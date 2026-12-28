package dev.bridgey.android.media

import android.annotation.SuppressLint
import android.content.ComponentName
import android.content.Context
import android.database.ContentObserver
import android.graphics.Bitmap
import android.media.AudioAttributes
import android.media.AudioManager
import android.media.MediaMetadata
import android.media.session.MediaController
import android.media.session.MediaSession
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import android.util.Base64
import dev.bridgey.android.BridgeyNotificationListenerService
import dev.bridgey.android.R
import java.io.ByteArrayOutputStream
import java.util.UUID
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

/**
 * This phone's player for the person's other devices (draft media_peers_draft1). It listens to the media sessions only
 * while a device shows them, and sends `media.state` when something changes: no timer, so a sleeping phone stays asleep.
 * It keeps its own observers beside [AndroidCallMediaPlatform], which pauses and restores around calls and is not told
 * about anything here: to it a command from a Mac is the person's own change. Every method runs on the main thread.
 */
@SuppressLint("MissingPermission") // Enabled NotificationListener component is the documented alternative to MEDIA_CONTENT_CONTROL.
class PhoneMediaSource(
    context: Context,
    private val scope: CoroutineScope,
    /** The devices that show this phone's player now, and the session each is connected on. */
    private val peers: () -> Map<String, String>,
    private val send: (deviceId: String, sessionId: String, payload: JSONObject) -> Unit,
    private val notificationListener: ComponentName = ComponentName(context, BridgeyNotificationListenerService::class.java),
    private val handler: Handler = Handler(Looper.getMainLooper()),
    /** Whether what an app plays may be shown on other devices. */
    private val allowed: (packageName: String) -> Boolean = { true },
) {
    private val context = context.applicationContext
    private val sessions = this.context.getSystemService(MediaSessionManager::class.java)
    private val audio = this.context.getSystemService(AudioManager::class.java)

    private class Told(val sessionId: String, val state: PhoneMediaState, val at: Long)

    private val told = mutableMapOf<String, Told>()
    private val tracked = linkedMapOf<MediaSession.Token, Tracked>()
    private var listening = false

    /** Android let Bridgey list the sessions: notification access is on. */
    private var access = false
    private var lastPlayed: String? = null
    private var lastVolume = -1

    private inner class Tracked(val controller: MediaController) {
        val id: String = UUID.randomUUID().toString()
        var state: PlaybackState? = controller.playbackState
        var title = ""
        var artist = ""
        var duration = 0

        /** The picture as the app gave it, until it is made small enough to send. */
        var picture: Bitmap? = null
        var shrinking = false
        var artwork: String? = null
        val player: String by lazy {
            val label = runCatching {
                context.packageManager.getApplicationLabel(context.packageManager.getApplicationInfo(controller.packageName, 0)).toString()
            }.getOrNull()
            label?.ifBlank { null } ?: context.getString(R.string.media_player_unknown)
        }

        val callback = object : MediaController.Callback() {
            override fun onPlaybackStateChanged(state: PlaybackState?) { this@Tracked.state = state; changed() }
            override fun onMetadataChanged(metadata: MediaMetadata?) { read(metadata); changed() }
            override fun onAudioInfoChanged(info: MediaController.PlaybackInfo) { changed() }
            override fun onSessionDestroyed() { forget(controller.sessionToken); changed() }
        }

        init { read(controller.metadata) }

        private fun read(metadata: MediaMetadata?) {
            fun text(vararg keys: String) = keys.firstNotNullOfOrNull { key -> phoneMediaText(metadata?.getText(key)).ifEmpty { null } }.orEmpty()
            val newTitle = text(MediaMetadata.METADATA_KEY_TITLE, MediaMetadata.METADATA_KEY_DISPLAY_TITLE)
            val newArtist = text(MediaMetadata.METADATA_KEY_ARTIST, MediaMetadata.METADATA_KEY_ALBUM_ARTIST, MediaMetadata.METADATA_KEY_DISPLAY_SUBTITLE)
            duration = phoneMediaSeconds(metadata?.getLong(MediaMetadata.METADATA_KEY_DURATION) ?: 0)
            // Addresses of pictures are left alone: nothing is fetched for this.
            picture = listOf(MediaMetadata.METADATA_KEY_ALBUM_ART, MediaMetadata.METADATA_KEY_ART, MediaMetadata.METADATA_KEY_DISPLAY_ICON)
                .firstNotNullOfOrNull { key -> metadata?.getBitmap(key) }
            if (newTitle != title || newArtist != artist) artwork = null
            title = newTitle
            artist = newArtist
        }

        val playing: Boolean get() = state?.let { phoneMediaPlaying(it.state) } == true

        fun candidate(): PhoneMediaCandidate {
            val usage = controller.playbackInfo?.audioAttributes?.usage
            // A call's own session is not media.
            val call = usage == AudioAttributes.USAGE_VOICE_COMMUNICATION || usage == AudioAttributes.USAGE_VOICE_COMMUNICATION_SIGNALLING
            return PhoneMediaCandidate(id, playing && !call, !call && title.isNotEmpty() && (playing || state?.state == PlaybackState.STATE_PAUSED))
        }

        fun controls(): List<String> = phoneMediaControls(state?.actions ?: 0, playing, duration, volumeCanChange(this))

        fun wire(): PhoneMediaState {
            val position = state?.let {
                val moving = it.state == PlaybackState.STATE_PLAYING
                callMediaPosition(it.position, it.playbackSpeed, it.lastPositionUpdateTime, SystemClock.elapsedRealtime(), moving)
            } ?: 0L
            return PhoneMediaState(
                player = player, title = title, artist = artist, playing = playing,
                position = phoneMediaSeconds(position).let { if (duration > 0) it.coerceAtMost(duration) else it },
                duration = duration, volume = volume(), controls = controls(), artwork = artwork,
            )
        }
    }

    private val sessionListener = MediaSessionManager.OnActiveSessionsChangedListener { controllers ->
        if (listening) { track(controllers.orEmpty()); changed() }
    }

    // There is no public broadcast for a stream's volume: a settings change is the hint, the stream itself the answer.
    private val volumeListener = object : ContentObserver(handler) {
        override fun onChange(selfChange: Boolean) { if (volume() != lastVolume) changed() }
    }

    /** One pass for a burst of callbacks: a track change comes as several. */
    private var waiting = false
    private val pass = Runnable { waiting = false; publish() }
    private fun changed() {
        if (!listening || waiting) return
        waiting = true
        handler.postDelayed(pass, SETTLE_MILLIS)
    }

    /** A device connected, left, or its or this phone's Media switch changed. */
    fun peersChanged() {
        val current = peers()
        told.entries.removeAll { (id, last) -> current[id] != last.sessionId }
        if (current.isEmpty()) { stop(); return }
        if (!listening) start()
        publish()
    }

    /** Notification access came or went. */
    fun accessChanged() {
        if (!listening) return
        val last = told.toMap()
        stop()
        told.putAll(last)
        peersChanged()
    }

    /** The phone is awake to answer a device's heartbeat: put right a position that drifted (speed, a missed change). */
    fun heartbeat() { if (listening && access) publish() }

    fun stop() {
        handler.removeCallbacks(pass)
        waiting = false
        if (access) {
            runCatching { sessions?.removeOnActiveSessionsChangedListener(sessionListener) }
            runCatching { context.contentResolver.unregisterContentObserver(volumeListener) }
        }
        tracked.keys.toList().forEach(::forget)
        told.clear()
        listening = false
        access = false
        lastPlayed = null
    }

    /** Runs a command from a device on the session it was shown; false when the player does not offer it. */
    fun command(action: String?, value: String?): Boolean {
        val command = PhoneMediaCommand.parse(action, value) ?: return false
        val shown = shown() ?: return false
        if (command.action !in shown.controls()) return false
        val transport = shown.controller.transportControls
        return runCatching {
            when (command.action) {
                "toggle" -> if (shown.playing) transport.pause() else transport.play()
                "pause" -> transport.pause()
                "next" -> transport.skipToNext()
                "previous" -> transport.skipToPrevious()
                "seek" -> transport.seekTo((command.amount ?: 0) * 1000L)
                "volume" -> setVolume(command.amount ?: 0)
            }
            changed()
            true
        }.getOrDefault(false)
    }

    private fun start() {
        listening = true
        val manager = sessions ?: return
        access = try {
            manager.addOnActiveSessionsChangedListener(sessionListener, notificationListener, handler)
            track(manager.getActiveSessions(notificationListener))
            context.contentResolver.registerContentObserver(Settings.System.CONTENT_URI, true, volumeListener)
            true
        } catch (_: SecurityException) {
            runCatching { manager.removeOnActiveSessionsChangedListener(sessionListener) }
            false
        }
    }

    private fun track(controllers: List<MediaController>) {
        val current = controllers.take(MAX_SESSIONS).associateBy { it.sessionToken }
        tracked.keys.filterNot(current::containsKey).forEach(::forget)
        // The system's order is kept: the most recent first.
        val known = tracked.toMap()
        tracked.clear()
        current.forEach { (token, controller) ->
            tracked[token] = known[token] ?: Tracked(controller).also { controller.registerCallback(it.callback, handler) }
        }
    }

    private fun forget(token: MediaSession.Token) {
        tracked.remove(token)?.let { gone -> runCatching { gone.controller.unregisterCallback(gone.callback) } }
    }

    private fun shown(): Tracked? {
        val id = choosePhoneMedia(tracked.values.filter { allowed(it.controller.packageName.orEmpty()) }.map { it.candidate() }, lastPlayed) ?: return null
        return tracked.values.firstOrNull { it.id == id }?.also { if (it.playing) lastPlayed = it.id }
    }

    private fun publish() {
        val current = peers()
        if (current.isEmpty()) { stop(); return }
        val shown = shown()
        val picture = shown?.picture
        if (shown != null && picture != null) {
            // The small picture first, so a new track goes out once and with it.
            if (shown.shrinking) return
            shown.shrinking = true
            scope.launch(Dispatchers.Default) {
                val small = runCatching { smallArtwork(picture) }.getOrNull()
                withContext(Dispatchers.Main) {
                    shown.shrinking = false
                    if (shown.picture === picture) { shown.picture = null; shown.artwork = small }
                    if (listening) publish()
                }
            }
            return
        }
        lastVolume = volume()
        val state = when {
            shown != null -> shown.wire()
            access -> PhoneMediaState.nothing()
            else -> PhoneMediaState.nothing(context.getString(R.string.media_peers_needs_access))
        }
        val now = SystemClock.elapsedRealtime()
        for ((deviceId, sessionId) in current) {
            val last = told[deviceId]
            if (last != null && last.sessionId == sessionId && !state.differs(last.state, now - last.at)) continue
            told[deviceId] = Told(sessionId, state, now)
            send(deviceId, sessionId, state.payload())
        }
    }

    private fun volume(): Int {
        val manager = audio ?: return 0
        val max = manager.getStreamMaxVolume(AudioManager.STREAM_MUSIC)
        return if (max <= 0) 0 else (manager.getStreamVolume(AudioManager.STREAM_MUSIC) * 100f / max).roundToInt().coerceIn(0, 100)
    }

    /** The media volume is this session's only while it plays on this phone; a cast has its own. */
    private fun volumeCanChange(session: Tracked): Boolean = audio?.isVolumeFixed == false &&
        session.controller.playbackInfo?.playbackType != MediaController.PlaybackInfo.PLAYBACK_TYPE_REMOTE

    private fun setVolume(percent: Int) {
        val manager = audio ?: return
        val index = (percent * manager.getStreamMaxVolume(AudioManager.STREAM_MUSIC) / 100f).roundToInt()
        manager.setStreamVolume(AudioManager.STREAM_MUSIC, index, 0)
    }

    companion object {
        private const val MAX_SESSIONS = 32
        private const val SETTLE_MILLIS = 150L
        private const val ARTWORK_PIXELS = 128
        private const val ARTWORK_BYTES = 16 * 1024

        /** Base64 JPEG, at most 128 pixels a side and 16 KiB, as `media.state` allows; null when it will not fit. */
        internal fun smallArtwork(picture: Bitmap): String? {
            val longest = maxOf(picture.width, picture.height)
            if (longest <= 0) return null
            val scale = minOf(1f, ARTWORK_PIXELS.toFloat() / longest)
            val small = Bitmap.createScaledBitmap(
                picture, (picture.width * scale).roundToInt().coerceIn(1, ARTWORK_PIXELS), (picture.height * scale).roundToInt().coerceIn(1, ARTWORK_PIXELS), true,
            )
            for (quality in intArrayOf(80, 60, 40)) {
                val bytes = ByteArrayOutputStream().also { small.compress(Bitmap.CompressFormat.JPEG, quality, it) }.toByteArray()
                if (bytes.isNotEmpty() && bytes.size <= ARTWORK_BYTES) return Base64.encodeToString(bytes, Base64.NO_WRAP)
            }
            return null
        }
    }
}
