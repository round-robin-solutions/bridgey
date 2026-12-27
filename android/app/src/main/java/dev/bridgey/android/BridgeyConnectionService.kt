package dev.bridgey.android

import android.app.Activity
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ComponentName
import android.content.Intent
import android.os.Bundle
import android.os.IBinder
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

/**
 * The devices Retry in the connection notification tries: while none is connected, every paired one except those the
 * person disconnected here.
 */
internal fun retryableDevices(trusted: List<String>, connected: List<String>, states: Map<String, ReconnectDisplay>): List<String> =
    if (connected.isNotEmpty()) emptyList() else trusted.filter { states[it]?.disconnectedByUser != true }

class BridgeyConnectionService : Service() {
    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private lateinit var notificationManager: NotificationManager
    private var supportedProfile = true
    private var lastStatus = ""
    private var wifiKeeper: WifiKeeper? = null
    private var localClipboardAction: ClipboardContextAction? = null
    private var pendingLocalClipboardAction: PendingIntent? = null
    private var firstInstallTime = 0L
    private var lastUpdateTime = 0L

    override fun onCreate() {
        super.onCreate()
        val bridgey = application as BridgeyApplication
        if (!bridgey.isPrimaryUser || !bridgey.isBridgeyEnabled) {
            supportedProfile = false
            stopSelf()
            return
        }
        notificationManager = getSystemService(NotificationManager::class.java)
        notificationManager.createNotificationChannel(
            NotificationChannel(CHANNEL_ID, getString(R.string.channel_connection), NotificationManager.IMPORTANCE_LOW).apply {
                description = getString(R.string.channel_connection_detail)
                setSound(null, null)
                enableVibration(false)
            },
        )
        notificationManager.createNotificationChannel(
            NotificationChannel(TRANSFER_CHANNEL_ID, getString(R.string.channel_transfers), NotificationManager.IMPORTANCE_LOW).apply {
                description = getString(R.string.channel_transfers_detail)
                setSound(null, null)
                enableVibration(false)
            },
        )
        notificationManager.createNotificationChannel(
            NotificationChannel(FIND_CHANNEL_ID, getString(R.string.channel_find), NotificationManager.IMPORTANCE_HIGH).apply {
                description = getString(R.string.channel_find_detail)
                setSound(null, null)
                enableVibration(false)
            },
        )
        lastStatus = getString(R.string.service_status_waiting)
        runCatching { packageManager.getPackageInfo(packageName, 0) }.onSuccess {
            firstInstallTime = it.firstInstallTime
            lastUpdateTime = it.lastUpdateTime
        }
        AppNotifications.startForeground(this, NOTIFICATION_ID, buildNotification(lastStatus))
        running = true
        // After startForeground: Android refuses to delete a channel a foreground service still shows on.
        runCatching { notificationManager.deleteNotificationChannel(OLD_CHANNEL_ID) }
        // Just after a fresh install the clipboard controls are standard actions (FRESH_INSTALL_STANDARD_MS); the
        // full-width buttons return when that time is up.
        if (!customNotificationLayoutsAllowed(System.currentTimeMillis(), firstInstallTime, lastUpdateTime)) {
            val wait = firstInstallTime + FRESH_INSTALL_STANDARD_MS - System.currentTimeMillis()
            serviceScope.launch {
                delay(wait.coerceIn(0, FRESH_INSTALL_STANDARD_MS) + 1_000)
                refreshNotification()
            }
        }
        serviceScope.launch {
            val pairing = (application as BridgeyApplication).pairing
            combine(pairing.connections, pairing.pairingFlow) { connections, flow ->
                connectionStatus(connections, flow) { id, args -> getString(id, *args.toTypedArray()) } to (flow is PairingState.Verification)
            }
                .distinctUntilChanged()
                .collect { (status, confirming) ->
                    lastStatus = status
                    if (confirming) swiped = false
                    // "Confirm the code" while pairing is a prompt: it does not wait behind status updates.
                    refreshNotification(if (confirming) NotificationUrgency.IMMEDIATE else NotificationUrgency.NORMAL)
                }
        }
        // Each of these re-posted the connection notification on every change, up to five posts for one event; they
        // now ask the throttle, which posts the latest state once.
        serviceScope.launch { bridgey.pairing.fileTransferActive.collect { refreshNotification() } }
        serviceScope.launch { bridgey.settings.state.collect { refreshNotification() } }
        serviceScope.launch {
            var connected = emptySet<String>()
            bridgey.pairing.connections.collect { connections ->
                val now = connections.mapTo(HashSet()) { it.deviceId }
                // A swipe holds until a device connects or drops.
                if (now != connected) swiped = false
                connected = now
                refreshNotification()
            }
        }
        // Retry comes and goes with the devices it could reach.
        serviceScope.launch {
            combine(bridgey.pairing.trustedDevices, bridgey.pairing.connections, bridgey.pairing.reconnectStates) { _, _, _ -> retryTargets().isNotEmpty() }
                .distinctUntilChanged()
                .collect { refreshNotification() }
        }
        serviceScope.launch { bridgey.clipboardContext.action.collect { refreshNotification() } }
        serviceScope.launch { bridgey.pairing.fileTransfers.collect(::updateTransferNotifications) }
        FolderNotifier.ensureChannels(this)
        serviceScope.launch { bridgey.pairing.folderQuestions.collect(::updateFolderQuestionNotifications) }
        serviceScope.launch { bridgey.pairing.clipboardInbox.progress.collect(::updatePasteNotifications) }
        serviceScope.launch { bridgey.updater.runPeriodicChecks() }
        // Calls hold Update all devices automatically: looked at every few seconds while connected.
        serviceScope.launch { bridgey.busyMonitor.watchCalls() }
        // Optional background clipboard: run the READ_LOGS source only while it is enabled, automatic
        // clipboard is on, and a device is connected. Stops on disconnect, when off, or when the
        // service stops.
        serviceScope.launch {
            combine(bridgey.settings.state, bridgey.pairing.state) { settings, pairingState ->
                settings.backgroundClipboardEnabled && settings.autoClipboardGlobal && pairingState is PairingState.Connected
            }.distinctUntilChanged().collect { active ->
                if (active) bridgey.backgroundClipboardSource.start() else bridgey.backgroundClipboardSource.stop()
            }
        }
        // Optional Wi-Fi lock (Android 13 and older): held while the service runs and the setting is on.
        val keeper = WifiKeeper(this).also { wifiKeeper = it }
        serviceScope.launch {
            bridgey.settings.state.map { it.keepWifiAwake }.distinctUntilChanged().collect(keeper::set)
        }
        serviceScope.launch {
            bridgey.pairing.phoneRinging.collect { ringing ->
                if (ringing) AppNotifications.post(this@BridgeyConnectionService, FIND_NOTIFICATION_ID, buildFindNotification(), urgency = NotificationUrgency.IMMEDIATE)
                else AppNotifications.cancel(this@BridgeyConnectionService, FIND_NOTIFICATION_ID)
            }
        }
    }

    private val shownTransferNotifications = mutableSetOf<Int>()

    private fun updateTransferNotifications(transfers: Map<String, FileTransferState>) {
        // Queued files get no notification until they start: 50 queued files must not post 50 "Cancel" notifications.
        val active = notifiableTransfers(transfers)
        val activeIds = active.map { transferNotificationId(it.id) }.toSet()
        // A transfer that ended (done, failed or cancelled) loses its notification at once, with any update still
        // waiting for it.
        (shownTransferNotifications - activeIds).forEach { AppNotifications.cancel(this, it) }
        shownTransferNotifications.clear()
        shownTransferNotifications.addAll(activeIds)
        // One update a second per transfer; the throttle keeps the latest and builds only that one.
        active.forEach { transfer ->
            AppNotifications.post(this, transferNotificationId(transfer.id), minIntervalMs = AppNotifications.PROGRESS_INTERVAL_MS) {
                transferNotification(transfer)
            }
        }
    }

    private fun transferNotification(transfer: FileTransferState): android.app.Notification {
        val notificationId = transferNotificationId(transfer.id)
        val cancelTransfer = PendingIntent.getService(
            this,
            notificationId,
            Intent()
                .setComponent(ComponentName(this, BridgeyConnectionService::class.java))
                .setAction(ACTION_CANCEL_TRANSFER)
                .putExtra(EXTRA_TRANSFER_ID, transfer.id),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val folder = transfer.folder
        // One notification per folder: "Photos · 37 of 124 files", Cancel cancels the whole folder.
        val builder = android.app.Notification.Builder(this, TRANSFER_CHANNEL_ID)
            .setSmallIcon(dev.bridgey.android.R.drawable.ic_bridgey_notification)
            .setContentTitle(if (folder != null) FolderNotifier.progressTitle(this, folder) else transfer.name)
            .setContentText(if (folder != null) FolderNotifier.progressText(this, folder) else compactTransferStatus(transfer))
            .setSubText(transfer.progressPercent?.let { "$it%" })
            .setContentIntent(openAppIntent())
            .setOnlyAlertOnce(true)
            .setOngoing(true)
            .setCategory(android.app.Notification.CATEGORY_PROGRESS)
            .addAction(
                android.R.drawable.ic_menu_close_clear_cancel,
                getString(if (folder != null) R.string.action_cancel else R.string.file_notification_cancel),
                cancelTransfer,
            )
        transfer.progressPercent?.let { builder.setProgress(100, it, false) }
            ?: builder.setProgress(0, 0, true)
        return builder.build()
    }

    private val shownFolderQuestions = mutableMapOf<String, dev.bridgey.android.folders.FolderQuestion>()

    /** The phone's folder questions (6.4); a question that is answered, cancelled or timed out loses its notification. */
    private fun updateFolderQuestionNotifications(questions: List<dev.bridgey.android.folders.FolderQuestion>) {
        val current = questions.associateBy { it.folderTransferId }
        (shownFolderQuestions.keys - current.keys).forEach { AppNotifications.cancel(this, FolderNotifier.questionNotificationId(it)) }
        shownFolderQuestions.keys.retainAll(current.keys)
        current.values.forEach { question ->
            if (shownFolderQuestions[question.folderTransferId] == question) return@forEach
            shownFolderQuestions[question.folderTransferId] = question
            val notification = FolderNotifier.question(this, question) { choice ->
                PendingIntent.getService(
                    this,
                    FolderNotifier.questionNotificationId(question.folderTransferId) * 8 + choice.ordinal,
                    Intent()
                        .setComponent(ComponentName(this, BridgeyConnectionService::class.java))
                        .setAction(ACTION_FOLDER_ANSWER)
                        .putExtra(EXTRA_TRANSFER_ID, question.folderTransferId)
                        .putExtra(EXTRA_FOLDER_CHOICE, choice.wire),
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                )
            }
            AppNotifications.post(this, FolderNotifier.questionNotificationId(question.folderTransferId), notification, urgency = NotificationUrgency.IMMEDIATE)
        }
    }

    private val shownPasteNotifications = mutableSetOf<Int>()

    /** A paste waiting on a big item from the Mac shows its progress, with Cancel. */
    private fun updatePasteNotifications(fetches: List<ClipFetchProgress>) {
        val big = fetches.filter { it.size >= PASTE_NOTIFICATION_MIN_BYTES }
        val ids = big.map { transferNotificationId(it.transferId) + 1 }.toSet()
        (shownPasteNotifications - ids).forEach { AppNotifications.cancel(this, it) }
        shownPasteNotifications.clear()
        shownPasteNotifications.addAll(ids)
        big.forEach { fetch ->
            // The last step (all of it here) does not wait behind progress.
            val urgency = if (fetch.received < fetch.size) NotificationUrgency.NORMAL else NotificationUrgency.IMMEDIATE
            AppNotifications.post(this, transferNotificationId(fetch.transferId) + 1, urgency = urgency, minIntervalMs = AppNotifications.PROGRESS_INTERVAL_MS) {
                pasteNotification(fetch)
            }
        }
    }

    private fun pasteNotification(fetch: ClipFetchProgress): android.app.Notification {
        val notificationId = transferNotificationId(fetch.transferId) + 1
        val cancel = PendingIntent.getService(
            this,
            notificationId,
            Intent()
                .setComponent(ComponentName(this, BridgeyConnectionService::class.java))
                .setAction(ACTION_CANCEL_PASTE)
                .putExtra(EXTRA_TRANSFER_ID, fetch.transferId),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val percent = if (fetch.size <= 0) 100 else ((fetch.received * 100) / fetch.size).toInt().coerceIn(0, 100)
        val showName = (application as BridgeyApplication).uiPreferences.showPreviews.value
        return android.app.Notification.Builder(this, TRANSFER_CHANNEL_ID)
            .setSmallIcon(dev.bridgey.android.R.drawable.ic_bridgey_notification)
            .setContentTitle(getString(R.string.paste_progress_title, fetch.peerName))
            .setContentText(
                if (showName) getString(R.string.paste_progress_detail, fetch.name, percent)
                else getString(R.string.paste_progress_detail_unnamed, percent),
            )
            .setOnlyAlertOnce(true)
            .setOngoing(true)
            .setCategory(android.app.Notification.CATEGORY_PROGRESS)
            .setProgress(100, percent, false)
            .setContentIntent(openAppIntent())
            .addAction(android.R.drawable.ic_menu_close_clear_cancel, getString(R.string.action_cancel), cancel)
            .build()
    }

    private fun compactTransferStatus(transfer: FileTransferState): String {
        val detail = transfer.status.substringAfter(": ", transfer.status)
        return detail
            .replace(Regex("^(Sending|Receiving)\\s+${Regex.escape(transfer.name)}:?\\s*"), "")
            .ifBlank { getString(if (transfer.progressPercent == null) R.string.file_status_preparing else R.string.file_status_transferring) }
    }

    private fun transferNotificationId(transferId: String) = 50_000 + (transferId.hashCode() and 0x0fff)

    /** The person swiped the connection notification away (Android 14 and later); the service itself keeps running. */
    private var swiped = false

    /** Retry was just tapped: the notification says Bridgey is looking. */
    private var searching: Job? = null

    /** The devices Retry would try now. */
    private fun retryTargets(): List<String> {
        val pairing = (application as BridgeyApplication).pairing
        return retryableDevices(pairing.trustedDevices.value.map { it.id }, pairing.connections.value.map { it.deviceId }, pairing.reconnectStates.value)
    }

    private fun retryConnections() {
        val pairing = (application as BridgeyApplication).pairing
        retryTargets().forEach(pairing::retryNow)
        searching?.cancel()
        searching = serviceScope.launch {
            delay(SEARCHING_SHOWN_MS)
            searching = null
            refreshNotification()
        }
        refreshNotification(NotificationUrgency.IMMEDIATE)
    }

    /** Posts the connection notification's latest state through the throttle, built when it goes out. */
    private fun refreshNotification(urgency: NotificationUrgency = NotificationUrgency.NORMAL) {
        if (swiped) return
        AppNotifications.post(this, NOTIFICATION_ID, urgency = urgency) { buildNotification(lastStatus) }
    }

    private fun openAppIntent(): PendingIntent = PendingIntent.getActivity(
        this,
        0,
        Intent()
            .setComponent(ComponentName(this, MainActivity::class.java))
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP),
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )

    private fun buildNotification(currentStatus: String): android.app.Notification {
        val retry = retryTargets().isNotEmpty()
        val status = if (retry && searching != null) getString(R.string.rediscover_looking) else currentStatus
        val captureIntent = Intent()
            .setComponent(ComponentName(this, ClipboardCaptureActivity::class.java)).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or
                Intent.FLAG_ACTIVITY_NEW_DOCUMENT or
                Intent.FLAG_ACTIVITY_MULTIPLE_TASK or
                Intent.FLAG_ACTIVITY_NO_ANIMATION
        }
        val pendingCapture = PendingIntent.getActivity(
            this,
            1,
            captureIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val swipedAway = PendingIntent.getService(
            this,
            3,
            Intent()
                .setComponent(ComponentName(this, BridgeyConnectionService::class.java))
                .setAction(ACTION_SWIPED_AWAY),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val turnOff = PendingIntent.getService(
            this,
            4,
            Intent()
                .setComponent(ComponentName(this, BridgeyConnectionService::class.java))
                .setAction(ACTION_TURN_OFF),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val notification = android.app.Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(dev.bridgey.android.R.drawable.ic_bridgey_notification)
            .setContentTitle(getString(R.string.brand_name))
            .setContentText(status)
            .setCategory(android.app.Notification.CATEGORY_SERVICE)
            .setVisibility(android.app.Notification.VISIBILITY_PUBLIC)
            .setOnlyAlertOnce(true)
            .setContentIntent(openAppIntent())
            .setDeleteIntent(swipedAway)
            .setAutoCancel(false)
            .setOngoing(true)
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.S) {
            notification.setForegroundServiceBehavior(android.app.Notification.FOREGROUND_SERVICE_IMMEDIATE)
        }
        val pairing = (application as BridgeyApplication).pairing
        if (pairing.copiedItemTarget() != null) {
            val action = (application as BridgeyApplication).clipboardContext.action.value
            val pendingLocal = localClipboardPendingIntent(action, captureIntent)
            notification.clipboardControls(
                this, status, pendingCapture, pendingLocal, action?.kind,
                customLayouts = customNotificationLayoutsAllowed(System.currentTimeMillis(), firstInstallTime, lastUpdateTime),
            )
        } else localClipboardPendingIntent(null, captureIntent)
        if (retry) {
            val pendingRetry = PendingIntent.getService(
                this,
                7,
                Intent()
                    .setComponent(ComponentName(this, BridgeyConnectionService::class.java))
                    .setAction(ACTION_RETRY),
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            notification.addAction(android.R.drawable.ic_popup_sync, getString(R.string.action_retry_now), pendingRetry)
        }
        return notification
            .addAction(android.R.drawable.ic_menu_close_clear_cancel, getString(R.string.notification_turn_off), turnOff)
            .build()
    }

    private fun localClipboardPendingIntent(action: ClipboardContextAction?, capture: Intent): PendingIntent? {
        if (action == localClipboardAction) return pendingLocalClipboardAction
        pendingLocalClipboardAction?.cancel()
        localClipboardAction = action
        pendingLocalClipboardAction = action?.let {
            val open = Intent(capture)
                .setAction(ClipboardCaptureActivity.ACTION_OPEN_CONTEXT)
                .putExtra(ClipboardCaptureActivity.EXTRA_CONTEXT_KIND, it.kind.name)
                .putExtra(ClipboardCaptureActivity.EXTRA_CONTEXT_FINGERPRINT, it.fingerprint)
            PendingIntent.getActivity(this, 6, open, PendingIntent.FLAG_CANCEL_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        }
        return pendingLocalClipboardAction
    }

    private fun buildFindNotification(): android.app.Notification {
        val stop = PendingIntent.getService(
            this,
            5,
            Intent()
                .setComponent(ComponentName(this, BridgeyConnectionService::class.java))
                .setAction(ACTION_STOP_FINDING),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        return android.app.Notification.Builder(this, FIND_CHANNEL_ID)
            .setSmallIcon(dev.bridgey.android.R.drawable.ic_bridgey_notification)
            .setContentTitle(
                (application as BridgeyApplication).pairing.phoneRingingName?.let { getString(R.string.notice_find_title, it) }
                    ?: getString(R.string.find_notification_title),
            )
            .setContentText(getString(R.string.notice_find_text))
            .setContentIntent(stop)
            .setCategory(android.app.Notification.CATEGORY_ALARM)
            .setVisibility(android.app.Notification.VISIBILITY_PUBLIC)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .addAction(android.R.drawable.ic_menu_close_clear_cancel, getString(R.string.action_stop), stop)
            .build()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (!supportedProfile) return START_NOT_STICKY
        if (intent?.action == ACTION_TURN_OFF) {
            (application as BridgeyApplication).disableBridgey()
            // No waiting update may bring the notification back after the process ends.
            running = false
            AppNotifications.stopForeground(this, NOTIFICATION_ID)
            OffNotice.show(this)
            stopSelf()
            Handler(Looper.getMainLooper()).postDelayed({
                android.os.Process.killProcess(android.os.Process.myPid())
            }, 250)
            return START_NOT_STICKY
        }
        if (intent?.action == ACTION_CANCEL_TRANSFER) {
            val transferId = intent.getStringExtra(EXTRA_TRANSFER_ID)
            if (transferId != null) (application as BridgeyApplication).pairing.cancelFileTransfer(transferId)
            else (application as BridgeyApplication).pairing.cancelFileTransfer()
            updateTransferNotifications((application as BridgeyApplication).pairing.fileTransfers.value)
            refreshNotification()
            return START_STICKY
        }
        if (intent?.action == ACTION_FOLDER_ANSWER) {
            val id = intent.getStringExtra(EXTRA_TRANSFER_ID)
            val choice = dev.bridgey.android.folders.ConflictChoice.fromWire(intent.getStringExtra(EXTRA_FOLDER_CHOICE))
            if (id != null && choice != null) (application as BridgeyApplication).pairing.answerFolderConflict(id, choice)
            return START_STICKY
        }
        if (intent?.action == ACTION_CANCEL_PASTE) {
            intent.getStringExtra(EXTRA_TRANSFER_ID)?.let((application as BridgeyApplication).pairing.clipboardInbox::cancel)
            return START_STICKY
        }
        if (intent?.action == ACTION_STOP_FINDING) {
            (application as BridgeyApplication).pairing.stopFinding()
            AppNotifications.cancel(this, FIND_NOTIFICATION_ID)
            return START_STICKY
        }
        if (intent?.action == ACTION_SWIPED_AWAY) {
            swiped = true
            // With any update still waiting, which would bring it straight back.
            AppNotifications.cancel(this, NOTIFICATION_ID)
            return START_STICKY
        }
        if (intent?.action == ACTION_RETRY) {
            retryConnections()
            return START_STICKY
        }
        // Every startForegroundService has to be answered with startForeground, so this one shows even after a swipe;
        // [start] does not ask again while the service runs.
        swiped = false
        AppNotifications.startForeground(this, NOTIFICATION_ID, buildNotification(lastStatus))
        return START_STICKY
    }
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        running = false
        serviceScope.cancel()
        if (supportedProfile) {
            // The service's own notifications go with it, with any update still waiting: a progress notification
            // whose Cancel reaches a stopped service would otherwise stay up.
            (shownTransferNotifications + shownPasteNotifications + NOTIFICATION_ID).forEach { AppNotifications.cancel(this, it) }
        }
        wifiKeeper?.set(false)
        pendingLocalClipboardAction?.cancel()
        pendingLocalClipboardAction = null
        if (supportedProfile) (application as BridgeyApplication).clipboardContext.clear()
        if (supportedProfile) runCatching { (application as BridgeyApplication).backgroundClipboardSource.stop() }
        super.onDestroy()
    }

    companion object {
        /** Low: it is always there, so it sits below real alerts. A channel's importance cannot be changed, only replaced. */
        internal const val CHANNEL_ID = "bridgey_connection_v3"
        private const val OLD_CHANNEL_ID = "bridgey_clipboard_v2"
        private const val SEARCHING_SHOWN_MS = 6_000L

        @Volatile private var running = false

        /** Starts the service unless it runs already: asking again would bring back a notification that was swiped away. */
        fun start(context: android.content.Context) {
            if (!running) context.startForegroundService(Intent(context, BridgeyConnectionService::class.java))
        }

        private const val NOTIFICATION_ID = 42_458
        internal const val TRANSFER_CHANNEL_ID = "bridgey_file_transfers_v1"
        private const val FIND_CHANNEL_ID = "bridgey_find_device_v1"
        private const val FIND_NOTIFICATION_ID = 42_459
        private const val ACTION_SWIPED_AWAY = "dev.bridgey.android.NOTIFICATION_SWIPED_AWAY"
        private const val ACTION_RETRY = "dev.bridgey.android.RETRY_CONNECTIONS"
        const val ACTION_TURN_OFF = "dev.bridgey.android.TURN_OFF"
        private const val ACTION_CANCEL_TRANSFER = "dev.bridgey.android.CANCEL_TRANSFER"
        private const val ACTION_STOP_FINDING = "dev.bridgey.android.STOP_FINDING"
        private const val ACTION_CANCEL_PASTE = "dev.bridgey.android.CANCEL_PASTE"
        private const val PASTE_NOTIFICATION_MIN_BYTES = 1_000_000L
        private const val EXTRA_TRANSFER_ID = "dev.bridgey.android.extra.TRANSFER_ID"
        private const val ACTION_FOLDER_ANSWER = "dev.bridgey.android.FOLDER_ANSWER"
        private const val EXTRA_FOLDER_CHOICE = "dev.bridgey.android.extra.FOLDER_CHOICE"
    }
}

class ClipboardCaptureActivity : Activity() {
    /** onResume runs again when the photo access dialog closes: send once. */
    private var started = false

    /** The clip read before asking for photo access, sent once the answer is in. */
    private var waitingForPhotos: Pair<LocalClip?, Long>? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.clipboard_capture)
        findViewById<android.view.View>(R.id.clipboard_capture_focus).requestFocus()
        window.setDimAmount(0f)
    }

    companion object {
        /** Set by the optional background clipboard source to auto-send silently (no toasts). */
        const val EXTRA_AUTOMATIC = "dev.bridgey.android.extra.AUTOMATIC"

        /** Device Controls and widgets: send to this device instead of the one in use. */
        const val EXTRA_DEVICE_ID = "dev.bridgey.android.extra.DEVICE_ID"
        internal const val ACTION_OPEN_CONTEXT = "dev.bridgey.android.OPEN_CLIPBOARD_CONTEXT"
        internal const val EXTRA_CONTEXT_KIND = "dev.bridgey.android.extra.CONTEXT_KIND"
        internal const val EXTRA_CONTEXT_FINGERPRINT = "dev.bridgey.android.extra.CONTEXT_FINGERPRINT"
        private const val REQUEST_PHOTOS = 7_301
    }

    private var gate: FocusGatedRun? = null

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        gate?.onWindowFocusChanged(hasFocus)
    }

    override fun onDestroy() {
        gate?.cancel()
        super.onDestroy()
    }

    override fun onResume() {
        super.onResume()
        if (started) return
        started = true
        // Clipboard access is allowed only to the app with input focus. From the Quick Settings tile
        // the shade is still collapsing after onResume, so wait for window focus.
        gate = FocusGatedRun(Handler(Looper.getMainLooper()), onTimeout = ::withoutFocus) {
            val app = application as BridgeyApplication
            val pairing = app.pairing
            if (intent?.action == ACTION_OPEN_CONTEXT) {
                openClipboardContext(app)
                close()
                return@FocusGatedRun
            }
            // Background trigger (optional READ_LOGS source): auto-send silently through the same
            // path as a copy made while Bridgey is open, with the same skip rules.
            if (intent?.getBooleanExtra(EXTRA_AUTOMATIC, false) == true) {
                pairing.autoSendClip(pairing.readClipForAutomaticSend())
                close()
                return@FocusGatedRun
            }
            val clip = pairing.readClipForManualSend(sendTo())
            val timestamp = clipTimeForScreenshot(clip, readClipTimestamp(this))
            if (photoAccessNeeded()) {
                // Send a fresh screenshot is on (the default) and has never had photo access: ask once,
                // on this tap, then send.
                waitingForPhotos = clip to timestamp
                requestPermissions(PhotoPermissions.request, REQUEST_PHOTOS)
                return@FocusGatedRun
            }
            send(clip, timestamp)
        }.also { it.arm() }
        // Focus may already be here by the time onResume runs.
        if (hasWindowFocus()) gate?.onWindowFocusChanged(true)
    }

    /** The device this tap sends to: the one it names, else the computer in use. */
    private fun sendTo(): String? = (application as BridgeyApplication).pairing.copiedItemTarget(intent?.getStringExtra(EXTRA_DEVICE_ID)?.takeIf { it.isNotBlank() })

    /** Android never let this window read the clipboard. Send nothing: what it says now is not what was copied. */
    private fun withoutFocus() {
        val app = application as BridgeyApplication
        when {
            // Its own check refuses without focus, and says so.
            intent?.action == ACTION_OPEN_CONTEXT -> openClipboardContext(app)
            intent?.getBooleanExtra(EXTRA_AUTOMATIC, false) == true -> Unit
            else -> {
                app.pairing.diagnosticsNoClipboardFocus()
                Toast.makeText(applicationContext, R.string.ux_share_clipboard_unread, Toast.LENGTH_LONG).show()
                startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            }
        }
        close()
    }

    private fun openClipboardContext(app: BridgeyApplication) {
        val kind = intent?.getStringExtra(EXTRA_CONTEXT_KIND)?.let { value ->
            ClipboardContextKind.entries.firstOrNull { it.name == value }
        }
        val fingerprint = intent?.getStringExtra(EXTRA_CONTEXT_FINGERPRINT)
        // The fallback focus timer must not turn a background clipboard denial into an action.
        val expected = if (kind != null && fingerprint != null) ClipboardContextAction(kind, fingerprint) else null
        // User initiated local intent only. Call uses the dialler; this path never sends to a peer,
        // asks for screenshot access, places a call, or sends an email automatically.
        when (executeClipboardContext(app.clipboardContext, expected, hasWindowFocus(), app.isBridgeyEnabled,
            read = { readClipboardContext(this) }, open = ::startActivity)) {
            ClipboardContextOpenResult.OPENED -> Unit
            ClipboardContextOpenResult.CHANGED -> Toast.makeText(this, R.string.clipboard_action_changed, Toast.LENGTH_LONG).show()
            ClipboardContextOpenResult.NO_HANDLER -> Toast.makeText(this, R.string.clipboard_action_no_app, Toast.LENGTH_LONG).show()
        }
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode != REQUEST_PHOTOS) return
        val (clip, timestamp) = waitingForPhotos ?: return close()
        waitingForPhotos = null
        when (PhotoPermissions.access(this)) {
            PhotoAccess.FULL -> Unit
            PhotoAccess.PARTIAL -> turnScreenshotsOff(R.string.screenshot_off_partial)
            PhotoAccess.NONE -> turnScreenshotsOff(R.string.screenshot_off_denied)
        }
        send(clip, timestamp)
    }

    /** True when photo access should be asked for now. Selected photos only cannot see new screenshots: the setting goes off. */
    private fun photoAccessNeeded(): Boolean {
        val app = application as BridgeyApplication
        if (!app.settings.state.value.screenshotSendEnabled || !app.pairing.clipboardOffersAvailable(sendTo())) return false
        return when (PhotoPermissions.access(this)) {
            PhotoAccess.FULL -> false
            PhotoAccess.PARTIAL -> {
                turnScreenshotsOff(R.string.screenshot_off_partial)
                false
            }
            PhotoAccess.NONE -> true
        }
    }

    private fun turnScreenshotsOff(reason: Int) {
        (application as BridgeyApplication).settings.setScreenshotSendEnabled(false)
        Toast.makeText(applicationContext, reason, Toast.LENGTH_LONG).show()
    }

    private fun send(clip: LocalClip?, timestamp: Long) {
        val pairing = (application as BridgeyApplication).pairing
        val appContext = applicationContext
        val main = Handler(Looper.getMainLooper())
        val deviceId = sendTo()
        pairing.sendCopiedItem(timestamp, deviceId = deviceId, sendClipboard = { sendClipboard(appContext, pairing, clip, deviceId) }) { result, peerName ->
            main.post {
                val message = if (result == ClipboardSendResult.DELIVERED) {
                    appContext.getString(R.string.screenshot_sent, peerName)
                } else {
                    sendResultMessage(appContext, result, peerName)
                }
                Toast.makeText(appContext, message, Toast.LENGTH_SHORT).show()
            }
        }
        close()
    }

    private fun sendClipboard(appContext: android.content.Context, pairing: PairingCoordinator, clip: LocalClip?, deviceId: String?) {
        if (clip == null || clip == LocalClip.Own) {
            Toast.makeText(
                appContext,
                appContext.getString(if (clip == null) R.string.clip_status_empty else R.string.clip_status_own),
                Toast.LENGTH_SHORT,
            ).show()
            return
        }
        val peerName = if (deviceId == null) (pairing.state.value as? PairingState.Connected)?.peerName
        else pairing.connections.value.firstOrNull { it.deviceId == deviceId }?.peerName
        pairing.sendClip(clip, deviceId) { result ->
            Handler(Looper.getMainLooper()).post {
                Toast.makeText(appContext, sendResultMessage(appContext, result, peerName), Toast.LENGTH_SHORT).show()
            }
        }
    }

    private fun sendResultMessage(context: android.content.Context, result: ClipboardSendResult, peerName: String?): String = when (result) {
        ClipboardSendResult.DELIVERED -> context.getString(R.string.notice_clip_sent, peerName ?: context.getString(R.string.share_device))
        ClipboardSendResult.EMPTY -> context.getString(R.string.clip_status_empty)
        ClipboardSendResult.DISABLED -> context.getString(R.string.clip_status_off_somewhere)
        ClipboardSendResult.NOT_CONNECTED -> context.getString(R.string.clip_status_clipboard_not_sent)
        ClipboardSendResult.CONNECTION_LOST -> context.getString(R.string.clip_status_connection_lost)
        ClipboardSendResult.NO_ACKNOWLEDGEMENT ->
            peerName?.let { context.getString(R.string.clip_status_mac_no_ack, it) } ?: context.getString(R.string.status_no_ack)
        ClipboardSendResult.TOO_LARGE -> context.getString(R.string.clip_status_too_large_short)
    }

    private fun close() {
        if (isFinishing) return
        finishAndRemoveTask()
        @Suppress("DEPRECATION")
        overridePendingTransition(0, 0)
    }
}
