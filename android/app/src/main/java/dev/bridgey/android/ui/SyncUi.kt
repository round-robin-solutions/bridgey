package dev.bridgey.android.ui

import android.content.Context
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import dev.bridgey.android.BridgeyFeature
import dev.bridgey.android.R
import dev.bridgey.android.sync.SyncChange
import dev.bridgey.android.sync.SyncFeatureKeys
import dev.bridgey.android.sync.SyncKey
import dev.bridgey.android.sync.SyncRowStatus
import dev.bridgey.android.sync.SyncUiState
import dev.bridgey.android.ui.theme.BridgeyTheme

/** Settings sync in Settings: the switch, and each row's Apply to all, Only on this phone and Allow. */
class SyncSettingsActions(
    val setEnabled: (Boolean) -> Unit = {},
    val applyToAll: (SyncKey) -> Unit = {},
    /** Only on this phone. */
    val setPinned: (SyncKey, Boolean) -> Unit = { _, _ -> },
    /** On here but waiting for a permission: the Permissions page. */
    val allow: (SyncKey) -> Unit = {},
)

/** A row's part in settings sync: [keys] are the settings it stands for. */
class RowSync(val keys: List<SyncKey>, val state: SyncUiState, val actions: SyncSettingsActions) {
    /** What differs, by setting. */
    val different: Map<SyncKey, SyncRowStatus> = keys.mapNotNull { key -> state.row(key)?.takeIf { it.differentOn.isNotEmpty() }?.let { key to it } }.toMap()
    val differs: Boolean get() = different.isNotEmpty()
    val pinned: Boolean get() = keys.any { state.row(it)?.pinned == true }
}

/** Null for a row that takes no part in sync. */
fun rowSync(keys: List<SyncKey>, state: SyncUiState, actions: SyncSettingsActions): RowSync? =
    keys.filter(state::syncs).takeIf { it.isNotEmpty() }?.let { RowSync(it, state, actions) }

fun rowSync(key: SyncKey, state: SyncUiState, actions: SyncSettingsActions): RowSync? = rowSync(listOf(key), state, actions)

/** The sync key behind a feature's global switch. */
fun syncKeyFor(feature: BridgeyFeature): SyncKey? = SyncFeatureKeys.entries.firstOrNull { it.value == feature }?.key

/** A setting's name in sync texts ("Calls", "Reduce motion"). */
fun syncKeyName(context: Context, key: SyncKey): String = context.getString(
    when (key) {
        SyncKey.FOLDER_DESTINATION -> R.string.sync_name_folder_destination
        SyncKey.FOLDER_CONFLICT -> R.string.sync_name_folder_conflict
        SyncKey.ACTIVITY_PREVIEWS -> R.string.sync_name_previews
        SyncKey.REDUCE_MOTION -> R.string.sync_name_reduce_motion
        SyncKey.CLIPBOARD -> R.string.sync_name_clipboard
        SyncKey.FILES -> R.string.sync_name_files
        SyncKey.NOTIFICATIONS -> R.string.sync_name_notifications
        SyncKey.BATTERY -> R.string.sync_name_battery
        SyncKey.FIND_DEVICE -> R.string.sync_name_find_device
        SyncKey.PING -> R.string.sync_name_ping
        SyncKey.LINKS -> R.string.sync_name_links
        SyncKey.MEDIA -> R.string.sync_name_media
        SyncKey.CALLS -> R.string.sync_name_calls
        SyncKey.REMOTE_INPUT -> R.string.sync_name_remote_input
        SyncKey.MAC_ACTIONS -> R.string.sync_name_mac_actions
        SyncKey.CAMERA -> R.string.sync_name_camera
        SyncKey.AUTO_CLIPBOARD -> R.string.sync_name_auto_clipboard
        SyncKey.CLIPBOARD_FILES -> R.string.sync_name_clipboard_files
        SyncKey.FOCUS_SHARE -> R.string.sync_name_focus_share
        SyncKey.FOCUS_FOLLOW -> R.string.sync_name_focus_follow
        SyncKey.CODES -> R.string.sync_name_codes
        SyncKey.SCREEN -> R.string.sync_name_screen
        SyncKey.SMS -> R.string.sync_name_sms
        SyncKey.CONNECT_AWAY -> R.string.settings_connect_away
        SyncKey.AUTO_UPDATE_ALL -> R.string.sync_name_auto_update_all
        SyncKey.FOLDER_INCLUDE_HIDDEN -> R.string.sync_name_folder_include_hidden
        SyncKey.FOLDER_INCLUDE_SYSTEM -> R.string.sync_name_folder_include_system
        SyncKey.EMAIL_CODES -> R.string.sync_name_codes_email
    },
)

/** "Calls turned on", "Folders: ask where to save". */
fun syncChangeLabel(context: Context, change: SyncChange): String = when (change.key) {
    SyncKey.FOLDER_DESTINATION -> context.getString(
        when (change.value) {
            "receiver_asks" -> R.string.sync_folder_receiver_asks
            "fixed" -> R.string.sync_folder_fixed
            else -> R.string.sync_folder_sender_picks
        },
    )
    SyncKey.FOLDER_CONFLICT -> context.getString(
        when (change.value) {
            "merge" -> R.string.sync_conflict_merge
            "replace" -> R.string.sync_conflict_replace
            "new_folder" -> R.string.sync_conflict_new_folder
            else -> R.string.sync_conflict_ask
        },
    )
    else -> context.getString(if (change.value == true) R.string.sync_turned_on else R.string.sync_turned_off, syncKeyName(context, change.key))
}

/** The detail line of a settings_synced item, or null when nothing decodes. */
fun syncChangesText(context: Context, changes: List<SyncChange>): String? =
    changes.takeIf { it.isNotEmpty() }?.joinToString(", ") { syncChangeLabel(context, it) }

/** "Work Mac", "Work Mac +1". */
@Composable
private fun deviceList(names: List<String>): String =
    if (names.size == 1) names.first() else stringResource(R.string.settings_sync_devices_more, names.first(), names.size - 1)

/** The lines under a synced row: waiting here (Allow), waiting elsewhere. What differs is behind the row's mark. */
fun GroupScope.syncRows(key: SyncKey?, sync: SyncUiState, actions: SyncSettingsActions) {
    syncRows(listOfNotNull(key), sync, actions)
}

/** The same lines for a switch that is more than one synced setting: each device named once. */
fun GroupScope.syncRows(keys: List<SyncKey>, sync: SyncUiState, actions: SyncSettingsActions) {
    val statuses = keys.mapNotNull { key -> sync.row(key)?.let { key to it } }
    val status = SyncRowStatus(
        waitingHere = statuses.any { it.second.waitingHere },
        waitingOn = statuses.flatMap { it.second.waitingOn }.distinct(),
    )
    if (status.waitingHere) {
        val waiting = statuses.first { it.second.waitingHere }.first
        row { shape -> SyncLine(shape, stringResource(R.string.settings_sync_waiting_here), stringResource(R.string.settings_sync_allow)) { actions.allow(waiting) } }
    }
    if (status.waitingOn.isNotEmpty()) {
        row { shape -> SyncLine(shape, stringResource(R.string.settings_sync_needs_permission_on, deviceList(status.waitingOn)), null) {} }
    }
}

@Composable
private fun SyncLine(shape: Shape, text: String, action: String?, onAction: () -> Unit) {
    ListRow(
        shape = shape,
        title = text,
        detail = null,
        icon = BridgeyIcons.Error,
        tint = Tint.PURPLE,
        compact = true,
        // A status line: search finds the setting above it by this text instead.
        searchable = false,
    ) {
        if (action != null) OutlinePillButton(action, null, onAction)
    }
}

/** The small mark after the title of a setting that is not the same everywhere. */
@Composable
internal fun SyncMark(onClick: () -> Unit) {
    Box(Modifier.size(32.dp).clip(CircleShape).clickable(role = Role.Button, onClick = onClick), contentAlignment = Alignment.Center) {
        Icon(BridgeyIcons.Sync, stringResource(R.string.settings_sync_choices), tint = BridgeyTheme.colors.onSurfaceVariant, modifier = Modifier.size(16.dp))
    }
}

/** What a setting is on each device, with Apply to all and Only on this phone. The two last only, while nothing differs. */
@Composable
internal fun SyncChoicesDialog(title: String, sync: RowSync, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val onlyHere = stringResource(R.string.settings_sync_only_here)
    // Several settings behind one switch: each is named.
    fun value(values: List<Pair<SyncKey, Any>>): String =
        if (values.size == 1) syncValueLabel(context, values[0].first, values[0].second) else syncChangesText(context, values.map { SyncChange(it.first, it.second) }).orEmpty()
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                if (sync.differs) {
                    SyncValueRow(stringResource(R.string.settings_this_phone), value(sync.different.mapNotNull { (key, status) -> status.here?.let { key to it } }))
                    sync.different.values.flatMap { it.there }.map { it.first }.distinct().forEach { device ->
                        SyncValueRow(device, value(sync.different.mapNotNull { (key, status) -> status.there.firstOrNull { it.first == device }?.let { key to it.second } }))
                    }
                }
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 48.dp)
                        .toggleable(sync.pinned, role = Role.Switch) { on -> sync.keys.forEach { sync.actions.setPinned(it, on) } },
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(onlyHere, Modifier.weight(1f))
                    BridgeySwitch(checked = sync.pinned, onCheckedChange = null)
                }
            }
        },
        confirmButton = {
            if (sync.differs) {
                TextButton(onClick = {
                    sync.different.keys.forEach(sync.actions.applyToAll)
                    onDismiss()
                }) { Text(stringResource(R.string.settings_sync_apply_all)) }
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_close)) } },
    )
}

@Composable
private fun SyncValueRow(device: String, value: String) {
    Row(Modifier.fillMaxWidth().padding(vertical = 6.dp).semantics(mergeDescendants = true) {}, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(device, Modifier.weight(1f), color = BridgeyTheme.colors.onSurface)
        Text(value)
    }
}

/** "On", or a folder choice by its name. */
private fun syncValueLabel(context: Context, key: SyncKey, value: Any): String =
    if (value is Boolean) context.getString(if (value) R.string.settings_summary_on else R.string.settings_summary_off) else syncChangeLabel(context, SyncChange(key, value))

/**
 * First connect with a device (8.4): "Use the same settings as <device>?", or, with no [deviceName], as all devices on the
 * list this phone joined. Asked once, in the app only; nothing moves between the two until it is answered. Not dismissed by tapping outside, so it is never lost.
 */
@Composable
fun FirstConnectQuestion(deviceName: String?, onUse: () -> Unit, onKeep: () -> Unit) {
    AlertDialog(
        onDismissRequest = {},
        icon = { Icon(BridgeyIcons.Sync, null) },
        title = { Text(deviceName?.let { stringResource(R.string.sync_first_title, it) } ?: stringResource(R.string.sync_first_title_list)) },
        text = if (deviceName == null) null else ({ Text(stringResource(R.string.sync_first_body, deviceName)) }),
        confirmButton = { TextButton(onClick = onUse) { Text(stringResource(R.string.sync_first_use)) } },
        dismissButton = { TextButton(onClick = onKeep) { Text(stringResource(R.string.sync_first_keep)) } },
        properties = androidx.compose.ui.window.DialogProperties(dismissOnClickOutside = false, dismissOnBackPress = false),
    )
}
