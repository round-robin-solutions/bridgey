package dev.bridgey.android.codes

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import dev.bridgey.android.AppNotifications
import dev.bridgey.android.NoticeActionReceiver
import dev.bridgey.android.NotificationUrgency
import dev.bridgey.android.R
import dev.bridgey.android.agents.CodeFound

/**
 * "Code 482913 from HDFC Bank" with Copy code, for a code that arrived on this phone (Show codes on this phone). It
 * makes no sound, because the message itself just did, and goes after ten minutes like the Mac's card. The lock screen
 * shows no code, and Bridgey never mirrors its own notifications.
 */
object CodeCopyNotifier {
    private const val CHANNEL_ID = "bridgey_codes_here_v1"
    private const val TAG = "bridgey.code"
    private const val SHOWN_MILLIS = 10 * 60_000L

    fun show(context: Context, found: CodeFound) {
        val manager = context.getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL_ID, context.getString(R.string.codes_here_channel), NotificationManager.IMPORTANCE_LOW),
        )
        // One notification for each service: a newer code takes the older one's place, and the same code by text
        // and email shows once.
        val id = found.serviceKey.hashCode()
        val copy = PendingIntent.getBroadcast(
            context, id,
            Intent(context, NoticeActionReceiver::class.java).setAction(NoticeActionReceiver.ACTION_COPY_CODE)
                .putExtra(NoticeActionReceiver.EXTRA_CODE, found.code).putExtra(NoticeActionReceiver.EXTRA_NOTIFICATION_ID, id),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val hidden = Notification.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_bridgey_notification)
            .setContentTitle(context.getString(R.string.codes_here_hidden))
            .build()
        val notification = Notification.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_bridgey_notification)
            .setContentTitle(context.getString(R.string.codes_here_found, found.code, found.service))
            .setWhen(found.postedAt)
            .setShowWhen(true)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setPublicVersion(hidden)
            .setContentIntent(copy)
            .addAction(Notification.Action.Builder(null, context.getString(R.string.codes_here_copy), copy).build())
            .setTimeoutAfter(SHOWN_MILLIS)
            .build()
        AppNotifications.post(context, id, notification, tag = TAG, urgency = NotificationUrgency.IMMEDIATE)
    }

    fun dismiss(context: Context, id: Int) = AppNotifications.cancel(context, id, TAG)
}
