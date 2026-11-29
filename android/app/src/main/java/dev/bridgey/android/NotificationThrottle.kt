package dev.bridgey.android

import kotlin.math.ceil
import kotlin.math.max

/** A notification as NotificationManager knows it: its tag and ID. */
internal data class NotificationKey(val tag: String?, val id: Int)

/** How soon a notification has to reach the shade. */
enum class NotificationUrgency {
    /**
     * Status, progress, received files and notices: at most one update per notification per interval, and new ones
     * too, within the app's ceiling.
     */
    NORMAL,

    /**
     * Prompts, calls, codes, pairing and final states: posted at once, unless Android would drop it as an update over
     * its rate, and then as soon as it would not.
     */
    IMMEDIATE,
}

/**
 * The throttle's limits, in Android's own measure (see [EnqueueRate]). Android drops updates once a package is over
 * 5 a second; the ceilings leave room below that. Normal posts at their ceiling leave Android's estimate, just after
 * one, at [ceilingPerSecond] / 0.7 (4.3 a second for 3), under [immediateCeilingPerSecond]: a prompt or call update
 * never waits behind status traffic.
 */
internal data class NotificationLimits(
    val ceilingPerSecond: Double = 3.0,
    val immediateCeilingPerSecond: Double = 4.5,
    val minIntervalMs: Long = 500,
    /** Android's estimate from an earlier process is not known: assume it had just posted at this rate. */
    val assumedStartPerSecond: Double = 4.0,
)

/**
 * Android's estimate of a package's notification enqueue rate (RateEstimator in AOSP): an exponentially weighted mean
 * of the time between accepted enqueues, in seconds. NotificationManagerService checks it before each update and
 * drops the update when the rate an enqueue now would give is over 5 a second; every accepted enqueue, new
 * notification or update, moves it.
 */
internal class EnqueueRate(private var lastAt: Long?, private var interarrivalSeconds: Double) {
    /** The rate Android would see for an enqueue at [now] (milliseconds). */
    fun rateAt(now: Long): Double = lastAt?.let { 1.0 / estimate(now, it) } ?: 0.0

    fun record(now: Long) {
        lastAt?.let { interarrivalSeconds = estimate(now, it) }
        lastAt = now
    }

    /** The first moment at or after [now] when an enqueue would be seen at no more than [ceiling] a second. */
    fun allowedAt(now: Long, ceiling: Double): Long {
        val last = lastAt ?: return now
        val gapSeconds = (1.0 / ceiling - ALPHA * interarrivalSeconds) / (1.0 - ALPHA)
        if (gapSeconds <= MIN_GAP_SECONDS) return now
        return max(now, last + ceil(gapSeconds * 1000.0).toLong())
    }

    private fun estimate(now: Long, last: Long): Double =
        ALPHA * interarrivalSeconds + (1.0 - ALPHA) * max((now - last) / 1000.0, MIN_GAP_SECONDS)

    private companion object {
        const val ALPHA = 0.7
        const val MIN_GAP_SECONDS = 0.0005
    }
}

/**
 * Every notification post and removal of the app goes through one of these (AppNotifications), so the app stays under
 * the rate at which Android sheds notification updates ("Package enqueue rate is 5.2. Shedding ..." in the system
 * log, and the update is lost).
 *
 * - An [NotificationUrgency.IMMEDIATE] new notification (a call, a code, a prompt) goes out at once: Android never
 *   sheds new notifications.
 * - A [NotificationUrgency.NORMAL] new notification (a received file, a transfer starting, a notice) waits while the
 *   app's rate, measured as Android measures it, is over the ceiling. Android would take it, but every post moves its
 *   estimate, and a burst of new ones (a batch of small files, 28 Nov 2026 soak) leaves the next update over 5 a second.
 *   Before this process has posted anything there is no burst of its own to make room for, so the first goes at once.
 * - An update waits until its notification's last post is [NotificationLimits.minIntervalMs] old (or the interval
 *   given) and until the app's rate would stay at or under the ceiling. While it waits a newer update replaces it in
 *   its place in the queue: the latest state wins.
 * - An [NotificationUrgency.IMMEDIATE] update skips the interval and the queue of normal posts, and waits only while
 *   Android would shed it.
 * - A removal goes out at once and takes any waiting post for that notification with it, so a late update can never
 *   bring back a notification the app removed, and a transfer's final state stays final.
 *
 * Waiting posts go out in the order they first waited, immediate ones first, from [flush], which [wakeAt] asks to be
 * called at a clock time. [prepare] (building the notification) runs outside the throttle's lock, on the caller's
 * thread for a post made at once and in [flush] for a waiting one; [post] and [remove] (the calls to Android) run
 * under it. The rate counts a post when [post] is called, under the lock, so it follows the order and the moments
 * Android sees: a post that another thread's post overtook while it was being built, and that would now be over the
 * ceiling, waits again instead. Each post takes a ticket when it is let go, and a post whose ticket is older than the
 * last post or removal Android has seen for that notification is dropped, so Android sees each notification's states
 * in the order the app made them.
 */
internal class NotificationThrottle<P, R : Any>(
    private val clock: () -> Long,
    private val wakeAt: (Long) -> Unit,
    private val prepare: (P) -> R?,
    private val post: (NotificationKey, R) -> Boolean,
    private val remove: (NotificationKey) -> Unit,
    private val limits: NotificationLimits = NotificationLimits(),
    shown: Collection<NotificationKey> = emptyList(),
) {
    private class Waiting<P>(var payload: P, var urgency: NotificationUrgency, var minIntervalMs: Long)

    private val lock = Any()
    private val shown = HashSet(shown)

    // What Android holds now as far as the throttle knows: a post to one of these is an update there.
    private val onAndroid = HashSet(shown)
    private val postedAt = HashMap<NotificationKey, Long>()
    private val waiting = LinkedHashMap<NotificationKey, Waiting<P>>()

    // Posts let go and not yet made, per notification, and the newest ticket Android has seen for each of those.
    private val inFlight = HashMap<NotificationKey, Int>()
    private val applied = HashMap<NotificationKey, Long>()
    private var tickets = 0L

    // The newest ticket let go per notification: a post sent back to wait gives way to a newer one.
    private val latest = HashMap<NotificationKey, Long>()

    // Android's estimate from an earlier process of the app is not known here: start as if the app had just posted at
    // 4 a second, which costs at most a fraction of a second before the first update.
    private val rate = EnqueueRate(clock(), 1.0 / limits.assumedStartPerSecond)
    private var postedYet = false
    private var wakeTime: Long? = null

    /**
     * Posts [payload] as [key] now, or keeps it until it may go. False only when a post made now failed (a waiting
     * update reports nothing).
     */
    fun notify(key: NotificationKey, payload: P, urgency: NotificationUrgency = NotificationUrgency.NORMAL, minIntervalMs: Long = limits.minIntervalMs): Boolean {
        var paced = false
        val ticket = synchronized(lock) {
            val now = clock()
            val already = waiting[key]
            paced = key in shown || urgency == NotificationUrgency.NORMAL
            if (already != null) {
                already.payload = payload
                already.urgency = maxOf(already.urgency, urgency)
                already.minIntervalMs = minIntervalMs
            } else if (paced && (readyAt(key, urgency, minIntervalMs, now) > now || nextReady(now, urgency) != null)) {
                waiting[key] = Waiting(payload, urgency, minIntervalMs)
            } else {
                return@synchronized letGo(key, now)
            }
            scheduleLocked(now)
            return true
        }
        return send(key, ticket, Waiting(payload, urgency, minIntervalMs), paced)
    }

    /** Removes [key] now, with any update still waiting for it. */
    fun cancel(key: NotificationKey) = synchronized(lock) {
        waiting.remove(key)
        shown.remove(key)
        onAndroid.remove(key)
        postedAt.remove(key)
        latest.remove(key)
        supersede(key)
        remove(key)
    }

    /** [key] was posted outside [notify] (Service.startForeground, which cannot wait): counted, and any waiting update dropped. */
    fun posted(key: NotificationKey) = synchronized(lock) {
        val now = clock()
        waiting.remove(key)
        supersede(key)
        record(now)
        shown.add(key)
        onAndroid.add(key)
        postedAt[key] = now
    }

    /** The notifications the throttle has posted or is holding an update for. */
    fun known(): Set<NotificationKey> = synchronized(lock) { shown + waiting.keys }

    /** Posts every waiting update that may go now; called back through [wakeAt]. */
    fun flush() {
        synchronized(lock) { wakeTime = null }
        while (true) {
            val (key, ticket, next) = synchronized(lock) {
                val now = clock()
                val key = nextReady(now, NotificationUrgency.NORMAL)
                val next = key?.let(waiting::remove)
                if (key == null || next == null) {
                    scheduleLocked(now)
                    return
                }
                Triple(key, letGo(key, now), next)
            }
            // Everything that waits keeps to the rate.
            send(key, ticket, next, paced = true)
        }
    }

    /** Gives a post its ticket; the rate counts it when it reaches Android ([send]). */
    private fun letGo(key: NotificationKey, now: Long): Long {
        shown.add(key)
        postedAt[key] = now
        inFlight[key] = (inFlight[key] ?: 0) + 1
        return (++tickets).also { latest[key] = it }
    }

    /** A removal or a foreground post reached Android: posts let go before it are now stale. */
    private fun supersede(key: NotificationKey) {
        if (key in inFlight) applied[key] = ++tickets
    }

    /** Builds and posts [entry]; [paced] (everything but a new immediate notification) keeps to the rate. */
    private fun send(key: NotificationKey, ticket: Long, entry: Waiting<P>, paced: Boolean): Boolean {
        val ready = prepare(entry.payload)
        synchronized(lock) {
            val now = clock()
            val current = ticket > (applied[key] ?: 0L)
            // Another post reached Android while this one was built: if it would now go over the ceiling, it waits again
            // (or gives way to a newer post of the same notification).
            val over = current && ready != null && paced && (postedYet || key in onAndroid) &&
                rate.rateAt(now) > ceiling(entry.urgency) + RATE_TOLERANCE
            val ok = when {
                !current -> true
                ready == null -> false
                over -> {
                    if (latest[key] == ticket && key !in waiting) waiting[key] = entry
                    true
                }
                else -> {
                    record(now)
                    onAndroid.add(key)
                    post(key, ready)
                }
            }
            if (current && !over) applied[key] = ticket
            val left = (inFlight[key] ?: 1) - 1
            if (left > 0) {
                inFlight[key] = left
            } else {
                inFlight.remove(key)
                applied.remove(key)
            }
            if (over) scheduleLocked(now)
            return ok
        }
    }

    private fun ceiling(urgency: NotificationUrgency) =
        if (urgency == NotificationUrgency.IMMEDIATE) limits.immediateCeilingPerSecond else limits.ceilingPerSecond

    private fun record(now: Long) {
        rate.record(now)
        postedYet = true
    }

    private fun readyAt(key: NotificationKey, urgency: NotificationUrgency, minIntervalMs: Long, now: Long): Long {
        val own = if (urgency == NotificationUrgency.IMMEDIATE) now else (postedAt[key]?.plus(minIntervalMs) ?: now)
        // A new notification is never shed: before this process has posted, nothing of its own needs the room.
        if (!postedYet && key !in shown) return own
        return max(own, rate.allowedAt(now, ceiling(urgency)))
    }

    /** The first waiting update of at least [atLeast] urgency that may go at [now]: immediate ones first, then in order. */
    private fun nextReady(now: Long, atLeast: NotificationUrgency): NotificationKey? {
        for (urgency in listOf(NotificationUrgency.IMMEDIATE, NotificationUrgency.NORMAL)) {
            if (urgency < atLeast) break
            for ((key, entry) in waiting) {
                if (entry.urgency == urgency && readyAt(key, urgency, entry.minIntervalMs, now) <= now) return key
            }
        }
        return null
    }

    private companion object {
        /** Floating point slack between the rate at a moment and [EnqueueRate.allowedAt], so a post is never sent back forever. */
        const val RATE_TOLERANCE = 1e-6
    }

    private fun scheduleLocked(now: Long) {
        if (waiting.isEmpty()) return
        val next = waiting.entries.minOf { (key, entry) -> readyAt(key, entry.urgency, entry.minIntervalMs, now) }
        val current = wakeTime
        if (current != null && current <= next) return
        wakeTime = next
        wakeAt(next)
    }
}
