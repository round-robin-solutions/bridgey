package dev.bridgey.android.media

import android.media.session.PlaybackState
import kotlin.math.abs
import org.json.JSONArray
import org.json.JSONObject

/*
 * What plays on this phone, for the person's other devices (draft media_peers_draft1, docs/protocol.md "Media of every
 * device"): which session is shown, what media.state says about it, and which commands it takes. No Android objects
 * here; PhoneMediaSource reads the sessions. Titles, artists and app names are never logged.
 */

/** This device takes part in media controls in every direction: advertised while Media is on, on protocol 2. */
const val MEDIA_PEERS_FEATURE_KEY = "media_peers_draft1"

/** `media.state` plaintext at most (docs/protocol.md). */
internal const val MEDIA_STATE_LIMIT = 32_768
private const val MAX_SECONDS = 604_800
private const val PLAYER_CHARS = 64
private const val TEXT_CHARS = 256

/** Only Macs show this key (always). Only they show other devices' players, so only they are told what plays here. */
const val MAC_ONLY_FEATURE_KEY = "handoff_takeover_draft1"

/**
 * This phone says what it plays only where both ends show `media` and `media_peers_draft1` and the other end shows it to
 * the person: never to another phone, a PC that would ignore it, or a restricted device.
 */
internal fun phoneMediaAllowed(
    mediaHere: Boolean, mediaThere: Boolean, peersThere: Boolean, showsPlayers: Boolean, protocol2: Boolean, restricted: Boolean,
): Boolean = mediaHere && mediaThere && peersThere && showsPlayers && protocol2 && !restricted

/** A media session as the choice sees it. [hasTrack]: paused or playing, with a title. */
internal data class PhoneMediaCandidate(val id: String, val playing: Boolean, val hasTrack: Boolean)

/**
 * The session to show: the one that plays (the last shown one first, so two players do not take turns), else the one
 * that played last, else the first with a track (Android lists the most recent first).
 */
internal fun choosePhoneMedia(sessions: List<PhoneMediaCandidate>, lastPlayed: String?): String? {
    val playing = sessions.filter { it.playing }
    return (playing.firstOrNull { it.id == lastPlayed } ?: playing.firstOrNull()
        ?: sessions.firstOrNull { it.id == lastPlayed && it.hasTrack } ?: sessions.firstOrNull { it.hasTrack })?.id
}

/** Buffering and skipping count as playing: a track change is not a stop. */
internal fun phoneMediaPlaying(state: Int): Boolean = when (state) {
    PlaybackState.STATE_PLAYING, PlaybackState.STATE_BUFFERING, PlaybackState.STATE_FAST_FORWARDING, PlaybackState.STATE_REWINDING,
    PlaybackState.STATE_SKIPPING_TO_NEXT, PlaybackState.STATE_SKIPPING_TO_PREVIOUS, PlaybackState.STATE_SKIPPING_TO_QUEUE_ITEM,
    -> true
    else -> false
}

/** `controls` of `media.state` from the playback state's actions. [volume]: this phone's media volume can be set. */
internal fun phoneMediaControls(actions: Long, playing: Boolean, durationSeconds: Int, volume: Boolean): List<String> = buildList {
    fun has(action: Long) = actions and action != 0L
    val either = has(PlaybackState.ACTION_PLAY_PAUSE)
    if (either || has(if (playing) PlaybackState.ACTION_PAUSE else PlaybackState.ACTION_PLAY)) add("toggle")
    if (either || has(PlaybackState.ACTION_PAUSE)) add("pause")
    if (has(PlaybackState.ACTION_SKIP_TO_NEXT)) add("next")
    if (has(PlaybackState.ACTION_SKIP_TO_PREVIOUS)) add("previous")
    if (durationSeconds > 0 && has(PlaybackState.ACTION_SEEK_TO)) add("seek")
    if (volume) add("volume")
}

/** Milliseconds as the wire's whole seconds; unknown (negative) is 0. */
internal fun phoneMediaSeconds(millis: Long): Int = (millis.coerceAtLeast(0) / 1000).coerceAtMost(MAX_SECONDS.toLong()).toInt()

/** One line of at most [max] characters, without control characters or half a surrogate pair at the end. */
internal fun phoneMediaText(value: CharSequence?, max: Int = TEXT_CHARS): String {
    val line = value?.toString().orEmpty().map { if (it.isISOControl()) ' ' else it }.joinToString("").trim()
    if (line.length <= max) return line
    return line.take(if (line[max - 1].isHighSurrogate()) max - 1 else max)
}

/** This phone's `media.state`. */
internal data class PhoneMediaState(
    val player: String,
    val title: String = "",
    val artist: String = "",
    val playing: Boolean = false,
    val position: Int = 0,
    val duration: Int = 0,
    val volume: Int = 0,
    val detail: String = "",
    val controls: List<String> = emptyList(),
    val artwork: String? = null,
) {
    /** The payload, without the artwork when it would be over the limit. */
    fun payload(): JSONObject {
        val payload = JSONObject().put("version", 1).put("player", phoneMediaText(player, PLAYER_CHARS)).put("title", phoneMediaText(title))
            .put("artist", phoneMediaText(artist)).put("playing", playing).put("position", position).put("duration", duration)
            .put("volume", volume).put("detail", phoneMediaText(detail)).put("controls", JSONArray(controls))
        if (artwork == null) return payload
        payload.put("artwork", artwork)
        if (payload.toString().toByteArray(Charsets.UTF_8).size > MEDIA_STATE_LIMIT) payload.remove("artwork")
        return payload
    }

    /** Different enough from what a device was told [elapsedMillis] ago: anything but the position, or a jump of 2 s or more. */
    fun differs(told: PhoneMediaState, elapsedMillis: Long): Boolean {
        if (copy(position = 0) != told.copy(position = 0)) return true
        val expected = (told.position + if (told.playing) elapsedMillis / 1000 else 0L).let { if (duration > 0) it.coerceAtMost(duration.toLong()) else it }
        return abs(expected - position) >= 2
    }

    companion object {
        /** Nothing plays, or [detail] says why this phone cannot tell. */
        fun nothing(detail: String = "") = PhoneMediaState(player = "Off", detail = detail)
    }
}

/** A checked `quick.request` media action. [amount]: seconds for seek, 0 to 100 for volume. */
internal data class PhoneMediaCommand(val action: String, val amount: Int? = null) {
    companion object {
        fun parse(action: String?, value: String?): PhoneMediaCommand? = when (action) {
            "toggle", "pause", "next", "previous" -> PhoneMediaCommand(action)
            "seek" -> value?.toIntOrNull()?.takeIf { it in 0..MAX_SECONDS }?.let { PhoneMediaCommand(action, it) }
            "volume" -> value?.toIntOrNull()?.takeIf { it in 0..100 }?.let { PhoneMediaCommand(action, it) }
            else -> null
        }
    }
}
