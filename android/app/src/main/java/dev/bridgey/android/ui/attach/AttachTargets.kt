package dev.bridgey.android.ui.attach

import android.content.Context
import dev.bridgey.android.BridgeyFeature
import dev.bridgey.android.PairingCoordinator
import dev.bridgey.android.R
import dev.bridgey.android.ui.destinationChoices

/** Where the attach sheet can send: computers first, the suggested one on top, then connected servers. */
fun attachTargets(context: Context, pairing: PairingCoordinator): List<AttachTarget> {
    val connected = pairing.connections.value.mapTo(HashSet()) { it.deviceId }
    val computers = destinationChoices(context, pairing, BridgeyFeature.FILES).map {
        val waits = pairing.filesCanWaitFor(it.deviceId)
        AttachTarget(it.deviceId, it.name, it.available, if (waits) context.getString(R.string.ux_share_offline_waits) else it.detail, it.suggested, waits)
    }
    val servers = pairing.trustedDevices.value.filter { it.isAgent && it.id in connected && pairing.canSendFilesTo(it.id) }
        .map { AttachTarget(it.id, it.name, detail = context.getString(R.string.ux_share_server), server = true) }
    return (computers + servers).distinctBy { it.deviceId }
}

/** The device Send files from the launcher opens on. Never a server, unless it was named. */
fun requestedTarget(asked: String?, targets: List<AttachTarget>, suggested: String?, last: String?, computers: Set<String>): String? =
    asked?.takeIf { id -> targets.any { it.deviceId == id } }
        ?: listOfNotNull(suggested, last).firstOrNull { it in computers }
        ?: computers.singleOrNull()
