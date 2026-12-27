package dev.bridgey.android.media

import android.app.Application
import android.media.AudioAttributes
import android.media.AudioManager
import android.media.MediaMetadata
import android.media.session.MediaController
import android.media.session.MediaSession
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.os.Looper
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.LooperMode
import org.robolectric.shadows.PlaybackInfoBuilder

/** Only Robolectric-owned sessions; never a device's real player. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
@LooperMode(LooperMode.Mode.PAUSED)
class PhoneMediaSourceTest {
    private val application = RuntimeEnvironment.getApplication()
    private val sessions = application.getSystemService(MediaSessionManager::class.java)
    private var peers = mapOf("mac" to "session-1")
    private val sent = mutableListOf<Pair<String, JSONObject>>()
    private val source = PhoneMediaSource(application, CoroutineScope(Dispatchers.Unconfined), { peers }, { id, _, payload -> sent += id to payload })

    @After fun cleanup() { source.stop() }

    private fun state(value: Int, position: Long = 10_000) = PlaybackState.Builder()
        .setState(value, position, if (value == PlaybackState.STATE_PLAYING) 1f else 0f)
        .setActions(PlaybackState.ACTION_PAUSE or PlaybackState.ACTION_PLAY or PlaybackState.ACTION_SEEK_TO).build()

    private fun player(title: String, playing: Int): MediaController {
        val controller = MediaController(application, MediaSession(application, title).sessionToken)
        shadowOf(controller).setPlaybackInfo(PlaybackInfoBuilder.newBuilder()
            .setVolumeType(MediaController.PlaybackInfo.PLAYBACK_TYPE_LOCAL)
            .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).build())
            .setVolumeControl(2).setMaxVolume(15).setCurrentVolume(6).build())
        shadowOf(controller).setPlaybackState(state(playing))
        shadowOf(controller).setMetadata(MediaMetadata.Builder().putString(MediaMetadata.METADATA_KEY_TITLE, title)
            .putLong(MediaMetadata.METADATA_KEY_DURATION, 200_000).build())
        shadowOf(sessions).addController(controller)
        return controller
    }

    @Test fun thePlayingSessionGoesToADeviceOnceAndTakesItsCommands() {
        player("Paused song", PlaybackState.STATE_PAUSED)
        val playing = player("Playing song", PlaybackState.STATE_PLAYING)
        source.peersChanged()
        source.peersChanged()

        assertEquals("told once while nothing changes", 1, sent.size)
        val (device, payload) = sent.single()
        assertEquals("mac", device)
        assertEquals("Playing song", payload.getString("title"))
        assertEquals(200, payload.getInt("duration"))
        assertTrue(source.command("toggle", ""))
        assertEquals(PlaybackState.ACTION_PAUSE, shadowOf(playing.transportControls).lastPerformedAction)
        assertFalse("this player cannot skip", source.command("next", ""))
        assertFalse(source.command("seek", "604801"))
    }

    @Test fun anAppThePersonTurnedOffIsNeitherShownNorControlled() {
        shadowOf(player("Private", PlaybackState.STATE_PLAYING)).setPackageName("app.off")
        shadowOf(player("Paused song", PlaybackState.STATE_PAUSED)).setPackageName("app.on")
        val filtered = PhoneMediaSource(
            application, CoroutineScope(Dispatchers.Unconfined), { peers }, { id, _, payload -> sent += id to payload }, allowed = { it != "app.off" },
        )
        try {
            filtered.peersChanged()
            assertEquals("Paused song", sent.single().second.getString("title"))
        } finally {
            filtered.stop()
        }
    }

    @Test fun volumeIsTheMediaStreamOnly() {
        val audio = application.getSystemService(AudioManager::class.java)
        val ring = audio.getStreamVolume(AudioManager.STREAM_RING)
        player("Song", PlaybackState.STATE_PLAYING)
        source.peersChanged()
        assertTrue(source.command("volume", "100"))
        assertEquals(audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC), audio.getStreamVolume(AudioManager.STREAM_MUSIC))
        assertEquals(ring, audio.getStreamVolume(AudioManager.STREAM_RING))
    }

    @Test fun nothingIsReadOrSentWhileNoDeviceShowsIt() {
        peers = emptyMap()
        player("Song", PlaybackState.STATE_PLAYING)
        source.peersChanged()
        source.heartbeat()
        shadowOf(Looper.getMainLooper()).idleFor(1, TimeUnit.SECONDS)
        assertTrue(sent.isEmpty())
        assertFalse(source.command("toggle", ""))
    }
}
