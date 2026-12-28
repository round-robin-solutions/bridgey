package dev.bridgey.android.ui

import android.text.format.DateUtils
import android.text.format.Formatter
import android.util.LruCache
import androidx.compose.animation.core.VisibilityThreshold
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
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
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import dev.bridgey.android.ClipboardContextKind
import dev.bridgey.android.ClipboardContextTarget
import dev.bridgey.android.R
import dev.bridgey.android.classifyClipboardContext
import dev.bridgey.android.clipboard.ClipDirection
import dev.bridgey.android.clipboard.ClipEntry
import dev.bridgey.android.clipboard.ClipHistoryRules
import dev.bridgey.android.clipboard.ClipHistorySearch
import dev.bridgey.android.clipboard.ClipKind
import dev.bridgey.android.ui.motion.LocalMotion
import dev.bridgey.android.ui.motion.springIn
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType
import dev.bridgey.android.ui.theme.OnBand
import dev.bridgey.android.ui.theme.ScreenBackdrop
import java.util.TimeZone
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/*
 * Clipboard history: the text and images Bridgey sent or received in the last 7 days (clipboard/ClipHistoryStore.kt),
 * the phone's side of the Mac's Clipboard History window. A tap copies; the ⋯ menu, a long press and TalkBack's
 * actions have the rest.
 */

/** A connected device a clip can go to; [images] when it takes images too. */
data class ClipDevice(val id: String, val name: String, val images: Boolean)

data class ClipboardHistoryState(
    /** Newest first; null while loading. */
    val entries: List<ClipEntry>?,
    val paused: Boolean,
    val devices: List<ClipDevice>,
    val now: Long,
)

class ClipboardHistoryActions(
    val back: () -> Unit = {},
    val setKeep: (Boolean) -> Unit = {},
    val copy: (ClipEntry) -> Unit = {},
    val open: (ClipEntry) -> Unit = {},
    val send: (ClipEntry, ClipDevice) -> Unit = { _, _ -> },
    val share: (ClipEntry) -> Unit = {},
    val setPinned: (ClipEntry, Boolean) -> Unit = { _, _ -> },
    val delete: (ClipEntry) -> Unit = {},
    /** True keeps the pinned items. */
    val clear: (Boolean) -> Unit = {},
    val thumbnail: suspend (ClipEntry) -> ImageBitmap? = { null },
)

/** The list: Pinned, then Today, Yesterday and Earlier. */
internal sealed interface ClipRow {
    val key: String

    /** [day] null: Pinned. */
    data class Header(val day: DaySection?) : ClipRow {
        override val key get() = "header:${day?.name ?: "PINNED"}"
    }

    data class Item(val entry: ClipEntry, val day: DaySection, val index: Int, val count: Int) : ClipRow {
        override val key get() = entry.id
    }
}

/** [entries] newest first, as the screen lists them. */
internal fun clipRows(entries: List<ClipEntry>, now: Long, zone: TimeZone): List<ClipRow> {
    val (pinned, others) = entries.partition { it.pinned }
    val groups = listOf<Pair<DaySection?, List<ClipEntry>>>(null to pinned) +
        others.groupBy { daySection(it.atMillis, now, zone) }.toSortedMap().toList()
    return groups.filter { it.second.isNotEmpty() }.flatMap { (day, items) ->
        listOf<ClipRow>(ClipRow.Header(day)) + items.mapIndexed { index, entry ->
            ClipRow.Item(entry, day ?: daySection(entry.atMillis, now, zone), index, items.size)
        }
    }
}

/** The web address a clip is, when it is nothing else; it gets Open. */
internal fun ClipEntry.link(): ClipboardContextTarget? {
    val start = snippet ?: return null
    // A longer text is cut here, and could look like an address it is not.
    if (kind != ClipKind.TEXT || start.length >= ClipHistoryRules.SNIPPET_LENGTH) return null
    val text = start.trim()
    if (!text.startsWith("http", ignoreCase = true)) return null
    return classifyClipboardContext(text)?.takeIf { it.kind == ClipboardContextKind.LINK }
}

private val Spaces = Regex("\\s+")

/** What a row shows of a text: its start, on up to three lines. */
private fun clipText(snippet: String?): String = snippet.orEmpty().trimStart().take(300).replace(Spaces, " ").trim()

/** The thumbnail's longer side, in pixels: sharp at 48 dp on a dense screen. */
internal const val CLIP_THUMBNAIL_PIXELS = 160

/** The page bar and, with something to search, the field below it. */
private val BarHeight = 64.dp
private val SearchHeight = 56.dp

@Composable
fun ClipboardHistoryScreen(state: ClipboardHistoryState, actions: ClipboardHistoryActions, snackbar: SnackbarHostState) {
    val statusTop = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
    val navBottom = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
    var query by rememberSaveable { mutableStateOf("") }
    var clearing by rememberSaveable { mutableStateOf(false) }
    var sendingId by rememberSaveable { mutableStateOf<String?>(null) }
    val search = remember { ClipHistorySearch() }
    val thumbnails = remember { LruCache<String, ImageBitmap>(48) }
    val entries = state.entries.orEmpty()
    val searchable = entries.isNotEmpty()
    val searching = searchable && query.isNotBlank()
    val all = remember(entries, state.now) { clipRows(entries, state.now, TimeZone.getDefault()) }
    // The first letter prepares every clip for searching, so it is done off the main thread; null until then.
    val found by produceState<List<ClipRow>?>(null, entries, query, state.now) {
        value = if (query.isBlank()) null
        else withContext(Dispatchers.Default) { clipRows(search.filter(entries, query), state.now, TimeZone.getDefault()) }
    }
    val rows = if (searching) found.orEmpty() else all
    val motion = LocalMotion.current
    ScreenBackdrop(bandHeight = statusTop + BarHeight + if (searchable) SearchHeight else 0.dp) {
        Column(Modifier.fillMaxSize()) {
            OnBand {
                Column {
                    PageBar(stringResource(R.string.clips_title), actions.back) {
                        BarIconButton(BridgeyIcons.Delete, stringResource(R.string.clips_clear), { clearing = true }, enabled = searchable)
                    }
                    if (searchable) ClipSearchField(query) { query = it }
                }
            }
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(top = 20.dp, bottom = navBottom + 88.dp)) {
                if (!searching) {
                    item(key = "keep") {
                        RowGroup {
                            row { shape ->
                                SwitchRow(
                                    shape, stringResource(R.string.clips_keep),
                                    if (state.paused && searchable) stringResource(R.string.clips_paused) else null,
                                    BridgeyIcons.ContentPaste, if (state.paused) Tint.NEUTRAL else Tint.BLUE, !state.paused, actions.setKeep,
                                )
                            }
                        }
                    }
                }
                when {
                    state.entries == null -> Unit
                    !searchable -> item(key = "empty") {
                        ClipsEmpty(stringResource(if (state.paused) R.string.clips_empty_paused else R.string.clips_empty))
                    }
                    searching && found == null -> Unit
                    rows.isEmpty() -> item(key = "none") {
                        Note(stringResource(R.string.clips_no_match), Modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 24.dp), center = true)
                    }
                    else -> items(rows, key = { it.key }, contentType = { it is ClipRow.Item }) { row ->
                        val moving = Modifier.animateItem(
                            fadeInSpec = null, fadeOutSpec = null,
                            placementSpec = motion.spatial(motion.small, IntOffset.VisibilityThreshold),
                        )
                        when (row) {
                            is ClipRow.Header -> SectionLabel(
                                row.day?.let { sectionTitle(it) } ?: stringResource(R.string.clips_pinned),
                                moving.padding(top = 24.dp, bottom = 8.dp),
                            )
                            is ClipRow.Item -> ClipItemRow(row, state, actions, thumbnails, { sendingId = row.entry.id }, moving)
                        }
                    }
                }
            }
        }
        SnackbarHost(snackbar, Modifier.align(Alignment.BottomCenter).navigationBarsPadding().padding(horizontal = 16.dp, vertical = 12.dp)) { data ->
            Snackbar(
                data, Modifier.springIn(), containerColor = BridgeyTheme.colors.onSurface, contentColor = BridgeyTheme.colors.background,
                actionColor = BridgeyTheme.colors.background, shape = RoundedCornerShape(16.dp),
            )
        }
    }
    if (clearing) {
        ClearClipsDialog(entries.any { it.pinned }, onDismiss = { clearing = false }) { keepPinned ->
            clearing = false
            query = ""
            actions.clear(keepPinned)
        }
    }
    entries.firstOrNull { it.id == sendingId }?.let { entry ->
        SendClipDialog(state.devices.taking(entry), onDismiss = { sendingId = null }) { device ->
            sendingId = null
            actions.send(entry, device)
        }
    }
}

private fun List<ClipDevice>.taking(entry: ClipEntry): List<ClipDevice> = filter { entry.kind == ClipKind.TEXT || it.images }

@Composable
private fun ClipSearchField(query: String, onQuery: (String) -> Unit) {
    val colors = BridgeyTheme.colors
    val keyboard = LocalSoftwareKeyboardController.current
    val label = stringResource(R.string.clips_search)
    Row(
        Modifier.padding(horizontal = 16.dp).fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(24.dp)).background(colors.surface2)
            .border(1.dp, fieldBorderColor, RoundedCornerShape(24.dp)).padding(start = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(BridgeyIcons.Search, null, tint = colors.onSurfaceVariant, modifier = Modifier.size(20.dp))
        Box(Modifier.weight(1f).padding(start = 10.dp, end = 8.dp), contentAlignment = Alignment.CenterStart) {
            if (query.isEmpty()) Text(label, style = BridgeyType.bodyText, color = colors.onSurfaceVariant, maxLines = 1)
            BasicTextField(
                value = query,
                onValueChange = onQuery,
                singleLine = true,
                textStyle = BridgeyType.bodyText.copy(color = colors.onSurface),
                cursorBrush = SolidColor(colors.primary),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
                modifier = Modifier.fillMaxWidth().semantics { contentDescription = label },
            )
        }
        if (query.isNotEmpty()) BarIconButton(BridgeyIcons.Close, stringResource(R.string.settings_search_clear), { onQuery("") })
    }
}

/** One thing the ⋯ menu, a long press and TalkBack offer for a clip. */
private class ClipAction(val label: String, val enabled: Boolean = true, val note: String? = null, val run: () -> Unit)

@Composable
private fun clipActions(entry: ClipEntry, link: Boolean, devices: List<ClipDevice>, actions: ClipboardHistoryActions, choose: () -> Unit): List<ClipAction> {
    val only = devices.singleOrNull()
    val open = ClipAction(stringResource(R.string.action_open)) { actions.open(entry) }
    val send = when {
        only != null -> ClipAction(stringResource(R.string.clips_send_to_device, only.name)) { actions.send(entry, only) }
        devices.isEmpty() -> ClipAction(stringResource(R.string.clips_send_to), enabled = false, note = stringResource(R.string.clips_send_none)) {}
        else -> ClipAction(stringResource(R.string.clips_send_to), run = choose)
    }
    return listOfNotNull(
        open.takeIf { link },
        send,
        ClipAction(stringResource(R.string.action_share)) { actions.share(entry) },
        ClipAction(stringResource(if (entry.pinned) R.string.clips_unpin else R.string.clips_pin)) { actions.setPinned(entry, !entry.pinned) },
        ClipAction(stringResource(R.string.clips_delete)) { actions.delete(entry) },
    )
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ClipItemRow(
    row: ClipRow.Item,
    state: ClipboardHistoryState,
    actions: ClipboardHistoryActions,
    thumbnails: LruCache<String, ImageBitmap>,
    chooseDevice: () -> Unit,
    modifier: Modifier,
) {
    val colors = BridgeyTheme.colors
    val entry = row.entry
    val link = remember(entry.id) { entry.link() != null }
    val menu = clipActions(entry, link, state.devices.taking(entry), actions, chooseDevice)
    val more = stringResource(R.string.settings_more_options)
    var showMenu by remember { mutableStateOf(false) }
    Row(
        modifier
            .padding(horizontal = 16.dp)
            .padding(bottom = if (row.index == row.count - 1) 0.dp else 2.dp)
            .fillMaxWidth()
            .heightIn(min = 64.dp)
            .clip(groupShape(row.index, row.count))
            .background(colors.surface1)
            .combinedClickable(
                onClickLabel = stringResource(R.string.action_copy),
                role = Role.Button,
                onLongClickLabel = more,
                onLongClick = { showMenu = true },
                onClick = { actions.copy(entry) },
            )
            .semantics { customActions = menu.filter { it.enabled }.map { action -> CustomAccessibilityAction(action.label) { action.run(); true } } }
            .padding(start = 16.dp, end = 4.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        if (entry.kind == ClipKind.IMAGE) {
            ClipThumbnail(entry, actions, thumbnails)
        } else {
            IconTile(if (link) BridgeyIcons.Link else BridgeyIcons.Description, Tint.BLUE)
        }
        Column(Modifier.weight(1f)) {
            Text(
                clipTitle(entry),
                // A clip reads in its own direction, whatever the app's language.
                style = BridgeyType.itemTitle.copy(textDirection = TextDirection.Content),
                color = colors.onSurface,
                maxLines = 3,
                overflow = TextOverflow.Ellipsis,
            )
            Text(clipDetail(entry, state.now, row.day), style = BridgeyType.itemBody, color = colors.onSurfaceVariant, modifier = Modifier.padding(top = 2.dp))
        }
        Box {
            BarIconButton(BridgeyIcons.MoreVert, more, { showMenu = true })
            DropdownMenu(
                expanded = showMenu,
                onDismissRequest = { showMenu = false },
                modifier = Modifier.springIn(),
                containerColor = colors.surface2,
                shape = RoundedCornerShape(20.dp),
            ) {
                menu.forEach { action ->
                    DropdownMenuItem(
                        text = {
                            Column {
                                Text(action.label, style = BridgeyType.label, color = if (action.enabled) colors.onSurface else colors.onSurfaceVariant)
                                action.note?.let { Text(it, style = BridgeyType.small, color = colors.onSurfaceVariant) }
                            }
                        },
                        enabled = action.enabled,
                        onClick = {
                            showMenu = false
                            action.run()
                        },
                        modifier = Modifier.heightIn(min = 48.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun ClipThumbnail(entry: ClipEntry, actions: ClipboardHistoryActions, cache: LruCache<String, ImageBitmap>) {
    val picture by produceState<ImageBitmap?>(cache.get(entry.id), entry.id) {
        if (value == null) value = actions.thumbnail(entry)?.also { cache.put(entry.id, it) }
    }
    val shown = picture
    if (shown == null) {
        IconTile(BridgeyIcons.Image, Tint.BLUE, size = 48.dp)
    } else {
        // The row's words already say it is an image.
        Image(shown, contentDescription = null, contentScale = ContentScale.Crop, modifier = Modifier.size(48.dp).clip(RoundedCornerShape(14.dp)))
    }
}

/** The text's first words, or "Image · 1.2 MB · 1920 × 1080". */
@Composable
private fun clipTitle(entry: ClipEntry): String {
    if (entry.kind == ClipKind.TEXT) return remember(entry.id) { clipText(entry.snippet) }
    val size = Formatter.formatShortFileSize(LocalContext.current, entry.bytes)
    if (entry.width == null || entry.height == null) return stringResource(R.string.clips_image, size)
    return stringResource(R.string.clips_image_sized, size, entry.width, entry.height)
}

/** "From Work MacBook · 14:05". */
@Composable
private fun clipDetail(entry: ClipEntry, now: Long, day: DaySection): String {
    val name = entry.deviceName.ifEmpty { stringResource(R.string.clips_unknown_device) }
    val device = stringResource(if (entry.direction == ClipDirection.RECEIVED) R.string.clips_from else R.string.clips_to, name)
    // A pinned item can be older than the week the weekday names cover.
    val time = if (now - entry.atMillis > 6 * DateUtils.DAY_IN_MILLIS) {
        DateUtils.formatDateTime(LocalContext.current, entry.atMillis, DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_ABBREV_MONTH)
    } else {
        timeLabel(entry.atMillis, now, day)
    }
    return stringResource(R.string.clips_detail, device, time)
}

@Composable
private fun ClipsEmpty(text: String) {
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 40.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        IconTile(BridgeyIcons.ContentPaste, Tint.BLUE, size = 48.dp, corner = 16.dp)
        Note(text, center = true)
    }
}

/** Which connected device gets the clip, when there are several. */
@Composable
private fun SendClipDialog(devices: List<ClipDevice>, onDismiss: () -> Unit, onSend: (ClipDevice) -> Unit) {
    val colors = BridgeyTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.surface2,
        title = { Text(stringResource(R.string.clips_send_title), style = BridgeyType.cardTitle, color = colors.onSurface) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                // The last one can disconnect while this is open.
                if (devices.isEmpty()) Note(stringResource(R.string.clips_send_none))
                devices.forEach { device ->
                    Box(
                        Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(12.dp)).clickable(role = Role.Button) { onSend(device) }
                            .padding(horizontal = 8.dp, vertical = 10.dp),
                        contentAlignment = Alignment.CenterStart,
                    ) { Text(device.name, style = BridgeyType.rowTitle, color = colors.onSurface) }
                }
            }
        },
        confirmButton = {},
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_cancel), style = BridgeyType.label, color = colors.onSurfaceVariant) } },
    )
}

/** Clear history, from the screen or Settings › Privacy. Pinned items stay unless the box is ticked. */
@Composable
internal fun ClearClipsDialog(hasPinned: Boolean, onDismiss: () -> Unit, onClear: (keepPinned: Boolean) -> Unit) {
    val colors = BridgeyTheme.colors
    var removePinned by rememberSaveable { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.surface2,
        title = { Text(stringResource(R.string.clips_clear_title), style = BridgeyType.cardTitle, color = colors.onSurface) },
        text = if (!hasPinned) null else ({
            Row(
                Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(12.dp))
                    .toggleable(value = removePinned, role = Role.Checkbox, onValueChange = { removePinned = it }),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Checkbox(checked = removePinned, onCheckedChange = null)
                Text(stringResource(R.string.clips_clear_pinned), style = BridgeyType.bodyText, color = colors.onSurface)
            }
        }),
        confirmButton = {
            TextButton(onClick = { onClear(!removePinned) }) { Text(stringResource(R.string.clips_clear), style = BridgeyType.label, color = colors.warn) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_cancel), style = BridgeyType.label, color = colors.onSurfaceVariant) } },
    )
}

/** Settings › Privacy: whether new clips are kept, and what there is to clear. */
data class ClipHistorySettingsState(val keep: Boolean = true, val count: Int = 0, val hasPinned: Boolean = false)

class ClipHistorySettingsActions(
    val setKeep: (Boolean) -> Unit = {},
    /** True keeps the pinned items. */
    val clear: (Boolean) -> Unit = {},
    val open: () -> Unit = {},
)

@Composable
internal fun ClipboardHistoryCard(state: ClipHistorySettingsState, actions: ClipHistorySettingsActions, modifier: Modifier) {
    var clearing by rememberSaveable { mutableStateOf(false) }
    FeatureCard(
        SettingsCard.CLIPBOARD_HISTORY, null, modifier,
        rows = {
            row { shape ->
                SwitchRow(
                    shape, stringResource(R.string.clips_settings), stringResource(R.string.clips_settings_detail),
                    BridgeyIcons.ContentPaste, if (state.keep) Tint.BLUE else Tint.NEUTRAL, state.keep, actions.setKeep,
                )
            }
            row { shape ->
                ListRow(
                    shape, stringResource(R.string.clips_title), null, BridgeyIcons.Description, Tint.NEUTRAL,
                    onClick = actions.open, onClickLabel = stringResource(R.string.action_open),
                ) {
                    OutlinePillButton(stringResource(R.string.action_clear), null, { clearing = true }, enabled = state.count > 0,
                        label = stringResource(R.string.clips_clear_label))
                }
            }
        },
    )
    if (clearing) {
        ClearClipsDialog(state.hasPinned, onDismiss = { clearing = false }) { keepPinned ->
            clearing = false
            actions.clear(keepPinned)
        }
    }
}
