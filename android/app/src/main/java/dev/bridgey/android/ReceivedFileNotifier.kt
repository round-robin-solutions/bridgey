package dev.bridgey.android

import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.ComponentName
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.os.SystemClock
import android.provider.DocumentsContract
import android.webkit.MimeTypeMap
import android.widget.Toast

private const val APK_MIME_TYPE = "application/vnd.android.package-archive"

/**
 * The type a received file opens with: from the stored name's extension, never the type the sender
 * claimed. Null (open the folder only) for an unknown type or an Android package, so a tap never
 * leads to the installer.
 */
internal fun receivedFileOpenType(name: String, typeForExtension: (String) -> String?): String? {
    val extension = name.substringAfterLast('.', "").lowercase()
    if (extension.isEmpty() || extension == "apk") return null
    return typeForExtension(extension)?.takeIf { it.isNotBlank() && !it.equals(APK_MIME_TYPE, ignoreCase = true) }
}

/**
 * At most this many received-file notifications stay up. Android refuses an app's notifications past 50 at a time, so
 * one per file would, after a large batch, hide Bridgey's pairing, call and control prompts (and keep the shade busy).
 * The files stay in Download/Bridgey and in the activity stream.
 */
internal const val MAX_RECEIVED_SHOWN = 8

/** Of the received-file notifications showing, as (id, posted at), the oldest to cancel so a new one leaves [keep]. */
internal fun receivedToRetire(shown: List<Pair<Int, Long>>, keep: Int = MAX_RECEIVED_SHOWN): List<Int> =
    shown.sortedBy { it.second }.dropLast((keep - 1).coerceAtLeast(0)).map { it.first }

/** A file within this long of the previous one joins its burst: one notification counts them. */
internal const val RECEIVED_BURST_WINDOW_MS = 10_000L

/**
 * Files arriving in a burst (a batch of small files comes in a few a second): the first gets its own notification, the
 * rest join one that counts them and shows the newest name. One new notification per file would keep Android's rate
 * for the app near its limit for the whole batch (the 28 Nov 2026 soak), and hold back the connection notification
 * and prompts; one notification updated at most once a second costs almost nothing.
 */
internal class ReceivedBurst(private val windowMs: Long = RECEIVED_BURST_WINDOW_MS) {
    private var lastAt: Long? = null
    private var count = 0

    /** A file arrived at [now] (milliseconds): how many files its burst has now, 1 for a file on its own. */
    @Synchronized fun arrived(now: Long): Int {
        count = if (lastAt?.let { now - it in 0 until windowMs } == true) count + 1 else 1
        lastAt = now
        return count
    }
}

object ReceivedFileNotifier {
    private const val CHANNEL_ID = "bridgey_received_files_v1"
    private const val BURST_NOTIFICATION_ID = 42_474

    private val burst = ReceivedBurst()

    /** The notification of the file that started the current burst, replaced by the burst's own when a second file comes. */
    @Volatile private var burstFirst: Int? = null

    fun show(context: Context, name: String, uri: Uri) {
        val manager = context.getSystemService(NotificationManager::class.java)
        val count = burst.arrived(SystemClock.elapsedRealtime())
        val id = if (count == 1) uri.toString().hashCode() else BURST_NOTIFICATION_ID
        if (count == 1) burstFirst = id
        if (count == 2) burstFirst?.let { AppNotifications.cancel(context, it) }
        runCatching {
            val shown = manager.activeNotifications
                .filter { it.notification.channelId == CHANNEL_ID && it.id != id && (it.notification.flags and Notification.FLAG_GROUP_SUMMARY) == 0 }
                .map { it.id to it.postTime }
            receivedToRetire(shown).forEach { AppNotifications.cancel(context, it) }
        }
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL_ID, context.getString(R.string.channel_received), NotificationManager.IMPORTANCE_DEFAULT).apply {
                description = context.getString(R.string.channel_received_detail)
            },
        )
        val intent = Intent()
            .setComponent(ComponentName(context, OpenReceivedFileActivity::class.java)).apply {
            data = uri
            receivedFileOpenType(name) { MimeTypeMap.getSingleton().getMimeTypeFromExtension(it) }
                ?.let { putExtra(OpenReceivedFileActivity.EXTRA_MIME_TYPE, it) }
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val pendingIntent = PendingIntent.getActivity(
            context,
            uri.toString().hashCode(),
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val title = if (count == 1) context.getString(R.string.received_notification_title)
        else context.resources.getQuantityString(R.plurals.received_notification_burst_title, count, count)
        val notification = Notification.Builder(context, CHANNEL_ID)
            .setSmallIcon(dev.bridgey.android.R.drawable.ic_bridgey_notification)
            .setContentTitle(title)
            .setContentText(name)
            .setSubText("Download/Bridgey")
            .setContentIntent(pendingIntent)
            .setAutoCancel(true)
            .setOnlyAlertOnce(true)
            .setCategory(Notification.CATEGORY_PROGRESS)
            .build()
        // The burst's notification changes at most once a second, the newest count and name winning.
        if (count == 1) AppNotifications.post(context, id, notification)
        else AppNotifications.post(context, id, notification, minIntervalMs = AppNotifications.PROGRESS_INTERVAL_MS)
    }
}

class OpenReceivedFileActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val fileUri = intent?.data
        val mimeType = intent?.getStringExtra(EXTRA_MIME_TYPE)?.takeIf { !it.equals(APK_MIME_TYPE, ignoreCase = true) }
        val folderUri = DocumentsContract.buildDocumentUri(
            "com.android.externalstorage.documents",
            "primary:Download/Bridgey",
        )
        val folderIntent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(folderUri, DocumentsContract.Document.MIME_TYPE_DIR)
            addCategory(Intent.CATEGORY_OPENABLE)
            flags = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK
        }
        val openedFolder = folderIntent.resolveActivity(packageManager) != null &&
            runCatching { startActivity(folderIntent) }.isSuccess
        if (!openedFolder && fileUri != null) {
            val fileIntent = mimeType?.let { type ->
                Intent(Intent.ACTION_VIEW).apply {
                    setDataAndType(fileUri, type)
                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
                }
            }
            if (fileIntent == null || runCatching { startActivity(fileIntent) }.isFailure) {
                Toast.makeText(this, R.string.received_notification_saved, Toast.LENGTH_LONG).show()
            }
        }
        finish()
    }

    companion object {
        const val EXTRA_MIME_TYPE = "dev.bridgey.android.extra.MIME_TYPE"
    }
}
