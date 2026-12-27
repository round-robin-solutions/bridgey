package dev.bridgey.android.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxState
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import dev.bridgey.android.R
import dev.bridgey.android.activity.ActivityItem
import dev.bridgey.android.activity.ActivityKind
import dev.bridgey.android.activity.ActivityPeerState
import dev.bridgey.android.activity.joinDeviceNames
import dev.bridgey.android.isPhotoName
import dev.bridgey.android.ui.motion.springIn
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * One timeline row: a tap does the obvious thing, ⋯ and a long press open the same menu, and a swipe towards the
 * start takes the row out of the timeline (never the file, link or notification it is about).
 * [visit] changes each time the screen comes back, so a file deleted meanwhile is noticed.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun TimelineRow(row: StreamRow.Item, device: String, now: Long, first: Boolean, visit: Int, timeline: TimelineActions) {
    val colors = BridgeyTheme.colors
    val item = row.item
    val facts = rememberRowFacts(item, timeline, visit, now)
    val offers = rowActions(item, facts)
    val title = itemTitle(item, device)
    val detail = if (facts.saved.state == SavedState.GONE) stringResource(R.string.timeline_gone) else itemDetail(item, device)
    val time = timeLabel(item.atMillis, now, row.section)
    var menu by remember { mutableStateOf(false) }
    val hasMenu = offers.menu.isNotEmpty()
    val more = stringResource(R.string.timeline_more)
    val click = when {
        offers.tap != null -> Modifier.combinedClickable(
            onClickLabel = tapLabel(offers.tap, item, facts),
            role = Role.Button,
            onLongClickLabel = more.takeIf { hasMenu },
            onLongClick = if (hasMenu) ({ menu = true }) else null,
            onClick = { timeline.tap(item, offers.tap, facts) },
        )
        hasMenu -> Modifier.combinedClickable(
            onClickLabel = more,
            role = Role.Button,
            onLongClickLabel = more,
            onLongClick = { menu = true },
            onClick = { menu = true },
        )
        else -> Modifier
    }
    val removeLabel = stringResource(R.string.timeline_remove)
    val menuLabels = offers.menu.map { it to menuLabel(it, item, facts, timeline) }
    Row(
        Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp)
            .padding(bottom = if (row.last) 0.dp else 8.dp)
            .itemRail(first, row.last, colors.outlineVariant)
            .heightIn(min = 80.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        RowTile(item, facts)
        SwipeToRemove(item.id, { timeline.remove(item) }, Modifier.weight(1f)) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .heightIn(min = 80.dp)
                    .clip(RoundedCornerShape(20.dp))
                    .background(colors.surface1)
                    .then(click)
                    .semantics(mergeDescendants = true) {
                        // The menu and the swipe, for TalkBack and Switch Access; the ⋯ itself is not a second stop.
                        customActions = menuLabels.map { (action, label) ->
                            CustomAccessibilityAction(label) { timeline.menu(item, action, facts); true }
                        } + CustomAccessibilityAction(removeLabel) { timeline.remove(item); true }
                    }
                    .padding(start = 14.dp, end = if (hasMenu) 2.dp else 14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                RowText(item, title, detail, time, Modifier.weight(1f).padding(vertical = 12.dp))
                if (hasMenu) {
                    Box {
                        Box(Modifier.clearAndSetSemantics {}) {
                            WithContentColor(colors.onSurfaceVariant) { BarIconButton(BridgeyIcons.MoreVert, more, { menu = true }) }
                        }
                        DropdownMenu(
                            expanded = menu,
                            onDismissRequest = { menu = false },
                            modifier = Modifier.springIn(),
                            containerColor = colors.surface2,
                            shape = RoundedCornerShape(20.dp),
                        ) {
                            menuLabels.forEach { (action, label) ->
                                DropdownMenuItem(
                                    text = { Text(label, style = BridgeyType.label, color = colors.onSurface) },
                                    leadingIcon = { Icon(menuIcon(action), null, tint = colors.onSurfaceVariant) },
                                    onClick = {
                                        menu = false
                                        timeline.menu(item, action, facts)
                                    },
                                    modifier = Modifier.heightIn(min = 48.dp),
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

/** The title, then the detail and time on one line. The time is never the part that is cut. */
@Composable
private fun RowText(item: ActivityItem, title: String, detail: String, time: String, modifier: Modifier) {
    val colors = BridgeyTheme.colors
    val large = largeText()
    Column(modifier) {
        Text(title, style = BridgeyType.itemTitle, maxLines = if (large) 3 else if (item.kind.isFolder) 2 else 1, overflow = TextOverflow.Ellipsis)
        if (large) {
            Text(
                listOf(detail, time).filter { it.isNotBlank() }.joinToString(SEPARATOR),
                style = BridgeyType.itemBody, color = colors.onSurfaceVariant, maxLines = 3, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(top = 2.dp),
            )
        } else {
            Row(Modifier.padding(top = 2.dp)) {
                if (detail.isNotBlank()) {
                    Text(detail, style = BridgeyType.itemBody, color = colors.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                }
                Text(if (detail.isBlank()) time else SEPARATOR + time, style = BridgeyType.itemBody, color = colors.onSurfaceVariant, maxLines = 1)
            }
        }
    }
}

private const val SEPARATOR = " \u00B7 "

/** The app's icon, the picture itself, or the kind's icon. */
@Composable
private fun RowTile(item: ActivityItem, facts: RowFacts) {
    val context = LocalContext.current
    val savedUri = facts.saved.uri
    val key = when {
        item.kind == ActivityKind.NOTIFICATIONS_SHOWN -> facts.packageName?.let(TimelineImages::appKey)
        item.kind == ActivityKind.FILE_RECEIVED && facts.previews && facts.saved.state == SavedState.HERE && savedUri != null && item.fileName?.let(::isPhotoName) == true ->
            TimelineImages.fileKey(savedUri)
        else -> null
    }
    val picture by produceState(TimelineImages.cached(key), key) { value = key?.let { TimelineImages.load(context, it) } }
    val shown = picture
    if (shown != null) {
        Image(
            shown, contentDescription = null, contentScale = ContentScale.Crop,
            modifier = Modifier.size(40.dp).clip(CircleShape).background(BridgeyTheme.colors.surface1),
        )
    } else {
        val (icon, tint) = item.kind.visual()
        IconTile(icon, tint, corner = 20.dp)
    }
}

/**
 * Swipe towards the start to remove; the other way does nothing. The state is plain [remember], not the saveable one:
 * a saved "swiped away" would come back with the row on Undo and hide it again.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SwipeToRemove(id: Long, onRemove: () -> Unit, modifier: Modifier, content: @Composable () -> Unit) {
    val density = LocalDensity.current
    val state = remember(id, density) {
        SwipeToDismissBoxState(
            initialValue = SwipeToDismissBoxValue.Settled,
            density = density,
            confirmValueChange = { true },
            positionalThreshold = { distance -> distance * 0.4f },
        )
    }
    val remove by rememberUpdatedState(onRemove)
    LaunchedEffect(state, state.currentValue) {
        if (state.currentValue == SwipeToDismissBoxValue.EndToStart) remove()
    }
    SwipeToDismissBox(
        state = state,
        backgroundContent = {
            if (state.dismissDirection == SwipeToDismissBoxValue.EndToStart) {
                Box(Modifier.fillMaxSize().padding(end = 20.dp), contentAlignment = Alignment.CenterEnd) {
                    Icon(BridgeyIcons.Delete, contentDescription = null, tint = BridgeyTheme.colors.onSurfaceVariant)
                }
            }
        },
        modifier = modifier,
        enableDismissFromStartToEnd = false,
    ) { content() }
}

/** The timeline's 2 dp line through the tiles, from the first tile's centre to the last one's. */
private fun Modifier.itemRail(first: Boolean, last: Boolean, color: Color): Modifier = drawBehind {
    val x = if (layoutDirection == LayoutDirection.Rtl) size.width - 20.dp.toPx() else 20.dp.toPx()
    val top = if (first) size.height / 2 else -8.dp.toPx()
    val bottom = if (last) size.height / 2 else size.height
    if (bottom > top) drawLine(color, Offset(x, top), Offset(x, bottom), strokeWidth = 2.dp.toPx())
}

@Composable
private fun rememberRowFacts(item: ActivityItem, timeline: TimelineActions, visit: Int, now: Long): RowFacts {
    val context = LocalContext.current
    val previews = LocalShowPreviews.current
    val shown by timeline.shown.collectAsState()
    val packageName = remember(item, timeline.applications, previews) { packageOf(item, timeline.applications, previews) }
    val candidates = if (item.kind == ActivityKind.WHATSAPP_CALL_STARTED) WhatsAppPackages else listOfNotNull(packageName)
    val opens by produceState<String?>(null, candidates, visit) {
        value = if (candidates.isEmpty()) null else withContext(Dispatchers.IO) {
            candidates.firstOrNull { runCatching { context.packageManager.getLaunchIntentForPackage(it) }.getOrNull() != null }
        }
    }
    val start = SavedPlace(item.target, if (item.target == null && !item.kind.carriesTarget) SavedState.UNKNOWN else SavedState.CHECKING)
    val saved by produceState(start, item, visit, now) {
        if (item.kind.carriesTarget) value = withContext(Dispatchers.IO) { SavedPlaces.check(context, item) }
    }
    val showing = item.notificationIds.orEmpty().filter { it in shown }
    return RowFacts(
        previews = previews,
        packageName = packageName,
        opens = opens,
        showing = showing,
        clearable = showing.filterTo(HashSet()) { shown[it] == true },
        forwarding = packageName != null && packageName in timeline.applications && packageName !in timeline.disabledApplications,
        saved = saved,
        devicePage = item.deviceId != null && item.deviceId in timeline.devicePages,
    )
}

/** WhatsApp, then WhatsApp Business: the first one installed. */
private val WhatsAppPackages = listOf("com.whatsapp", "com.whatsapp.w4b")

/** What TalkBack says a tap does. */
@Composable
private fun tapLabel(tap: RowTap, item: ActivityItem, facts: RowFacts): String = when (tap) {
    RowTap.NOTIFICATION -> stringResource(R.string.timeline_open_notification)
    RowTap.APP -> item.appName?.takeIf { facts.previews }?.let { stringResource(R.string.timeline_open_app_named, it) } ?: stringResource(R.string.timeline_open_app)
    RowTap.FILE -> stringResource(R.string.timeline_open_file)
    RowTap.DOWNLOADS -> stringResource(R.string.timeline_show_in_folder)
    RowTap.FOLDER -> stringResource(R.string.timeline_open_folder)
    RowTap.LINK -> stringResource(R.string.timeline_open_link)
    RowTap.CALL_HISTORY -> stringResource(R.string.timeline_open_calls)
    RowTap.DEVICE -> stringResource(R.string.ring_open_device)
    RowTap.UPDATES -> stringResource(R.string.timeline_open_updates)
    RowTap.CODES -> stringResource(R.string.timeline_open_codes)
}

@Composable
private fun menuLabel(action: RowMenu, item: ActivityItem, facts: RowFacts, timeline: TimelineActions): String = when (action) {
    RowMenu.CLEAR_NOTIFICATION -> stringResource(if (facts.clearable.size > 1) R.string.timeline_clear_notifications else R.string.timeline_clear_notification)
    RowMenu.STOP_FORWARDING -> stringResource(R.string.timeline_stop_forwarding, facts.packageName?.let(timeline.applications::get) ?: item.appName.orEmpty())
    RowMenu.NOTIFICATION_APPS -> stringResource(R.string.settings_notification_apps)
    RowMenu.SHOW_IN_FOLDER -> stringResource(R.string.timeline_show_in_folder)
    RowMenu.SHARE -> stringResource(R.string.action_share)
    RowMenu.SEND_TO -> stringResource(R.string.timeline_send_to)
    RowMenu.COPY_LINK -> stringResource(R.string.timeline_copy_link)
}

private fun menuIcon(action: RowMenu): ImageVector = when (action) {
    RowMenu.CLEAR_NOTIFICATION -> BridgeyIcons.Close
    RowMenu.STOP_FORWARDING -> BridgeyIcons.Notifications
    RowMenu.NOTIFICATION_APPS -> BridgeyIcons.Settings
    RowMenu.SHOW_IN_FOLDER -> BridgeyIcons.Folder
    RowMenu.SHARE -> BridgeyIcons.IosShare
    RowMenu.SEND_TO -> BridgeyIcons.Send
    RowMenu.COPY_LINK -> BridgeyIcons.ContentPaste
}

/**
 * "Shown on Work Mac": only the computers that alerted. "Sent quietly" when none did. Items from before the devices
 * were stored keep [device].
 */
@Composable
internal fun shownOnText(item: ActivityItem, device: String): String {
    val peers = item.peers ?: return stringResource(R.string.stream_shown_on, device)
    val names = peers.filter { it.state == ActivityPeerState.DELIVERED }.map { if (it.deviceId == item.deviceId) device else it.deviceName }
    return when {
        names.isEmpty() -> stringResource(R.string.timeline_sent_quietly)
        names.size <= 2 -> stringResource(R.string.stream_shown_on, joinDeviceNames(names, stringResource(R.string.stream_list_and)))
        else -> pluralStringResource(R.plurals.timeline_shown_on_others, names.size - 1, names.first(), names.size - 1)
    }
}

/** An empty filter says what would be there; Alerts offers notification access while it is off. */
@Composable
internal fun TimelineEmpty(filter: StreamFilter, timeline: TimelineActions) {
    val offerAccess = filter == StreamFilter.ALERTS && !timeline.notificationAccess
    Column(horizontalAlignment = Alignment.CenterHorizontally, modifier = Modifier.fillMaxWidth()) {
        StreamEmpty(
            stringResource(R.string.stream_empty_filter_title),
            stringResource(
                when {
                    offerAccess -> R.string.timeline_empty_alerts_off
                    filter == StreamFilter.ALERTS -> R.string.timeline_empty_alerts
                    filter == StreamFilter.FILES -> R.string.timeline_empty_files
                    filter == StreamFilter.CALLS -> R.string.timeline_empty_calls
                    else -> R.string.stream_empty_filter_body
                },
            ),
        )
        if (offerAccess) TonalPillButton(stringResource(R.string.timeline_turn_on_access), timeline.turnOnNotificationAccess)
    }
}
