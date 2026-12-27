package dev.bridgey.android.remote

import android.content.Context
import android.content.Intent
import dev.bridgey.android.BridgeyFeature
import dev.bridgey.android.DeviceConnection
import dev.bridgey.android.MainActivity

/** A Mac the launcher's "Remote control" quick action opens. */
data class RemoteShortcutTarget(val deviceId: String, val name: String)

/** Connected Macs where remote control is on here and the Mac allows this phone. */
fun remoteShortcutTargets(connections: List<DeviceConnection>, enabledHere: (String) -> Boolean): List<RemoteShortcutTarget> =
    connections
        .filter { enabledHere(it.deviceId) && it.state.remoteFeatures[BridgeyFeature.REMOTE_INPUT] == true }
        .take(MAX_REMOTE_SHORTCUTS)
        .map { RemoteShortcutTarget(it.deviceId, it.peerName) }

private const val MAX_REMOTE_SHORTCUTS = 2

/**
 * The launcher quick action (long-press the Bridgey icon): "Control Personal Mac". Offered only while both sides allow
 * remote control; sharing/AppShortcuts.kt publishes it with the others.
 */
object RemoteShortcuts {
    const val ACTION_REMOTE_CONTROL = "dev.bridgey.android.action.REMOTE_CONTROL"
    const val EXTRA_DEVICE_ID = "dev.bridgey.android.extra.DEVICE_ID"

    fun intent(context: Context, deviceId: String): Intent =
        Intent(ACTION_REMOTE_CONTROL)
            .setClass(context, MainActivity::class.java)
            .putExtra(EXTRA_DEVICE_ID, deviceId)
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP)
}
