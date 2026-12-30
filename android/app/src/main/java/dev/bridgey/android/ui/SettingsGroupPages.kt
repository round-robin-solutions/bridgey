package dev.bridgey.android.ui

import androidx.annotation.StringRes
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.RadioButton
import androidx.compose.material3.RadioButtonDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import dev.bridgey.android.BridgeyFeature
import dev.bridgey.android.BuildGates
import dev.bridgey.android.R
import dev.bridgey.android.featuresBehind
import dev.bridgey.android.needsDeviceGrant
import dev.bridgey.android.sync.FixedSyncKeys
import dev.bridgey.android.sync.SyncKey
import dev.bridgey.android.ui.search.settingsSearchHighlight
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType

/*
 * The six group pages. Each card follows SettingsCards.kt: header switch, the rows people use most, the Devices chips,
 * then More options. What sits where is the 26 Nov 2026 plan (outputs/bridgey/settings-redesign/spec.md); the Mac's
 * groups hold the same cards.
 */

/** The cards a group's page shows in this state and build, in page order. */
internal fun cardsOn(group: SettingsGroup, state: SettingsState): List<SettingsCard> = SettingsCard.entries.filter { card ->
    card.group == group && when (card) {
        // Codes from messages reads notifications: it shows while forwarding is on.
        SettingsCard.CODES -> state.featureOn(BridgeyFeature.NOTIFICATIONS)
        SettingsCard.MESSAGES -> BuildGates.sms
        SettingsCard.UPDATES -> BuildGates.selfUpdate
        SettingsCard.ACCOUNT -> BuildGates.accounts && state.accountBuilt
        SettingsCard.DEVELOPER -> state.developerMenu
        else -> true
    }
}

/**
 * One group's page: its title on the page bar, then its cards. [focus] starts the page at that card with its More
 * options open (tests and screenshots; the app scrolls through search, which also highlights).
 */
@Composable
internal fun SettingsGroupPage(group: SettingsGroup, state: SettingsState, actions: SettingsActions, listState: LazyListState, focus: SettingsCard? = null) {
    val cards = cardsOn(group, state)
    if (focus != null) {
        androidx.compose.runtime.LaunchedEffect(focus) {
            val index = cards.indexOf(focus)
            if (index > 0) listState.scrollToItem(index + 1)
        }
    }
    androidx.compose.runtime.CompositionLocalProvider(LocalOpenCard provides focus?.key) {
        SettingsPage(stringResource(group.titleRes), actions.back, listState) {
            item(key = "${group.name}.top") { Spacer(Modifier.height(8.dp)) }
            cards.forEach { card -> item(key = card.key) { CardView(card, state, actions) } }
        }
    }
}

@Composable
private fun CardView(card: SettingsCard, state: SettingsState, actions: SettingsActions) {
    // Rows answer to search inside their card, so two cards may share a row title (Contacts in Text messages and in
    // Calls).
    androidx.compose.runtime.CompositionLocalProvider(dev.bridgey.android.ui.search.LocalSearchScope provides card.key) { CardContent(card, state, actions) }
}

@Composable
private fun CardContent(card: SettingsCard, state: SettingsState, actions: SettingsActions) {
    when (card) {
        SettingsCard.THIS_PHONE -> ThisPhone(state, actions)
        SettingsCard.PAIRED -> PairedCard(state, actions)
        SettingsCard.ACCOUNT -> AccountCard(state, actions)
        SettingsCard.AWAY -> AwayCard(state, actions)
        SettingsCard.FIND_PING -> ChoiceCard(card, BridgeyFeature.FIND_DEVICE, R.string.feature_find_ping, state, actions)
        SettingsCard.BATTERY -> ChoiceCard(card, BridgeyFeature.BATTERY, R.string.feature_battery, state, actions, detail = false)
        SettingsCard.CLIPBOARD -> ClipboardCard(state, actions)
        SettingsCard.FILES -> FilesCard(state, actions)
        SettingsCard.MEDIA -> ChoiceCard(card, BridgeyFeature.MEDIA, R.string.feature_media, state, actions)
        SettingsCard.LINKS -> ChoiceCard(card, BridgeyFeature.LINKS, R.string.feature_links, state, actions, detail = false)
        SettingsCard.CAMERA -> ChoiceCard(card, BridgeyFeature.CAMERA, R.string.feature_camera, state, actions)
        SettingsCard.NOTIFICATIONS -> NotificationsCard(state, actions)
        SettingsCard.CODES -> FeatureCard(
            SettingsCard.CODES, null, CardGap,
            rows = { codesMainRows(state.codes, actions.codes, state.sync, actions.sync) },
            footer = { CodesFootnote(state.codes, actions.codes) },
        )
        SettingsCard.FOCUS -> FeatureCard(
            SettingsCard.FOCUS, titleHeader(R.string.focus_section, BridgeyIcons.Bedtime, Tint.PURPLE), CardGap,
            rows = { focusRows(state.focus, actions.focus, state.sync, actions.sync) },
            footer = { Note(stringResource(R.string.focus_note), Modifier.padding(start = 32.dp, end = 32.dp, top = 8.dp)) },
        )
        SettingsCard.MESSAGES -> MessagesCard(state, actions)
        SettingsCard.CALLS -> CallsCard(state, actions)
        SettingsCard.REMOTE -> RemoteCard(state, actions)
        SettingsCard.SEE_MAC_SCREEN -> ChoiceCard(card, BridgeyFeature.SCREEN_CONTROL, R.string.feature_screen_control, state, actions)
        SettingsCard.SHARE_SCREEN -> if (state.phoneControl.built) {
            ShareScreenCard(
                featureHeader(BridgeyFeature.SCREEN, state, actions, detail = true), state.phoneControl, actions.phoneControl,
                share = { id, on -> actions.setDeviceFeature(id, listOf(BridgeyFeature.SCREEN), on) },
                offOn = state.devices.filter { BridgeyFeature.SCREEN in it.remoteOff }.mapTo(HashSet()) { it.id },
                modifier = CardGap,
                sync = { featureSync(BridgeyFeature.SCREEN, state, actions) },
            )
        } else {
            ChoiceCard(card, BridgeyFeature.SCREEN, R.string.feature_screen, state, actions)
        }
        SettingsCard.MAC_ACTIONS -> ChoiceCard(card, BridgeyFeature.MAC_ACTIONS, R.string.feature_mac_actions, state, actions)
        SettingsCard.ACTIVITY -> ActivityCard(state, actions)
        SettingsCard.CLIPBOARD_HISTORY -> ClipboardHistoryCard(state.clipHistory, actions.clipHistory, CardGap)
        SettingsCard.NOTIFICATION_HISTORY -> NotificationHistoryCard(state.notificationHistory, actions.notificationHistory, CardGap)
        SettingsCard.PERMISSIONS -> FeatureCard(SettingsCard.PERMISSIONS, null, CardGap, rows = { privacySetupRows(actions.setup) })
        SettingsCard.LOGGING -> LoggingCard(actions.exportDiagnostics, actions.clearLogs, CardGap)
        SettingsCard.UPDATES -> UpdatesCard(state, actions)
        SettingsCard.GENERAL -> GeneralCard(state, actions)
        SettingsCard.SYNC -> SyncCard(state, actions, CardGap)
        SettingsCard.ABOUT -> AboutCard(state, actions)
        SettingsCard.DEVELOPER -> DeveloperCard(state, actions)
    }
}

/** A feature that is its switch and its Devices chips (Battery, Media, Links, Camera, the screens, Mac actions). */
@Composable
private fun ChoiceCard(card: SettingsCard, feature: BridgeyFeature, @StringRes choice: Int, state: SettingsState, actions: SettingsActions, detail: Boolean = true) {
    FeatureCard(
        card, featureHeader(feature, state, actions, detail), CardGap,
        rows = {
            featureSync(feature, state, actions)
            choiceChips(choice, state, actions)
        },
    )
}

/** Space between cards. */
private val CardGap = Modifier.padding(top = 16.dp)

/** The header of a feature's card: the feature's switch, with its part in settings sync. [detail] adds the switch's description. */
@Composable
private fun featureHeader(feature: BridgeyFeature, state: SettingsState, actions: SettingsActions, detail: Boolean = false): CardHeader {
    val (icon, tint) = permissionVisual(feature)
    return CardHeader(
        title = permissionTitle(feature),
        icon = icon,
        tint = tint,
        detail = if (detail) globalFeatureDetail(feature) else null,
        switch = CardSwitch(state.switchOn(feature), { actions.setGlobal(feature, it) }, sync = rowSync(syncKeysBehind(feature), state.sync, actions.sync)),
    )
}

/** A title-only header, for cards that hold settings but are not one feature. */
@Composable
private fun titleHeader(@StringRes title: Int, icon: androidx.compose.ui.graphics.vector.ImageVector, tint: Tint) =
    CardHeader(stringResource(title), icon, tint)

/** The sync lines under a feature's switch, for every synced setting it stands for. */
private fun GroupScope.featureSync(feature: BridgeyFeature, state: SettingsState, actions: SettingsActions) {
    syncRows(syncKeysBehind(feature), state.sync, actions.sync)
}

private fun syncKeysBehind(feature: BridgeyFeature): List<SyncKey> {
    val keys = featuresBehind(feature).mapNotNull(::syncKeyFor)
    return if (feature == BridgeyFeature.CLIPBOARD) keys + SyncKey.CLIPBOARD_FILES else keys
}

/** A feature's switch inside another feature's card. */
private fun GroupScope.featureSwitchRow(feature: BridgeyFeature, state: SettingsState, actions: SettingsActions) {
    row { shape ->
        val (icon, tint) = permissionVisual(feature)
        val on = state.switchOn(feature)
        SwitchRow(
            shape, permissionTitle(feature), globalFeatureDetail(feature), icon, if (on) tint else Tint.NEUTRAL, on,
            { actions.setGlobal(feature, it) }, sync = rowSync(syncKeysBehind(feature), state.sync, actions.sync),
        )
    }
    featureSync(feature, state, actions)
}

/** The Devices chips for a per-device feature choice (the device page's switch, as it read and wrote it). */
private fun GroupScope.choiceChips(@StringRes choice: Int, state: SettingsState, actions: SettingsActions, @StringRes title: Int = R.string.settings_card_devices) {
    val features = DeviceChoices.first { it.titleRes == choice }.features
    val chips = shownChips(
        featureChips(state, features, actions.setDeviceFeature), features.any(state::featureOn), features.any { it.needsDeviceGrant },
    )
    deviceChips(choice, chips, remotelyOffNames(state, features), title)
}

// region Devices

@Composable
private fun ThisPhone(state: SettingsState, actions: SettingsActions) {
    var renaming by rememberSaveable { mutableStateOf(false) }
    ThisPhoneCard(state, onRename = { renaming = true })
    if (renaming) RenameDialog(state.deviceName, onDismiss = { renaming = false }, onSave = { renaming = false; actions.rename(it) })
}

@Composable
private fun PairedCard(state: SettingsState, actions: SettingsActions) {
    val paired = state.rings.filter { it.trusted && it.deviceId != null }
    FeatureCard(
        SettingsCard.PAIRED, titleHeader(R.string.devices_paired, BridgeyIcons.Devices, Tint.BLUE), CardGap,
        rows = {
            paired.forEach { ring ->
                row { shape ->
                    ListRow(
                        shape, ring.name, ringStatusLabel(ring), null, Tint.NEUTRAL,
                        onClick = { actions.openDevice(ring) },
                        leading = { DeviceGlyph(ring.state.style(), deviceIcon(ring.platform), 40.dp, iconSize = 18.dp) },
                        // A way to the device's page; search offers the page itself for its name.
                        searchable = false,
                    ) { Chevron() }
                }
            }
            row { shape ->
                ListRow(
                    shape, stringResource(R.string.look_again), stringResource(R.string.look_again_detail),
                    BridgeyIcons.Refresh, Tint.NEUTRAL,
                    onClick = if (state.rediscovering) null else actions.lookForDevices,
                )
            }
            row { shape ->
                ListRow(
                    shape, stringResource(R.string.devices_pair_new), stringResource(R.string.devices_pair_new_detail),
                    BridgeyIcons.Add, Tint.BLUE, onClick = actions.addDevice,
                ) { Chevron() }
            }
        },
        footer = {
            Note(
                stringResource(if (paired.isEmpty()) R.string.devices_none else R.string.devices_per_device_note),
                Modifier.padding(start = 32.dp, end = 32.dp, top = 8.dp),
            )
        },
    )
}

/** The way to the Account page. */
@Composable
private fun AccountCard(state: SettingsState, actions: SettingsActions) {
    FeatureCard(
        SettingsCard.ACCOUNT, null, CardGap,
        rows = {
            row { shape ->
                ListRow(
                    shape, stringResource(R.string.account_title),
                    state.accountDevices.takeIf { it > 0 }?.let { pluralStringResource(R.plurals.account_summary_devices, it, it) },
                    BridgeyIcons.Key, Tint.PURPLE, onClick = actions.openAccount,
                ) { Chevron() }
            }
        },
    )
}

/** Connect away from home: the switch, and where it stands. */
@Composable
private fun AwayCard(state: SettingsState, actions: SettingsActions) {
    val connect = state.connect
    val available = connect.state != ConnectState.UNAVAILABLE
    FeatureCard(
        SettingsCard.AWAY,
        CardHeader(
            stringResource(R.string.settings_connect_away), BridgeyIcons.Public, Tint.BLUE,
            detail = stringResource(R.string.connect_away_detail),
            switch = CardSwitch(connect.on && available, actions.connect.setOn, enabled = available),
        ),
        CardGap,
        rows = {
            if (connect.on) {
                row { shape ->
                    val (text, tint) = connectStatusText(connect)
                    ListRow(shape, stringResource(R.string.connect_status), text, BridgeyIcons.Cloud, tint, compact = true)
                }
            }
        },
    )
}

// endregion

// region Sharing

@Composable
private fun ClipboardCard(state: SettingsState, actions: SettingsActions) {
    FeatureCard(
        SettingsCard.CLIPBOARD,
        featureHeader(BridgeyFeature.CLIPBOARD, state, actions).let { header ->
            // Images and files were a switch of their own: say so where they are still off.
            if (state.featureOn(BridgeyFeature.CLIPBOARD) && !state.clipboardFilesEnabled) header.copy(detail = stringResource(R.string.clipboard_text_only)) else header
        },
        CardGap,
        rows = {
            featureSync(BridgeyFeature.CLIPBOARD, state, actions)
            row { shape ->
                // Each device had a switch of its own: name the ones still left out.
                val leftOut = if (state.autoClipboardEnabled) state.devices.filterNot { it.autoClipboard }.map { it.name } else emptyList()
                SwitchRow(
                    shape, stringResource(R.string.auto_clipboard_title),
                    if (leftOut.isEmpty()) stringResource(R.string.auto_clipboard_detail) else stringResource(R.string.auto_clipboard_left_out, leftOut.joinToString(", ")),
                    BridgeyIcons.Sync, if (state.autoClipboardEnabled) Tint.BLUE else Tint.NEUTRAL,
                    state.autoClipboardEnabled, actions.setAutoClipboard,
                    sync = rowSync(SyncKey.AUTO_CLIPBOARD, state.sync, actions.sync),
                )
            }
            syncRows(SyncKey.AUTO_CLIPBOARD, state.sync, actions.sync)
            choiceChips(R.string.feature_clipboard, state, actions)
        },
        more = {
            row { shape ->
                when {
                    state.tileAddSupported && !state.tileAdded -> ListRow(
                        shape, stringResource(R.string.settings_tile), stringResource(R.string.settings_tile_one_tap),
                        BridgeyIcons.AddToHomeScreen, Tint.BLUE,
                    ) { OutlinePillButton(stringResource(R.string.settings_tile_add), null, actions.addTile) }
                    state.tileAddSupported -> ListRow(
                        shape, stringResource(R.string.settings_tile), stringResource(R.string.settings_tile_added),
                        BridgeyIcons.AddToHomeScreen, Tint.GREEN,
                    )
                    else -> ListRow(
                        shape, stringResource(R.string.settings_tile), stringResource(R.string.settings_tile_detail),
                        BridgeyIcons.AddToHomeScreen, Tint.BLUE,
                    )
                }
            }
        },
        footer = { Note(stringResource(R.string.auto_clipboard_explain), Modifier.padding(start = 32.dp, end = 32.dp, top = 8.dp)) },
    )
}

@Composable
private fun FilesCard(state: SettingsState, actions: SettingsActions) {
    val folders = state.featureOn(BridgeyFeature.FILES) && state.folders.supported
    FeatureCard(
        SettingsCard.FILES, featureHeader(BridgeyFeature.FILES, state, actions), CardGap,
        rows = {
            featureSync(BridgeyFeature.FILES, state, actions)
            if (folders) folderModeRows(state.folders, actions.folders, state.sync, actions.sync)
            choiceChips(R.string.feature_files, state, actions)
        },
        more = {
            if (folders) folderMoreRows(state.folders, actions.folders)
            row { shape -> ShareWhenRow(shape, state, actions) }
        },
        footer = {
            if (folders) {
                Note(stringResource(if (state.folders.allowBrowse) R.string.settings_folders_note_browse else R.string.settings_folders_note), Modifier.padding(start = 32.dp, end = 32.dp, top = 8.dp))
            }
        },
    )
}

/** When I share to Bridgey: send to the active device, or always ask. */
@Composable
private fun ShareWhenRow(shape: Shape, state: SettingsState, actions: SettingsActions) {
    val colors = BridgeyTheme.colors
    Column(
        Modifier.fillMaxWidth().clip(shape).background(colors.surface1)
            .settingsSearchHighlight(stringResource(R.string.share_when), shape)
            .padding(bottom = 6.dp).selectableGroup(),
    ) {
        ListRow(androidx.compose.ui.graphics.RectangleShape, stringResource(R.string.share_when), null, BridgeyIcons.IosShare, Tint.BLUE, searchable = false)
        listOf(false to R.string.share_auto, true to R.string.share_ask).forEach { (ask, label) ->
            val selected = state.shareAlwaysAsk == ask
            Row(
                Modifier.fillMaxWidth().heightIn(min = 48.dp)
                    .selectable(selected = selected, role = Role.RadioButton) { actions.setShareAlwaysAsk(ask) }
                    .padding(start = 60.dp, end = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                RadioButton(
                    selected = selected, onClick = null,
                    colors = RadioButtonDefaults.colors(selectedColor = colors.primary, unselectedColor = colors.outline),
                )
                Text(stringResource(label), style = BridgeyType.bodyText, color = colors.onSurface, modifier = Modifier.padding(start = 12.dp))
            }
        }
    }
}

// endregion

// region Notifications and calls

@Composable
private fun NotificationsCard(state: SettingsState, actions: SettingsActions) {
    val notificationsOn = state.featureOn(BridgeyFeature.NOTIFICATIONS)
    FeatureCard(
        SettingsCard.NOTIFICATIONS,
        CardHeader(
            stringResource(R.string.settings_forwarding_title), BridgeyIcons.Notifications, Tint.PURPLE,
            switch = CardSwitch(notificationsOn, { actions.setGlobal(BridgeyFeature.NOTIFICATIONS, it) }, sync = rowSync(SyncKey.NOTIFICATIONS, state.sync, actions.sync)),
        ),
        CardGap,
        rows = {
            syncRows(SyncKey.NOTIFICATIONS, state.sync, actions.sync)
            if (notificationsOn) {
                row { shape ->
                    ListRow(
                        // Named by what it opens: the card's header already says Notification forwarding.
                        shape, stringResource(R.string.perm_notification_access_name),
                        stringResource(if (state.notificationAccessEnabled) R.string.settings_forwarding_on else R.string.settings_forwarding_off),
                        BridgeyIcons.Notifications, if (state.notificationAccessEnabled) Tint.GREEN else Tint.NEUTRAL,
                        detailWarning = !state.notificationAccessEnabled,
                        onClick = actions.notificationAccess,
                    ) { ManageLabel(state.notificationAccessEnabled) }
                }
                row { shape ->
                    ListRow(
                        shape, stringResource(R.string.settings_notification_apps),
                        pluralStringResource(R.plurals.settings_notification_apps_count, state.notificationAppsTotal, state.notificationAppsEnabled, state.notificationAppsTotal),
                        BridgeyIcons.Notifications, Tint.PURPLE, onClick = actions.openNotificationApps,
                    ) { Chevron() }
                }
            }
            if (!state.appNotificationsEnabled) appNotificationsOffRow(actions)
            choiceChips(R.string.feature_notifications, state, actions)
        },
        more = {
            row { shape -> PreferredMacRow(shape, state.smartRouting, actions.smartRouting) }
            if (state.appNotificationsEnabled) row { shape ->
                ListRow(
                    shape, stringResource(R.string.settings_app_notifications),
                    stringResource(if (state.appNotificationsEnabled) R.string.settings_app_notifications_on else R.string.settings_app_notifications_off),
                    BridgeyIcons.Notifications, if (state.appNotificationsEnabled) Tint.GREEN else Tint.NEUTRAL,
                    onClick = actions.appNotifications,
                ) { ManageLabel(state.appNotificationsEnabled) }
            }
        },
        footer = { Note(stringResource(R.string.smart_routing_note), Modifier.padding(start = 32.dp, end = 32.dp, top = 8.dp)) },
    )
}

@Composable
private fun MessagesCard(state: SettingsState, actions: SettingsActions) {
    val on = state.featureOn(BridgeyFeature.SMS)
    FeatureCard(
        SettingsCard.MESSAGES, featureHeader(BridgeyFeature.SMS, state, actions, detail = true), CardGap,
        rows = {
            featureSync(BridgeyFeature.SMS, state, actions)
            if (on) messagesMainRows(state.messages, actions.messages)
            choiceChips(R.string.feature_sms, state, actions)
        },
        more = { if (on) messagesMoreRows(state.messages, actions.messages) },
        footer = { Note(stringResource(R.string.messages_note), Modifier.padding(start = 32.dp, end = 32.dp, top = 8.dp)) },
    )
}

/** Calls: its switch, then the two features that build on it, each with its own switch, access and devices. */
@Composable
private fun CallsCard(state: SettingsState, actions: SettingsActions) {
    val dialerOn = state.featureOn(BridgeyFeature.DIALER)
    FeatureCard(
        SettingsCard.CALLS, featureHeader(BridgeyFeature.CALLS, state, actions, detail = true), CardGap,
        rows = {
            featureSync(BridgeyFeature.CALLS, state, actions)
            // Calls asks for this when it is turned on. Without it the Mac can only ask this phone to call, which is also
            // what "Just show who's calling" in setup chooses: an offer, not a warning.
            if (state.featureOn(BridgeyFeature.CALLS) && !state.directCallsEnabled) {
                row { shape ->
                    val title = stringResource(R.string.perm_phone_calls_name)
                    ListRow(
                        shape, title, stringResource(R.string.calls_access_missing), BridgeyIcons.Call, Tint.NEUTRAL,
                        onClick = actions.allowCallControl,
                    ) { TonalPillButton(stringResource(R.string.messages_allow), actions.allowCallControl, label = stringResource(R.string.action_allow_named, title)) }
                }
            }
            choiceChips(R.string.feature_calls, state, actions)
            featureSwitchRow(BridgeyFeature.DIALER, state, actions)
            if (dialerOn) dialerMainRows(state.dialer, actions.dialer)
            choiceChips(R.string.dialer_title, state, actions, title = R.string.dialer_macs)
            if (dialerOn || state.featureOn(BridgeyFeature.CALLS)) callSpeakerRow(state.dialer, actions.dialer)
            if (BuildGates.featureBuilt(BridgeyFeature.CONTACTS_SYNC)) {
                featureSwitchRow(BridgeyFeature.CONTACTS_SYNC, state, actions)
                if (state.featureOn(BridgeyFeature.CONTACTS_SYNC)) contactsNeededRow(state.dialer, actions.dialer)
                choiceChips(R.string.phonebook_contacts_title, state, actions, title = R.string.phonebook_devices)
            }
            if (BuildGates.featureBuilt(BridgeyFeature.CALL_HISTORY_SYNC)) {
                featureSwitchRow(BridgeyFeature.CALL_HISTORY_SYNC, state, actions)
                if (state.featureOn(BridgeyFeature.CALL_HISTORY_SYNC)) callLogNeededRow(state.dialer, actions.dialer)
                choiceChips(R.string.phonebook_calls_title, state, actions, title = R.string.phonebook_devices)
            }
            featureSwitchRow(BridgeyFeature.CALL_QUIET, state, actions)
            if (state.featureOn(BridgeyFeature.CALL_QUIET)) callQuietAccessRows(state.callQuiet, actions.callQuiet)
            choiceChips(R.string.call_quiet_title, state, actions, title = R.string.call_quiet_devices)
        },
        more = { if (dialerOn) dialerMoreRows(state.dialer, actions.dialer) },
        footer = { if (dialerOn) Note(stringResource(R.string.dialer_note), Modifier.padding(start = 32.dp, end = 32.dp, top = 8.dp)) },
    )
}

// endregion

// region Control

@Composable
private fun RemoteCard(state: SettingsState, actions: SettingsActions) {
    val remoteOn = state.featureOn(BridgeyFeature.REMOTE_INPUT)
    FeatureCard(
        SettingsCard.REMOTE, featureHeader(BridgeyFeature.REMOTE_INPUT, state, actions, detail = true), CardGap,
        rows = {
            featureSync(BridgeyFeature.REMOTE_INPUT, state, actions)
            if (remoteOn) {
                row { shape -> PointerSpeedRow(shape, state, actions) }
                row { shape ->
                    SwitchRow(
                        shape, stringResource(R.string.remote_volume_keys_title), stringResource(R.string.remote_volume_keys_detail),
                        BridgeyIcons.VolumeUp, if (state.remoteVolumeKeys) Tint.PURPLE else Tint.NEUTRAL,
                        state.remoteVolumeKeys, actions.setRemoteVolumeKeys,
                    )
                }
            }
            choiceChips(R.string.feature_remote_input, state, actions)
        },
        footer = { Note(stringResource(R.string.remote_settings_note), Modifier.padding(start = 32.dp, end = 32.dp, top = 8.dp)) },
    )
}

// endregion

// region Privacy

@Composable
private fun ActivityCard(state: SettingsState, actions: SettingsActions) {
    var confirmClear by rememberSaveable { mutableStateOf(false) }
    FeatureCard(
        SettingsCard.ACTIVITY, null, CardGap,
        rows = {
            row { shape ->
                SwitchRow(
                    shape, stringResource(R.string.settings_show_previews), stringResource(R.string.settings_show_previews_detail),
                    BridgeyIcons.ContentPaste, if (state.showPreviews) Tint.BLUE else Tint.NEUTRAL, state.showPreviews, actions.setShowPreviews,
                    sync = rowSync(SyncKey.ACTIVITY_PREVIEWS, state.sync, actions.sync),
                )
            }
            syncRows(SyncKey.ACTIVITY_PREVIEWS, state.sync, actions.sync)
            row { shape ->
                ListRow(shape, stringResource(R.string.settings_activity), stringResource(R.string.settings_activity_detail), BridgeyIcons.Update, Tint.PURPLE) {
                    OutlinePillButton(stringResource(R.string.action_clear), null, { confirmClear = true }, enabled = state.activityCount > 0,
                        label = stringResource(R.string.action_clear_activity))
                }
            }
        },
    )
    if (confirmClear) {
        AlertDialog(
            onDismissRequest = { confirmClear = false },
            title = { Text(stringResource(R.string.clear_activity_title)) },
            text = { Text(stringResource(R.string.clear_activity_body)) },
            confirmButton = { TextButton(onClick = { confirmClear = false; actions.clearActivity() }) { Text(stringResource(R.string.action_clear)) } },
            dismissButton = { TextButton(onClick = { confirmClear = false }) { Text(stringResource(R.string.action_cancel)) } },
        )
    }
}

// endregion

// region App

@Composable
private fun UpdatesCard(state: SettingsState, actions: SettingsActions) {
    FeatureCard(
        SettingsCard.UPDATES, titleHeader(R.string.settings_updates, BridgeyIcons.SystemUpdate, Tint.PURPLE), CardGap,
        rows = { updatesRows(state.update, state.installedVersion, state.now, actions, state.updateAll.auto) },
        more = {
            row { shape ->
                YourDevicesCard(
                    state.updateAll, actions.updateAll,
                    Modifier.fillMaxWidth().clip(shape).background(BridgeyTheme.colors.surface1).padding(bottom = 4.dp),
                )
            }
        },
    )
}

@Composable
private fun GeneralCard(state: SettingsState, actions: SettingsActions) {
    FeatureCard(
        SettingsCard.GENERAL, titleHeader(R.string.settings_general, BridgeyIcons.Settings, Tint.NEUTRAL), CardGap,
        rows = {
            row { shape ->
                ListRow(
                    shape, stringResource(R.string.settings_background_title),
                    stringResource(if (state.batteryExempt) R.string.settings_background_on else R.string.settings_background_off),
                    BridgeyIcons.Bolt, if (state.batteryExempt) Tint.GREEN else Tint.NEUTRAL,
                    detailWarning = !state.batteryExempt,
                    onClick = actions.openBatterySettings, onClickLabel = stringResource(R.string.settings_background_open),
                ) {
                    if (state.batteryExempt) {
                        Icon(BridgeyIcons.Check, null, tint = BridgeyTheme.colors.onTintGreen)
                    } else {
                        OutlinePillButton(stringResource(R.string.action_allow), null, actions.requestBatteryExemption,
                            label = stringResource(R.string.action_allow_background))
                    }
                }
            }
        },
        more = {
            row { shape ->
                ListRow(
                    shape, stringResource(R.string.settings_turn_off), stringResource(R.string.settings_turn_off_detail),
                    BridgeyIcons.PowerSettingsNew, Tint.NEUTRAL, onClick = actions.turnOff,
                ) { Icon(BridgeyIcons.ChevronRight, null, tint = BridgeyTheme.colors.warn) }
            }
            generalSetupRows(actions.setup)
        },
        footer = {
            Note(stringResource(R.string.settings_background_note), Modifier.padding(start = 32.dp, end = 32.dp, top = 8.dp))
            GeneralOemChecklist(state.setup, actions.setup, actions.openUrl)
        },
    )
}

@Composable
private fun AboutCard(state: SettingsState, actions: SettingsActions) {
    var licences by rememberSaveable { mutableStateOf(false) }
    FeatureCard(
        SettingsCard.ABOUT, titleHeader(R.string.settings_about, BridgeyIcons.Info, Tint.NEUTRAL), CardGap,
        rows = {
            row { shape ->
                ListRow(
                    shape, stringResource(R.string.settings_version), dev.bridgey.android.VersionNames.full(state.installedVersion, state.installedBuild),
                    BridgeyIcons.Info, Tint.BLUE,
                    // Five taps turn on the Developer and experimental card; once on, a tap opens it.
                    onClick = actions.versionTapped,
                )
            }
            row { shape ->
                ListRow(
                    shape, stringResource(R.string.settings_licences), stringResource(R.string.settings_licences_detail),
                    BridgeyIcons.Gavel, Tint.NEUTRAL, onClick = { licences = true },
                ) { Chevron() }
            }
        },
        footer = { Credit(actions) },
    )
    if (licences) {
        AlertDialog(
            onDismissRequest = { licences = false },
            title = { Text(stringResource(R.string.settings_licences)) },
            text = { Text(stringResource(R.string.licences_body)) },
            confirmButton = { TextButton(onClick = { licences = false }) { Text(stringResource(R.string.action_close)) } },
        )
    }
}

/** Sync settings with paired devices: the switch, and which devices it syncs with. */
@Composable
private fun SyncCard(state: SettingsState, actions: SettingsActions, modifier: Modifier) {
    val switches = state.sync.switches
    // Settings the person kept on this phone while they could choose each one.
    val keptHere = switches.excluded.count { it !in FixedSyncKeys }
    FeatureCard(
        SettingsCard.SYNC,
        CardHeader(
            stringResource(R.string.settings_sync_title), BridgeyIcons.Sync, Tint.BLUE,
            detail = stringResource(R.string.settings_sync_detail),
            switch = CardSwitch(switches.enabled, actions.sync.setEnabled),
        ),
        modifier,
        rows = {
            val offThere = state.devices.filter { it.sync && it.syncOffRemote }.map { it.name }
            val chips = syncChips(state, actions.setDeviceSync)
            // The note about the other device's side needs its row, even with one device.
            deviceChips(R.string.devices_sync_title, if (offThere.isEmpty()) shownChips(chips, switches.enabled) else chips, offThere)
        },
        footer = {
            if (switches.enabled && keptHere > 0) {
                Note(pluralStringResource(R.plurals.settings_sync_kept_here, keptHere, keptHere), Modifier.padding(start = 32.dp, end = 32.dp, top = 8.dp))
            }
        },
    )
}

/**
 * Developer and experimental (hidden, DeveloperMenu.kt): tests and facts for people chasing a problem, the switches few
 * people need (background clipboard, Wi-Fi, the away-from-home identity, and what is logged under More options), then the
 * way to hide the card again. Hiding it changes none of them.
 */
@Composable
private fun DeveloperCard(state: SettingsState, actions: SettingsActions) {
    var confirmReset by rememberSaveable { mutableStateOf(false) }
    FeatureCard(
        SettingsCard.DEVELOPER, titleHeader(R.string.settings_developer, BridgeyIcons.DeveloperMode, Tint.PURPLE), CardGap,
        rows = {
            row { shape ->
                ListRow(
                    shape, stringResource(R.string.settings_speed_test), stringResource(R.string.settings_speed_test_detail),
                    BridgeyIcons.Wifi, Tint.BLUE, onClick = actions.openSpeedTest,
                ) { Chevron() }
            }
            row { shape ->
                ListRow(
                    shape, stringResource(R.string.perf_title), stringResource(R.string.developer_perf_detail),
                    BridgeyIcons.Bolt, Tint.PURPLE, onClick = actions.openPerfTest,
                ) { Chevron() }
            }
            if (state.transferPaths.isEmpty()) {
                row { shape -> ListRow(shape, stringResource(R.string.developer_no_devices), stringResource(R.string.developer_transfers), BridgeyIcons.Devices, Tint.NEUTRAL, searchable = false) }
            }
            state.transferPaths.forEach { path ->
                row { shape ->
                    val route = when (path.tunnelRoute) {
                        null -> stringResource(R.string.developer_route_local)
                        "relay" -> stringResource(R.string.developer_route_relay)
                        else -> stringResource(R.string.developer_route_direct)
                    }
                    val how = stringResource(if (path.fast) R.string.developer_path_fast else R.string.developer_path_json)
                    ListRow(
                        shape, path.deviceName, "$how. $route", if (path.tunnelRoute == null) BridgeyIcons.Lan else BridgeyIcons.Public,
                        if (path.fast) Tint.GREEN else Tint.NEUTRAL, searchable = false,
                    )
                }
            }
            row { shape ->
                SwitchRow(
                    shape, stringResource(R.string.bg_clipboard_title), stringResource(R.string.bg_clipboard_detail),
                    BridgeyIcons.DeveloperMode, if (state.backgroundClipboardEnabled) Tint.BLUE else Tint.NEUTRAL,
                    state.backgroundClipboardEnabled, actions.setBackgroundClipboard,
                )
            }
            if (state.keepWifiAwakeSupported) {
                row { shape ->
                    SwitchRow(
                        shape, stringResource(R.string.settings_wifi_awake_title), stringResource(R.string.settings_wifi_awake_detail),
                        BridgeyIcons.Wifi, if (state.keepWifiAwake) Tint.BLUE else Tint.NEUTRAL,
                        state.keepWifiAwake, actions.setKeepWifiAwake,
                    )
                }
            }
            row { shape ->
                val usable = state.connect.on && state.connect.state != ConnectState.UNAVAILABLE
                ListRow(
                    shape, stringResource(R.string.connect_reset),
                    stringResource(if (usable) R.string.connect_reset_detail else R.string.connect_reset_needs_on),
                    BridgeyIcons.Refresh, Tint.NEUTRAL, onClick = if (usable) ({ confirmReset = true }) else null,
                )
            }
            row { shape ->
                ListRow(
                    shape, stringResource(R.string.developer_turn_off), stringResource(R.string.developer_turn_off_detail),
                    BridgeyIcons.PowerSettingsNew, Tint.NEUTRAL,
                ) { OutlinePillButton(stringResource(R.string.developer_turn_off_action), null, actions.turnOffDeveloper) }
            }
        },
        more = { loggingCategoryRows(state.logging, actions.setLogging) },
        footer = { if (state.backgroundClipboardEnabled) BackgroundClipboardCard(state, actions) },
    )
    if (confirmReset) {
        AlertDialog(
            onDismissRequest = { confirmReset = false },
            title = { Text(stringResource(R.string.connect_reset_confirm_title)) },
            text = { Text(stringResource(R.string.connect_reset_confirm_body)) },
            confirmButton = {
                TextButton(onClick = {
                    confirmReset = false
                    actions.connect.resetIdentity()
                }) { Text(stringResource(R.string.connect_reset_confirm)) }
            },
            dismissButton = { TextButton(onClick = { confirmReset = false }) { Text(stringResource(R.string.action_cancel)) } },
        )
    }
}

// endregion
