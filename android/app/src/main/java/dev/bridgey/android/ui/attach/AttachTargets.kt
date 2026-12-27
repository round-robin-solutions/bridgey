package dev.bridgey.android.ui.attach

import android.content.Context
import dev.bridgey.android.BridgeyFeature
import dev.bridgey.android.PairingCoordinator
import dev.bridgey.android.R
import dev.bridgey.android.ui.destinationChoices

/** Where the attach sheet can send: computers first, the suggested one on top, then servers, with the reason when one cannot take files. */
fun attachTargets(context: Context, pairing: PairingCoordinator): List<AttachTarget> {
    val servers = pairing.trustedDevices.value.filter { it.isAgent }.mapTo(HashSet()) { it.id }
    return destinationChoices(context, pairing, BridgeyFeature.FILES).map {
        val server = it.deviceId in servers
        val waits = pairing.filesCanWaitFor(it.deviceId)
        val detail = when {
            waits -> context.getString(R.string.ux_share_offline_waits)
            server && it.available -> context.getString(R.string.ux_share_server)
            else -> it.detail
        }
        AttachTarget(it.deviceId, it.name, it.available, detail, it.suggested, waits, server)
    }
}

/** The device Send files from the launcher opens on. Never a server, unless it was named. */
fun requestedTarget(asked: String?, targets: List<AttachTarget>, suggested: String?, last: String?, computers: Set<String>): String? =
    asked?.takeIf { id -> targets.any { it.deviceId == id } }
        ?: listOfNotNull(suggested, last).firstOrNull { it in computers }
        ?: computers.singleOrNull()
