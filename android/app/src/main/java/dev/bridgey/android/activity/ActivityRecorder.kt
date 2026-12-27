package dev.bridgey.android.activity

import dev.bridgey.android.FileTransferState
import dev.bridgey.android.TransferEnd
import dev.bridgey.android.TransferKind
import dev.bridgey.android.folders.ConflictChoice
import dev.bridgey.android.folders.FolderCodes
import dev.bridgey.android.folders.FolderEnd
import dev.bridgey.android.PairingCoordinator
import dev.bridgey.android.PairingState
import dev.bridgey.android.PeerActivity
import dev.bridgey.android.PeerEvent
import dev.bridgey.android.ClipboardSendResult
import dev.bridgey.android.routing.NotificationRecipient
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

/** How a finished transfer ends up in the stream. */
enum class TransferOutcome { SENT, RECEIVED, FAILED }

/**
 * Maps a file transfer's final state to a stream event, or null while it runs, when the user cancelled it, or
 * when it can be retried (then its card with Retry is the record). Reads the explicit [FileTransferState.outcome];
 * folders go through [folderRecord].
 */
fun transferOutcome(transfer: FileTransferState): TransferOutcome? {
    if (transfer.active || transfer.kind == TransferKind.FOLDER) return null
    return when (transfer.outcome) {
        TransferEnd.SENT -> TransferOutcome.SENT
        TransferEnd.RECEIVED -> TransferOutcome.RECEIVED
        TransferEnd.CANCELLED, TransferEnd.INTERRUPTED -> null
        TransferEnd.FAILED, null -> if (transfer.retryable) null else TransferOutcome.FAILED
    }
}

/** A finished folder as a stream item. */
data class FolderRecord(val kind: ActivityKind, val fileCount: Int, val bytes: Long, val destination: String?, val detail: String?)

/**
 * The stream item for a folder that ended, or null: while it runs, while it can resume, and when it ended
 * before anything was written for a reason the person chose (their own Cancel, or the Mac's).
 */
fun folderRecord(transfer: FileTransferState): FolderRecord? {
    if (transfer.kind != TransferKind.FOLDER || transfer.active) return null
    val folder = transfer.folder ?: return null
    val tokens = ArrayList<Pair<String, Int?>>()
    when (folder.choice) {
        ConflictChoice.MERGE -> tokens += FolderDetail.MERGED to folder.renamedFiles
        ConflictChoice.REPLACE -> tokens += FolderDetail.REPLACED to folder.replacedFiles
        ConflictChoice.NEW_FOLDER -> tokens += FolderDetail.SAVED_AS_COPY to null
        else -> Unit
    }
    val skipped = folder.skipped
    if (skipped.links > 0) tokens += FolderDetail.LINKS to skipped.links
    if (skipped.hidden > 0) tokens += FolderDetail.HIDDEN to skipped.hidden
    if (skipped.system > 0) tokens += FolderDetail.SYSTEM to skipped.system
    val others = skipped.total - skipped.links - skipped.hidden - skipped.system
    if (others > 0) tokens += FolderDetail.OTHER_SKIPPED to others
    if (folder.emptyFoldersSkipped > 0) tokens += FolderDetail.EMPTY_SKIPPED to folder.emptyFoldersSkipped
    if (folder.failedCount > 0) tokens += FolderDetail.FAILED to folder.failedCount
    fun reason(): String = when (folder.endCode) {
        FolderCodes.PLACE_UNAVAILABLE, FolderCodes.NOT_FOUND -> FolderDetail.LOST_ACCESS
        FolderCodes.INSUFFICIENT_SPACE -> FolderDetail.NO_SPACE
        FolderCodes.TIMEOUT -> FolderDetail.TIMEOUT
        else -> FolderDetail.CANCELLED
    }
    val kind = when (folder.end) {
        FolderEnd.COMPLETE -> if (folder.outgoing) ActivityKind.FOLDER_SENT else ActivityKind.FOLDER_RECEIVED
        FolderEnd.INCOMPLETE -> {
            if (folder.endCode != FolderCodes.TOO_MANY_FAILURES) tokens += reason() to null
            ActivityKind.FOLDER_INCOMPLETE
        }
        FolderEnd.TIMED_OUT -> {
            tokens += FolderDetail.TIMEOUT to null
            ActivityKind.FOLDER_INCOMPLETE
        }
        FolderEnd.CANCELLED -> {
            val code = reason()
            if (code == FolderDetail.CANCELLED) return null
            tokens += code to null
            ActivityKind.FOLDER_INCOMPLETE
        }
        FolderEnd.INTERRUPTED -> {
            if (folder.resumable || folder.choice == null) return null
            tokens += FolderDetail.CONNECTION_LOST to null
            ActivityKind.FOLDER_INCOMPLETE
        }
        null -> return null
    }
    return FolderRecord(kind, folder.filesDone, folder.bytesDone, folder.destinationLabel, FolderDetail.encode(tokens))
}

/**
 * Feeds the activity stream by watching the coordinator's existing state flows, plus the
 * coordinator's [PairingCoordinator.activityListener] for events that leave no state behind
 * (clipboard, ping or call from the Mac). Records kinds, device and file names and where a received file was
 * saved; previews, app names, callers and link addresses only while previews are on.
 */
class ActivityRecorder(
    private val log: ActivityLog,
    private val pairing: PairingCoordinator,
    private val scope: CoroutineScope,
    /** Settings > Privacy > Show previews in activity. Off: no preview text, app names or link addresses are kept. */
    private val showPreviews: () -> Boolean = { true },
) {
    private val recordedTransfers = LinkedHashSet<String>()
    private val clipGroups = ClipActivityGroups()

    fun start() {
        // One event at a time: two devices answering together must not both record the copy's item.
        pairing.activityListener = { event -> synchronized(clipGroups) { recordPeerEvent(log, event, showPreviews(), clipGroups) } }
        // Ping sent, Find Mac and Find phone arrive as PeerEvents tagged with their own device.
        // Links name the device they went to or came from, whichever one is selected.
        scope.launch {
            pairing.quickActions.sentLinks.collect { recordLink(log, ActivityKind.LINK_SENT, it.deviceId, it.deviceName, it.url, showPreviews()) }
        }
        scope.launch {
            pairing.quickActions.receivedLinks.collect { recordLink(log, ActivityKind.LINK_RECEIVED, it.deviceId, it.deviceName, it.url, showPreviews()) }
        }
        scope.launch {
            var known = pairing.trustedDeviceIds.value
            pairing.trustedDevices.collect { devices ->
                devices.filter { it.id !in known }.forEach { log.record(ActivityKind.PAIRED, it.id, it.name) }
                known = devices.mapTo(HashSet()) { it.id }
            }
        }
        scope.launch {
            pairing.fileTransfers.collect { transfers ->
                transfers.values.forEach { transfer ->
                    if (transfer.id in recordedTransfers) return@forEach
                    // The transfer's own device, not whichever device is selected now.
                    val ownDevice = transfer.deviceId ?: connected()?.deviceId
                    val ownName = transfer.deviceName.ifBlank { connected()?.peerName.orEmpty() }
                    folderRecord(transfer)?.let { folder ->
                        remember(transfer.id)
                        log.record(
                            folder.kind, ownDevice, ownName, fileName = transfer.name, bytes = folder.bytes,
                            fileCount = folder.fileCount, destination = folder.destination, detail = folder.detail,
                            target = transfer.savedUri?.toString(),
                        )
                        return@forEach
                    }
                    val outcome = transferOutcome(transfer) ?: return@forEach
                    remember(transfer.id)
                    val kind = when (outcome) {
                        TransferOutcome.SENT -> ActivityKind.FILE_SENT
                        TransferOutcome.RECEIVED -> ActivityKind.FILE_RECEIVED
                        TransferOutcome.FAILED -> ActivityKind.FILE_FAILED
                    }
                    log.record(kind, ownDevice, ownName, transfer.name, target = transfer.savedUri?.toString())
                }
            }
        }
    }

    private fun remember(id: String) {
        recordedTransfers += id
        while (recordedTransfers.size > 256) recordedTransfers.remove(recordedTransfers.first())
    }

    /** Called once an alert or call was sent, with the devices that really received it. */
    fun notificationForwarded(recipients: List<NotificationRecipient>, alert: ForwardedAlert) =
        recordNotification(log, recipients, alert, showPreviews())

    private fun connected(): PairingState.Connected? = pairing.state.value as? PairingState.Connected
}

/**
 * Records a coordinator event; clipboard text becomes a preview only when previews are on. With [groups],
 * one copy to several devices is one item, and one clip through several devices is one item.
 */
internal fun recordPeerEvent(log: ActivityLog, event: PeerEvent, previews: Boolean, groups: ClipActivityGroups? = null, now: () -> Long = System::currentTimeMillis) {
    val kind = when (event.activity) {
        PeerActivity.CLIPBOARD_SENT -> ActivityKind.CLIPBOARD_SENT
        PeerActivity.CLIPBOARD_RECEIVED -> ActivityKind.CLIPBOARD_RECEIVED
        PeerActivity.CLIPBOARD_RECEIVE_FAILED -> ActivityKind.CLIPBOARD_RECEIVE_FAILED
        PeerActivity.PING_RECEIVED -> ActivityKind.PING_RECEIVED
        PeerActivity.CALL_STARTED -> ActivityKind.CALL_STARTED
        PeerActivity.WHATSAPP_CALL_STARTED -> ActivityKind.WHATSAPP_CALL_STARTED
        PeerActivity.CALL_WAITING -> ActivityKind.CALL_WAITING
        PeerActivity.PING_SENT -> ActivityKind.PING_SENT
        PeerActivity.FIND_REMOTE_STARTED -> ActivityKind.FIND_MAC
        PeerActivity.FIND_PHONE_STARTED -> ActivityKind.FIND_PHONE
        PeerActivity.CLIP_OFFER_SENT -> ActivityKind.CLIP_OFFER_SENT
        PeerActivity.CLIP_OFFER_RECEIVED -> ActivityKind.CLIP_OFFER_RECEIVED
        PeerActivity.CLIP_PASTED -> ActivityKind.CLIP_PASTED
        PeerActivity.CLIP_PASTE_FAILED -> ActivityKind.CLIP_PASTE_FAILED
    }
    val groupId = event.groupId
    var peers: List<ActivityPeer>? = null
    var arrivalHash: String? = null
    if (groups != null && groupId != null && (kind == ActivityKind.CLIPBOARD_SENT || kind == ActivityKind.CLIP_OFFER_SENT)) {
        val update = groups.answered(groupId, event.groupTargets, event.deviceId, event.deviceName, event.result.peerState()) ?: return
        val itemId = update.itemId
        if (itemId != null) {
            log.updatePeers(itemId, update.peers)
            return
        }
        peers = update.peers
    } else if (event.result != ClipboardSendResult.DELIVERED) {
        // Without a group, only a delivered send is an item.
        return
    } else if (groups != null && (kind == ActivityKind.CLIPBOARD_RECEIVED || kind == ActivityKind.CLIP_OFFER_RECEIVED)) {
        arrivalHash = event.clipHash ?: event.clipboardText?.let(ClipActivityGroups::textHash)
        if (arrivalHash != null) {
            // An earlier item that was cleared or pruned meanwhile no longer counts: this arrival gets its own.
            val update = groups.arrived(arrivalHash, event.deviceId, event.deviceName, now())
            val joined = update?.itemId
            if (update != null && joined != null && log.updatePeers(joined, update.peers)) return
        }
    }
    val id = if (kind.isClipOffer) {
        // Names only with previews on, and never for a clip marked sensitive.
        log.record(
            kind,
            event.deviceId,
            event.deviceName,
            fileName = event.clipName?.takeIf { previews && !event.sensitive && event.clipCount == 1 },
            automatic = event.automatic,
            bytes = event.clipBytes,
            content = event.clipContent,
            itemCount = event.clipCount,
            peers = peers,
        )
    } else {
        log.record(
            kind,
            event.deviceId,
            event.deviceName,
            preview = if (previews) event.clipboardText else null,
            sensitive = event.sensitive,
            automatic = event.automatic,
            peers = peers,
        )
    }
    if (id != null && groupId != null && peers != null) groups?.recorded(groupId, id)
    if (id != null && arrivalHash != null) groups?.rememberArrival(arrivalHash, id, event.deviceId, event.deviceName, now())
}

/** What the timeline may keep about a forwarded alert or call. */
data class ForwardedAlert(
    val appName: String,
    val packageName: String,
    /** Bridgey's hashed ID, never Android's key. */
    val notificationId: String,
    val isCall: Boolean = false,
    val caller: String? = null,
    /** The phone's own dialler, not an app's call. */
    val phoneCall: Boolean = false,
)

/** One item for one alert, however many devices got it. Named after a device that alerted, when one did. */
internal fun recordNotification(log: ActivityLog, recipients: List<NotificationRecipient>, alert: ForwardedAlert, previews: Boolean) {
    val first = recipients.firstOrNull { it.alerted } ?: recipients.firstOrNull() ?: return
    val peers = (listOf(first) + (recipients - first)).map {
        ActivityPeer(it.deviceId, it.deviceName, if (it.alerted) ActivityPeerState.DELIVERED else ActivityPeerState.QUIET)
    }
    if (alert.isCall) {
        log.record(
            ActivityKind.CALL_SHOWN, first.deviceId, first.deviceName, preview = alert.caller.takeIf { previews }, peers = peers,
            packageName = alert.packageName.takeIf { previews && !alert.phoneCall },
            content = if (alert.phoneCall) CALL_FROM_PHONE else CALL_FROM_APP,
        )
    } else {
        log.record(
            ActivityKind.NOTIFICATIONS_SHOWN, first.deviceId, first.deviceName, appName = alert.appName.takeIf { previews }, peers = peers,
            packageName = alert.packageName.takeIf { previews }, notificationIds = listOf(alert.notificationId),
        )
    }
}

/** Link addresses can hold sign-in tokens: kept only with previews on. */
internal fun recordLink(log: ActivityLog, kind: ActivityKind, deviceId: String?, deviceName: String, url: String, previews: Boolean) {
    log.record(kind, deviceId, deviceName, url = url.takeIf { previews })
}
