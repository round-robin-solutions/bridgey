package dev.bridgey.android.ui

import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.os.Build
import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.bridgey.android.BridgeyFeature
import dev.bridgey.android.BridgeyNotificationListenerService
import dev.bridgey.android.BridgeySettings
import dev.bridgey.android.R
import dev.bridgey.android.ShownNotifications
import dev.bridgey.android.history.HistoryEntry
import dev.bridgey.android.history.NotificationHistory
import dev.bridgey.android.ownCopy
import dev.bridgey.android.setup.OemBattery
import dev.bridgey.android.setup.PermissionKind
import dev.bridgey.android.setup.RestrictedSettings
import kotlinx.coroutines.launch

/** Route.NotificationHistory: the history opened in memory while the page shows, and what its actions do. */
@Composable
internal fun NotificationHistoryRoute(
    history: NotificationHistory,
    settings: BridgeySettings,
    /** Show only this app at first. */
    startApp: String?,
    access: Boolean,
    allowAccess: () -> Unit,
    /** The words went to this phone's clipboard: Automatic clipboard must not send them on. */
    copied: (String) -> Unit,
    now: Long,
    snackbar: SnackbarHostState,
    onBack: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val undo = remember(scope) { TimelineUndo<HistoryEntry>(scope) }
    val choices by history.choices.collectAsStateWithLifecycle()
    val entries by history.entries.collectAsStateWithLifecycle()
    val settingsState by settings.state.collectAsStateWithLifecycle()
    var asked by rememberSaveable { mutableStateOf(false) }
    DisposableEffect(history) {
        history.show()
        onDispose { history.hide() }
    }

    fun say(message: Int) {
        scope.launch {
            snackbar.currentSnackbarData?.dismiss()
            snackbar.showSnackbar(context.getString(message))
        }
    }

    fun ask() {
        asked = true
        allowAccess()
    }

    fun deletedText(count: Int): String =
        if (count == 1) context.getString(R.string.notif_history_deleted) else context.resources.getQuantityString(R.plurals.notif_history_deleted_count, count, count)

    fun setForwarding(packageName: String, on: Boolean) {
        settings.setNotificationApplicationEnabled(packageName, on)
        BridgeyNotificationListenerService.filterChanged(packageName, on)
    }

    val undoLabel = stringResource(R.string.timeline_undo)
    NotificationHistoryScreen(
        state = NotificationHistoryState(
            choices = choices,
            entries = entries,
            access = access,
            accessMayBeBlocked = RestrictedSettings.mayBeBlocked(PermissionKind.NOTIFICATION_ACCESS, Build.VERSION.SDK_INT, asked, access),
            now = now,
            startApp = startApp,
            appNames = settingsState.notificationApplications,
            forwarding = settingsState.globalFeatures[BridgeyFeature.NOTIFICATIONS] != false,
            notForwarded = settingsState.disabledNotificationPackages,
            shown = ShownNotifications.state,
        ),
        actions = NotificationHistoryActions(
            back = onBack,
            turnOn = {
                history.setOn(true)
                if (!access) ask()
            },
            turnOff = history::turnOff,
            allowAccess = ::ask,
            openAppInfo = { runCatching { context.startActivity(OemBattery.appDetails(context.packageName)) } },
            setView = history::setView,
            open = { entry ->
                // The notification itself while it shows, else its app.
                val opened = (entry.notificationId.isNotEmpty() && BridgeyNotificationListenerService.openShown(listOf(entry.notificationId))) ||
                    openApp(context, entry.packageName)
                if (!opened) say(R.string.timeline_open_failed)
            },
            copy = { text ->
                copied(text)
                context.getSystemService(ClipboardManager::class.java).setPrimaryClip(ownCopy(text))
                // Android 13 and later show what was copied themselves.
                if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) say(R.string.notif_history_copied)
            },
            share = { text -> if (!shareText(context, text)) say(R.string.timeline_open_failed) },
            setForwarding = { packageName, name, on ->
                // Only apps the settings know can be switched; the history also sees ones that were never forwarded.
                settings.observeNotificationApplication(packageName, name)
                setForwarding(packageName, on)
                val message = context.getString(if (on) R.string.notif_history_forwarded else R.string.timeline_stopped_forwarding, name)
                undo.offer(message, undoLabel) { setForwarding(packageName, !on) }
            },
            exclude = { packageName, name, delete ->
                history.exclude(packageName, name)
                if (delete) history.deleteApp(packageName)
            },
            include = history::include,
            delete = { entry ->
                history.delete(listOf(entry))
                undo.removed(entry, ::deletedText, undoLabel, history::restore)
            },
            clearApp = { packageName ->
                history.deleteApp(packageName) { gone ->
                    if (gone.isNotEmpty()) scope.launch { undo.offer(deletedText(gone.size), undoLabel) { history.restore(gone) } }
                }
            },
            clear = history::clear,
        ),
        snackbar = snackbar,
        undo = undo.host,
    )
}

private fun shareText(context: Context, text: String): Boolean =
    started(context, Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text), null))

/** Settings › Privacy. */
@Composable
internal fun rememberHistorySettings(
    history: NotificationHistory, access: Boolean, forwarding: Boolean, allowAccess: () -> Unit, open: () -> Unit,
): Pair<HistorySettingsState, HistorySettingsActions> {
    val choices by history.choices.collectAsStateWithLifecycle()
    val count by history.count.collectAsStateWithLifecycle()
    return HistorySettingsState(choices.on, access, count) to HistorySettingsActions(
        turnOn = {
            history.setOn(true)
            askForHistoryAccess(access, forwarding, allowAccess, open)
        },
        turnOff = history::turnOff,
        clear = history::clear,
        open = open,
    )
}

/** Where allowing access would also start forwarding, the page goes first: it says so, beside its Allow access button. */
internal fun askForHistoryAccess(access: Boolean, forwarding: Boolean, allowAccess: () -> Unit, openPage: () -> Unit) {
    if (access) return
    if (forwarding) openPage() else allowAccess()
}
