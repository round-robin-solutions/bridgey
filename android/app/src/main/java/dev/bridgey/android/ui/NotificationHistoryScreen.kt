package dev.bridgey.android.ui

import android.text.format.DateUtils
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.VisibilityThreshold
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import dev.bridgey.android.R
import dev.bridgey.android.history.HistoryChoices
import dev.bridgey.android.history.HistoryEntry
import dev.bridgey.android.history.HistoryView
import dev.bridgey.android.setup.PermissionKind
import dev.bridgey.android.ui.motion.LocalMotion
import dev.bridgey.android.ui.motion.springIn
import dev.bridgey.android.ui.motion.tabContentTransform
import dev.bridgey.android.ui.search.SearchPill
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType
import dev.bridgey.android.ui.theme.OnBand
import dev.bridgey.android.ui.theme.ScreenBackdrop
import java.util.TimeZone
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.withContext

/*
 * Notification history: every app's notifications for 7 days, on this phone only (history/NotificationHistory.kt).
 * The rows are the timeline's (ActionCard): a tap opens, ⋯ and a long press have the rest, a swipe deletes with Undo.
 */

data class NotificationHistoryState(
    val choices: HistoryChoices,
    /** Newest first; null while loading. */
    val entries: List<HistoryEntry>?,
    /** Android lets Bridgey see notifications. */
    val access: Boolean,
    /** Access was asked for and is still missing on an Android that may block it (setup/RestrictedSettings.kt). */
    val accessMayBeBlocked: Boolean = false,
    val now: Long,
    /** The app to show only, when an alert's row in the timeline opened the page. */
    val startApp: String? = null,
    /** Apps Bridgey knows by name, package to name. */
    val appNames: Map<String, String> = emptyMap(),
    /** Notification forwarding is on, and the apps it leaves out. */
    val forwarding: Boolean = false,
    val notForwarded: Set<String> = emptySet(),
    /** Notifications showing now, by Bridgey's hashed ID. */
    val shown: StateFlow<Map<String, Boolean>> = MutableStateFlow(emptyMap()),
)

class NotificationHistoryActions(
    val back: () -> Unit = {},
    val turnOn: () -> Unit = {},
    /** True deletes what is kept. */
    val turnOff: (Boolean) -> Unit = {},
    val allowAccess: () -> Unit = {},
    val openAppInfo: () -> Unit = {},
    val setView: (HistoryView) -> Unit = {},
    val open: (HistoryEntry) -> Unit = {},
    /** What the row shows of the entry. */
    val copy: (String) -> Unit = {},
    val share: (String) -> Unit = {},
    val setForwarding: (packageName: String, name: String, on: Boolean) -> Unit = { _, _, _ -> },
    /** True deletes what is kept of the app. */
    val exclude: (packageName: String, name: String, delete: Boolean) -> Unit = { _, _, _ -> },
    val include: (String) -> Unit = {},
    val delete: (HistoryEntry) -> Unit = {},
    val clearApp: (String) -> Unit = {},
    val clear: () -> Unit = {},
)

/** The page bar and the search field below it. */
private val BarHeight = 64.dp
private val SearchHeight = 56.dp

private enum class HistoryDialog { TURN_OFF, CLEAR, EXCLUDED }

@Composable
fun NotificationHistoryScreen(state: NotificationHistoryState, actions: NotificationHistoryActions, snackbar: SnackbarHostState, undo: SnackbarHostState?) {
    val statusTop = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
    var search by rememberSaveable { mutableStateOf("") }
    var app by rememberSaveable { mutableStateOf(state.startApp) }
    var opened by rememberSaveable { mutableStateOf(emptySet<String>()) }
    var closed by rememberSaveable { mutableStateOf(emptySet<String>()) }
    var dialog by rememberSaveable { mutableStateOf<HistoryDialog?>(null) }
    var excluding by rememberSaveable { mutableStateOf<String?>(null) }
    val entries = state.entries.orEmpty()
    val listed = entries.isNotEmpty()
    val motion = LocalMotion.current
    fun nameOf(packageName: String): String = entries.firstOrNull { it.packageName == packageName }?.appName ?: state.appNames[packageName] ?: packageName

    // An app chosen here is a step inside the page: back shows every app again.
    PageBackHandler(enabled = app != null && app != state.startApp) { app = state.startApp }
    ScreenBackdrop(bandHeight = statusTop + BarHeight + if (listed) SearchHeight else 0.dp) {
        Column(Modifier.fillMaxSize()) {
            OnBand {
                Column {
                    PageBar(stringResource(R.string.notif_history_title), actions.back) {
                        HistoryMenu(state.choices, listed, actions.turnOn, { actions.turnOff(false) }) { dialog = it }
                    }
                    if (listed) HistorySearch(search) { search = it; closed = emptySet() }
                }
            }
            if (listed) {
                HistoryChips(state.choices.view, actions.setView, app?.let(::nameOf), { app = null }, Modifier.padding(top = 12.dp))
            }
            AnimatedContent(
                targetState = state.choices.view,
                transitionSpec = { motion.tabContentTransform(forward = targetState.ordinal > initialState.ordinal) },
                label = "historyView",
                modifier = Modifier.weight(1f),
            ) { view ->
                HistoryList(
                    state, actions, HistoryQuery(view, search, app, opened, closed),
                    onApp = { app = it; closed = emptySet() },
                    onToggle = { packageName ->
                        if (search.isNotBlank() || app != null) {
                            closed = closed.toggled(packageName)
                        } else {
                            opened = opened.toggled(packageName)
                        }
                    },
                    onExclude = { excluding = it },
                )
            }
        }
        Column(Modifier.align(Alignment.BottomCenter).fillMaxWidth().navigationBarsPadding().padding(bottom = 12.dp)) {
            SnackbarHost(snackbar, Modifier.padding(horizontal = 16.dp)) { data ->
                Snackbar(data, Modifier.springIn(), containerColor = BridgeyTheme.colors.onSurface, contentColor = BridgeyTheme.colors.background, shape = RoundedCornerShape(16.dp))
            }
            TimelineUndoHost(undo)
        }
    }
    when (dialog) {
        HistoryDialog.TURN_OFF -> TurnOffHistoryDialog(onDismiss = { dialog = null }) { delete ->
            dialog = null
            actions.turnOff(delete)
        }
        HistoryDialog.CLEAR -> ClearHistoryDialog(onDismiss = { dialog = null }) {
            dialog = null
            actions.clear()
        }
        HistoryDialog.EXCLUDED -> ExcludedAppsDialog(state.choices.excluded, actions.include, onDismiss = { dialog = null })
        null -> Unit
    }
    excluding?.let { packageName ->
        val name = nameOf(packageName)
        KeepOrDeleteDialog(
            title = stringResource(R.string.notif_history_exclude_title, name),
            body = stringResource(R.string.notif_history_exclude_body),
            keep = stringResource(R.string.notif_history_exclude),
            delete = stringResource(R.string.notif_history_exclude_delete),
            onDismiss = { excluding = null },
        ) { delete ->
            excluding = null
            if (delete && app == packageName) app = null
            actions.exclude(packageName, name, delete)
        }
    }
}

/** A plain HashSet, which saved state can hold. */
private fun Set<String>.toggled(item: String): Set<String> = HashSet(this).also { if (!it.remove(item)) it.add(item) }

/** The page bar's ⋯: what concerns the whole history. */
@Composable
private fun HistoryMenu(choices: HistoryChoices, listed: Boolean, turnOn: () -> Unit, turnOff: () -> Unit, show: (HistoryDialog) -> Unit) {
    var open by remember { mutableStateOf(false) }
    val actions = listOfNotNull(
        RowAction(stringResource(R.string.notif_history_excluded), BridgeyIcons.Apps) { show(HistoryDialog.EXCLUDED) }.takeIf { choices.excluded.isNotEmpty() },
        RowAction(stringResource(R.string.notif_history_clear), BridgeyIcons.Delete) { show(HistoryDialog.CLEAR) }.takeIf { listed },
        // With nothing kept there is nothing to ask.
        if (choices.on) RowAction(stringResource(R.string.notif_history_turn_off), BridgeyIcons.PowerSettingsNew) { if (listed) show(HistoryDialog.TURN_OFF) else turnOff() }
        else RowAction(stringResource(R.string.notif_history_turn_on), BridgeyIcons.PowerSettingsNew, turnOn),
    )
    Box {
        BarIconButton(BridgeyIcons.MoreVert, stringResource(R.string.settings_more_options), { open = true })
        ActionMenu(open, { open = false }, actions)
    }
}

@Composable
private fun HistorySearch(query: String, onQuery: (String) -> Unit) {
    val keyboard = LocalSoftwareKeyboardController.current
    val focus = remember { FocusRequester() }
    SearchPill(query, onQuery, stringResource(R.string.notif_history_search), focus, { keyboard?.hide() }, Modifier.fillMaxWidth().padding(horizontal = 16.dp))
}

/** One row, as Home's filters: the app shown, when only one is, then the three ways to list. */
@Composable
private fun HistoryChips(view: HistoryView, onView: (HistoryView) -> Unit, app: String?, onAllApps: () -> Unit, modifier: Modifier) {
    Row(
        modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (app != null) FilterChip(app, selected = true, onClick = onAllApps, icon = BridgeyIcons.Close)
        HistoryView.entries.forEach { choice ->
            FilterChip(
                stringResource(
                    when (choice) {
                        HistoryView.LATEST -> R.string.notif_history_latest
                        HistoryView.APPS -> R.string.notif_history_by_app
                        HistoryView.NAMES -> R.string.notif_history_by_name
                    },
                ),
                selected = choice == view,
                onClick = { onView(choice) },
            )
        }
    }
}

@Composable
private fun HistoryList(
    state: NotificationHistoryState,
    actions: NotificationHistoryActions,
    query: HistoryQuery,
    onApp: (String) -> Unit,
    onToggle: (String) -> Unit,
    onExclude: (String) -> Unit,
) {
    val navBottom = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
    val codeText = stringResource(R.string.notif_history_code)
    val motion = LocalMotion.current
    val list = rememberLazyListState()
    val rows by produceState<List<HistoryRow>?>(null, state.entries, query, codeText) {
        value = state.entries?.let { entries -> withContext(Dispatchers.Default) { historyRows(entries, query, codeText, TimeZone.getDefault()) } }
    }
    val shown by state.shown.collectAsState()
    LaunchedEffect(query.text, query.app) { list.scrollToItem(0) }
    // Keep a new first row in view at the top; further down the list keeps the reader's place.
    LaunchedEffect(rows?.firstOrNull()?.key) { if (list.firstVisibleItemIndex <= 1) list.scrollToItem(0) }
    LazyColumn(Modifier.fillMaxSize(), state = list, contentPadding = PaddingValues(top = 8.dp, bottom = navBottom + 88.dp)) {
        val listed = !state.entries.isNullOrEmpty()
        if (state.entries != null && (!listed || !state.choices.on || !state.access)) {
            item(key = "status", contentType = "status") { HistoryStatus(state, listed, actions) }
        }
        val current = rows.orEmpty()
        if (listed && rows != null && current.isEmpty()) {
            item(key = "none", contentType = "status") {
                Note(stringResource(R.string.notif_history_no_match), Modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 24.dp), center = true)
            }
        }
        items(current, key = { it.key }, contentType = { it::class }) { row ->
            val moving = Modifier.animateItem(
                fadeInSpec = null, fadeOutSpec = null, placementSpec = motion.spatial(motion.small, IntOffset.VisibilityThreshold),
            )
            when (row) {
                is HistoryRow.Day -> SectionLabel(dayLabel(row.start, state.now), moving.padding(top = 16.dp, bottom = 8.dp))
                is HistoryRow.App -> HistoryAppRow(row, state.now, actions, onApp.takeIf { query.app == null }, onToggle, onExclude, moving)
                is HistoryRow.Item -> HistoryItemRow(
                    row, state, row.entry.notificationId in shown, actions, onApp.takeIf { query.app == null }, onExclude, moving,
                )
            }
        }
    }
}

/** Off, no access, or nothing yet: one line on what is kept, what else access starts, and the one button that helps. */
@Composable
private fun HistoryStatus(state: NotificationHistoryState, listed: Boolean, actions: NotificationHistoryActions) {
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = if (listed) 12.dp else 40.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (!listed) IconTile(BridgeyIcons.Notifications, Tint.PURPLE, size = 48.dp, corner = 16.dp)
        Note(
            stringResource(
                when {
                    !state.choices.on -> if (listed) R.string.notif_history_off_kept else R.string.notif_history_off
                    !state.access -> R.string.notif_history_no_access
                    else -> R.string.notif_history_empty
                },
            ),
            center = true,
        )
        // The one permission serves both: forwarding that waited for it starts too.
        if (!state.access && state.forwarding) Note(stringResource(R.string.notif_history_access_forwards), center = true)
        when {
            !state.choices.on -> GradientButton(stringResource(R.string.notif_history_turn_on), null, actions.turnOn, height = 48.dp)
            !state.access -> {
                GradientButton(stringResource(R.string.notif_history_allow), null, actions.allowAccess, height = 48.dp)
                if (state.accessMayBeBlocked) RestrictedSettingsHint(PermissionKind.NOTIFICATION_ACCESS, actions.openAppInfo)
            }
        }
    }
}

/** An app's icon. A tap shows only that app; TalkBack has it in the row's actions instead of a second stop. */
@Composable
private fun AppTile(packageName: String, onApp: ((String) -> Unit)?) {
    Box(
        Modifier.size(48.dp).clip(CircleShape).then(if (onApp == null) Modifier else Modifier.clickable { onApp(packageName) }).clearAndSetSemantics {},
        contentAlignment = Alignment.Center,
    ) {
        PictureTile(TimelineImages.appKey(packageName)) { IconTile(BridgeyIcons.Notifications, Tint.PURPLE, corner = 20.dp) }
    }
}

/** The icon's column and the card beside it. */
@Composable
private fun TiledRow(modifier: Modifier, tile: (@Composable () -> Unit)?, card: @Composable RowScope.() -> Unit) {
    Row(
        modifier.fillMaxWidth().padding(start = 12.dp, end = 16.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (tile != null) tile() else Spacer(Modifier.width(48.dp))
        card()
    }
}

/** An app's group: its name, how many and the newest line; a tap opens it in place. */
@Composable
private fun HistoryAppRow(
    row: HistoryRow.App, now: Long, actions: NotificationHistoryActions, onApp: ((String) -> Unit)?, onToggle: (String) -> Unit, onExclude: (String) -> Unit, modifier: Modifier,
) {
    val colors = BridgeyTheme.colors
    val packageName = row.newest.packageName
    val name = row.newest.appName
    val menu = listOfNotNull(
        onApp?.let { RowAction(stringResource(R.string.notif_history_only, name), BridgeyIcons.Search) { it(packageName) } },
        RowAction(stringResource(R.string.notif_history_dont_keep, name), BridgeyIcons.StopCircle) { onExclude(packageName) },
        RowAction(stringResource(R.string.notif_history_clear_app, name), BridgeyIcons.Delete) { actions.clearApp(packageName) },
    )
    TiledRow(modifier, { AppTile(packageName, onApp) }) {
        ActionCard(
            id = row.key,
            clickLabel = stringResource(if (row.open) R.string.notif_history_close_group else R.string.notif_history_open_group),
            onClick = { onToggle(packageName) },
            menu = menu,
            minHeight = 64.dp,
            modifier = Modifier.weight(1f),
        ) {
            Column(Modifier.weight(1f).padding(vertical = 10.dp)) {
                Text(name, style = BridgeyType.itemTitle, color = colors.onSurface, maxLines = if (largeText()) 2 else 1, overflow = TextOverflow.Ellipsis)
                if (!row.open) {
                    val line = listOf(row.newest.title, entryText(row.newest)).filter { it.isNotEmpty() }.joinToString(": ")
                    Text(line, style = BridgeyType.itemBody, color = colors.onSurface, maxLines = if (largeText()) 2 else 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(top = 2.dp))
                }
                Text(
                    pluralStringResource(R.plurals.notif_history_count, row.count, row.count) + SEPARATOR + groupTime(row.newest.at, now),
                    style = BridgeyType.itemBody, color = colors.onSurfaceVariant, modifier = Modifier.padding(top = 2.dp),
                )
            }
            Icon(BridgeyIcons.ArrowDropDown, null, tint = colors.onSurfaceVariant, modifier = Modifier.graphicsLayer { rotationZ = if (row.open) 180f else 0f })
        }
    }
}

@Composable
private fun HistoryItemRow(
    row: HistoryRow.Item, state: NotificationHistoryState, live: Boolean, actions: NotificationHistoryActions, onApp: ((String) -> Unit)?, onExclude: (String) -> Unit, modifier: Modifier,
) {
    val colors = BridgeyTheme.colors
    val entry = row.entry
    val name = entry.appName
    val text = entryText(entry)
    var expanded by rememberSaveable(entry.id) { mutableStateOf(false) }
    var longer by remember(entry.id, text) { mutableStateOf(false) }
    val words = listOf(entry.title, entry.text).filter { it.isNotEmpty() }.joinToString("\n")
    val forwarded = entry.packageName !in state.notForwarded
    val menu = listOfNotNull(
        RowAction(stringResource(R.string.notif_history_copy), BridgeyIcons.ContentPaste) { actions.copy(entry.text.ifEmpty { entry.title }) }.takeIf { words.isNotEmpty() && !entry.code },
        RowAction(stringResource(R.string.action_share), BridgeyIcons.IosShare) { actions.share(words) }.takeIf { words.isNotEmpty() && !entry.code },
        onApp?.let { RowAction(stringResource(R.string.notif_history_only, name), BridgeyIcons.Search) { it(entry.packageName) } },
        RowAction(stringResource(if (forwarded) R.string.timeline_stop_forwarding else R.string.notif_history_forward, name), BridgeyIcons.Notifications) {
            actions.setForwarding(entry.packageName, name, !forwarded)
        }.takeIf { state.forwarding },
        RowAction(stringResource(R.string.notif_history_dont_keep, name), BridgeyIcons.StopCircle) { onExclude(entry.packageName) },
    )
    val delete = RowAction(stringResource(R.string.notif_history_delete), BridgeyIcons.Delete) { actions.delete(entry) }
    val readAll = RowAction(stringResource(if (expanded) R.string.notif_history_less else R.string.notif_history_all), BridgeyIcons.Description) { expanded = !expanded }
    TiledRow(modifier, if (row.grouped) null else ({ AppTile(entry.packageName, onApp) })) {
        ActionCard(
            id = entry.id,
            clickLabel = if (live) stringResource(R.string.timeline_open_notification) else stringResource(R.string.timeline_open_app_named, name),
            onClick = { actions.open(entry) },
            menu = menu + delete,
            onRemove = { actions.delete(entry) },
            minHeight = 64.dp,
            spokenActions = if (longer || expanded) listOf(readAll) else emptyList(),
            modifier = Modifier.weight(1f),
        ) { openMenu ->
            Column(Modifier.weight(1f).padding(vertical = 10.dp)) {
                val large = largeText()
                Text(entry.title.ifEmpty { name }, style = BridgeyType.itemTitle, color = colors.onSurface, maxLines = if (large) 3 else 1, overflow = TextOverflow.Ellipsis)
                if (text.isNotEmpty()) {
                    Text(
                        text,
                        style = BridgeyType.itemBody,
                        color = colors.onSurface,
                        maxLines = if (expanded) Int.MAX_VALUE else if (large) 4 else 2,
                        overflow = TextOverflow.Ellipsis,
                        onTextLayout = { if (!expanded) longer = it.hasVisualOverflow },
                        // Text that is cut opens with a tap on it; the rest of the row opens the notification.
                        modifier = Modifier.padding(top = 2.dp).then(
                            if (!longer && !expanded) Modifier else Modifier.pointerInput(entry.id) {
                                detectTapGestures(onLongPress = { openMenu() }, onTap = { expanded = !expanded })
                            },
                        ),
                    )
                }
                val time = if (row.grouped) groupTime(entry.at, state.now) else timeLabel(entry.at, state.now, DaySection.TODAY)
                Text(
                    if (row.grouped || entry.title.isEmpty()) time else name + SEPARATOR + time,
                    style = BridgeyType.itemBody, color = colors.onSurfaceVariant, modifier = Modifier.padding(top = 2.dp),
                )
            }
        }
    }
}

private const val SEPARATOR = " \u00B7 "

@Composable
private fun entryText(entry: HistoryEntry): String = if (entry.code) stringResource(R.string.notif_history_code) else entry.text

/** "14:05" today, "Thu, 14:05" before: a group has no day above its rows. */
@Composable
private fun groupTime(at: Long, now: Long): String =
    timeLabel(at, now, if (daySection(at, now, TimeZone.getDefault()) == DaySection.TODAY) DaySection.TODAY else DaySection.EARLIER)

/** "Today", "Yesterday", then "Thursday 24 December" in the phone's own order. */
@Composable
private fun dayLabel(start: Long, now: Long): String = when (val section = daySection(start, now, TimeZone.getDefault())) {
    DaySection.TODAY, DaySection.YESTERDAY -> sectionTitle(section)
    DaySection.EARLIER -> DateUtils.formatDateTime(
        LocalContext.current, start, DateUtils.FORMAT_SHOW_WEEKDAY or DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_NO_YEAR,
    )
}

/** Something stops: [keep] leaves what is here, [delete] takes it too. */
@Composable
private fun KeepOrDeleteDialog(title: String, body: String, keep: String, delete: String, onDismiss: () -> Unit, onChoose: (delete: Boolean) -> Unit) {
    val colors = BridgeyTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.surface2,
        title = { Text(title, style = BridgeyType.cardTitle, color = colors.onSurface) },
        text = { Text(body, style = BridgeyType.bodyText, color = colors.onSurface) },
        confirmButton = {
            TextButton(onClick = { onChoose(true) }) { Text(delete, style = BridgeyType.label, color = colors.warn) }
            TextButton(onClick = { onChoose(false) }) { Text(keep, style = BridgeyType.label, color = colors.primary) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_cancel), style = BridgeyType.label, color = colors.onSurfaceVariant) } },
    )
}

@Composable
private fun TurnOffHistoryDialog(onDismiss: () -> Unit, onTurnOff: (delete: Boolean) -> Unit) = KeepOrDeleteDialog(
    title = stringResource(R.string.notif_history_off_title),
    body = stringResource(R.string.notif_history_off_body),
    keep = stringResource(R.string.notif_history_turn_off),
    delete = stringResource(R.string.notif_history_off_delete),
    onDismiss = onDismiss,
    onChoose = onTurnOff,
)

@Composable
private fun ClearHistoryDialog(onDismiss: () -> Unit, onClear: () -> Unit) {
    val colors = BridgeyTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.surface2,
        title = { Text(stringResource(R.string.notif_history_clear_title), style = BridgeyType.cardTitle, color = colors.onSurface) },
        confirmButton = { TextButton(onClick = onClear) { Text(stringResource(R.string.action_clear), style = BridgeyType.label, color = colors.warn) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_cancel), style = BridgeyType.label, color = colors.onSurfaceVariant) } },
    )
}

/** Apps the person chose not to keep, each with a way back. */
@Composable
private fun ExcludedAppsDialog(excluded: Map<String, String>, onInclude: (String) -> Unit, onDismiss: () -> Unit) {
    val colors = BridgeyTheme.colors
    if (excluded.isEmpty()) {
        LaunchedEffect(Unit) { onDismiss() }
        return
    }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.surface2,
        title = { Text(stringResource(R.string.notif_history_excluded), style = BridgeyType.cardTitle, color = colors.onSurface) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                excluded.entries.sortedBy { it.value.lowercase() }.forEach { (packageName, name) ->
                    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(name, style = BridgeyType.rowTitle, color = colors.onSurface, modifier = Modifier.weight(1f))
                        TonalPillButton(stringResource(R.string.notif_history_include), { onInclude(packageName) }, label = stringResource(R.string.notif_history_include_named, name))
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.notif_history_done), style = BridgeyType.label, color = colors.primary) } },
    )
}

/** Settings › Privacy: the switch, and the way in with Clear. */
data class HistorySettingsState(val on: Boolean = false, val access: Boolean = true, val count: Int = 0)

class HistorySettingsActions(
    val turnOn: () -> Unit = {},
    /** True deletes what is kept. */
    val turnOff: (Boolean) -> Unit = {},
    val clear: () -> Unit = {},
    val open: () -> Unit = {},
)

@Composable
internal fun NotificationHistoryCard(state: HistorySettingsState, actions: HistorySettingsActions, modifier: Modifier) {
    var dialog by rememberSaveable { mutableStateOf<HistoryDialog?>(null) }
    val blocked = state.on && !state.access
    FeatureCard(
        SettingsCard.NOTIFICATION_HISTORY, null, modifier,
        rows = {
            row { shape ->
                SwitchRow(
                    shape, stringResource(R.string.notif_history_setting),
                    stringResource(if (blocked) R.string.notif_history_no_access else R.string.notif_history_setting_detail),
                    BridgeyIcons.Notifications, if (state.on) Tint.PURPLE else Tint.NEUTRAL, state.on,
                    { on ->
                        // Something is kept: ask what happens to it.
                        if (!on && state.count > 0) {
                            dialog = HistoryDialog.TURN_OFF
                        } else if (on) {
                            actions.turnOn()
                        } else {
                            actions.turnOff(false)
                        }
                    },
                    detailWarning = blocked,
                )
            }
            row { shape ->
                ListRow(
                    shape, stringResource(R.string.notif_history_title), null, BridgeyIcons.Description, Tint.NEUTRAL,
                    onClick = actions.open, onClickLabel = stringResource(R.string.action_open),
                ) {
                    OutlinePillButton(stringResource(R.string.action_clear), null, { dialog = HistoryDialog.CLEAR }, enabled = state.count > 0,
                        label = stringResource(R.string.notif_history_clear_label))
                }
            }
        },
    )
    when (dialog) {
        HistoryDialog.TURN_OFF -> TurnOffHistoryDialog(onDismiss = { dialog = null }) { delete ->
            dialog = null
            actions.turnOff(delete)
        }
        HistoryDialog.CLEAR -> ClearHistoryDialog(onDismiss = { dialog = null }) {
            dialog = null
            actions.clear()
        }
        HistoryDialog.EXCLUDED, null -> Unit
    }
}
