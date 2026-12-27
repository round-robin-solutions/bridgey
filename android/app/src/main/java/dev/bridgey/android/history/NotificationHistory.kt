package dev.bridgey.android.history

import android.app.Notification
import android.content.Context
import android.content.SharedPreferences
import android.os.Process
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** How the page lists the history. */
enum class HistoryView(val key: String) {
    /** By day, newest first. */
    LATEST("latest"),

    /** One group per app, the app that posted last on top. */
    APPS("apps"),

    /** One group per app, by name. */
    NAMES("names"),
}

/** The person's choices, on this phone only. Off until turned on. */
data class HistoryChoices(
    val on: Boolean = false,
    /** When it was last turned on: a conversation's older messages stay out. */
    val since: Long = 0,
    /** Apps that are not kept, package to name. */
    val excluded: Map<String, String> = emptyMap(),
    val view: HistoryView = HistoryView.LATEST,
)

/** The one thread all of the history's reading and writing runs on. */
internal interface HistoryThread {
    fun run(task: () -> Unit)
    fun later(delayMillis: Long, task: () -> Unit)
}

/**
 * Notification history: [posted] and [removed] come from the notification listener, before any forwarding rule, and
 * cost it only the reading of a few strings. The rest runs on [thread], with writes in batches. The rows are opened in
 * memory only while the page shows them ([show] to [hide]).
 */
class NotificationHistory internal constructor(
    private val store: HistoryStore,
    private val preferences: SharedPreferences,
    private val thread: HistoryThread,
    private val appName: (String) -> String,
    /** Android's own words for a notification it hid a code from. */
    private val hiddenText: () -> String?,
    private val clock: () -> Long = System::currentTimeMillis,
) {
    private val mutableChoices = MutableStateFlow(read())
    val choices: StateFlow<HistoryChoices> = mutableChoices.asStateFlow()

    private val mutableEntries = MutableStateFlow<List<HistoryEntry>?>(null)

    /** Newest first; null while the page is closed or still loading. */
    val entries: StateFlow<List<HistoryEntry>?> = mutableEntries.asStateFlow()

    private val mutableCount = MutableStateFlow(0)
    val count: StateFlow<Int> = mutableCount.asStateFlow()

    // From here on: touched on [thread] only.
    private var lastId = 0L
    private val capture = HistoryCapture { ++lastId }
    private var ready = false
    private var viewers = 0
    private val waiting = LinkedHashMap<Long, HistoryEntry>()
    private var flushPlanned = false
    private var writtenSincePrune = 0
    private var prunedAt = 0L

    /** Deleted since the last [clear]: Undo never brings back what was erased. */
    private val deleted = HashSet<Long>()

    /** Old entries go even while the history is off or nothing arrives. */
    fun start() = thread.later(START_DELAY_MILLIS, ::upkeep)

    private fun upkeep() {
        prune()
        thread.later(UPKEEP_MILLIS, ::upkeep)
    }

    /** Whether a notification from this app is kept: cheap, asked for every notification on the listener's thread. */
    fun keeps(packageName: String): Boolean = mutableChoices.value.let { it.on && packageName !in it.excluded }

    /** On the listener's thread. */
    internal fun posted(notification: Notification, systemKey: String, packageName: String, postedAt: Long) {
        if (!keeps(packageName)) return
        postedNotification(notification, systemKey, packageName, postedAt)?.let { posted(it) }
    }

    internal fun posted(posted: PostedNotification) = thread.run {
        // Turned off, or the app excluded, while this waited its turn.
        if (!keeps(posted.packageName)) return@run
        prepare()
        val taken = capture.take(posted, appName(posted.packageName), clock(), mutableChoices.value.since, hiddenText())
        if (taken.isEmpty()) return@run
        taken.forEach {
            waiting[it.id] = it
            deleted -= it.id
        }
        shown { current -> taken + current.filterNot { old -> taken.any { it.id == old.id } } }
        if (waiting.size >= BATCH) flush() else planFlush()
    }

    /** On the listener's thread. */
    fun removed(systemKey: String) {
        if (mutableChoices.value.on) thread.run { capture.removed(systemKey, clock()) }
    }

    fun setOn(on: Boolean) = change { if (on == it.on) it else it.copy(on = on, since = if (on) clock() else it.since) }

    fun turnOff(delete: Boolean) {
        setOn(false)
        if (delete) clear()
    }

    fun setView(view: HistoryView) = change { it.copy(view = view) }

    fun exclude(packageName: String, name: String) = change { it.copy(excluded = it.excluded + (packageName to name)) }

    fun include(packageName: String) = change { it.copy(excluded = it.excluded - packageName) }

    /** The page is open: load the entries and keep them up to date. */
    fun show() = thread.run {
        viewers++
        flush()
        prune()
        if (mutableEntries.value == null) mutableEntries.value = store.load(clock())
    }

    fun hide() = thread.run {
        viewers = (viewers - 1).coerceAtLeast(0)
        if (viewers == 0) mutableEntries.value = null
    }

    fun delete(entries: List<HistoryEntry>) = thread.run {
        flush()
        val ids = entries.mapTo(HashSet()) { it.id }
        deleted += ids
        store.delete(ids)
        shown { current -> current.filterNot { it.id in ids } }
        recount()
    }

    /** Undo of [delete]. */
    fun restore(entries: List<HistoryEntry>) = thread.run {
        val back = entries.filter { deleted.remove(it.id) }
        store.write(back)
        shown { current -> current + back }
        recount()
    }

    /** Every entry of one app; [then] gets them, for Undo. */
    fun deleteApp(packageName: String, then: (List<HistoryEntry>) -> Unit = {}) = thread.run {
        flush()
        val entries = (mutableEntries.value ?: store.load(clock())).filter { it.packageName == packageName }
        delete(entries)
        then(entries)
    }

    /** Everything goes, with the key it was sealed with, and cannot be undone. The choices stay. */
    fun clear() = thread.run {
        waiting.clear()
        deleted.clear()
        capture.forget()
        store.clear()
        shown { emptyList() }
        mutableCount.value = 0
    }

    private fun prepare() {
        if (ready) return
        ready = true
        // From the clock at least: numbers must not start again over stored entries when the Keystore does not answer now.
        lastId = maxOf(lastId, store.lastId(), clock())
        capture.seed(store.load(clock(), SEED_ENTRIES))
    }

    private fun planFlush() {
        if (flushPlanned) return
        flushPlanned = true
        thread.later(FLUSH_MILLIS) {
            flushPlanned = false
            flush()
        }
    }

    private fun flush() {
        if (waiting.isEmpty()) return
        store.write(waiting.values)
        writtenSincePrune += waiting.size
        waiting.clear()
        if (writtenSincePrune >= PRUNE_EVERY || clock() - prunedAt >= HOUR_MILLIS) prune() else recount()
    }

    private fun prune() {
        writtenSincePrune = 0
        prunedAt = clock()
        if (!store.exists) return
        store.prune(prunedAt)
        recount()
    }

    private fun recount() {
        mutableCount.value = store.count()
    }

    private fun shown(change: (List<HistoryEntry>) -> List<HistoryEntry>) {
        mutableEntries.value = mutableEntries.value?.let { change(it).sortedWith(NewestFirst) }
    }

    @Synchronized
    private fun change(update: (HistoryChoices) -> HistoryChoices) {
        val next = update(mutableChoices.value)
        if (next == mutableChoices.value) return
        preferences.edit()
            .putBoolean(KEY_ON, next.on)
            .putLong(KEY_SINCE, next.since)
            .putString(KEY_VIEW, next.view.key)
            .putStringSet(KEY_EXCLUDED, next.excluded.mapTo(HashSet()) { (packageName, name) -> "$packageName\n$name" })
            .apply()
        mutableChoices.value = next
    }

    private fun read() = HistoryChoices(
        on = preferences.getBoolean(KEY_ON, false),
        since = preferences.getLong(KEY_SINCE, 0),
        excluded = preferences.getStringSet(KEY_EXCLUDED, null).orEmpty().associate { it.substringBefore('\n') to it.substringAfter('\n') },
        view = preferences.getString(KEY_VIEW, null).let { key -> HistoryView.entries.firstOrNull { it.key == key } } ?: HistoryView.LATEST,
    )

    companion object {
        /** Its own file, which settings sync does not read. */
        const val PREFERENCES = "bridgey.notification_history"
        const val KEY_ON = "on"
        private const val KEY_SINCE = "since"
        private const val KEY_VIEW = "view"
        private const val KEY_EXCLUDED = "excluded"

        internal const val FLUSH_MILLIS = 3_000L
        internal const val BATCH = 50
        private const val SEED_ENTRIES = 500
        private const val PRUNE_EVERY = 100
        private const val HOUR_MILLIS = 60 * 60_000L
        private const val UPKEEP_MILLIS = 6 * HOUR_MILLIS
        private const val START_DELAY_MILLIS = 5_000L

        fun create(context: Context, hiddenText: () -> String?): NotificationHistory {
            val directory = File(context.noBackupFilesDir, HistoryStore.DIRECTORY)
            val names = HashMap<String, String>()
            return NotificationHistory(
                HistoryStore(directory, KeystoreHistoryKeys(File(directory, HistoryStore.KEY_FILE_NAME))),
                context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE),
                BackgroundThread(),
                appName = { packageName ->
                    names[packageName] ?: runCatching {
                        context.packageManager.getApplicationLabel(context.packageManager.getApplicationInfo(packageName, 0)).toString()
                    }.getOrNull()?.also { names[packageName] = it } ?: packageName
                },
                hiddenText = hiddenText,
            )
        }
    }
}

private class BackgroundThread : HistoryThread {
    private val executor = Executors.newSingleThreadScheduledExecutor { task ->
        Thread({
            Process.setThreadPriority(Process.THREAD_PRIORITY_BACKGROUND)
            task.run()
        }, "bridgey-notification-history").apply { isDaemon = true }
    }

    override fun run(task: () -> Unit) = executor.execute(guarded(task))

    override fun later(delayMillis: Long, task: () -> Unit) {
        executor.schedule(guarded(task), delayMillis, TimeUnit.MILLISECONDS)
    }

    /** History is a convenience: whatever goes wrong here must not take the app down. */
    private fun guarded(task: () -> Unit) = Runnable { runCatching(task) }
}
