package dev.bridgey.android.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.CallLog
import android.provider.DocumentsContract
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import dev.bridgey.android.BridgeyNotificationListenerService
import dev.bridgey.android.BridgeySettings
import dev.bridgey.android.R
import dev.bridgey.android.SendToMacActivity
import dev.bridgey.android.ShownNotifications
import dev.bridgey.android.activity.ActivityItem
import dev.bridgey.android.activity.ActivityLog
import dev.bridgey.android.files.ReceivedFileActions
import dev.bridgey.android.ui.motion.springIn
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.DarkBridgeyColors
import dev.bridgey.android.ui.theme.LightBridgeyColors
import dev.bridgey.android.validatedWebLink
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/**
 * Undo for the timeline and Notification history, in a bar of its own: a status message in the usual bar never takes it away. Rows removed
 * while it shows join it, and one Undo puts them all back.
 */
class TimelineUndo<T>(private val scope: CoroutineScope) {
    val host = SnackbarHostState()
    private val removed = ArrayList<T>()
    private var job: Job? = null

    /** [message] says how many rows are gone; [restore] gets every one of them. */
    fun removed(item: T, message: (Int) -> String, action: String, restore: (List<T>) -> Unit) {
        removed += item
        show(message(removed.size), action) { undone ->
            val items = removed.toList()
            removed.clear()
            if (undone) restore(items)
        }
    }

    fun offer(message: String, action: String, undo: () -> Unit) {
        removed.clear()
        show(message, action) { undone -> if (undone) undo() }
    }

    private fun show(message: String, action: String, ended: (Boolean) -> Unit) {
        job?.cancel()
        job = scope.launch {
            ended(host.showSnackbar(message, action, withDismissAction = false, duration = SnackbarDuration.Long) == SnackbarResult.ActionPerformed)
        }
    }
}

/** Where Undo shows: just above the send bar, over any status message. */
@Composable
internal fun TimelineUndoHost(host: SnackbarHostState?) {
    if (host == null) return
    val colors = BridgeyTheme.colors
    SnackbarHost(host, Modifier.padding(horizontal = 16.dp)) { data ->
        Snackbar(
            data, Modifier.springIn(), actionOnNewLine = largeText(), shape = RoundedCornerShape(16.dp),
            containerColor = colors.onSurface, contentColor = colors.background,
            // The bar has the other theme's brightness, so its action takes the other theme's blue.
            actionColor = if (colors.isDark) LightBridgeyColors.primary else DarkBridgeyColors.primary,
        )
    }
}

/** The timeline's actions for Home. A device's page uses the same ones without its own link to itself. */
@Composable
internal fun rememberTimelineActions(
    log: ActivityLog,
    settings: BridgeySettings,
    settingsApplications: Map<String, String>,
    disabledApplications: Set<String>,
    snackbar: SnackbarHostState,
    devicePages: Set<String>,
    notificationAccess: Boolean,
    turnOnNotificationAccess: () -> Unit,
    copied: (String) -> Unit,
    openDevice: (String) -> Unit,
    openUpdates: () -> Unit,
    openCodes: () -> Unit,
    openNotificationApps: () -> Unit,
    historyOn: Boolean,
    openHistory: (packageName: String) -> Unit,
): TimelineActions {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val undo = remember(scope) { TimelineUndo<ActivityItem>(scope) }

    fun say(message: Int) {
        scope.launch {
            snackbar.currentSnackbarData?.dismiss()
            snackbar.showSnackbar(context.getString(message))
        }
    }

    fun tried(opened: Boolean) {
        if (!opened) say(R.string.timeline_open_failed)
    }

    fun setForwarding(packageName: String, on: Boolean) {
        settings.setNotificationApplicationEnabled(packageName, on)
        BridgeyNotificationListenerService.filterChanged(packageName, on)
    }

    return TimelineActions(
        shown = ShownNotifications.state,
        applications = settingsApplications,
        disabledApplications = disabledApplications,
        devicePages = devicePages,
        notificationAccess = notificationAccess,
        turnOnNotificationAccess = turnOnNotificationAccess,
        historyOn = historyOn,
        tap = { item, tap, facts ->
            val saved = facts.saved.uri?.let(Uri::parse)
            when (tap) {
                // It can go between the look and the tap: then the app itself.
                RowTap.NOTIFICATION -> tried(BridgeyNotificationListenerService.openShown(facts.showing) || openApp(context, facts.opens))
                RowTap.APP -> tried(openApp(context, facts.opens))
                RowTap.FILE -> tried(saved != null && ReceivedFileActions.open(context, saved, item.fileName.orEmpty()))
                RowTap.DOWNLOADS -> tried(ReceivedFileActions.showInFolder(context, null))
                RowTap.FOLDER -> tried(saved != null && openFolder(context, saved))
                RowTap.LINK -> if (!openLink(context, item.url)) say(R.string.quick_no_browser)
                RowTap.CALL_HISTORY -> tried(openCallHistory(context))
                RowTap.DEVICE -> item.deviceId?.let(openDevice)
                RowTap.UPDATES -> openUpdates()
                RowTap.CODES -> openCodes()
            }
        },
        menu = { item, action, facts ->
            val saved = facts.saved.uri?.let(Uri::parse)
            when (action) {
                RowMenu.CLEAR_NOTIFICATION -> BridgeyNotificationListenerService.clearShown(facts.clearable)
                RowMenu.SHOW_IN_HISTORY -> facts.packageName?.let(openHistory)
                RowMenu.STOP_FORWARDING -> facts.packageName?.let { packageName ->
                    setForwarding(packageName, false)
                    val name = settingsApplications[packageName] ?: item.appName.orEmpty()
                    undo.offer(context.getString(R.string.timeline_stopped_forwarding, name), context.getString(R.string.timeline_undo)) {
                        setForwarding(packageName, true)
                    }
                }
                RowMenu.NOTIFICATION_APPS -> openNotificationApps()
                RowMenu.SHOW_IN_FOLDER -> tried(ReceivedFileActions.showInFolder(context, saved))
                RowMenu.SHARE -> tried(saved != null && ReceivedFileActions.share(context, saved, item.fileName.orEmpty()))
                RowMenu.SEND_TO -> tried(saved != null && runCatching { context.startActivity(SendToMacActivity.sendUris(context, listOf(saved))) }.isSuccess)
                RowMenu.COPY_LINK -> item.url?.let { url ->
                    copied(url)
                    context.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("", url))
                    // Android 13 and later show what was copied themselves.
                    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) say(R.string.timeline_link_copied)
                }
            }
        },
        remove = { item ->
            log.remove(item.id)?.let { gone ->
                undo.removed(
                    gone,
                    message = { count ->
                        if (count == 1) context.getString(R.string.timeline_removed)
                        else context.resources.getQuantityString(R.plurals.timeline_removed_count, count, count)
                    },
                    action = context.getString(R.string.timeline_undo),
                    restore = log::restore,
                )
            }
        },
        undo = undo.host,
    )
}

internal fun started(context: Context, intent: Intent): Boolean =
    runCatching { context.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }.isSuccess

internal fun openApp(context: Context, packageName: String?): Boolean {
    val intent = packageName?.let { runCatching { context.packageManager.getLaunchIntentForPackage(it) }.getOrNull() } ?: return false
    return started(context, intent)
}

private fun openFolder(context: Context, folder: Uri): Boolean = started(
    context,
    Intent(Intent.ACTION_VIEW).setDataAndType(folder, DocumentsContract.Document.MIME_TYPE_DIR).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION),
)

private fun openLink(context: Context, url: String?): Boolean {
    val link = url?.let(::validatedWebLink) ?: return false
    return started(context, Intent(Intent.ACTION_VIEW, Uri.parse(link)))
}

/** Viewing the call history needs no permission; diallers that do not offer it open on their own screen. */
private fun openCallHistory(context: Context): Boolean =
    started(context, Intent(Intent.ACTION_VIEW).setType(CallLog.Calls.CONTENT_TYPE)) || started(context, Intent(Intent.ACTION_DIAL))
