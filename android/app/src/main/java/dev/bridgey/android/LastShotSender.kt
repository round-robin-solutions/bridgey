package dev.bridgey.android

import android.content.Context
import android.net.Uri
import android.widget.Toast
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** How the last screenshot or recording goes to a device. */
internal enum class ShotRoute { IMAGE, FILE }

/** A screenshot goes as an image to paste where the device takes one, else as a file; a recording always as a file. */
internal fun shotRoute(kind: ShotKind, takesImages: Boolean, takesFiles: Boolean): ShotRoute? = when {
    kind == ShotKind.SCREENSHOT && takesImages -> ShotRoute.IMAGE
    takesFiles -> ShotRoute.FILE
    else -> null
}

/** What [LastShotSender] needs of the connection: [PairingCoordinator] in the app, a fake in tests. */
internal interface ShotLink {
    /** Where Send copied item goes too: a computer, never a server. */
    fun target(): String?
    fun name(deviceId: String): String?
    fun takesImages(deviceId: String): Boolean
    fun takesFiles(deviceId: String): Boolean
    fun sendImage(clip: LocalClip, deviceId: String, onResult: (ClipboardSendResult) -> Unit)

    /** An ordinary file transfer, with its progress, resume and retry. False when the device has just gone. */
    fun sendFile(uri: Uri, deviceId: String): Boolean
}

internal class PairingShotLink(private val pairing: PairingCoordinator) : ShotLink {
    override fun target() = pairing.copiedItemTarget()
    override fun name(deviceId: String) = pairing.connections.value.firstOrNull { it.deviceId == deviceId }?.peerName
    override fun takesImages(deviceId: String) = pairing.clipboardOffersAvailable(deviceId)
    override fun takesFiles(deviceId: String) = pairing.isFeatureAvailable(BridgeyFeature.FILES, deviceId)
    override fun sendImage(clip: LocalClip, deviceId: String, onResult: (ClipboardSendResult) -> Unit) = pairing.sendClip(clip, deviceId, onResult = onResult)
    override fun sendFile(uri: Uri, deviceId: String): Boolean {
        val session = pairing.shareSessionId(deviceId) ?: return false
        return pairing.sendSharedFiles(listOf(uri), deviceId, session) {}
    }
}

/**
 * Sends the newest screenshot or screen recording to the computer in use, and says what went where. It outlives the
 * window that asked for photo access ([LastShotActivity]). [scope] runs on the main thread.
 */
internal class LastShotSender(
    private val context: Context,
    private val link: ShotLink,
    private val scope: CoroutineScope,
    private val finder: LastShotFinder = LastShotFinder(MediaStoreShotSource(context.contentResolver)),
    private val say: (String) -> Unit = { Toast.makeText(context, it, Toast.LENGTH_LONG).show() },
) {
    private var search: Job? = null

    fun send() {
        val target = link.target() ?: return say(context.getString(R.string.ux_shot_no_computer))
        // A second tap while a recording is being saved starts the wait again; it does not send twice.
        search?.cancel()
        search = scope.launch {
            val pick = withContext(Dispatchers.IO) {
                finder.find { kind ->
                    // A second is not worth a word; ten are.
                    if (kind == ShotKind.RECORDING) scope.launch { say(context.getString(R.string.ux_shot_waiting)) }
                }
            }
            when (pick) {
                ShotPick.None -> say(context.getString(R.string.ux_shot_none))
                is ShotPick.Writing -> say(
                    context.getString(if (pick.row.kind == ShotKind.RECORDING) R.string.ux_shot_unfinished_recording else R.string.ux_shot_unfinished_screenshot),
                )
                is ShotPick.Ready -> send(pick.row, target)
            }
        }
    }

    private fun send(row: ShotRow, target: String) {
        val name = link.name(target) ?: return say(context.getString(R.string.ux_shot_no_computer))
        when (shotRoute(row.kind, link.takesImages(target), link.takesFiles(target))) {
            ShotRoute.IMAGE -> link.sendImage(row.asClip(), target) { result ->
                // It may come on any thread.
                scope.launch { say(imageResult(result, name)) }
            }
            ShotRoute.FILE -> say(
                when {
                    !link.sendFile(row.uri(), target) -> context.getString(R.string.ux_shot_no_computer)
                    row.kind == ShotKind.RECORDING -> context.getString(R.string.ux_shot_sending_recording, name)
                    else -> context.getString(R.string.ux_shot_sending_screenshot, name)
                },
            )
            null -> say(context.getString(R.string.file_status_off_somewhere))
        }
    }

    private fun imageResult(result: ClipboardSendResult, name: String): String = when (result) {
        ClipboardSendResult.DELIVERED -> context.getString(R.string.ux_shot_sent_screenshot, name)
        ClipboardSendResult.NO_ACKNOWLEDGEMENT -> context.getString(R.string.clip_status_mac_no_ack, name)
        else -> context.getString(R.string.ux_shot_failed_screenshot, name)
    }
}
