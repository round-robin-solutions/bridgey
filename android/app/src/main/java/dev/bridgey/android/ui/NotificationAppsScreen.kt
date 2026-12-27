package dev.bridgey.android.ui

import android.graphics.Bitmap
import android.graphics.Canvas
import android.util.LruCache
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsBottomHeight
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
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
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.toggleableState
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.bridgey.android.BridgeyNotificationListenerService
import dev.bridgey.android.BridgeySettings
import dev.bridgey.android.InstalledApps
import dev.bridgey.android.NotificationApp
import dev.bridgey.android.R
import dev.bridgey.android.RECENT_NOTIFICATION_APPS
import dev.bridgey.android.goneNotificationApps
import dev.bridgey.android.groupNotificationApps
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

private val AppIconSize = 36.dp

/** App icons drawn once, off the main thread. */
internal class NotificationAppIcons(private val installed: InstalledApps, private val sizePx: Int) {
    private val cache = LruCache<String, ImageBitmap>(100)

    fun cached(packageName: String): ImageBitmap? = cache.get(packageName)

    suspend fun load(packageName: String): ImageBitmap? = cached(packageName) ?: withContext(Dispatchers.IO) {
        installed.icon(packageName)?.let { drawable ->
            runCatching {
                val bitmap = Bitmap.createBitmap(sizePx, sizePx, Bitmap.Config.ARGB_8888)
                drawable.setBounds(0, 0, sizePx, sizePx)
                drawable.draw(Canvas(bitmap))
                bitmap.asImageBitmap()
            }.getOrNull()
        }?.also { cache.put(packageName, it) }
    }
}

/** Route.NotificationApps: the apps with their names now, and without the ones no longer installed. */
@Composable
internal fun NotificationAppsRoute(settings: BridgeySettings, onBack: () -> Unit) {
    val context = LocalContext.current.applicationContext
    val state by settings.state.collectAsStateWithLifecycle()
    val installed = remember(context) { InstalledApps(context) }
    val iconSize = with(LocalDensity.current) { AppIconSize.roundToPx() }
    val icons = remember(installed, iconSize) { NotificationAppIcons(installed, iconSize) }
    // Read once, so a row never moves while someone reaches for its switch.
    val posted = remember(settings) { settings.notificationAppTimes.snapshot() }
    var names by remember { mutableStateOf(emptyMap<String, String>()) }
    val known = state.notificationApplications
    LaunchedEffect(known.keys) {
        val found = withContext(Dispatchers.IO) { known.keys.mapNotNull { app -> installed.name(app)?.let { app to it } }.toMap() }
        names = found
        settings.forgetNotificationApplications(goneNotificationApps(known, found.keys, posted, System.currentTimeMillis()))
    }
    NotificationAppsScreen(
        state = NotificationAppsState(
            applications = remember(known, names) { known.map { (app, name) -> NotificationApp(app, names[app] ?: name, posted[app]) } },
            disabled = state.disabledNotificationPackages,
        ),
        back = onBack,
        setEnabled = { packageName, enabled ->
            settings.setNotificationApplicationEnabled(packageName, enabled)
            BridgeyNotificationListenerService.filterChanged(packageName, enabled)
        },
        icons = icons,
    )
}

internal data class NotificationAppsState(
    val applications: List<NotificationApp>,
    val disabled: Set<String>,
)

/** Which apps may forward notifications: the ones that posted last at the top, the rest by name, and a search. */
@Composable
internal fun NotificationAppsScreen(
    state: NotificationAppsState,
    back: () -> Unit,
    setEnabled: (String, Boolean) -> Unit,
    icons: NotificationAppIcons? = null,
) {
    var query by rememberSaveable { mutableStateOf("") }
    val groups = remember(state.applications, query) { groupNotificationApps(state.applications, query) }
    fun LazyListScope.rows(apps: List<NotificationApp>) = itemsIndexed(apps, key = { _, app -> app.packageName }, contentType = { _, _ -> "app" }) { index, app ->
        AppRow(app, index, apps.size, app.packageName !in state.disabled, icons) { setEnabled(app.packageName, it) }
    }
    SettingsPage(stringResource(R.string.settings_notification_apps), back) {
        item(key = "note") {
            Note(
                stringResource(if (state.applications.isEmpty()) R.string.notification_apps_empty else R.string.notification_apps_intro),
                Modifier.padding(start = 32.dp, end = 32.dp, top = 20.dp),
            )
        }
        if (state.applications.size > RECENT_NOTIFICATION_APPS) {
            item(key = "search") { AppSearchField(query, { query = it }, Modifier.padding(top = 16.dp)) }
        }
        if (groups.recent.isNotEmpty()) {
            item(key = "recent") { SectionLabel(stringResource(R.string.notification_apps_recent), Modifier.padding(top = 20.dp, bottom = 8.dp)) }
            rows(groups.recent)
            if (groups.others.isNotEmpty()) {
                item(key = "others") { SectionLabel(stringResource(R.string.notification_apps_others), Modifier.padding(top = 24.dp, bottom = 8.dp)) }
            }
        } else {
            item(key = "gap") { Spacer(Modifier.padding(top = 12.dp)) }
        }
        rows(groups.others)
        if (query.isNotBlank() && groups.others.isEmpty()) {
            item(key = "none") { Note(stringResource(R.string.notification_apps_no_match, query.trim()), Modifier.padding(horizontal = 32.dp)) }
        }
        // The last rows can be scrolled above the keyboard.
        item(key = "keyboard") { Spacer(Modifier.windowInsetsBottomHeight(WindowInsets.ime)) }
    }
}

/** An app's icon, name and switch; the whole row toggles it. */
@Composable
private fun AppRow(app: NotificationApp, index: Int, count: Int, checked: Boolean, icons: NotificationAppIcons?, onChange: (Boolean) -> Unit) {
    ListRow(
        groupShape(index, count), app.name, null, null, Tint.NEUTRAL,
        modifier = Modifier.padding(start = 16.dp, end = 16.dp, bottom = 2.dp)
            .semantics(mergeDescendants = true) { toggleableState = ToggleableState(checked) },
        compact = true,
        onClick = { onChange(!checked) },
        role = Role.Switch,
        leading = { AppIcon(app.packageName, icons) },
    ) {
        BridgeySwitch(checked = checked, onCheckedChange = null)
    }
}

@Composable
private fun AppIcon(packageName: String, icons: NotificationAppIcons?) {
    val icon by produceState(icons?.cached(packageName), packageName, icons) { value = icons?.load(packageName) }
    icon?.let { Image(it, contentDescription = null, modifier = Modifier.size(AppIconSize)) }
        ?: IconTile(BridgeyIcons.Apps, Tint.NEUTRAL, size = AppIconSize, corner = 12.dp, iconSize = 20.dp)
}

@Composable
private fun AppSearchField(query: String, onQuery: (String) -> Unit, modifier: Modifier = Modifier) {
    val colors = BridgeyTheme.colors
    val keyboard = LocalSoftwareKeyboardController.current
    val label = stringResource(R.string.notification_apps_search)
    Row(
        modifier.padding(horizontal = 16.dp).fillMaxWidth().heightIn(min = 56.dp).clip(RoundedCornerShape(28.dp)).background(colors.surface1)
            .border(1.dp, fieldBorderColor, RoundedCornerShape(28.dp)).padding(start = 20.dp, end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(BridgeyIcons.Search, null, tint = colors.onSurfaceVariant, modifier = Modifier.size(22.dp))
        Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
            if (query.isEmpty()) Text(label, style = BridgeyType.bodyText, color = colors.onSurfaceVariant, maxLines = 1)
            BasicTextField(
                value = query,
                onValueChange = onQuery,
                singleLine = true,
                textStyle = BridgeyType.bodyText.copy(color = colors.onSurface),
                cursorBrush = SolidColor(colors.primary),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
                modifier = Modifier.fillMaxWidth().padding(vertical = 14.dp).testTag("notification-apps-search").semantics { contentDescription = label },
            )
        }
        if (query.isNotEmpty()) BarIconButton(BridgeyIcons.Close, stringResource(R.string.settings_search_clear), { onQuery("") })
    }
}
