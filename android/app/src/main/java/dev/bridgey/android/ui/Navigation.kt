package dev.bridgey.android.ui

import androidx.activity.BackEventCompat
import androidx.activity.compose.PredictiveBackHandler
import androidx.compose.animation.core.Animatable
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.SnapshotStateList
import androidx.compose.runtime.toMutableStateList
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.LayoutDirection
import dev.bridgey.android.ui.motion.LocalMotion
import dev.bridgey.android.ui.search.LocalSearchRoute
import dev.bridgey.android.ui.motion.MotionMode
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

/** The app's screens. Settings is a pushed page; the stream is the whole app. */
sealed interface Route {
    val key: String

    data object Home : Route {
        override val key = "home"
    }

    data class Device(val deviceId: String) : Route {
        override val key get() = "device:$deviceId"
    }

    /** Remote control of a Mac: touchpad, keyboard and slides. */
    data class Remote(val deviceId: String) : Route {
        override val key get() = "remote:$deviceId"
    }

    data object Settings : Route {
        override val key = "settings"
    }

    /** Settings › one group's page of cards (Devices, Sharing, ... App). See [settingsRoute]. */
    data class SettingsGroupPage(val group: SettingsGroup) : Route {
        override val key get() = "settings:${group.name.lowercase()}"
    }

    /** Settings › Search (ui/search/SettingsSearchScreen.kt). */
    data object SettingsSearch : Route {
        override val key = "settings_search"
    }

    /** Text and images moved to or from this phone, from Home's app bar or Settings › Privacy. */
    data object ClipboardHistory : Route {
        override val key = "clipboard_history"
    }

    /** Every app's notifications kept on this phone, from Home's app bar, an alert's row or Settings › Privacy. */
    data object NotificationHistory : Route {
        override val key = "notification_history"
    }

    data object NotificationApps : Route {
        override val key = "notification_apps"
    }

    data object PerfTest : Route {
        override val key = "perf_test"
    }

    /** Settings > Developer and experimental > Transfer speed (hidden until the version is tapped five times) (SpeedTest.kt). */
    data object SpeedTest : Route {
        override val key = "speed_test"
    }

    /** Lab builds: the Code reader test (Phase 0), opened from the Performance test. */
    data object CodeTest : Route {
        override val key = "code_test"
    }

    /** Settings › Files › Places. */
    data object Places : Route {
        override val key = "places"
    }

    /** First-run setup (v0.10); also Settings > General > Run setup again. */
    data object Setup : Route {
        override val key = "setup"
    }

    /** Settings > Privacy > Permissions. */
    data object Permissions : Route {
        override val key = "permissions"
    }

    /** Settings > Devices > Account; also Restore on setup's welcome screen. */
    data object Account : Route {
        override val key = "account"
    }

    /** Settings > Privacy > Reset Bridgey on this device. */
    data object Reset : Route {
        override val key = "reset"
    }

    companion object {
        fun fromKey(key: String): Route? = when {
            key == Home.key -> Home
            key == Setup.key -> Setup
            key == Permissions.key -> Permissions
            key == Reset.key -> Reset
            key == Account.key -> Account
            key == Settings.key -> Settings
            // Saved before the six groups (26 Nov 2026): the Devices page, and each old section's page.
            key == "devices" -> SettingsGroupPage(SettingsGroup.DEVICES)
            key == SettingsSearch.key -> SettingsSearch
            key == ClipboardHistory.key -> ClipboardHistory
            key == NotificationHistory.key -> NotificationHistory
            key == NotificationApps.key -> NotificationApps
            key == PerfTest.key -> PerfTest
            key == SpeedTest.key -> SpeedTest
            key == CodeTest.key -> CodeTest
            key == Places.key -> Places
            key.startsWith("settings:") -> key.removePrefix("settings:").let { name ->
                SettingsGroup.entries.firstOrNull { it.name.lowercase() == name }?.let(::SettingsGroupPage)
                    ?: SettingsSection.entries.firstOrNull { it.name.lowercase() == name }?.let(::settingsRoute)
            }
            key.startsWith("device:") -> Device(key.removePrefix("device:"))
            key.startsWith("remote:") -> Remote(key.removePrefix("remote:"))
            else -> null
        }
    }
}

/** The page a Settings group opens. */
fun settingsRoute(group: SettingsGroup): Route = Route.SettingsGroupPage(group)

/** The page a Settings section opens: its group's page (the caller scrolls to [SettingsSection.anchorRes]). */
fun settingsRoute(section: SettingsSection): Route = settingsRoute(section.group)

/** Opening the app on a Settings page, e.g. Updates from the update notification. */
object SettingsDeepLink {
    /** The [SettingsSection] name to open. */
    const val EXTRA_SECTION = "dev.bridgey.android.extra.SETTINGS_SECTION"

    fun section(name: String?): SettingsSection? = SettingsSection.entries.firstOrNull { it.name == name }

    /** Settings sync's notification: the Permissions page. */
    const val PERMISSIONS = "PERMISSIONS"

    /** The account's notifications: the Account page. */
    const val ACCOUNT = "ACCOUNT"

    /** Lost access to a folder: Settings > Files > Places. */
    const val PLACES = "PLACES"

    /** A pairing request or a failed transfer: Home, where its card is. */
    const val HOME = "HOME"
}

class BackStack(initial: List<Route>) {
    val entries: SnapshotStateList<Route> = initial.toMutableStateList()
    val top: Route get() = entries.last()

    fun push(route: Route) {
        if (top != route) entries += route
    }

    fun pop(): Boolean {
        if (entries.size <= 1) return false
        entries.removeAt(entries.lastIndex)
        return true
    }

    /**
     * Shows [target] (a Settings page) with the Settings home below it, so back goes to the home,
     * then to where you were. Pages already above the Settings home are closed first.
     */
    fun openSettings(target: Route) {
        if (top == target) return
        val home = entries.indexOf(Route.Settings)
        if (home >= 0) {
            while (entries.lastIndex > home) entries.removeAt(entries.lastIndex)
        } else {
            entries += Route.Settings
        }
        if (target != Route.Settings) entries += target
    }

    /** Drops pages for devices that no longer exist, e.g. after Forget. */
    fun removeWhere(predicate: (Route) -> Boolean) {
        val kept = entries.filterIndexed { index, route -> index == 0 || !predicate(route) }
        if (kept.size != entries.size) {
            entries.clear()
            entries.addAll(kept)
        }
    }
}

/**
 * A page's own back step, for pages with steps inside them (setup). The host has the only back
 * handler: while [enabled], system back and the predictive gesture go to [onBack] instead of
 * closing the page, and [progress] follows the gesture so the page can show where back leads.
 * One handler means the order in which handlers registered can never decide what back does.
 */
class PageBack {
    var enabled by mutableStateOf(false)
    var onBack: () -> Unit = {}
    /** The predictive back gesture, 0 to 1; 0 when no gesture is in progress. */
    var progress by mutableFloatStateOf(0f)
}

/** The current page's [PageBack]; null outside [MotionNavHost]. */
val LocalPageBack = staticCompositionLocalOf<PageBack?> { null }

/** Takes back for this page while [enabled] (see [PageBack]). */
@Composable
fun PageBackHandler(enabled: Boolean, onBack: () -> Unit) {
    val page = LocalPageBack.current ?: return
    SideEffect {
        page.enabled = enabled
        page.onBack = onBack
    }
    DisposableEffect(page) { onDispose { page.enabled = false; page.progress = 0f } }
}

/** [initial]: the first launch's pages, for example Home with first-run setup above it. */
@Composable
fun rememberBackStack(initial: List<Route> = listOf(Route.Home)): BackStack = rememberSaveable(
    saver = listSaver(
        save = { stack -> stack.entries.map { it.key } },
        restore = { keys -> BackStack(keys.mapNotNull(Route::fromKey).ifEmpty { listOf(Route.Home) }) },
    ),
) { BackStack(initial) }

/**
 * Shows the top of [stack]. A pushed page comes in on a shared axis (15 % of the width on the page
 * spring) while the page behind recedes to 0.95 under an 0.18 dim; back reverses it, and the
 * predictive back gesture scrubs it. Reduced motion cross-fades; animator scale 0 cuts.
 * Transform and opacity only.
 */
@Composable
fun MotionNavHost(stack: BackStack, content: @Composable (Route) -> Unit) {
    val motion = LocalMotion.current
    val holder = rememberSaveableStateHolder()
    val scope = rememberCoroutineScope()
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    // Progress of the top page: 1 shown, 0 gone.
    val progress = remember { Animatable(1f) }
    var shown by remember { mutableStateOf(stack.entries.toList()) }
    var popping by remember { mutableStateOf<Route?>(null) }

    val current = stack.entries.toList()
    val pageBacks = remember { HashMap<String, PageBack>() }
    fun pageBack(key: String): PageBack = pageBacks.getOrPut(key) { PageBack() }
    LaunchedEffect(current) {
        pageBacks.keys.retainAll(current.map { it.key }.toSet())
    }
    LaunchedEffect(current) {
        val before = shown
        when {
            current.size > before.size && current.dropLast(1) == before -> {
                shown = current
                if (motion.mode == MotionMode.Instant) {
                    progress.snapTo(1f)
                } else {
                    progress.snapTo(0f)
                    progress.animateTo(1f, motion.page.takeIf { motion.moves }?.spec() ?: motion.fadeSpec())
                }
            }
            current.size < before.size && before.take(current.size) == current -> {
                val leaving = before.last()
                popping = leaving
                if (motion.mode != MotionMode.Instant) {
                    progress.animateTo(0f, motion.page.takeIf { motion.moves }?.spec() ?: motion.fadeSpec())
                }
                before.drop(current.size).forEach { holder.removeState(it.key) }
                popping = null
                shown = current
                progress.snapTo(1f)
            }
            else -> {
                (before - current.toSet()).forEach { holder.removeState(it.key) }
                shown = current
                progress.snapTo(1f)
            }
        }
    }

    val topBack = pageBack(current.last().key)
    PredictiveBackHandler(enabled = current.size > 1 || topBack.enabled) { events ->
        // The page's own step first (setup's previous question); the page itself stays.
        val page = pageBacks[stack.top.key]?.takeIf { it.enabled }
        if (page != null) {
            try {
                events.collect { event: BackEventCompat -> page.progress = event.progress }
                page.progress = 0f
                page.onBack()
            } catch (cancelled: CancellationException) {
                page.progress = 0f
                throw cancelled
            }
            return@PredictiveBackHandler
        }
        if (stack.entries.size <= 1) return@PredictiveBackHandler
        try {
            events.collect { event: BackEventCompat -> progress.snapTo(1f - event.progress) }
            stack.pop()
        } catch (cancelled: CancellationException) {
            scope.launch { progress.animateTo(1f, motion.page.takeIf { motion.moves }?.spec() ?: motion.fadeSpec()) }
            throw cancelled
        }
    }

    val pages = shown
    val top = pages.last()
    val below = pages.getOrNull(pages.lastIndex - 1)
    val p = progress.value
    // The page behind only while a page is coming or going. Both layers come from this one loop, keyed by route, so a
    // page that moves from behind to the top (back from a search result) keeps its composition and everything it
    // remembers. With a separate call site per layer it was composed afresh in the same frame its old place was
    // disposed, before that state was saved, and Settings search lost its query.
    val layers = listOfNotNull(below?.takeIf { p < 1f || progress.isRunning || popping != null }, top)
    Box(Modifier.fillMaxSize()) {
        layers.forEach { page ->
            key(page.key) {
                val isTop = page == top
                Box(
                    Modifier.fillMaxSize().graphicsLayer {
                        val v = progress.value.coerceIn(0f, 1f)
                        if (isTop) {
                            alpha = v
                            if (motion.moves) translationX = (1f - progress.value) * size.width * motion.pageSlideFraction * (if (rtl) -1f else 1f)
                        } else if (motion.moves) {
                            val s = 1f - (1f - motion.recedeScale) * v
                            scaleX = s
                            scaleY = s
                        }
                    },
                ) {
                    holder.SaveableStateProvider(page.key) {
                        CompositionLocalProvider(LocalPageBack provides pageBack(page.key), LocalSearchRoute provides page.key) { content(page) }
                    }
                    if (!isTop && motion.moves) {
                        Box(Modifier.fillMaxSize().graphicsLayer { alpha = motion.recedeDim * progress.value.coerceIn(0f, 1f) }.background(Color.Black))
                    }
                }
            }
        }
    }
}
