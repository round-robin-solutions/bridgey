package dev.bridgey.android

import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.core.content.FileProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.bridgey.android.clipboard.ClipEntry
import dev.bridgey.android.clipboard.ClipHistoryStore
import dev.bridgey.android.clipboard.ClipKind
import dev.bridgey.android.ui.CLIP_THUMBNAIL_PIXELS
import dev.bridgey.android.ui.ClipDevice
import dev.bridgey.android.ui.ClipHistorySettingsActions
import dev.bridgey.android.ui.ClipHistorySettingsState
import dev.bridgey.android.ui.ClipboardHistoryActions
import dev.bridgey.android.ui.ClipboardHistoryScreen
import dev.bridgey.android.ui.ClipboardHistoryState
import dev.bridgey.android.ui.link
import java.io.File
import kotlinx.coroutines.launch

/** The Clipboard history screen over the running app: the store, the connected devices, Android's share sheet. */
@Composable
internal fun ClipHistoryRoute(pairing: PairingCoordinator, snackbar: SnackbarHostState, now: Long, onBack: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val store = pairing.clipHistory
    val entries by store.entries.collectAsStateWithLifecycle()
    val paused by store.paused.collectAsStateWithLifecycle()
    val connections by pairing.connections.collectAsStateWithLifecycle()
    LaunchedEffect(store) { store.prune() }

    fun say(text: String) {
        scope.launch {
            snackbar.currentSnackbarData?.dismiss()
            snackbar.showSnackbar(text)
        }
    }

    fun gone() = say(context.getString(R.string.clips_gone))

    ClipboardHistoryScreen(
        state = ClipboardHistoryState(
            entries = entries,
            paused = paused,
            devices = connections.filter { pairing.isFeatureAvailable(BridgeyFeature.CLIPBOARD, it.deviceId) }
                .map { ClipDevice(it.deviceId, it.peerName, images = pairing.clipboardOffersAvailable(it.deviceId)) },
            // The clock ticks every 30 seconds; a clip that came since is still from now.
            now = maxOf(now, entries?.firstOrNull()?.atMillis ?: 0L),
        ),
        actions = ClipboardHistoryActions(
            back = onBack,
            setKeep = { store.setPaused(!it) },
            copy = { entry -> scope.launch { if (pairing.copyFromHistory(entry)) say(context.getString(R.string.clips_copied)) else gone() } },
            open = { entry ->
                entry.link()?.let { link ->
                    runCatching { context.startActivity(link.intent()) }.onFailure { say(context.getString(R.string.quick_no_browser)) }
                }
            },
            send = { entry, device ->
                scope.launch {
                    val clip = localClip(context, store, entry) ?: return@launch gone()
                    // What went wrong shows by itself: the clipboard status uses this same snackbar.
                    pairing.sendClip(clip, device.id) { result ->
                        if (result == ClipboardSendResult.DELIVERED) say(context.getString(R.string.clips_sent, device.name))
                    }
                }
            },
            share = { entry ->
                scope.launch {
                    val intent = shareIntent(context, store, entry) ?: return@launch gone()
                    runCatching { context.startActivity(Intent.createChooser(intent, null)) }
                }
            },
            setPinned = { entry, pinned -> store.setPinned(entry.id, pinned) },
            delete = { entry ->
                store.delete(entry.id)
                scope.launch {
                    try {
                        snackbar.currentSnackbarData?.dismiss()
                        val result = snackbar.showSnackbar(
                            context.getString(R.string.clips_deleted), actionLabel = context.getString(R.string.clips_undo), duration = SnackbarDuration.Long,
                        )
                        if (result == SnackbarResult.ActionPerformed) store.restore(entry)
                    } finally {
                        // Also when the screen closes with Undo still showing.
                        store.discard(entry)
                    }
                }
            },
            clear = store::clear,
            thumbnail = { entry -> store.thumbnail(entry, CLIP_THUMBNAIL_PIXELS)?.asImageBitmap() },
        ),
        snackbar = snackbar,
    )
}

/** Settings › Privacy's rows for the history. */
@Composable
internal fun clipHistorySettingsState(pairing: PairingCoordinator): ClipHistorySettingsState {
    val entries by pairing.clipHistory.entries.collectAsStateWithLifecycle()
    val paused by pairing.clipHistory.paused.collectAsStateWithLifecycle()
    return ClipHistorySettingsState(keep = !paused, count = entries.orEmpty().size, hasPinned = entries.orEmpty().any { it.pinned })
}

internal fun clipHistorySettingsActions(pairing: PairingCoordinator, open: () -> Unit) = ClipHistorySettingsActions(
    setKeep = { pairing.clipHistory.setPaused(!it) },
    clear = pairing.clipHistory::clear,
    open = open,
)

/** A history item as a clip to send; null when its content is gone. */
private suspend fun localClip(context: Context, store: ClipHistoryStore, entry: ClipEntry): LocalClip? = when (entry.kind) {
    ClipKind.TEXT -> store.read(entry)?.let { LocalClip.Text(it.toString(Charsets.UTF_8), null, sensitive = false) }
    ClipKind.IMAGE -> store.export(entry)?.let { file ->
        LocalClip.Items(listOf(LocalClipItem(exportUri(context, file).toString(), entry.mime ?: "image/png", file.name, file.length())), sensitive = false)
    }
}

/** Text goes as text while it fits an intent; an image, or a longer text, as a file the chosen app may read. */
private suspend fun shareIntent(context: Context, store: ClipHistoryStore, entry: ClipEntry): Intent? {
    if (entry.kind == ClipKind.TEXT && entry.bytes <= SHARE_TEXT_BYTES) {
        val text = store.read(entry)?.toString(Charsets.UTF_8) ?: return null
        return Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text)
    }
    val uri = exportUri(context, store.export(entry) ?: return null)
    return Intent(Intent.ACTION_SEND)
        .setType(entry.mime ?: "text/plain")
        .putExtra(Intent.EXTRA_STREAM, uri)
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        .apply { clipData = ClipData.newRawUri(null, uri) }
}

private fun exportUri(context: Context, file: File): Uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", file)

/** An intent crosses Binder, which has 1 MB for the whole process. */
private const val SHARE_TEXT_BYTES = 100_000L
