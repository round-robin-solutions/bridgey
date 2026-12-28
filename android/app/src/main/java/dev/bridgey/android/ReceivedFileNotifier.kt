package dev.bridgey.android

import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.util.Size
import android.widget.Toast
import dev.bridgey.android.files.ReceivedFileActions
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch

/**
 * At most this many received-file notifications stay up. Android refuses an app's notifications past 50 at a time, so
 * one per file would, after a large batch, hide Bridgey's pairing, call and control prompts (and keep the shade busy).
 * The files stay in Download/Bridgey and in the activity stream.
 */
internal const val MAX_RECEIVED_SHOWN = 8

/** Of the received-file notifications showing, as (id, posted at), the oldest to cancel so a new one leaves [keep]. */
internal fun receivedToRetire(shown: List<Pair<Int, Long>>, keep: Int = MAX_RECEIVED_SHOWN): List<Int> =
    shown.sortedBy { it.second }.dropLast((keep - 1).coerceAtLeast(0)).map { it.first }

/** Makes room on [channelId] for the notification [id]: the oldest others past [MAX_RECEIVED_SHOWN] go. */
internal fun retireOldest(context: Context, channelId: String, id: Int, tag: String? = null) {
    runCatching {
        val shown = context.getSystemService(NotificationManager::class.java).activeNotifications
            .filter { it.notification.channelId == channelId && it.id != id && (it.notification.flags and Notification.FLAG_GROUP_SUMMARY) == 0 }
            .map { it.id to it.postTime }
        receivedToRetire(shown).forEach { AppNotifications.cancel(context, it, tag) }
    }
}

/** A file within this long of the previous one joins its burst: one notification counts them. */
internal const val RECEIVED_BURST_WINDOW_MS = 10_000L

/**
 * Files arriving in a burst (a batch of small files comes in a few a second): the first gets its own notification, the
 * rest join one that counts them and shows the newest name. One new notification per file would keep Android's rate
 * for the app near its limit for the whole batch (the 28 Nov 2026 soak), and hold back the connection notification
 * and prompts; one notification updated at most once a second costs almost nothing.
 */
internal class ReceivedBurst(private val windowMs: Long = RECEIVED_BURST_WINDOW_MS) {
    /** How many files the burst has, and the one device they all came from (null: more than one). */
    data class Arrival(val count: Int, val sender: String?)

    private var lastAt: Long? = null
    private var count = 0
    private var sender: String? = null

    /** A file arrived at [now] (milliseconds) from [from]: its burst so far, 1 for a file on its own. */
    @Synchronized fun arrived(now: Long, from: String = ""): Arrival {
        if (lastAt?.let { now - it in 0 until windowMs } == true) {
            count += 1
            if (sender != from) sender = null
        } else {
            count = 1
            sender = from
        }
        lastAt = now
        return Arrival(count, sender)
    }
}

object ReceivedFileNotifier {
    private const val CHANNEL_ID = "bridgey_received_files_v1"
    private const val BURST_NOTIFICATION_ID = 42_474

    private val burst = ReceivedBurst()

    /** One file at a time, in the order they came, and never on the session's thread: a picture takes a moment to load. */
    @OptIn(ExperimentalCoroutinesApi::class)
    private val lane = CoroutineScope(SupervisorJob() + Dispatchers.IO.limitedParallelism(1))

    /** The notification of the file that started the current burst, replaced by the burst's own when a second file comes. */
    private var burstFirst: Int? = null

    /** [name] from [deviceName] is saved at [uri]. */
    fun show(context: Context, name: String, uri: Uri, deviceName: String) {
        lane.launch { runCatching { post(context, name, uri, deviceName) } }
    }

    private fun post(context: Context, name: String, uri: Uri, deviceName: String) {
        val (count, sender) = burst.arrived(SystemClock.elapsedRealtime(), deviceName)
        val single = count == 1
        val id = if (single) uri.toString().hashCode() else BURST_NOTIFICATION_ID
        if (single) burstFirst = id
        if (count == 2) burstFirst?.let { AppNotifications.cancel(context, it) }
        retireOldest(context, CHANNEL_ID, id)
        context.getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL_ID, context.getString(R.string.channel_received), NotificationManager.IMPORTANCE_DEFAULT).apply {
                description = context.getString(R.string.channel_received_detail)
            },
        )
        val folder = folderLabel(context, uri)
        val builder = Notification.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_bridgey_notification)
            .setAutoCancel(true)
            .setOnlyAlertOnce(true)
        if (single) {
            builder.setContentTitle(if (deviceName.isBlank()) name else context.getString(R.string.notice_from, name, deviceName))
                .setContentText(folder)
                .setContentIntent(action(context, OpenReceivedFileActivity.ACTION_OPEN, uri, name))
                .addAction(Notification.Action.Builder(null, context.getString(R.string.action_share), action(context, OpenReceivedFileActivity.ACTION_SHARE, uri, name)).build())
                .addAction(Notification.Action.Builder(null, context.getString(R.string.notice_show_in_folder), action(context, OpenReceivedFileActivity.ACTION_FOLDER, uri, name)).build())
            picture(context, uri, name)?.let { bitmap ->
                builder.setLargeIcon(bitmap)
                    .setStyle(Notification.BigPictureStyle().bigPicture(bitmap).bigLargeIcon(null as Bitmap?))
            }
            AppNotifications.post(context, id, builder.build())
        } else {
            val title = if (sender.isNullOrBlank()) context.resources.getQuantityString(R.plurals.received_notification_burst_title, count, count)
            else context.resources.getQuantityString(R.plurals.notice_files_from, count, count, sender)
            builder.setContentTitle(title)
                .setContentText(name)
                .setSubText(folder)
                .setContentIntent(action(context, OpenReceivedFileActivity.ACTION_FOLDER, uri, name))
            // The burst's notification changes at most once a second, the newest count and name winning.
            AppNotifications.post(context, id, builder.build(), minIntervalMs = AppNotifications.PROGRESS_INTERVAL_MS)
        }
    }

    private fun action(context: Context, action: String, uri: Uri, name: String): PendingIntent = PendingIntent.getActivity(
        context,
        uri.toString().hashCode(),
        Intent(context, OpenReceivedFileActivity::class.java)
            .setAction(action)
            .setData(uri)
            .putExtra(OpenReceivedFileActivity.EXTRA_NAME, name)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP),
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )

    /** Where it is, as Files shows it: Download/Bridgey, or a server's own folder in it. */
    private fun folderLabel(context: Context, uri: Uri): String {
        val path = if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) null else runCatching {
            context.contentResolver.query(uri, arrayOf(android.provider.MediaStore.MediaColumns.RELATIVE_PATH), null, null, null)?.use {
                if (it.moveToFirst()) it.getString(0)?.trim('/') else null
            }
        }.getOrNull()
        return path?.takeIf { it.isNotEmpty() } ?: "Download/Bridgey"
    }

    private fun picture(context: Context, uri: Uri, name: String): Bitmap? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || ReceivedFileActions.openType(name)?.startsWith("image/") != true) return null
        return runCatching { context.contentResolver.loadThumbnail(uri, Size(PICTURE_WIDTH, PICTURE_HEIGHT), null) }.getOrNull()
    }

    private const val PICTURE_WIDTH = 960
    private const val PICTURE_HEIGHT = 480
}

/** A tap on a received file's notification, or on one of its buttons. Without a file it shows Download/Bridgey. */
class OpenReceivedFileActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val uri = intent?.data
        val name = intent?.getStringExtra(EXTRA_NAME).orEmpty()
        val done = when (intent?.action) {
            ACTION_SHARE -> uri != null && ReceivedFileActions.share(this, uri, name)
            ACTION_FOLDER -> ReceivedFileActions.showInFolder(this, uri)
            // A type no app here opens: its folder is the next best place.
            else -> (uri != null && ReceivedFileActions.open(this, uri, name)) || ReceivedFileActions.showInFolder(this, uri)
        }
        if (!done) Toast.makeText(this, R.string.received_notification_saved, Toast.LENGTH_LONG).show()
        finish()
    }

    companion object {
        const val ACTION_OPEN = "dev.bridgey.android.OPEN_RECEIVED_FILE"
        const val ACTION_SHARE = "dev.bridgey.android.SHARE_RECEIVED_FILE"
        const val ACTION_FOLDER = "dev.bridgey.android.SHOW_RECEIVED_FILE"
        const val EXTRA_NAME = "dev.bridgey.android.extra.FILE_NAME"
    }
}
