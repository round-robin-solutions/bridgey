package dev.bridgey.android

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.SystemClock
import android.widget.Toast
import dev.bridgey.android.folders.FolderEnd
import dev.bridgey.android.ui.SettingsDeepLink
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** An interrupted transfer gets this long to go again by itself (the connection only blinked) before anyone is told. */
private const val INTERRUPTED_GRACE_MS = 5_000L

/** A failure notification posted this recently still counts as showing, though Android may not list it yet. */
private const val RECENT_POST_MS = 10_000L

/** The other end of a pairing asks again every few seconds: one alert per device in this time. */
private const val PAIRING_ALERT_EVERY_MS = 2 * 60_000L

/** A device that is not paired picks its own ID, so all of them together get this many alerts in that time. */
private const val PAIRING_ALERTS_AT_MOST = 3

/** Which requests to pair raise an alert. The card on Home shows every one of them. */
internal class PairingAlerts {
    private val last = HashMap<String, Long>()

    fun admit(deviceId: String, nowMillis: Long): Boolean {
        last.values.removeAll { nowMillis - it >= PAIRING_ALERT_EVERY_MS }
        if (deviceId in last || last.size >= PAIRING_ALERTS_AT_MOST) return false
        last[deviceId] = nowMillis
        return true
    }
}

/** The transfers one notification speaks for: a device, and which way they went. */
internal data class FailureGroup(val deviceId: String, val outgoing: Boolean)

/** [retry]: this phone can start it again. [listed]: it has a row in the app, so it goes when the row does. */
internal data class FailedTransfer(val id: String, val name: String, val reason: String, val retry: Boolean, val listed: Boolean = true)

/** This phone sent [transfer]. Where the row does not say, only a file sent from here can be retried here. */
internal fun sentFromHere(transfer: FileTransferState): Boolean = transfer.folder?.outgoing ?: transfer.outgoing ?: transfer.retryable

/**
 * Whether an ended transfer is worth a notification. Not when someone cancelled it, not when it goes on by itself
 * ([resumesByItself]), not for a download the Mac asked for (it says so there), and not for a received folder with
 * files missing, which has its own ([FolderNotifier.finished]).
 */
internal fun failureToTell(transfer: FileTransferState, resumesByItself: Boolean): Boolean = when {
    transfer.active || transfer.folder?.download == true -> false
    transfer.outcome == TransferEnd.INTERRUPTED -> !resumesByItself
    transfer.outcome == TransferEnd.FAILED -> transfer.folder?.let { it.outgoing || it.end != FolderEnd.INCOMPLETE } ?: true
    else -> false
}

/**
 * What Bridgey says outside the app about things it cannot settle alone: a link that came, a device that wants to pair,
 * a transfer that failed. Runs on the main thread for as long as the app does.
 */
internal class BridgeyNotices(
    private val context: Context,
    private val pairing: PairingCoordinator,
    private val scope: CoroutineScope,
    /** Bridgey's main screen is showing, where its own cards say the same. */
    private val inFront: () -> Boolean,
) {
    fun start() {
        withoutRetry()
        // In front, its card on Home says so, and stays until it is opened or dismissed.
        scope.launch { pairing.quickActions.receivedLinks.collect { if (!inFront()) LinkNotifier.show(context, it) } }
        scope.launch { pairing.pairingRequest.collect(::pairingRequestChanged) }
        scope.launch { pairing.pairingFlow.collect(::pairingFlowChanged) }
        scope.launch { pairing.fileTransfers.collect(::transfersChanged) }
        pairing.fileRefusedForSpace = { transferId, name, deviceId, deviceName ->
            scope.launch {
                val reason = context.getString(R.string.file_receive_no_space)
                fail(FailureGroup(deviceId, outgoing = false), deviceName, FailedTransfer(transferId, name, reason, retry = false, listed = false))
            }
        }
    }

    /** Rows from before a restart are gone, so their Retry could do nothing. What it says is still true, so it stays. */
    private fun withoutRetry() {
        runCatching {
            context.getSystemService(NotificationManager::class.java).activeNotifications
                .filter { it.tag == FAILURE_TAG && !it.notification.actions.isNullOrEmpty() }
                .forEach { shown ->
                    val notification = Notification.Builder.recoverBuilder(context, shown.notification).setActions().build()
                    AppNotifications.post(context, shown.id, notification, tag = FAILURE_TAG)
                }
        }
    }

    // region Pairing

    private val pairingAlerts = PairingAlerts()
    private var shownCode: String? = null

    private fun pairingRequestChanged(request: PairingRequest?) {
        if (request == null) {
            AppNotifications.cancel(context, PAIRING_REQUEST_ID)
            return
        }
        if (inFront() || !pairingAlerts.admit(request.deviceId.lowercase(), SystemClock.elapsedRealtime())) return
        val text = if (request.oldVersion) context.getString(R.string.pairing_failed_old_version, request.peerName) else context.getString(R.string.pairing_request_body)
        postPairing(PAIRING_REQUEST_ID, context.getString(R.string.pairing_request_title, request.peerName), text)
    }

    /** The code to compare, while Bridgey is not on screen to show it. */
    private fun pairingFlowChanged(flow: PairingState) {
        val prompt = (flow as? PairingState.Verification)?.takeIf { !it.localConfirmed }
        if (prompt == null) {
            if (shownCode != null) AppNotifications.cancel(context, PAIRING_CODE_ID)
            shownCode = null
        } else if (prompt.token != shownCode && !inFront()) {
            shownCode = prompt.token
            postPairing(PAIRING_CODE_ID, context.getString(R.string.notice_pairing_code_title, prompt.peerName), context.getString(R.string.notice_pairing_code_text))
        }
    }

    private fun postPairing(id: Int, title: String, text: String) {
        context.getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(PAIRING_CHANNEL_ID, context.getString(R.string.notice_pairing_channel), NotificationManager.IMPORTANCE_HIGH).apply {
                description = context.getString(R.string.notice_pairing_channel_detail)
            },
        )
        val notification = Notification.Builder(context, PAIRING_CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_bridgey_notification)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(Notification.BigTextStyle().bigText(text))
            .setContentIntent(openHome(id))
            .setAutoCancel(true)
            .setOnlyAlertOnce(true)
            // Both ends give up long before this; it only covers Bridgey being closed meanwhile.
            .setTimeoutAfter(PAIRING_TIMEOUT_MS)
            .build()
        AppNotifications.post(context, id, notification, urgency = NotificationUrgency.IMMEDIATE)
    }

    // endregion

    // region Failed transfers

    private class Told(var deviceName: String) {
        val transfers = LinkedHashMap<String, FailedTransfer>()
        var postedAt = 0L
    }

    private val told = HashMap<FailureGroup, Told>()

    /** How each ended row ended, so one ending is looked at once. */
    private val settled = HashMap<String, Pair<TransferEnd?, String>>()

    private fun transfersChanged(rows: Map<String, FileTransferState>) {
        settled.keys.retainAll(rows.keys)
        // Retried or dismissed in the app: no longer something to tell.
        for ((group, notice) in told) {
            if (notice.transfers.values.removeAll { it.listed && rows[it.id]?.active != false }) refresh(group, notice)
        }
        for (row in rows.values) {
            if (row.active) {
                settled.remove(row.id)
                continue
            }
            val ending = row.outcome to row.status
            if (settled.put(row.id, ending) == ending) continue
            when (row.outcome) {
                TransferEnd.INTERRUPTED -> scope.launch {
                    delay(INTERRUPTED_GRACE_MS)
                    pairing.fileTransfers.value[row.id]?.takeIf { it.outcome == TransferEnd.INTERRUPTED }?.let(::consider)
                }
                TransferEnd.FAILED -> consider(row)
                else -> Unit
            }
        }
    }

    private fun consider(row: FileTransferState) {
        if (!failureToTell(row, pairing.resumesByItself(row))) return
        val group = FailureGroup(row.deviceId.orEmpty(), sentFromHere(row))
        // On screen its card says so already. One that is being told keeps its text up to date (Retry while still away).
        if (inFront() && told[group]?.transfers?.containsKey(row.id) != true) return
        val reason = row.folder?.let { FolderNotifier.progressText(context, it) } ?: row.status
        fail(group, row.deviceName, FailedTransfer(row.id, row.name, reason, retry = row.retryable))
    }

    private fun fail(group: FailureGroup, deviceName: String, transfer: FailedTransfer) {
        val notice = told.getOrPut(group) { Told(deviceName) }
        // Swiped away or opened since: this failure starts a new count.
        if (!showing(group, notice)) notice.transfers.clear()
        if (deviceName.isNotBlank()) notice.deviceName = deviceName
        notice.transfers[transfer.id] = transfer
        post(group, notice)
    }

    private fun refresh(group: FailureGroup, notice: Told) {
        when {
            notice.transfers.isEmpty() -> AppNotifications.cancel(context, notificationId(group), FAILURE_TAG)
            showing(group, notice) -> post(group, notice)
            else -> notice.transfers.clear()
        }
    }

    private fun showing(group: FailureGroup, notice: Told): Boolean {
        if (notice.postedAt != 0L && SystemClock.elapsedRealtime() - notice.postedAt < RECENT_POST_MS) return true
        return runCatching {
            context.getSystemService(NotificationManager::class.java).activeNotifications.any { it.tag == FAILURE_TAG && it.id == notificationId(group) }
        }.getOrDefault(false)
    }

    private fun notificationId(group: FailureGroup): Int = group.hashCode()

    private fun post(group: FailureGroup, notice: Told) {
        context.getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(FAILURE_CHANNEL_ID, context.getString(R.string.notice_failed_channel), NotificationManager.IMPORTANCE_DEFAULT).apply {
                description = context.getString(R.string.notice_failed_channel_detail)
            },
        )
        val transfers = notice.transfers.values.toList()
        val newest = transfers.last()
        val device = notice.deviceName.ifBlank { context.getString(R.string.share_device) }
        val title = if (transfers.size == 1) {
            context.getString(if (group.outgoing) R.string.notice_send_failed else R.string.notice_receive_failed, newest.name, device)
        } else {
            context.resources.getQuantityString(
                if (group.outgoing) R.plurals.notice_send_failed_many else R.plurals.notice_receive_failed_many, transfers.size, transfers.size, device,
            )
        }
        val id = notificationId(group)
        val builder = Notification.Builder(context, FAILURE_CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_bridgey_notification)
            .setContentTitle(title)
            .setContentText(newest.reason)
            .setStyle(Notification.BigTextStyle().bigText(newest.reason))
            .setContentIntent(openHome(FAILURE_REQUEST))
            .setAutoCancel(true)
            .setOnlyAlertOnce(true)
        val retry = transfers.filter { it.retry }.map { it.id }
        if (retry.isNotEmpty()) {
            val intent = Intent(context, NoticeActionReceiver::class.java).setAction(NoticeActionReceiver.ACTION_RETRY_TRANSFERS)
                .putExtra(NoticeActionReceiver.EXTRA_TRANSFER_IDS, retry.toTypedArray())
            val pending = PendingIntent.getBroadcast(context, id, intent, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
            builder.addAction(Notification.Action.Builder(null, context.getString(R.string.action_retry), pending).build())
        }
        notice.postedAt = SystemClock.elapsedRealtime()
        AppNotifications.post(context, id, builder.build(), tag = FAILURE_TAG)
    }

    // endregion

    /** Bridgey on Home, where the cards are. Its own request code: an Intent's extras are shared by every PendingIntent equal to it. */
    private fun openHome(requestCode: Int): PendingIntent = PendingIntent.getActivity(
        context,
        requestCode,
        Intent(context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            .putExtra(SettingsDeepLink.EXTRA_SECTION, SettingsDeepLink.HOME),
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )

    private companion object {
        const val PAIRING_CHANNEL_ID = "bridgey_pairing_requests_v1"
        const val PAIRING_REQUEST_ID = 42_475
        const val PAIRING_CODE_ID = 42_476
        const val PAIRING_TIMEOUT_MS = 5 * 60_000L
        const val FAILURE_CHANNEL_ID = "bridgey_failed_transfers_v1"
        const val FAILURE_TAG = "bridgey.transfer.failed"
        const val FAILURE_REQUEST = 42_477
    }
}

/** "Bridgey is off", left behind by Turn off: the way back on. Swiped away, it stays away. */
internal object OffNotice {
    private const val NOTIFICATION_ID = 42_460

    fun show(context: Context) {
        val open = PendingIntent.getActivity(
            context, NOTIFICATION_ID, Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val turnOn = PendingIntent.getBroadcast(
            context, NOTIFICATION_ID, Intent(context, NoticeActionReceiver::class.java).setAction(NoticeActionReceiver.ACTION_TURN_ON),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val notification = Notification.Builder(context, BridgeyConnectionService.CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_bridgey_notification)
            .setContentTitle(context.getString(R.string.notice_off_title))
            .setContentText(context.getString(R.string.notice_off_text))
            .setContentIntent(open)
            .setAutoCancel(true)
            .addAction(Notification.Action.Builder(null, context.getString(R.string.notice_turn_on), turnOn).build())
            .build()
        // The process ends a moment from now, so this one cannot wait its turn.
        AppNotifications.post(context, NOTIFICATION_ID, notification, urgency = NotificationUrgency.IMMEDIATE)
    }

    fun cancel(context: Context) = AppNotifications.cancel(context, NOTIFICATION_ID)
}

/** Buttons on Bridgey's own notifications that open no screen. Not exported: only Bridgey's PendingIntents reach it. */
class NoticeActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val app = context.applicationContext as? BridgeyApplication ?: return
        if (!app.isPrimaryUser) return
        when (intent.action) {
            ACTION_COPY_LINK -> copyLink(app, intent.dataString?.let(::validatedWebLink) ?: return)
            ACTION_COPY_CODE -> {
                copyCode(app, intent.getStringExtra(EXTRA_CODE) ?: return)
                dev.bridgey.android.codes.CodeCopyNotifier.dismiss(app, intent.getIntExtra(EXTRA_NOTIFICATION_ID, 0))
            }
            ACTION_RETRY_TRANSFERS -> {
                val rows = app.pairing.fileTransfers.value
                val ids = intent.getStringArrayExtra(EXTRA_TRANSFER_IDS).orEmpty().filter { rows[it]?.active == false }
                // Android ended Bridgey since: what it was sending is no longer known.
                if (ids.isEmpty()) Toast.makeText(app, R.string.notice_retry_gone, Toast.LENGTH_LONG).show()
                ids.forEach(app.pairing::retryFileTransfer)
            }
            ACTION_TURN_ON -> {
                app.enableBridgey()
                // Android allows a foreground service from a notification's button; if it does not, the notice stays.
                runCatching { BridgeyConnectionService.start(app) }.onFailure {
                    app.disableBridgey()
                    OffNotice.show(app)
                }
            }
        }
    }

    private fun copyLink(app: BridgeyApplication, url: String) {
        app.pairing.linkCopied(url)
        val copied = runCatching { app.getSystemService(ClipboardManager::class.java).setPrimaryClip(ownCopy(url)) }.isSuccess
        // Android 13 and later show what was copied themselves.
        if (copied && Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) Toast.makeText(app, R.string.notice_link_copied, Toast.LENGTH_SHORT).show()
    }

    /** A one-time code: marked sensitive, so Android hides its preview and Automatic clipboard and the history skip it. */
    private fun copyCode(app: BridgeyApplication, code: String) {
        val copied = runCatching { app.getSystemService(ClipboardManager::class.java).setPrimaryClip(ownCopy(code, sensitive = true)) }.isSuccess
        if (copied && Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) Toast.makeText(app, R.string.codes_here_copied, Toast.LENGTH_SHORT).show()
    }

    companion object {
        const val ACTION_COPY_CODE = "dev.bridgey.android.COPY_CODE"
        const val EXTRA_CODE = "dev.bridgey.android.extra.CODE"
        const val EXTRA_NOTIFICATION_ID = "dev.bridgey.android.extra.NOTIFICATION_ID"
        const val ACTION_COPY_LINK = "dev.bridgey.android.COPY_LINK"
        const val ACTION_RETRY_TRANSFERS = "dev.bridgey.android.RETRY_TRANSFERS"
        const val ACTION_TURN_ON = "dev.bridgey.android.TURN_ON"
        const val EXTRA_TRANSFER_IDS = "dev.bridgey.android.extra.TRANSFER_IDS"
    }
}
