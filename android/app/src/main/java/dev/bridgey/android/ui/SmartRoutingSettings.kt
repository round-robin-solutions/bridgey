package dev.bridgey.android.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType
import dev.bridgey.android.R

/** Notification fallback is an explicit preference, separate from each share's deliberate choice. */
data class PreferredRoutingDevice(val id: String, val name: String)
data class SmartRoutingSettingsState(
    val preferredId: String? = null,
    val devices: List<PreferredRoutingDevice> = emptyList(),
)
class SmartRoutingSettingsActions(
    val setPreferred: (String?) -> Unit = {},
)

/** Alerts go to the Mac in use; this is where they go when none is. */
@Composable
internal fun PreferredMacRow(shape: androidx.compose.ui.graphics.Shape, state: SmartRoutingSettingsState, actions: SmartRoutingSettingsActions) {
    val colors = BridgeyTheme.colors
    var choosing by remember { mutableStateOf(false) }
    val preferredName = state.devices.firstOrNull { it.id == state.preferredId }?.name
    ListRow(shape, stringResource(R.string.smart_routing_preferred),
        preferredName ?: stringResource(R.string.smart_routing_none), BridgeyIcons.LaptopMac, Tint.BLUE,
        onClick = { choosing = true }) { Text(stringResource(R.string.smart_routing_change), style = BridgeyType.label, color = colors.primary) }
    if (choosing) {
        AlertDialog(
            onDismissRequest = { choosing = false },
            title = { Text(stringResource(R.string.smart_routing_preferred)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    DeviceDestinationList(
                        choices = listOf(DeviceDestination("", stringResource(R.string.smart_routing_none_option), true, stringResource(R.string.smart_routing_none))) +
                            state.devices.map { DeviceDestination(it.id, it.name, true, "") },
                        selectedId = state.preferredId ?: "",
                        onSelect = { actions.setPreferred(it.takeIf(String::isNotEmpty)); choosing = false },
                        showHeading = false,
                    )
                }
            },
            confirmButton = { TextButton(onClick = { choosing = false }) { Text(stringResource(R.string.action_close)) } },
        )
    }
}
