package dev.bridgey.android

import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.widget.Toast

/** Opens a link in the browser, or in the app that owns the site. The link has been through [validatedWebLink]. */
internal fun webLinkIntent(url: String): Intent =
    Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)

/** One notification per link another device sent: a tap opens it, with Copy and Share. */
internal object LinkNotifier {
    private const val CHANNEL_ID = "bridgey_received_links_v1"
    private const val TAG = "bridgey.link"
    private const val FLAGS = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE

    /** The same link from the same device again takes its place. */
    private fun notificationId(link: ReceivedLink): Int = "${link.deviceId}|${link.url}".hashCode()

    fun show(context: Context, link: ReceivedLink) {
        val url = validatedWebLink(link.url) ?: return
        val id = notificationId(link)
        context.getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL_ID, context.getString(R.string.notice_links_channel), NotificationManager.IMPORTANCE_DEFAULT).apply {
                description = context.getString(R.string.notice_links_channel_detail)
            },
        )
        retireOldest(context, CHANNEL_ID, id, TAG)
        val open = PendingIntent.getActivity(
            context, id, Intent(context, OpenLinkActivity::class.java).setData(Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), FLAGS,
        )
        val copy = PendingIntent.getBroadcast(
            context, id, Intent(context, NoticeActionReceiver::class.java).setAction(NoticeActionReceiver.ACTION_COPY_LINK).setData(Uri.parse(url)), FLAGS,
        )
        val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, url)
        val share = PendingIntent.getActivity(context, id, Intent.createChooser(send, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), FLAGS)
        val site = linkHost(url) ?: url
        val notification = Notification.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_bridgey_notification)
            .setContentTitle(if (link.deviceName.isBlank()) site else context.getString(R.string.notice_from, site, link.deviceName))
            .setContentText(url)
            .setStyle(Notification.BigTextStyle().bigText(url))
            .setContentIntent(open)
            .setAutoCancel(true)
            .addAction(Notification.Action.Builder(null, context.getString(R.string.action_copy), copy).build())
            .addAction(Notification.Action.Builder(null, context.getString(R.string.action_share), share).build())
            .build()
        AppNotifications.post(context, id, notification, tag = TAG)
    }

    fun cancel(context: Context, link: ReceivedLink) = AppNotifications.cancel(context, notificationId(link), TAG)
}

/** A tap on a link's notification. It opens the link itself, so the card on Home goes too. */
class OpenLinkActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val url = intent?.dataString?.let(::validatedWebLink)
        if (url != null) {
            if (runCatching { startActivity(webLinkIntent(url)) }.isSuccess) {
                (application as? BridgeyApplication)?.takeIf { it.isPrimaryUser }?.pairing?.quickActions?.linkOpened(url)
            } else {
                Toast.makeText(this, R.string.quick_no_browser, Toast.LENGTH_SHORT).show()
            }
        }
        finish()
    }
}
