package dev.bridgey.android.guest

import android.app.Application
import java.io.File
import java.net.InetAddress
import java.time.ZoneId
import java.time.ZonedDateTime
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** protocol/test-vectors/guest-v1.json (draft guest_draft1) against this app's own rules, as the Mac and rust/client do. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class GuestRulesTest {
    private val root = File(System.getProperty("bridgey.repoRoot") ?: "../..")
    private val vectors = JSONObject(File(root, "protocol/test-vectors/guest-v1.json").readText(Charsets.UTF_8))

    private fun JSONArray.objects() = (0 until length()).map(::getJSONObject)
    private fun JSONArray.strings() = (0 until length()).map(::getString).toSet()

    @Test
    fun onlyTheListedKindsPass() {
        val contract = JSONObject(File(root, "protocol/messages.json").readText(Charsets.UTF_8)).getJSONArray("messages").objects().map { it.getString("kind") }
        val open = vectors.getJSONObject("allowed").getJSONArray("open").strings()
        val ending = vectors.getJSONObject("allowed").getJSONArray("ending").strings()
        (contract + open + listOf("input.pointer", "speed.start", "not.a.kind")).forEach { kind ->
            assertEquals(kind, kind in open, GuestRules.allowed(kind, GuestPhase.OPEN))
            assertEquals(kind, kind in ending, GuestRules.allowed(kind, GuestPhase.ENDING))
            assertFalse(kind, GuestRules.allowed(kind, GuestPhase.OVER))
        }
        assertEquals(vectors.getJSONArray("shown").strings(), GuestRules.SHOWN)
    }

    @Test
    fun aRestartNeverBringsBackOrLengthensAGuest() = vectors.getJSONArray("start").objects().forEach { case ->
        assertEquals(case.getString("name"), case.getBoolean("over"),
            GuestRules.overAtStart(case.getLong("wall"), case.getLong("expiresAt"), case.getLong("seenAt")))
    }

    @Test
    fun aClockMovedBackDoesNotAddTime() = vectors.getJSONArray("clock").objects().forEach { case ->
        val steps = case.getJSONArray("steps").objects()
        var step = steps.first()
        val clock = GuestClock({ step.getLong("wall") }, { step.getLong("counter") })
        steps.forEach {
            step = it
            assertEquals(case.getString("name"), it.getLong("now"), clock.now())
        }
    }

    @Test
    fun networksPayloadsAndLimitsMatch() {
        vectors.getJSONArray("networks").objects().forEach { case ->
            val local = case.optString("local").takeUnless { case.isNull("local") }?.let(InetAddress::getByName)
            assertEquals(case.getString("peer"), case.getBoolean("same"), GuestRules.sameNetwork(InetAddress.getByName(case.getString("peer")), local))
        }
        vectors.getJSONArray("messages").objects().forEach { case ->
            val plaintext = case.getString("plaintext").toByteArray()
            if (case.getString("kind") == GuestKinds.STATE) {
                assertEquals(if (case.isNull("secondsLeft")) null else case.getLong("secondsLeft"), GuestRules.decodeState(plaintext))
            } else {
                assertEquals(if (case.isNull("text")) null else case.getString("text"), GuestRules.decodeText(plaintext))
            }
        }
        val usage = GuestUsage()
        assertFalse(usage.take(GuestRules.MAX_FILE_BYTES + 1))
        repeat(5) { assertTrue(usage.take(GuestRules.MAX_FILE_BYTES)) }
        assertFalse("10 GiB in all", usage.take(1))
    }

    @Test
    fun aGuestsMapReadsOffOutsideTheList() {
        val masked = JSONObject(String(GuestRules.maskFeatures("""{"version":1,"features":{"clipboard":true,"files":true,"settings_sync_draft1":true}}""".toByteArray())))
            .getJSONObject("features")
        assertFalse(masked.getBoolean("clipboard"))
        assertFalse(masked.getBoolean("settings_sync_draft1"))
        assertTrue(masked.getBoolean("files"))
        assertNull(GuestRules.decodeState("nothing".toByteArray()))
    }

    @Test
    fun midnightIsTheNextOneHere() {
        val evening = ZonedDateTime.of(2026, 12, 30, 23, 15, 0, 0, ZoneId.of("Europe/London"))
        assertEquals(45 * 60_000L, GuestTime.MIDNIGHT.millis(evening))
    }
}
