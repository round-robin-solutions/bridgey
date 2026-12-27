package dev.bridgey.android.clipboard

import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import dev.bridgey.android.AppNotifications
import dev.bridgey.android.BridgeyConnectionService
import dev.bridgey.android.MainActivity
import dev.bridgey.android.R

/**
 * A paste that failed, or a clip Android would not take. The person is in another app when it happens, so it is a
 * notification; one at a time, quiet, gone after ten minutes. Never the clip or its name.
 */
internal object ClipProblemNotifier {
    private const val NOTIFICATION_ID = 42_490

    /** False when Bridgey may not show notifications. */
    fun show(context: Context, title: String, detail: String): Boolean {
        if (!context.getSystemService(NotificationManager::class.java).areNotificationsEnabled()) return false
        val open = PendingIntent.getActivity(
            context, NOTIFICATION_ID, Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val notification = Notification.Builder(context, BridgeyConnectionService.TRANSFER_CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_bridgey_notification)
            .setContentTitle(title)
            .setContentText(detail)
            .setContentIntent(open)
            .setAutoCancel(true)
            .setTimeoutAfter(10 * 60_000L)
            .build()
        return AppNotifications.post(context, NOTIFICATION_ID, notification)
    }
}
