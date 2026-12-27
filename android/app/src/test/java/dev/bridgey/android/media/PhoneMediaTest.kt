package dev.bridgey.android.media

import android.media.session.PlaybackState
import dev.bridgey.android.MacMediaState
import java.io.File
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** What plays on this phone, for the person's other devices: the choice, the payload, the commands and who gets it. */
class PhoneMediaTest {
    private val vectors = JSONObject(File(System.getProperty("bridgey.repoRoot") ?: "../..", "protocol/test-vectors/media-peers-v1.json").readText())
    private fun cases(name: String) = vectors.getJSONArray(name).let { list -> (0 until list.length()).map(list::getJSONObject) }
    private fun strings(list: JSONArray) = (0 until list.length()).map(list::getString)

    @Test fun statesReadAsTheSharedVectorsSay() {
        cases("state").forEach { case ->
            val name = case.getString("name")
            val state = MacMediaState.parse(case.getJSONObject("plaintext"))
            if (case.isNull("expect")) return@forEach assertNull(name, state)
            val expect = case.getJSONObject("expect")
            assertEquals(name, expect.getString("player"), state!!.player)
            assertEquals(name, expect.getString("title"), state.title)
            assertEquals(name, expect.getString("artist"), state.artist)
            assertEquals(name, expect.getBoolean("playing"), state.playing)
            assertEquals(name, expect.getInt("position"), state.position)
            assertEquals(name, expect.getInt("duration"), state.duration)
            assertEquals(name, expect.getInt("volume"), state.volume)
            assertEquals(name, expect.getString("detail"), state.detail)
            assertEquals(name, strings(expect.getJSONArray("controls")), (state.controls ?: MacMediaState.CONTROLS).sorted())
            assertEquals(name, expect.getBoolean("artwork"), state.artwork != null)
        }
    }

    @Test fun commandsReadAsTheSharedVectorsSay() {
        cases("command").forEach { case ->
            val command = PhoneMediaCommand.parse(case.getString("action"), case.getString("value"))
            val expect = case.optJSONObject("expect")
            assertEquals(case.getString("name"),
                expect?.let { PhoneMediaCommand(it.getString("action"), if (it.isNull("amount")) null else it.getInt("amount")) }, command)
        }
    }

    @Test fun theSessionThatPlaysIsShownElseTheOneThatPlayedLast() {
        val music = PhoneMediaCandidate("music", playing = false, hasTrack = true)
        val video = PhoneMediaCandidate("video", playing = false, hasTrack = true)
        assertEquals("video", choosePhoneMedia(listOf(music, video.copy(playing = true)), lastPlayed = "music"))
        assertEquals("two that play do not take turns", "video",
            choosePhoneMedia(listOf(music.copy(playing = true), video.copy(playing = true)), lastPlayed = "video"))
        assertEquals("video", choosePhoneMedia(listOf(music, video), lastPlayed = "video"))
        assertEquals("the most recent first", "music", choosePhoneMedia(listOf(music, video), lastPlayed = null))
        assertEquals("music", choosePhoneMedia(listOf(music, video.copy(hasTrack = false)), lastPlayed = "video"))
        assertNull(choosePhoneMedia(listOf(video.copy(hasTrack = false)), lastPlayed = "video"))
    }

    @Test fun controlsAreWhatThePlayerOffers() {
        val all = PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PAUSE or PlaybackState.ACTION_SKIP_TO_NEXT or
            PlaybackState.ACTION_SKIP_TO_PREVIOUS or PlaybackState.ACTION_SEEK_TO
        assertEquals(listOf("toggle", "pause", "next", "previous", "seek", "volume"), phoneMediaControls(all, true, 200, volume = true))
        assertEquals("a live stream has nowhere to seek", listOf("toggle", "pause", "next", "previous"), phoneMediaControls(all, true, 0, volume = false))
        assertEquals("paused, and it cannot play", listOf("pause"), phoneMediaControls(PlaybackState.ACTION_PAUSE, false, 0, volume = false))
        assertEquals(listOf("toggle", "pause"), phoneMediaControls(PlaybackState.ACTION_PLAY_PAUSE, false, 0, volume = false))
        assertTrue("a track change is not a stop", phoneMediaPlaying(PlaybackState.STATE_SKIPPING_TO_NEXT) && phoneMediaPlaying(PlaybackState.STATE_BUFFERING))
        assertFalse(phoneMediaPlaying(PlaybackState.STATE_PAUSED))
    }

    @Test fun payloadStaysWithinTheWireLimits() {
        val state = PhoneMediaState("P".repeat(100), "\u4E16".repeat(400), "a\nb", true, 5, 9, 40, controls = listOf("toggle"), artwork = "A".repeat(21_848))
        val payload = state.payload()
        assertEquals(64, payload.getString("player").length)
        assertEquals(256, payload.getString("title").length)
        assertEquals("a b", payload.getString("artist"))
        assertTrue(payload.toString().toByteArray().size <= MEDIA_STATE_LIMIT)
        assertEquals("Song", MacMediaState.parse(PhoneMediaState("Player", "Song").payload())!!.title)
        assertFalse("too large with its picture: it goes without", state.copy(artwork = "A".repeat(40_000)).payload().has("artwork"))
        assertEquals("no half character at the end", "x".repeat(255), phoneMediaText("x".repeat(255) + "\uD83C\uDFB5"))
        assertEquals(0, phoneMediaSeconds(-1))
        assertEquals(604_800, phoneMediaSeconds(Long.MAX_VALUE))
    }

    @Test fun aDeviceIsToldOnlyWhenSomethingChanged() {
        val told = PhoneMediaState("Player", "Song", playing = true, position = 10, duration = 200)
        assertFalse("the other device moves the position itself", told.copy(position = 15).differs(told, 5_000))
        assertTrue("a jump", told.copy(position = 90).differs(told, 5_000))
        assertTrue(told.copy(playing = false, position = 15).differs(told, 5_000))
        assertTrue(told.copy(volume = 40, position = 15).differs(told, 5_000))
        assertFalse("paused stays where it was", told.copy(playing = false).let { it.differs(it, 60_000) })
    }

    @Test fun olderServersAndRestrictedDevicesGetNothing() {
        fun allowed(
            here: Boolean = true, there: Boolean = true, peers: Boolean = true, shows: Boolean = true, protocol2: Boolean = true, restricted: Boolean = false,
        ) = phoneMediaAllowed(here, there, peers, shows, protocol2, restricted)
        assertTrue(allowed())
        assertFalse("Media off here", allowed(here = false))
        assertFalse("Media off there", allowed(there = false))
        assertFalse("an older device", allowed(peers = false))
        assertFalse("another phone, or a PC: it does not show what plays here", allowed(shows = false))
        assertFalse("a protocol 1 session", allowed(protocol2 = false))
        assertFalse("a server or a device not trusted yet", allowed(restricted = true))
    }
}
