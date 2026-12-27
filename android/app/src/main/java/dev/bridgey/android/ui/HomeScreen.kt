package dev.bridgey.android.ui

import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.animation.AnimatedContent
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Snackbar
import androidx.compose.material3.Text
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.bridgey.android.BridgeyFeature
import dev.bridgey.android.R
import dev.bridgey.android.activity.ActivityItem
import dev.bridgey.android.ui.motion.LocalMotion
import dev.bridgey.android.ui.motion.selectionPop
import dev.bridgey.android.ui.motion.springIn
import dev.bridgey.android.ui.motion.tabContentTransform
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType
import dev.bridgey.android.ui.theme.OnBand
import dev.bridgey.android.ui.theme.ScreenBackdrop
import java.util.TimeZone

data class HomeState(
    val rings: List<DeviceRing>,
    val target: DeviceRing?,
    val activity: List<ActivityItem>,
    val live: List<LiveCard>,
    /** Clipboard can be sent to the target right now. */
    val canSendClipboard: Boolean,
    val now: Long,
    /** "Look for devices again" is running. */
    val rediscovering: Boolean = false,
    /** Files can go to the target: the attach button opens the attach sheet. */
    val canAttach: Boolean = false,
    /** A few letters about the target ("In use", "Idle"); null shows "Send to". */
    val targetDetail: String? = null,
    /** Why the clipboard, or a file, cannot go to the target now; null when it can. */
    val clipboardBlock: SendBlock? = null,
    val filesBlock: SendBlock? = null,
    /** Goes up by one each time the target confirms a clipboard sent from here. */
    val clipboardDeliveries: Int = 0,
)

class HomeActions(
    val openSettings: () -> Unit = {},
    /** The Clipboard history screen. */
    val openClipboard: () -> Unit = {},
    /** Every app's notifications kept on this phone. */
    val openNotificationHistory: () -> Unit = {},
    val openDevice: (DeviceRing) -> Unit = {},
    val pairRing: (DeviceRing) -> Unit = {},
    val addDevice: () -> Unit = {},
    val pickTarget: (String) -> Unit = {},
    val sendClipboard: () -> Unit = {},
    /** Opens the attach sheet (photos, documents, folders) for the target. */
    val attach: () -> Unit = {},
    /** A greyed Send or attach button was tapped: say why it is off. */
    val explainBlock: (BridgeyFeature, SendBlock) -> Unit = { _, _ -> },
    /** Restarts discovery, announces this phone again and retries every paired device now. */
    val lookForDevices: () -> Unit = {},
    val live: LiveActions = LiveActions(),
    val timeline: TimelineActions = TimelineActions(),
)

/** Light mode band: status bar + 56 dp app bar + 118 dp rings + 10 dp. */
private val HomeBand = 184.dp

/**
 * Home: device rings, then what moved between them, newest first. The one main action is
 * Send clipboard in the send bar, aimed at the device on its left.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HomeScreen(state: HomeState, actions: HomeActions, snackbar: SnackbarHostState, deviceName: (ActivityItem) -> String) {
    val statusTop = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
    val navBottom = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
    var chosen by rememberSaveable { mutableStateOf(StreamFilter.ALL) }
    val filter = chosen.takeIf { it in StreamFilter.chips } ?: StreamFilter.ALL
    ScreenBackdrop(bandHeight = statusTop + HomeBand) {
        Column(Modifier.fillMaxSize()) {
            OnBand {
                Column(Modifier.statusBarsPadding()) {
                    HomeAppBar(actions.openSettings, actions.openClipboard, actions.openNotificationHistory, actions.lookForDevices, state.rediscovering)
                    RingStrip(state, actions)
                }
            }
            FilterChips(filter, onFilter = { chosen = it }, modifier = Modifier.padding(top = 12.dp))
            val motion = LocalMotion.current
            AnimatedContent(
                targetState = filter,
                transitionSpec = { motion.tabContentTransform(forward = targetState.ordinal > initialState.ordinal) },
                label = "streamFilter",
                modifier = Modifier.weight(1f),
            ) { shownFilter ->
                val rows = remember(state.activity, shownFilter, state.now) {
                    streamRows(state.activity, shownFilter, null, state.now, TimeZone.getDefault())
                }
                // Pull down on the stream: look for devices again.
                PullToRefreshBox(
                    isRefreshing = state.rediscovering,
                    onRefresh = actions.lookForDevices,
                    modifier = Modifier.fillMaxSize(),
                ) {
                    StreamList(
                        rows = rows,
                        live = if (shownFilter == StreamFilter.ALL || shownFilter == StreamFilter.FILES) {
                            state.live.filter { shownFilter == StreamFilter.ALL || it is LiveCard.Transfer || it is LiveCard.Batch }
                        } else {
                            emptyList()
                        },
                        liveActions = actions.live,
                        deviceName = deviceName,
                        now = state.now,
                        state = rememberLazyListState(),
                        contentPadding = PaddingValues(bottom = 64.dp + 12.dp + navBottom + 24.dp),
                        empty = {
                            if (shownFilter == StreamFilter.ALL) {
                                StreamEmpty(stringResource(R.string.stream_empty_title), stringResource(if (state.rings.none { it.trusted }) R.string.stream_empty_unpaired else R.string.stream_empty_body))
                            } else {
                                TimelineEmpty(shownFilter, actions.timeline)
                            }
                        },
                        modifier = Modifier.fillMaxSize(),
                        timeline = actions.timeline,
                    )
                }
            }
        }
        Column(Modifier.align(Alignment.BottomCenter).fillMaxWidth().navigationBarsPadding().padding(bottom = 12.dp)) {
            SnackbarHost(snackbar, Modifier.padding(horizontal = 16.dp)) { data ->
                Snackbar(data, Modifier.springIn(), containerColor = BridgeyTheme.colors.onSurface, contentColor = BridgeyTheme.colors.background, shape = RoundedCornerShape(16.dp))
            }
            TimelineUndoHost(actions.timeline.undo)
            HomeComposer(state, actions)
        }
    }
}

@Composable
private fun HomeAppBar(
    openSettings: () -> Unit, openClipboard: () -> Unit, openNotificationHistory: () -> Unit, lookForDevices: () -> Unit, rediscovering: Boolean,
) {
    val colors = BridgeyTheme.colors
    val brand = stringResource(R.string.brand_name)
    val fit = rememberHomeBarFit()
    Row(
        Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(start = 20.dp, end = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            // Alone, the mark says the name.
            Modifier.weight(1f).semantics(mergeDescendants = true) {
                if (!fit.name) {
                    contentDescription = brand
                }
            },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Image(painterResource(R.drawable.ic_app_mark), contentDescription = null, modifier = Modifier.size(30.dp))
            if (fit.name) Column {
                Text(brand, style = BridgeyType.brand, color = colors.onSurface)
                Text(stringResource(R.string.brand_by), style = BridgeyType.brandSub, color = colors.onSurfaceVariant, modifier = Modifier.padding(top = 3.dp))
            }
        }
        if (fit.refresh) BarIconButton(BridgeyIcons.Refresh, stringResource(R.string.look_again), lookForDevices, enabled = !rediscovering)
        BarIconButton(BridgeyIcons.ContentPaste, stringResource(R.string.clips_title), openClipboard)
        BarIconButton(BridgeyIcons.Notifications, stringResource(R.string.notif_history_title), openNotificationHistory)
        BarIconButton(BridgeyIcons.Settings, stringResource(R.string.settings_title), openSettings)
    }
}

/** A ring's column: 92 dp, 128 dp with large text so names and statuses fit (the strip scrolls sideways). */
@Composable
private fun ringWidth() = if (largeText()) 128.dp else 92.dp

/** Device rings: 92 dp columns, centred, scrolling sideways when they do not fit. The send bar's device leads. */
@Composable
private fun RingStrip(state: HomeState, actions: HomeActions) {
    val targetId = state.target?.deviceId
    val rings = remember(state.rings, targetId) { homeRings(state.rings, targetId) }
    val listState = rememberLazyListState()
    // The list keeps its place by key, so a new first device would sit out of sight to the left.
    LaunchedEffect(targetId) { listState.scrollToItem(0) }
    LazyRow(
        Modifier.fillMaxWidth(),
        state = listState,
        contentPadding = PaddingValues(start = 10.dp, end = 10.dp, top = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
    ) {
        items(rings, key = { it.key }) { ring ->
            val selected = ring.trusted && ring.deviceId != null && ring.deviceId == targetId
            RingItem(ring, selected, actions)
        }
        item(key = "add") { AddRing(actions.addDevice) }
    }
}

/** One tap opens the device's page (a new device: pairs it). The send bar's device is marked. */
@Composable
private fun RingItem(ring: DeviceRing, selected: Boolean, actions: HomeActions) {
    val colors = BridgeyTheme.colors
    val openLabel = stringResource(R.string.ring_open_device)
    val pairLabel = stringResource(R.string.ring_pair_action)
    val selectLabel = stringResource(R.string.ring_select_action)
    val status = if (ring.trusted) ringStatusLabel(ring) else stringResource(R.string.ring_new)
    Column(
        Modifier
            .width(ringWidth())
            .clip(RoundedCornerShape(16.dp))
            .clickable(onClickLabel = if (ring.trusted) openLabel else pairLabel, role = Role.Button) {
                if (ring.trusted) actions.openDevice(ring) else actions.pairRing(ring)
            }
            .semantics(mergeDescendants = true) {
                contentDescription = "${ring.name}, $status"
                if (ring.trusted) this.selected = selected
                // An agent is never a send target.
                val deviceId = ring.deviceId
                if (ring.trusted && !selected && !ring.isAgent && deviceId != null) {
                    customActions = listOf(CustomAccessibilityAction(selectLabel) { actions.pickTarget(deviceId); true })
                }
            }
            // Inside the rounded shape, so its corners never cut a long status ("Relay (Mumbai)").
            .padding(bottom = 6.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        DeviceGlyph(ring.state.style(), deviceIcon(ring.platform), 60.dp, Modifier.padding(top = 6.dp).selectionPop(selected), selected = selected)
        Text(
            ring.name,
            style = BridgeyType.smallStrong,
            maxLines = if (largeText()) 2 else 1,
            overflow = TextOverflow.Ellipsis,
            textAlign = TextAlign.Center,
            color = colors.onSurface,
            // The ring's description already says the name and status: read once.
            modifier = Modifier.padding(top = 6.dp).clearAndSetSemantics {},
        )
        Text(
            status,
            style = BridgeyType.tiny,
            color = if (ring.trusted) ringStateColor(ring.state) else colors.onTintBlue,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            textAlign = TextAlign.Center,
            modifier = Modifier.padding(top = 2.dp).clearAndSetSemantics {},
        )
    }
}

@Composable
private fun AddRing(onAdd: () -> Unit) {
    val colors = BridgeyTheme.colors
    Column(
        Modifier
            .width(ringWidth())
            .clip(RoundedCornerShape(16.dp))
            .clickable(onClickLabel = stringResource(R.string.ring_add_description), role = Role.Button, onClick = onAdd)
            .padding(bottom = 6.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        DeviceGlyph(RingStyle.ADD, BridgeyIcons.Add, 60.dp, Modifier.padding(top = 6.dp))
        Text(stringResource(R.string.ring_add), style = BridgeyType.smallStrong, color = colors.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(top = 6.dp))
        Text(stringResource(R.string.ring_pair), style = BridgeyType.tiny, color = colors.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(top = 2.dp))
    }
}

@Composable
private fun FilterChips(filter: StreamFilter, onFilter: (StreamFilter) -> Unit, modifier: Modifier = Modifier) {
    Row(
        modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        StreamFilter.chips.forEach { chip ->
            FilterChip(
                label = stringResource(
                    when (chip) {
                        StreamFilter.ALL, StreamFilter.CLIPBOARD -> R.string.filter_all
                        StreamFilter.FILES -> R.string.filter_files
                        StreamFilter.ALERTS -> R.string.filter_alerts
                        StreamFilter.CALLS -> R.string.filter_calls
                    },
                ),
                selected = chip == filter,
                onClick = { onFilter(chip) },
            )
        }
    }
}

@Composable
internal fun FilterChip(label: String, selected: Boolean, onClick: () -> Unit, icon: ImageVector = BridgeyIcons.Check) {
    val colors = BridgeyTheme.colors
    // 32 dp drawn, 48 dp to touch.
    Box(
        Modifier
            .heightIn(min = 48.dp)
            .selectable(selected = selected, role = Role.Tab, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Row(
            Modifier
                .heightIn(min = 32.dp)
                .clip(RoundedCornerShape(10.dp))
                .then(if (selected) Modifier.background(colors.tintBlue) else Modifier.border(1.dp, colors.outline, RoundedCornerShape(10.dp)))
                .padding(horizontal = 11.dp)
                .selectionPop(selected),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            if (selected) Icon(icon, null, tint = colors.onTintBlue, modifier = Modifier.size(16.dp))
            Text(label, style = BridgeyType.chip, color = if (selected) colors.onSurface else colors.onSurfaceVariant, maxLines = 1)
        }
    }
}

/** The send bar: who it sends to on the left, Send clipboard on the right. */
@Composable
private fun HomeComposer(state: HomeState, actions: HomeActions) {
    val target = state.target
    // Something is off or away: the picker says so in the place of the device's activity.
    val detail = when (state.clipboardBlock) {
        SendBlock.OFFLINE -> target?.let { ringStatusLabel(it) }
        SendBlock.OFF_HERE, SendBlock.OFF_THERE -> stringResource(R.string.composer_clipboard_off)
        SendBlock.NO_DEVICE, null -> state.targetDetail
    } ?: stringResource(R.string.composer_send_to)
    val name = target?.name ?: stringResource(R.string.composer_no_device)
    ComposerSurface {
        BarIconButton(
            BridgeyIcons.AttachFile, stringResource(R.string.composer_attach), actions.attach, size = 48.dp, enabled = state.canAttach,
            onDisabledClick = state.filesBlock?.let { block -> { actions.explainBlock(BridgeyFeature.FILES, block) } },
        )
        BoxWithConstraints(Modifier.weight(1f)) {
            val label = sendLabel(maxWidth, name, detail)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(SendBarGap)) {
                Box(Modifier.weight(1f)) { TargetPicker(state, name, detail, actions.pickTarget) }
                SendClipboardButton(state, label, actions)
            }
        }
    }
}

@Composable
private fun TargetPicker(state: HomeState, name: String, detail: String, onPick: (String) -> Unit) {
    val colors = BridgeyTheme.colors
    var picking by remember { mutableStateOf(false) }
    val target = state.target
    Row(
        Modifier
            .widthIn(max = if (largeText()) 320.dp else PickerMaxWidth)
            .heightIn(min = 48.dp)
            .clip(RoundedCornerShape(24.dp))
            .clickable(enabled = state.rings.count { it.trusted } > 0, onClickLabel = stringResource(R.string.composer_pick_device), role = Role.Button) { picking = true }
            .padding(horizontal = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (target != null) {
            DeviceGlyph(target.state.style(), deviceIcon(target.platform), 36.dp, iconSize = 16.dp)
        } else {
            DeviceGlyph(RingStyle.OFFLINE, BridgeyIcons.LaptopMac, 36.dp, iconSize = 16.dp)
        }
        Column(Modifier.weight(1f, fill = false)) {
            Text(detail, style = BridgeyType.tinyLabel, color = colors.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(name, style = BridgeyType.label, maxLines = if (largeText()) 2 else 1, overflow = TextOverflow.Ellipsis)
        }
        Icon(BridgeyIcons.ArrowDropDown, null, tint = colors.onSurfaceVariant, modifier = Modifier.size(20.dp))
    }
    DropdownMenu(
        expanded = picking,
        onDismissRequest = { picking = false },
        modifier = Modifier.springIn(),
        containerColor = colors.surface2,
        shape = RoundedCornerShape(20.dp),
    ) {
        state.rings.filter { it.trusted && it.deviceId != null && !it.isAgent }.forEach { ring ->
            DropdownMenuItem(
                text = {
                    Column {
                        Text(ring.name, style = BridgeyType.label, color = colors.onSurface)
                        Text(ringStatusLabel(ring), style = BridgeyType.small, color = ringStateColor(ring.state))
                    }
                },
                leadingIcon = { DeviceGlyph(ring.state.style(), deviceIcon(ring.platform), 36.dp, iconSize = 16.dp) },
                trailingIcon = if (ring.deviceId == target?.deviceId) ({ Icon(BridgeyIcons.Check, null, tint = colors.primary) }) else null,
                onClick = {
                    picking = false
                    onPick(ring.deviceId!!)
                },
                modifier = Modifier.heightIn(min = 56.dp),
            )
        }
    }
}

/**
 * The floating bar both composers sit in: 64 dp, fully rounded, 16 dp from the edges. With a text field in it
 * ([field], the device page) its edge is the fields' 3:1 border in light and dark.
 */
@Composable
fun ComposerSurface(field: Boolean = false, content: @Composable androidx.compose.foundation.layout.RowScope.() -> Unit) {
    val colors = BridgeyTheme.colors
    Row(
        Modifier
            .padding(horizontal = 16.dp)
            .fillMaxWidth()
            .heightIn(min = 64.dp)
            .shadow(if (colors.isDark) 16.dp else 8.dp, RoundedCornerShape(32.dp), ambientColor = Color.Black.copy(alpha = if (colors.isDark) 1f else 0.2f), spotColor = Color.Black.copy(alpha = if (colors.isDark) 0.5f else 0.2f))
            .clip(RoundedCornerShape(32.dp))
            .background(colors.composer)
            .then(
                when {
                    field -> Modifier.border(1.dp, fieldBorderColor, RoundedCornerShape(32.dp))
                    colors.isDark -> Modifier
                    else -> Modifier.border(1.dp, colors.composerOutline, RoundedCornerShape(32.dp))
                },
            )
            .padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        content = content,
    )
}
