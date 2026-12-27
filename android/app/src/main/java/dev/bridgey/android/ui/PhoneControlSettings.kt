package dev.bridgey.android.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.bridgey.android.R
import dev.bridgey.android.control.PhoneControlGrantMode
import dev.bridgey.android.ui.search.LocalSearchScope
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType

/** A paired Mac on the Share screen with other devices card: whether it may see this phone, and control it. */
data class PhoneControlMac(
    val id: String,
    val name: String,
    /** What it may do now: its own choice, else what Unattended access gives. */
    val mode: PhoneControlGrantMode,
    /** Share screen with other devices is on, and on for it: control happens inside a share, so without it nothing can start. */
    val sharing: Boolean,
    /** Its own choice; null is Default (it follows Unattended access). */
    val choice: PhoneControlGrantMode? = mode,
)

/** Settings > Control > Share screen with other devices: Unattended access, Bridgey control and each Mac's choice. */
data class PhoneControlSettingsState(
    /** This build has phone control (not the Play build). */
    val built: Boolean = true,
    /** Bridgey control is on in Android's accessibility settings. */
    val serviceEnabled: Boolean = false,
    /** Typing works here (Android 13 and later). */
    val typing: Boolean = true,
    /** Android may block the service as a restricted setting (Android 13 and later, installed from a file). */
    val restrictedPossible: Boolean = false,
    /** The Mac controlling this phone now, if any: grants cannot be raised meanwhile. */
    val controlledBy: String? = null,
    val macs: List<PhoneControlMac> = emptyList(),
    /** Unattended access: Macs on Default see and control this phone without asking. On by default. */
    val unattended: Boolean = true,
    /** Screenshots need Android 11 or later (seeing this phone with nobody here). */
    val screenshots: Boolean = true,
    /** Share screen with other devices was turned on by settings sync, not here: Macs are still asked. */
    val screenOnBySync: Boolean = false,
) {
    /** What Default gives a Mac now. */
    val defaultMode: PhoneControlGrantMode get() = if (unattended) PhoneControlGrantMode.ALWAYS else PhoneControlGrantMode.OFF
}

class PhoneControlSettingsActions(
    val openServiceSettings: () -> Unit = {},
    val openAppInfo: () -> Unit = {},
    /** A Mac's choice, null for Default. False when refused (raising a grant while a Mac controls this phone). */
    val setMode: (String, PhoneControlGrantMode?) -> Boolean = { _, _ -> true },
    /** False when refused (turning it on while a Mac controls this phone). */
    val setUnattended: (Boolean) -> Boolean = { true },
)

@Composable
private fun modeLabel(mode: PhoneControlGrantMode): String = stringResource(
    when (mode) {
        PhoneControlGrantMode.OFF -> R.string.control_mode_off
        PhoneControlGrantMode.ASK -> R.string.control_mode_ask
        PhoneControlGrantMode.ALWAYS -> R.string.control_mode_always
    },
)

/** What a Mac row says: its own choice, or Default with what Default gives now ("Default (Allow without asking)"). */
@Composable
private fun choiceLabel(choice: PhoneControlGrantMode?, defaultMode: PhoneControlGrantMode): String =
    choice?.let { modeLabel(it) } ?: stringResource(R.string.control_mode_default_value, modeLabel(defaultMode))

/** What the dialog offers for one Mac: not shared, or shared with its control choice (null for Default). */
private data class MacAccess(val share: Boolean, val mode: PhoneControlGrantMode? = null)

private val MacAccessChoices = listOf(MacAccess(share = true), MacAccess(share = false)) + PhoneControlGrantMode.entries.map { MacAccess(share = true, it) }

/**
 * Share screen with other devices, in one card: its switch ([header]), Unattended access, Bridgey control's status with Android's
 * settings one tap away, then one row per Mac (Default, Not shared, View only, Ask each time, Allow without asking), and
 * why Android asks for an accessibility service. [share] turns sharing on or off for one Mac, as its Devices chip did;
 * [offOn] are the Macs that turned it off on their side.
 */
@Composable
internal fun ShareScreenCard(
    header: CardHeader,
    state: PhoneControlSettingsState,
    actions: PhoneControlSettingsActions,
    share: (String, Boolean) -> Unit,
    offOn: Set<String>,
    modifier: Modifier = Modifier,
    sync: GroupScope.() -> Unit = {},
) {
    val screenOn = header.switch?.checked == true
    var choosing by rememberSaveable { mutableStateOf<String?>(null) }
    var asked by rememberSaveable { mutableStateOf(false) }
    var unattendedRefused by rememberSaveable { mutableStateOf(false) }
    val openSettings = {
        asked = true
        actions.openServiceSettings()
    }
    FeatureCard(
        SettingsCard.SHARE_SCREEN, header, modifier,
        rows = {
            sync()
            row { shape ->
                SwitchRow(
                    shape, stringResource(R.string.unattended_title),
                    if (unattendedRefused && state.controlledBy != null) stringResource(R.string.control_raise_refused, state.controlledBy)
                    else stringResource(R.string.unattended_detail),
                    BridgeyIcons.ScreenShare, if (state.unattended) Tint.PURPLE else Tint.NEUTRAL,
                    checked = state.unattended,
                    onCheckedChange = { on -> unattendedRefused = !actions.setUnattended(on) },
                    detailWarning = unattendedRefused && state.controlledBy != null,
                )
            }
            row { shape ->
                ListRow(
                    shape, stringResource(R.string.control_settings_title),
                    stringResource(if (state.serviceEnabled) R.string.control_service_on else R.string.control_service_off),
                    BridgeyIcons.AdsClick, if (state.serviceEnabled) Tint.GREEN else Tint.NEUTRAL,
                    detailWarning = !state.serviceEnabled && state.macs.any { it.sharing && it.mode != PhoneControlGrantMode.OFF },
                    onClick = openSettings,
                ) {
                    if (state.serviceEnabled) {
                        Icon(BridgeyIcons.OpenInNew, null, tint = BridgeyTheme.colors.onSurfaceVariant)
                    } else {
                        TonalPillButton(stringResource(R.string.control_service_open), openSettings)
                    }
                }
            }
            // With sharing off no Mac's choice does anything: the switch above comes first.
            if (screenOn) state.macs.forEach { mac ->
                row { shape ->
                    val offThere = mac.sharing && mac.id in offOn
                    // The row stands for this Mac's Share screen choice, as its chip did: search finds it by that name.
                    CompositionLocalProvider(LocalSearchScope provides mac.id) {
                        ListRow(
                            shape, mac.name,
                            when {
                                offThere -> stringResource(R.string.permission_off_remote, mac.name)
                                !mac.sharing -> stringResource(R.string.control_mode_not_shared)
                                else -> choiceLabel(mac.choice, state.defaultMode)
                            },
                            namedDeviceIcon(mac.name), if (!mac.sharing || offThere) Tint.NEUTRAL else Tint.PURPLE,
                            compact = true,
                            detailWarning = offThere,
                            onClick = { choosing = mac.id },
                            role = Role.Button,
                            searchTitle = stringResource(R.string.feature_screen),
                        ) {
                            Icon(BridgeyIcons.ChevronRight, null, tint = BridgeyTheme.colors.onSurfaceVariant)
                        }
                    }
                }
            }
        },
        footer = {
            if (asked && !state.serviceEnabled && state.restrictedPossible) {
                RestrictedSettingsHint(stringResource(R.string.control_service_label), actions.openAppInfo, Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp))
            }
            // Unattended access needs Bridgey's screenshots: say what is missing rather than fail quietly.
            val unattendedNeeds = when {
                !screenOn -> null
                !state.unattended && state.macs.none { it.choice == PhoneControlGrantMode.ALWAYS } -> null
                !state.screenshots -> R.string.unattended_needs_android
                !state.serviceEnabled -> R.string.unattended_needs_service
                state.screenOnBySync -> R.string.unattended_needs_share_here
                else -> null
            }
            unattendedNeeds?.let { Note(stringResource(it), Modifier.padding(start = 32.dp, end = 32.dp, top = 8.dp)) }
            Note(
                stringResource(if (state.typing) R.string.control_settings_note else R.string.control_settings_note_no_typing),
                Modifier.padding(start = 32.dp, end = 32.dp, top = 8.dp),
            )
        },
    )
    state.macs.firstOrNull { it.id == choosing }?.let { mac ->
        PhoneControlModeDialog(mac, state.defaultMode, state.controlledBy, onDismiss = { choosing = null }) { access ->
            when {
                !access.share -> { share(mac.id, false); true }
                // Sharing cannot start for a Mac while one controls this phone, as its control choice cannot be raised.
                !mac.sharing && state.controlledBy != null -> false
                else -> actions.setMode(mac.id, access.mode).also { done -> if (done && !mac.sharing) share(mac.id, true) }
            }
        }
    }
}

/** One Mac's access ([MacAccessChoices]). Raising it is refused while a Mac controls this phone. */
@Composable
private fun PhoneControlModeDialog(
    mac: PhoneControlMac,
    defaultMode: PhoneControlGrantMode,
    controlledBy: String?,
    onDismiss: () -> Unit,
    choose: (MacAccess) -> Boolean,
) {
    var refused by rememberSaveable { mutableStateOf(false) }
    val colors = BridgeyTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.control_mode_title, mac.name)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                MacAccessChoices.forEach { access ->
                    val selected = if (mac.sharing) access.share && access.mode == mac.choice else !access.share
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 56.dp).clip(RoundedCornerShape(16.dp))
                            .selectable(selected = selected, role = Role.RadioButton) {
                                if (choose(access)) onDismiss() else refused = true
                            }
                            .padding(horizontal = 12.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        RadioButton(selected = selected, onClick = null)
                        Column(Modifier.weight(1f)) {
                            Text(
                                if (access.share) choiceLabel(access.mode, defaultMode) else stringResource(R.string.control_mode_not_shared),
                                style = BridgeyType.itemTitle, color = colors.onSurface,
                            )
                            Text(
                                stringResource(
                                    if (!access.share) R.string.control_mode_not_shared_detail else when (access.mode) {
                                        null -> R.string.control_mode_default_detail
                                        PhoneControlGrantMode.OFF -> R.string.control_mode_off_detail
                                        PhoneControlGrantMode.ASK -> R.string.control_mode_ask_detail
                                        PhoneControlGrantMode.ALWAYS -> R.string.control_mode_always_detail
                                    },
                                ),
                                style = BridgeyType.itemBody, color = colors.onSurfaceVariant,
                            )
                        }
                    }
                }
                if (refused && controlledBy != null) {
                    Text(stringResource(R.string.control_raise_refused, controlledBy), style = BridgeyType.itemBody, color = colors.warn, modifier = Modifier.padding(top = 4.dp))
                }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_cancel)) } },
    )
}

private val idleControl = kotlinx.coroutines.flow.MutableStateFlow(dev.bridgey.android.control.PhoneControlViewState())

/** The Share screen card's phone control state and actions, read again when the app comes back from Android settings. */
class PhoneControlSettingsUi(val state: PhoneControlSettingsState, val actions: PhoneControlSettingsActions)

@Composable
fun rememberPhoneControlSettings(macs: List<Pair<String, String>>, sharingWith: (String) -> Boolean): PhoneControlSettingsUi {
    val context = androidx.compose.ui.platform.LocalContext.current
    val app = context.applicationContext as? dev.bridgey.android.BridgeyApplication
    val hub = app?.phoneControlOrNull
    var serviceEnabled by androidx.compose.runtime.remember { mutableStateOf(dev.bridgey.android.control.BridgeyControlService.enabled(context)) }
    var revision by androidx.compose.runtime.remember { mutableStateOf(0) }
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current
    androidx.compose.runtime.DisposableEffect(lifecycle) {
        val observer = androidx.lifecycle.LifecycleEventObserver { _, event ->
            if (event == androidx.lifecycle.Lifecycle.Event.ON_RESUME) {
                serviceEnabled = dev.bridgey.android.control.BridgeyControlService.enabled(context)
                revision++
            }
        }
        lifecycle.lifecycle.addObserver(observer)
        onDispose { lifecycle.lifecycle.removeObserver(observer) }
    }
    val controlState by (hub?.state ?: idleControl).collectAsStateWithLifecycle()
    val modes = androidx.compose.runtime.remember(revision, macs, hub) { macs.associate { (id, _) -> id to (hub?.mode(id) ?: PhoneControlGrantMode.OFF) } }
    val choices = androidx.compose.runtime.remember(revision, macs, hub) { macs.associate { (id, _) -> id to hub?.choice(id) } }
    val state = PhoneControlSettingsState(
        built = hub != null,
        serviceEnabled = serviceEnabled,
        typing = android.os.Build.VERSION.SDK_INT >= dev.bridgey.android.control.PhoneControlLimits.TYPING_SDK,
        restrictedPossible = android.os.Build.VERSION.SDK_INT >= dev.bridgey.android.setup.RestrictedSettings.FIRST_SDK,
        controlledBy = controlState.takeIf { it.active }?.macName,
        macs = if (hub == null) emptyList() else macs.map { (id, name) -> PhoneControlMac(id, name, modes[id] ?: PhoneControlGrantMode.OFF, sharingWith(id), choices[id]) },
        unattended = androidx.compose.runtime.remember(revision, hub) { hub?.unattended ?: false },
        screenshots = android.os.Build.VERSION.SDK_INT >= dev.bridgey.android.screen.StillFrameRates.MIN_SDK,
        screenOnBySync = androidx.compose.runtime.remember(revision, app) { app?.settings?.screenOnBySync == true },
    )
    val actions = PhoneControlSettingsActions(
        openServiceSettings = { runCatching { context.startActivity(dev.bridgey.android.control.BridgeyControlService.settingsIntent()) } },
        openAppInfo = {
            runCatching {
                context.startActivity(
                    android.content.Intent(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS, android.net.Uri.fromParts("package", context.packageName, null))
                        .addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK),
                )
            }
        },
        setMode = { id, mode -> (hub?.setGrant(id, mode) == true).also { if (it) revision++ } },
        setUnattended = { on -> (hub?.setUnattended(on) == true).also { if (it) revision++ } },
    )
    return PhoneControlSettingsUi(state, actions)
}
