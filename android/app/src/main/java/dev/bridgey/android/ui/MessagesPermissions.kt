package dev.bridgey.android.ui

import android.Manifest
import android.content.pm.PackageManager
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import dev.bridgey.android.setup.PermissionAsk

/**
 * Text messages asks Android only when it is turned on or Allow is tapped: SMS (read and send) and
 * contacts together, and on a dual-SIM phone Phone and calls, to list the SIMs. A row that is already
 * allowed, or refused for good, opens App info ([PermissionAsk]).
 */
class MessagesPermissions(
    val state: MessagesSettingsState,
    val askAll: () -> Unit,
    val askSms: () -> Unit,
    val askContacts: () -> Unit,
    val askSims: () -> Unit,
)

@Composable
fun rememberMessagesPermissions(replyAsSms: Boolean, dualSim: Boolean, onChanged: () -> Unit): MessagesPermissions {
    val context = LocalContext.current
    var resumes by remember { mutableIntStateOf(0) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { resumes++ }
    val request = PermissionAsk.remembered { _, _ ->
        resumes++
        onChanged()
    }
    fun granted(permission: String) = context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED
    val state = remember(resumes, replyAsSms, dualSim) {
        MessagesSettingsState(
            smsAllowed = granted(Manifest.permission.READ_SMS) && granted(Manifest.permission.SEND_SMS),
            contactsAllowed = granted(Manifest.permission.READ_CONTACTS),
            dualSim = dualSim,
            simsAllowed = granted(Manifest.permission.READ_PHONE_STATE),
            replyAsSms = replyAsSms,
        )
    }
    val sms = listOf(Manifest.permission.READ_SMS, Manifest.permission.SEND_SMS)
    val contacts = listOf(Manifest.permission.READ_CONTACTS)
    val sims = listOf(Manifest.permission.READ_PHONE_STATE)
    return MessagesPermissions(
        state = state,
        askAll = { (sms + contacts + if (dualSim) sims else emptyList()).let { if (!request.allowed(it)) request.ask(it) } },
        askSms = { request.ask(sms) },
        askContacts = { request.ask(contacts) },
        askSims = { request.ask(sims) },
    )
}
