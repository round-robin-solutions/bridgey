package dev.bridgey.android.updates

/*
 * Update all without a hub (docs/protocol.md "Update all, one step further"): the device the person used asks its own
 * devices, and each of those may pass the same run on once to its own. Pure, so every rule is unit tested. The Mac has
 * the same rules in MeshUpdates.swift.
 */

/** The device understands `runId` and `forward` in updates.start, and invites `v: 2`. */
const val MESH_FEATURE_KEY = "mesh_draft1"

/** How long a run is remembered, and how many. */
const val SEEN_RUN_MILLIS = 60L * 60 * 1000
const val SEEN_RUNS_MAX = 64

/** What this device knows about the one that sent a start. */
data class ForwardFacts(
    /** "May start updates for my other devices" is on for it here (off by default). */
    val mayForward: Boolean,
    val restricted: Boolean,
    val byInvite: Boolean,
    val guest: Boolean,
)

sealed interface MeshStart {
    /** This device updates itself, and nothing else: as before. */
    data object UpdateOnly : MeshStart

    /** It updates itself and passes the run on, once. */
    data object UpdateAndForward : MeshStart

    /** This run was here before: answered `accepted`, with nothing started twice and nothing passed on. */
    data object Seen : MeshStart
}

/** The runs this device has seen: what stops loops and double installs. */
class SeenRuns(private val clock: () -> Long) {
    /** `direct`: the device that sent the run itself (`forward: true`), whose name may then be shown. */
    private class Seen(val at: Long, var direct: String?)

    private val runs = LinkedHashMap<String, Seen>()

    /** A run of this device's own, so its echo is known. */
    @Synchronized fun started(runId: String) {
        note(runId, null)
    }

    /** Call once for an accepted start, never for a refused one. */
    @Synchronized fun decide(deviceId: String, start: UpdateStart, facts: ForwardFacts): MeshStart {
        val runId = start.runId ?: return MeshStart.UpdateOnly
        // The person's Retry names one device: never a run to pass on or to skip.
        if (start.retry) return MeshStart.UpdateOnly
        prune()
        runs[runId]?.let { seen ->
            if (start.forward && seen.direct == null) seen.direct = deviceId
            return MeshStart.Seen
        }
        note(runId, deviceId.takeIf { start.forward })
        val may = facts.mayForward && !facts.restricted && !facts.byInvite && !facts.guest
        return if (start.forward && may) MeshStart.UpdateAndForward else MeshStart.UpdateOnly
    }

    /** The device that started [runId], known only once it has said so itself. */
    @Synchronized fun starter(runId: String?): String? = runId?.let { runs[it]?.direct }

    private fun note(runId: String, direct: String?) {
        prune()
        runs[runId] = Seen(clock(), direct)
        while (runs.size > SEEN_RUNS_MAX) runs.remove(runs.keys.first())
    }

    private fun prune() {
        val now = clock()
        runs.entries.removeAll { now - it.value.at >= SEEN_RUN_MILLIS || now < it.value.at }
    }
}

/** The devices a run is passed on to: everything this device would update itself, but itself and the sender. */
fun forwardPlan(plan: UpdatePlan, from: String): UpdatePlan {
    val targets = plan.targets.filterNot { it.isLocal || it.deviceId == from }
    return plan.copy(
        targets = targets, skipped = plan.skipped.filterNot { it.deviceId == LOCAL_DEVICE_ID || it.deviceId == from }, upToDate = emptyList(),
        channelsDiffer = targets.map { it.channel }.distinct().size > 1, visible = targets.any { it.to != null },
    )
}
