package dev.bridgey.android.ui

import androidx.compose.ui.res.stringResource
import dev.bridgey.android.R

/** What Quiet media during calls needs from Android. */
data class CallQuietSettingsState(
    /** READ_PHONE_STATE: this phone's own calls quiet the other devices. */
    val phoneState: Boolean = false,
    /** Notification access: media here can be paused, and calls in apps are seen. */
    val notificationAccess: Boolean = false,
)

class CallQuietSettingsActions(
    val requestPhoneState: () -> Unit = {},
    val openNotificationAccess: () -> Unit = {},
)

/** The access Quiet media still needs; nothing once it has both. */
internal fun GroupScope.callQuietAccessRows(state: CallQuietSettingsState, actions: CallQuietSettingsActions) {
    if (!state.phoneState) {
        row { shape ->
            ListRow(
                shape, stringResource(R.string.call_quiet_phone_state), stringResource(R.string.call_quiet_phone_state_off),
                BridgeyIcons.Call, Tint.NEUTRAL, detailWarning = true, onClick = actions.requestPhoneState,
            ) { TonalPillButton(stringResource(R.string.messages_allow), actions.requestPhoneState, label = stringResource(R.string.action_allow_named, stringResource(R.string.call_quiet_phone_state))) }
        }
    }
    if (!state.notificationAccess) {
        row { shape ->
            ListRow(
                shape, stringResource(R.string.call_quiet_access), stringResource(R.string.call_quiet_access_off),
                BridgeyIcons.MusicNote, Tint.NEUTRAL, detailWarning = true, onClick = actions.openNotificationAccess,
            ) { TonalPillButton(stringResource(R.string.messages_allow), actions.openNotificationAccess, label = stringResource(R.string.action_allow_named, stringResource(R.string.call_quiet_access))) }
        }
    }
}
