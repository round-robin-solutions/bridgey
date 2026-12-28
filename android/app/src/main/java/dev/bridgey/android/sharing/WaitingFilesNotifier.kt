package dev.bridgey.android.sharing

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import dev.bridgey.android.AppNotifications
import dev.bridgey.android.MainActivity
import dev.bridgey.android.R

/** Tells the person that files they left waiting for a computer will not be sent. */
internal object WaitingFilesNotifier {
    /** The File transfers channel of BridgeyConnectionService. */
    private const val CHANNEL_ID = "bridgey_file_transfers_v1"
    private const val TAG = "waiting-files"
    private const val REQUEST_OPEN = 7_410

    /** [showNames]: Settings > Privacy > Show previews in activity. */
    fun show(context: Context, end: WaitingEnd, showNames: Boolean) {
        context.getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL_ID, context.getString(R.string.channel_transfers), NotificationManager.IMPORTANCE_LOW).apply {
                description = context.getString(R.string.channel_transfers_detail)
                setSound(null, null)
                enableVibration(false)
            },
        )
        val open = PendingIntent.getActivity(
            context, REQUEST_OPEN,
            Intent().setComponent(ComponentName(context, MainActivity::class.java))
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val body = body(context, end)
        val notification = Notification.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_bridgey_notification)
            .setContentTitle(title(context, end, showNames))
            .setContentText(body)
            .setStyle(Notification.BigTextStyle().bigText(body))
            .setContentIntent(open)
            .setAutoCancel(true)
            .build()
        AppNotifications.post(context, "${end.deviceId}:${end.reason}".hashCode(), notification, tag = TAG)
    }

    fun title(context: Context, end: WaitingEnd, showNames: Boolean): String {
        val single = end.names.singleOrNull()?.takeIf { showNames && it.isNotBlank() }
        val unsure = end.reason == WaitingEnd.Reason.UNSURE
        return when {
            single != null -> context.getString(if (unsure) R.string.ux_share_unsure_one else R.string.ux_share_not_sent_one, single)
            else -> context.resources.getQuantityString(
                if (unsure) R.plurals.ux_share_unsure else R.plurals.ux_share_not_sent, end.names.size, end.names.size,
            )
        }
    }

    fun body(context: Context, end: WaitingEnd): String = when (end.reason) {
        WaitingEnd.Reason.EXPIRED -> context.getString(R.string.ux_share_expired, end.deviceName)
        WaitingEnd.Reason.UNREADABLE -> context.getString(R.string.ux_share_source_gone)
        WaitingEnd.Reason.UNSURE -> context.getString(R.string.ux_share_unsure_body, end.deviceName)
    }
}
