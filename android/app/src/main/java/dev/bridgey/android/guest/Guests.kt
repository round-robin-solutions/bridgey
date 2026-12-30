package dev.bridgey.android.guest

import dev.bridgey.android.FILES_FAST_FEATURE_KEY
import dev.bridgey.android.FILES_PARALLEL_FEATURE_KEY
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress
import java.time.Duration
import java.time.ZonedDateTime
import org.json.JSONObject

/*
 * Guests (docs/protocol.md "Guests", guest_draft1): a device paired for a while, for sending things and nothing else.
 * The rules, apart from the coordinator that applies them; rust/client/src/guest.rs and Guests.swift hold the same ones,
 * and protocol/test-vectors/guest-v1.json checks all three.
 */

const val GUEST_FEATURE_KEY = "guest_draft1"

object GuestKinds {
    const val STATE = "guest.state"
    const val TEXT = "guest.text"
    const val TEXT_ACK = "guest.text.ack"
    const val WAIT = "guest.wait"
}

/** Where a guest link is: open, past its end time with a file still finishing, or over. */
enum class GuestPhase { OPEN, ENDING, OVER }

object GuestRules {
    const val HOUR_MILLIS = 3_600_000L

    /** The longest a guest link lasts from now, also after Extend. */
    const val MAX_MILLIS = 24 * HOUR_MILLIS

    /** A file already moving at the end time may finish within this. Nothing new starts, and it is never extended. */
    const val GRACE_MILLIS = 120_000L

    /** How far a clock may be behind the last time this phone saw before a start counts as "the clock moved back". */
    const val CLOCK_SLACK_MILLIS = 120_000L
    const val MAX_FILE_BYTES = 2L shl 30
    const val MAX_FILES = 200
    const val MAX_TOTAL_BYTES = 10L shl 30

    /** Files waiting for the person's answer at once, and how long the person has. The sender waits a little longer. */
    const val MAX_ASKS = 4
    const val ASK_WINDOW_MILLIS = 120_000L
    const val ASK_WAIT_MILLIS = 130_000L

    /** Links and texts together. */
    const val MAX_NOTES_PER_MINUTE = 20
    const val MAX_TEXT_BYTES = 32_768

    /** Every kind a guest link carries, in either direction. Anything else is dropped where it arrives, and never sent. */
    val OPEN_KINDS = setOf(
        "heartbeat.ping", "heartbeat.pong", "features.update", "files.offer", "files.accept", "files.chunk", "files.chunk.ack",
        "files.complete", "files.complete.ack", "files.rejected", "files.cancel", "files.cancel.ack", "quick.request",
        "quick.result", GuestKinds.STATE, GuestKinds.TEXT, GuestKinds.TEXT_ACK, GuestKinds.WAIT, "pairing.cancel",
    )

    /** What is left in the grace period: a file already moving finishes, or is cancelled. */
    val ENDING_KINDS = setOf(
        "heartbeat.ping", "heartbeat.pong", "files.chunk", "files.chunk.ack", "files.complete", "files.complete.ack",
        "files.rejected", "files.cancel", "files.cancel.ack", GuestKinds.STATE, "pairing.cancel",
    )

    /** The features a guest link shows, whatever the switches say. Everything else reads off. */
    val SHOWN = setOf("files", "links", GUEST_FEATURE_KEY, FILES_FAST_FEATURE_KEY, FILES_PARALLEL_FEATURE_KEY)

    fun phase(now: Long, expiresAt: Long): GuestPhase = when {
        now < expiresAt -> GuestPhase.OPEN
        now < expiresAt + GRACE_MILLIS -> GuestPhase.ENDING
        else -> GuestPhase.OVER
    }

    fun allowed(kind: String, phase: GuestPhase): Boolean = when (phase) {
        GuestPhase.OPEN -> kind in OPEN_KINDS
        GuestPhase.ENDING -> kind in ENDING_KINDS
        GuestPhase.OVER -> false
    }

    /**
     * A stored guest that must not come back after a start: its time is over, the clock is behind the last time this phone
     * saw, or its end is further away than any guest link lasts (the clock moved back, or the record is damaged).
     */
    fun overAtStart(wall: Long, expiresAt: Long, seenAt: Long): Boolean =
        wall >= expiresAt || wall + CLOCK_SLACK_MILLIS < seenAt || expiresAt > wall + MAX_MILLIS + CLOCK_SLACK_MILLIS

    /** The end of a guest link chosen for [millis] from [now]: at least a minute, at most 24 hours. */
    fun endsAt(now: Long, millis: Long): Long = now + millis.coerceIn(60_000L, MAX_MILLIS)

    /** Extend: an hour more, never past 24 hours from now. */
    fun extended(now: Long, endsAt: Long): Long = minOf(maxOf(endsAt, now) + HOUR_MILLIS, now + MAX_MILLIS)

    /** The end both choices give: the earlier one. */
    fun earliest(own: Long?, peer: Long?): Long? = listOfNotNull(own, peer).minOrNull()

    fun statePayload(secondsLeft: Long): ByteArray =
        JSONObject().put("version", 1).put("secondsLeft", secondsLeft).toString().toByteArray(Charsets.UTF_8)

    /** Whole seconds left, 0 when it ended; null for a payload this version does not take. */
    fun decodeState(plaintext: ByteArray): Long? {
        val payload = runCatching { JSONObject(plaintext.toString(Charsets.UTF_8)) }.getOrNull() ?: return null
        if (payload.opt("version") != 1) return null
        val seconds = (payload.opt("secondsLeft") as? Number)?.takeIf { it is Int || it is Long }?.toLong() ?: return null
        return seconds.takeIf { it in 0..MAX_MILLIS / 1_000 }
    }

    fun textPayload(text: String): ByteArray = JSONObject().put("version", 1).put("text", text).toString().toByteArray(Charsets.UTF_8)

    fun decodeText(plaintext: ByteArray): String? {
        val payload = runCatching { JSONObject(plaintext.toString(Charsets.UTF_8)) }.getOrNull() ?: return null
        if (payload.opt("version") != 1) return null
        return (payload.opt("text") as? String)?.takeIf { it.isNotEmpty() && it.toByteArray(Charsets.UTF_8).size <= MAX_TEXT_BYTES }
    }

    /**
     * The other device's features.update as a guest link reads it: every key outside [SHOWN] is off, so nothing that looks
     * at the map starts anything. A payload that does not parse goes on as it is and is refused by the decoder.
     */
    fun maskFeatures(plaintext: ByteArray): ByteArray {
        val payload = runCatching { JSONObject(plaintext.toString(Charsets.UTF_8)) }.getOrNull() ?: return plaintext
        val features = payload.optJSONObject("features") ?: return plaintext
        features.keys().asSequence().toList().filterNot(SHOWN::contains).forEach { key ->
            if (features.opt(key) == true) features.put(key, false)
        }
        return payload.toString().toByteArray(Charsets.UTF_8)
    }

    /**
     * Guests connect on the same network only: a private or link-local address, or one in this phone's own subnet. Never the
     * tailnet, a public address or a relay (tunnels are refused before this).
     */
    fun sameNetwork(peer: InetAddress?, local: InetAddress?): Boolean = when (peer) {
        is Inet4Address -> {
            val bytes = peer.address
            val tailnet = bytes[0].toInt() and 0xff == 100 && (bytes[1].toInt() and 0xff) in 64..127
            !tailnet && (peer.isLoopbackAddress || peer.isSiteLocalAddress || peer.isLinkLocalAddress ||
                local is Inet4Address && samePrefix(bytes, local.address, 3))
        }
        is Inet6Address -> !samePrefix(peer.address, TAILNET_V6, 6) && (peer.isLoopbackAddress || peer.isLinkLocalAddress ||
            local is Inet6Address && samePrefix(peer.address, local.address, 8))
        else -> false
    }

    private fun samePrefix(a: ByteArray, b: ByteArray, count: Int): Boolean = (0 until count).all { a[it] == b[it] }

    /** fd7a:115c:a1e0::/48. */
    private val TAILNET_V6 = byteArrayOf(0xfd.toByte(), 0x7a, 0x11, 0x5c, 0xa1.toByte(), 0xe0.toByte())
}

/** How long a guest stays, as the pairing sheet offers it. */
enum class GuestTime {
    HOUR, FOUR_HOURS, MIDNIGHT;

    fun millis(now: ZonedDateTime = ZonedDateTime.now()): Long = when (this) {
        HOUR -> GuestRules.HOUR_MILLIS
        FOUR_HOURS -> 4 * GuestRules.HOUR_MILLIS
        MIDNIGHT -> Duration.between(now, now.toLocalDate().plusDays(1).atStartOfDay(now.zone)).toMillis()
    }
}

/**
 * Guest time: the wall clock, except that it never runs backwards. A clock moved back is made up for by [counter], which
 * counts deep sleep too; a clock moved forward ends guests early, never late.
 */
class GuestClock(private val wall: () -> Long, private val counter: () -> Long, seenAt: Long = 0L) {
    private var at = maxOf(wall(), seenAt)
    private var counted = counter()

    @Synchronized fun now(): Long {
        val count = counter()
        at = maxOf(wall(), at + (count - counted).coerceAtLeast(0L))
        counted = count
        return at
    }
}

/** What one guest has used of its limits, for as long as the link lasts: a reconnect does not start it again. */
class GuestUsage {
    private var files = 0
    private var bytes = 0L
    private val notes = ArrayDeque<Long>()

    /** "Accept all from this guest". */
    @Volatile var acceptAll = false
    private var limitTold = false

    @Synchronized fun fits(size: Long): Boolean =
        size in 0..GuestRules.MAX_FILE_BYTES && files < GuestRules.MAX_FILES && bytes + size <= GuestRules.MAX_TOTAL_BYTES

    /** Counts an accepted file by its offered size, whether or not it arrives. */
    @Synchronized fun take(size: Long): Boolean = fits(size).also { if (it) { files++; bytes += size } }

    /** A link or a text at [now] (monotonic): false past the rate. */
    @Synchronized fun note(now: Long): Boolean {
        while (notes.isNotEmpty() && now - notes.first() >= 60_000L) notes.removeFirst()
        if (notes.size >= GuestRules.MAX_NOTES_PER_MINUTE) return false
        notes.addLast(now)
        return true
    }

    /** True once per guest link: the limit is said once. */
    @Synchronized fun tellLimit(): Boolean = !limitTold.also { limitTold = true }
}

/** A guest's record. [expiresAt] is the earlier of the end chosen here ([ownEndsAt]) and there ([peerEndsAt]). */
data class GuestRecord(val expiresAt: Long, val ownEndsAt: Long?, val peerEndsAt: Long?, val seenAt: Long)

/** A guest as the screens show it. [endsAt] is wall time, for "48 min left". */
data class GuestView(
    val deviceId: String,
    val name: String,
    val endsAt: Long,
    val ending: Boolean,
    /** Chosen on this phone: Extend and Accept all are here. */
    val own: Boolean,
    val acceptAll: Boolean,
    /** The other device takes text over the guest link. */
    val takesText: Boolean,
)

/** A guest's file waiting for Accept or Decline. */
data class GuestAsk(val transferId: String, val deviceId: String, val deviceName: String, val name: String, val size: Long)

/** Text from a guest, to read or copy. */
data class GuestText(val id: String, val deviceId: String, val deviceName: String, val text: String)
