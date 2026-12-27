package dev.bridgey.android

import android.app.Notification
import android.app.PendingIntent
import android.content.Context
import android.view.View
import android.widget.RemoteViews

/**
 * How long after a fresh install the connection notification keeps to the standard template.
 * Android 16's System UI caches each package's resources by package name and does not check the APK path. If it
 * inflates a notification of a build that is being uninstalled after that build's APK is gone, it caches the removed
 * path, and a fresh install under the same name does not replace that entry (an update does: PACKAGE_REPLACED).
 * Until System UI garbage-collects the entry (on the emulator from a few seconds to almost a minute) it cannot load
 * this build's resources, an app layout is "not found", and for the foreground-service notification Android crashes
 * the app (acceptance soak, 28 Nov 2026). The standard template needs no app layout, so System UI can always
 * inflate it.
 */
internal const val FRESH_INSTALL_STANDARD_MS = 10 * 60_000L

/**
 * Whether the connection notification may use its app layouts at [now] (wall-clock milliseconds): always after an
 * update, and after a fresh install once [FRESH_INSTALL_STANDARD_MS] has passed.
 */
internal fun customNotificationLayoutsAllowed(now: Long, firstInstallTime: Long, lastUpdateTime: Long): Boolean =
    firstInstallTime != lastUpdateTime || now !in firstInstallTime until firstInstallTime + FRESH_INSTALL_STANDARD_MS

internal fun clipboardContextLabel(kind: ClipboardContextKind): Int = when (kind) {
    ClipboardContextKind.LINK -> R.string.notification_open_link
    ClipboardContextKind.CALL -> R.string.notification_call
    ClipboardContextKind.EMAIL -> R.string.notification_email
}

/**
 * The clipboard controls of the connection notification: the decorated custom view, or, while [customLayouts] is
 * false (see [FRESH_INSTALL_STANDARD_MS]), standard actions. Android shows three of those and Turn off is one, so
 * then the action for what was copied ([local]) gives way.
 */
internal fun Notification.Builder.clipboardControls(
    context: Context,
    status: String,
    send: PendingIntent,
    shot: PendingIntent,
    local: PendingIntent?,
    kind: ClipboardContextKind?,
    customLayouts: Boolean,
): Notification.Builder {
    if (customLayouts) {
        return setStyle(Notification.DecoratedCustomViewStyle())
            .setCustomContentView(clipboardNotificationContent(context, status, send, shot, expanded = false))
            .setCustomBigContentView(clipboardNotificationContent(context, status, send, shot, local, kind))
    }
    return addAction(android.R.drawable.ic_menu_send, context.getString(R.string.notification_send_copied_text), send)
        .addAction(android.R.drawable.ic_menu_gallery, context.getString(R.string.ux_shot_action_short), shot)
}

/** Fixtures use the same RemoteViews as the service; no clipboard text enters either view. */
internal fun clipboardNotificationContent(
    context: Context,
    status: String,
    send: PendingIntent,
    shot: PendingIntent,
    local: PendingIntent? = null,
    kind: ClipboardContextKind? = null,
    expanded: Boolean = true,
): RemoteViews = RemoteViews(context.packageName, R.layout.notification_clipboard).apply {
    setTextViewText(R.id.notification_status, status)
    // Android 12+ caps collapsed custom content at about one 48dp row: the two buttons.
    setViewVisibility(R.id.notification_status, if (expanded) View.VISIBLE else View.GONE)
    setTextViewText(R.id.notification_send, context.getString(R.string.notification_send_copied_text))
    setOnClickPendingIntent(R.id.notification_send, send)
    setContentDescription(R.id.notification_shot, context.getString(R.string.ux_shot_action))
    setOnClickPendingIntent(R.id.notification_shot, shot)
    if (expanded && local != null && kind != null) {
        setTextViewText(R.id.notification_local_action, context.getString(clipboardContextLabel(kind)))
        setOnClickPendingIntent(R.id.notification_local_action, local)
        setViewVisibility(R.id.notification_local_action, View.VISIBLE)
    }
}
