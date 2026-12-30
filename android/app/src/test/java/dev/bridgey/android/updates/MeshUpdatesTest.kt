package dev.bridgey.android.updates

import dev.bridgey.android.sync.RelayedSyncKeys
import dev.bridgey.android.sync.SETTINGS_FUTURE_LIMIT_MILLIS
import java.io.File
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Update all passed on once, and the limits that end a run (protocol/test-vectors/mesh-updates-v1.json). */
class MeshUpdatesTest {
    private var now = 1_800_000_000_000L
    private val vectors = JSONObject(
        generateSequence(File("").absoluteFile) { it.parentFile }.map { File(it, "protocol/test-vectors/mesh-updates-v1.json") }.first { it.exists() }.readText(),
    )
    private val run = "7e57d00d-0000-4000-8000-0000000000b1"

    private fun JSONArray.objects() = List(length()) { getJSONObject(it) }

    @Test fun readsAndWritesTheRun() = vectors.getJSONArray("start").objects().forEach { case ->
        val name = case.getString("name")
        val start = decodeUpdateStart(case.getJSONObject("plaintext").toString().toByteArray())!!
        val expect = case.getJSONObject("expect")
        assertEquals(name, if (expect.isNull("runId")) null else expect.getString("runId"), start.runId)
        assertEquals(name, expect.getBoolean("forward"), start.forward)
        assertEquals(name, start, decodeUpdateStart(updateStartPayload(start).toString().toByteArray()))
    }

    @Test fun passesARunOnOnce() = vectors.getJSONArray("steps").objects().forEach { case ->
        val seen = SeenRuns { now }
        case.getJSONArray("steps").objects().forEach { step ->
            val start = UpdateStart("7e57d00d-0000-4000-8000-0000000000a1", retry = false, runId = run, forward = step.getBoolean("forward"))
            val got = seen.decide(step.getString("from"), start, ForwardFacts(step.getBoolean("mayForward"), restricted = false, byInvite = false, guest = false))
            val expect = when (step.getString("expect")) {
                "update_and_forward" -> MeshStart.UpdateAndForward
                "seen" -> MeshStart.Seen
                else -> MeshStart.UpdateOnly
            }
            assertEquals(case.getString("name"), expect, got)
        }
    }

    @Test fun neverForAServerAGuestOrADevicePairedByLink() {
        val start = UpdateStart("7e57d00d-0000-4000-8000-0000000000a1", retry = false, runId = run, forward = true)
        for (facts in listOf(ForwardFacts(true, true, false, false), ForwardFacts(true, false, true, false), ForwardFacts(true, false, false, true))) {
            assertEquals(MeshStart.UpdateOnly, SeenRuns { now }.decide("a", start, facts))
        }
    }

    @Test fun namesTheStarterOnlyOnceItSaidSoItself() {
        val seen = SeenRuns { now }
        val facts = ForwardFacts(mayForward = false, restricted = false, byInvite = false, guest = false)
        val copy = UpdateStart("7e57d00d-0000-4000-8000-0000000000a1", retry = false, runId = run)
        seen.decide("b", copy, facts)
        assertEquals(null, seen.starter(run))
        assertEquals(MeshStart.Seen, seen.decide("a", copy.copy(forward = true), facts))
        assertEquals("a", seen.starter(run))
        now += SEEN_RUN_MILLIS
        assertEquals("forgotten after an hour", MeshStart.UpdateOnly, seen.decide("b", copy, facts))
    }

    @Test fun relaysOnlyTheListedSettings() {
        val listed = vectors.getJSONArray("relayedSettings").let { list -> List(list.length()) { list.getString(it) } }
        assertEquals(listed.toSet(), RelayedSyncKeys.map { it.key }.toSet())
        assertEquals(vectors.getLong("settingsFutureLimitMs"), SETTINGS_FUTURE_LIMIT_MILLIS)
    }

    private class Effects : UpdateRunEffects {
        val starts = mutableListOf<UpdateStart>()
        override fun sendStart(deviceId: String, start: UpdateStart) = starts.add(start)
        override fun prepareLocal() = Unit
        override fun commitLocal() = Unit
        override fun newRequestId() = "00000000-0000-4000-8000-%012d".format(starts.size)
    }

    private fun peerStatus(state: UpdateState, build: Long = 1, progress: Int? = null, reason: UpdateReason? = null) =
        UpdateStatus(UpdatePlatform.MACOS, "rr", "1.0.$build", build, WireChannel.STABLE, state, "1.0.2".takeIf { state != UpdateState.CURRENT }, null, progress, reason, true, now)

    private fun machine(effects: Effects, relayed: Boolean = false) = UpdateRunMachine({ now }, effects).apply {
        val target = PlanTarget("a", "Office Mac", "1.0.1", 1, "1.0.2", 2, WireChannel.STABLE, UpdatePlatform.MACOS)
        start(UpdatePlan(listOf(target), emptyList(), emptyList(), channelsDiffer = false, visible = true), this@MeshUpdatesTest.run, relayed = relayed)
        onResult("a", UpdateResult(effects.starts.last().requestId, UpdateResultStatus.ACCEPTED))
    }

    /** 28 December: a Mac accepted, stayed connected and never finished, so the run never ended and blocked the next one. */
    @Test fun aDeviceThatStopsGettingAnywhereNoLongerHoldsTheRun() {
        for (stuck in listOf(UpdateState.CHECKING, UpdateState.DOWNLOADING, UpdateState.READY, UpdateState.INSTALLING)) {
            val machine = machine(Effects())
            machine.onStatus("a", peerStatus(stuck))
            now += UPDATE_STALL_LIMIT_MILLIS
            machine.tick()
            assertTrue("$stuck", machine.run!!.finished)
            assertEquals("$stuck", RunFailure.TIMED_OUT, machine.run!!.items.single().failure)
            // It managed after all.
            machine.onStatus("a", peerStatus(UpdateState.CURRENT, build = 2))
            assertEquals("$stuck", RunStep.DONE, machine.run!!.items.single().step)
        }
    }

    @Test fun aSlowDownloadIsNotGivenUpWhileItMoves() {
        val machine = machine(Effects())
        repeat(3) { step ->
            machine.onStatus("a", peerStatus(UpdateState.DOWNLOADING, progress = step * 10))
            now += UPDATE_STALL_LIMIT_MILLIS - 1_000
            machine.tick()
            assertFalse(machine.run!!.finished)
        }
    }

    @Test fun nobodyConfirmingThereIsItsOwnResult() {
        val machine = machine(Effects())
        machine.onStatus("a", peerStatus(UpdateState.NEEDS_USER, reason = UpdateReason.CONFIRM))
        now += UPDATE_STALL_LIMIT_MILLIS
        machine.tick()
        assertEquals(RunFailure.NOT_CONFIRMED, machine.run!!.items.single().failure)
    }

    @Test fun onlyTheStartersCopiesMayBePassedOn() {
        val own = Effects().also { machine(it) }
        assertEquals(run to true, own.starts.single().let { it.runId to it.forward })
        val relayed = Effects().also { machine(it, relayed = true) }
        assertEquals(run to false, relayed.starts.single().let { it.runId to it.forward })
    }
}
