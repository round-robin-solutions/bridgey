package dev.bridgey.android.ui.attach

import android.content.Context
import android.content.Intent
import dev.bridgey.android.MainActivity
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** Send files from the launcher. Without a device the sheet opens on the suggested one. */
data class AttachRequest(val deviceId: String?)

/**
 * Launcher shortcuts that open the attach sheet. MainActivity is exported, so any app can ask for this: it only opens
 * the sheet, and the device must be one this phone is paired with.
 */
object AttachRequests {
    private const val ACTION_SEND_FILES = "dev.bridgey.android.action.SEND_FILES"
    private const val EXTRA_DEVICE_ID = "dev.bridgey.android.extra.SEND_FILES_DEVICE_ID"
    private val mutablePending = MutableStateFlow<AttachRequest?>(null)
    val pending: StateFlow<AttachRequest?> = mutablePending.asStateFlow()

    fun intent(context: Context, deviceId: String?): Intent =
        Intent(ACTION_SEND_FILES).setClass(context, MainActivity::class.java)
            .putExtra(EXTRA_DEVICE_ID, deviceId).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP)

    fun from(intent: Intent) {
        if (intent.action != ACTION_SEND_FILES) return
        mutablePending.value = AttachRequest(runCatching { intent.getStringExtra(EXTRA_DEVICE_ID) }.getOrNull()?.takeIf { it.length in 1..128 })
    }

    fun handled() { mutablePending.value = null }
}
