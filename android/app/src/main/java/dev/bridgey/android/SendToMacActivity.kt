package dev.bridgey.android

import android.app.Activity
import android.app.Application
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.core.view.OneShotPreDrawListener
import androidx.compose.runtime.CompositionLocalProvider
import dev.bridgey.android.ui.motion.LocalMotion
import dev.bridgey.android.ui.motion.resolveMotion
import dev.bridgey.android.ui.motion.rememberAnimatorScale
import androidx.compose.runtime.getValue
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.viewModelScope
import dev.bridgey.android.sharing.AppShortcuts
import dev.bridgey.android.sharing.HoldResult
import dev.bridgey.android.sharing.ShareFlow
import dev.bridgey.android.sharing.ShareMac
import dev.bridgey.android.sharing.SharePhase
import dev.bridgey.android.sharing.ShareProgress
import dev.bridgey.android.sharing.shareDestination
import dev.bridgey.android.sharing.shareProgress
import dev.bridgey.android.ui.SendToMacSheet
import dev.bridgey.android.ui.ShareExtras
import dev.bridgey.android.ui.theme.BridgeyTheme
import java.net.URI
import kotlin.coroutines.resume
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/** The first http(s) link in shared text, including browser shares with a title. */
internal fun firstWebLink(text: String?): String? {
    if (text.isNullOrBlank()) return null
    return Regex("""https?://[^\s<>"']+""", RegexOption.IGNORE_CASE).findAll(text).firstNotNullOfOrNull { match ->
        validatedWebLink(match.value.trimEnd('.', ',', ';', ':', '!', '?', ')', ']', '}'))
    }
}
internal fun linkHost(link: String): String? = runCatching { URI(link).host }.getOrNull()?.removePrefix("www.")

/** [selection]: text selected in another app. It goes as text; only a selection that is a link and nothing else opens there. */
internal data class SharedMacContent(val text: String?, val files: List<Uri>, val selection: Boolean = false) {
    val link: String? get() = when {
        files.isNotEmpty() -> null
        selection -> text?.trim()?.takeIf { it.startsWith("http", ignoreCase = true) && it.none(Char::isWhitespace) }?.let(::firstWebLink)
        else -> firstWebLink(text)
    }
    val feature: BridgeyFeature get() = when {
        files.isNotEmpty() -> BridgeyFeature.FILES
        link != null -> BridgeyFeature.LINKS
        else -> BridgeyFeature.CLIPBOARD
    }
}

/** Exported input is untrusted. Never accept internal URIs, paths or non-share intents. */
@Suppress("DEPRECATION")
internal fun sharedMacContent(intent: Intent, packageName: String): SharedMacContent? = runCatching {
    if (intent.action == Intent.ACTION_PROCESS_TEXT) {
        // Send to device in the menu for selected text. The selection is only read; nothing is handed back to change it.
        val selected = intent.getCharSequenceExtra(Intent.EXTRA_PROCESS_TEXT)?.toString()?.takeIf { it.isNotBlank() } ?: return null
        return SharedMacContent(selected, emptyList(), selection = true)
    }
    if (intent.action !in setOf(Intent.ACTION_SEND, Intent.ACTION_SEND_MULTIPLE)) return null
    val streams = if (intent.action == Intent.ACTION_SEND_MULTIPLE) {
        if (Build.VERSION.SDK_INT >= 33) intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
        else intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
    } else listOfNotNull(if (Build.VERSION.SDK_INT >= 33) intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
        else intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM))
    val uris = (streams.ifEmpty {
        intent.clipData?.let { clip -> (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri } }.orEmpty()
    }).distinct()
    if (uris.size > 1000 || uris.any { !isShareableStream(it.scheme, it.authority, packageName) }) return null
    val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()?.takeIf { it.isNotBlank() && uris.isEmpty() }
    if (text == null && uris.isEmpty()) return null
    SharedMacContent(text, uris)
}.getOrNull()

/**
 * The device named by Bridgey's own Send to, or by the computer tapped in Android's share sheet. Any app can write these
 * extras, so it is a hint: matched against the paired devices, and shown before anything is sent.
 */
internal fun sharedMacTarget(intent: Intent): String? = runCatching {
    val shortcut = intent.getStringExtra(ShortcutManagerCompat.EXTRA_SHORTCUT_ID)
        ?.takeIf { it.startsWith(AppShortcuts.COMPUTER_PREFIX) }?.removePrefix(AppShortcuts.COMPUTER_PREFIX)
    (intent.getStringExtra(EXTRA_SHARE_DEVICE_ID) ?: shortcut)?.takeIf { it.length in 1..128 }
}.getOrNull()

private const val EXTRA_SHARE_DEVICE_ID = "dev.bridgey.android.extra.SHARE_DEVICE_ID"

/** Always show the list: Send to was tapped without naming a device. */
private const val EXTRA_SHARE_CHOOSE = "dev.bridgey.android.extra.SHARE_CHOOSE"

/** The files are Bridgey's to read without a grant from another app. */
private const val EXTRA_SHARE_OWN_FILES = "dev.bridgey.android.extra.SHARE_OWN_FILES"

/** One share owns its destination and results across rotation. Process death requires a fresh choice. */
class SendToMacModel(application: Application) : AndroidViewModel(application) {
    private val app = application as BridgeyApplication
    private val pairing get() = app.pairing
    private var content: SharedMacContent? = null
    private var initialized = false
    private var wanted: String? = null
    private var ask = false
    private var ownFiles = false
    private var remainingFiles = emptyList<Uri>()

    /** The rows of files that failed here. The sheet sends those again itself, so their own Retry goes once it has. */
    private var failedRows = emptyList<String>()

    /** The transfers of this sheet that are under way. */
    private var batch = emptyList<String>()
    private val mutableFlow = MutableStateFlow(ShareFlow(SharePhase.CHOOSING))
    val flow = mutableFlow.asStateFlow()
    private val mutableMacs = MutableStateFlow<List<ShareMac>>(emptyList())
    val macs = mutableMacs.asStateFlow()
    private val mutableProgress = MutableStateFlow<ShareProgress?>(null)
    val progress = mutableProgress.asStateFlow()

    /** The files stay readable without this sheet, so it may close while they go. */
    private val mutableCanLeave = MutableStateFlow(false)
    val canLeave = mutableCanLeave.asStateFlow()
    val host: String? get() = content?.link?.let(::linkHost)
    val isFileShare: Boolean get() = content?.files?.isNotEmpty() == true
    val feature: BridgeyFeature get() = content?.feature ?: BridgeyFeature.LINKS

    fun initialize(intent: Intent, recreated: Boolean) {
        if (initialized) return
        initialized = true
        content = sharedMacContent(intent, app.packageName)
        remainingFiles = content?.files.orEmpty()
        wanted = sharedMacTarget(intent)
        ask = recreated || runCatching { intent.getBooleanExtra(EXTRA_SHARE_CHOOSE, false) }.getOrDefault(true)
        ownFiles = runCatching { intent.getBooleanExtra(EXTRA_SHARE_OWN_FILES, false) }.getOrDefault(false)
        refresh()
        mutableFlow.value = when {
            content == null -> ShareFlow(SharePhase.FAILED, message = app.getString(R.string.share_nothing))
            !app.isBridgeyEnabled -> ShareFlow(SharePhase.OFF)
            else -> begin()
        }
        viewModelScope.launch {
            combine(pairing.connections, pairing.trustedDevices, pairing.presenceRevision, app.settings.state) { _, _, _, _ -> Unit }
                .collect {
                    refresh()
                    // Bridgey was just turned on, or a computer came back: select it, and wait for the tap.
                    val id = wanted?.takeIf { id -> macs.value.any { it.id == id } }
                        ?: shareDestination(macs.value, app.settings.state.value.lastSharedMac, SystemClock.elapsedRealtime())
                    mutableFlow.value = flow.value.suggest(macs.value.firstOrNull { it.id == id })
                }
        }
    }

    private fun begin() = ShareFlow.begin(macs.value, app.settings.state.value.lastSharedMac,
        app.settings.state.value.shareAlwaysAsk || ask, SystemClock.elapsedRealtime(), wanted)

    private fun refresh() {
        val files = isFileShare
        mutableMacs.value = pairing.trustedDevices.value.mapNotNull { device ->
            val session = pairing.shareSessionId(device.id)
            if (device.isAgent) {
                // Servers take files only, and only while they are connected.
                if (files && session != null && pairing.canSendFilesTo(device.id)) ShareMac(device.id, device.name, session, true, server = true) else null
            } else {
                ShareMac(device.id, device.name, session,
                    if (files) pairing.canSendFilesTo(device.id) else pairing.isFeatureAvailable(feature, device.id),
                    pairing.sharePresence(device.id),
                    offHere = !app.settings.isEnabled(feature, device.id),
                    canWait = files && pairing.filesCanWaitFor(device.id))
            }
        }.sortedWith(compareBy<ShareMac> { it.server }
            .thenByDescending { it.presence?.activeAge(SystemClock.elapsedRealtime()) != null }.thenBy { it.name })
    }

    fun choose(id: String) { refresh(); macs.value.firstOrNull { it.id == id }?.let { mutableFlow.value = flow.value.choose(it) } }
    fun change() { refresh(); mutableFlow.value = flow.value.change() }

    /** Cancel: files on their way stop too. */
    fun cancel() {
        batch.forEach { pairing.cancelFileTransfer(it) }
        batch = emptyList()
        mutableFlow.value = flow.value.cancel()
    }

    /** Continue in background: the transfers belong to the application, and the read grants to its service. */
    fun leave() { flow.value.target?.let(::sentTo) }

    /** The switch the chosen device needs, turned on here by the person's own tap. */
    fun turnOnFeature() {
        val id = flow.value.target ?: return
        if (macs.value.none { it.id == id && it.offHere }) return
        if (app.settings.state.value.globalFeatures[feature] == false) {
            // The tap was about this device: the others keep the feature off, and Files with it browsing.
            pairing.trustedDevices.value.filter { it.id != id }.forEach { app.settings.setForDevice(it.id, feature, false) }
            app.settings.setGlobal(feature, true)
        }
        if (!app.settings.isEnabled(feature, id)) app.settings.setForDevice(id, feature, true)
        refresh()
    }

    fun turnOnBridgey() {
        if (flow.value.phase != SharePhase.OFF || !app.isPrimaryUser) return
        app.enableBridgey()
        keepRunning()
        // Nothing is connected yet: the list fills as devices come back.
        ask = true
        refresh()
        mutableFlow.value = begin()
    }

    /** A share can be what started Bridgey: without its service, Android ends the process soon after the sheet closes. */
    private fun keepRunning() {
        runCatching { BridgeyConnectionService.start(app) }
    }

    private fun sentTo(id: String) {
        if (macs.value.any { it.id == id && it.server }) return
        app.settings.setLastSharedMac(id)
        AppShortcuts.used(app, id)
    }

    fun send() {
        val shared = content ?: return
        if (!app.isPrimaryUser || !app.isBridgeyEnabled) {
            mutableFlow.value = flow.value.copy(phase = SharePhase.OFF, message = null)
            return
        }
        refresh()
        if (flow.value.phase == SharePhase.GRACE && app.settings.state.value.shareAlwaysAsk) {
            mutableFlow.value = flow.value.change()
            return
        }
        val later = flow.value.sendLater(macs.value)
        if (later !== flow.value) {
            keepForLater(later)
            return
        }
        val before = flow.value.let { state ->
            if (state.phase == SharePhase.FAILED || state.phase == SharePhase.CHOOSING) state.copy(sessionId = macs.value.firstOrNull { it.id == state.target }?.sessionId) else state
        }
        val target = macs.value.firstOrNull { it.id == before.target }
        val unavailable = app.getString(when {
            target?.canWait == true -> R.string.ux_share_offline
            target?.sessionId == null -> R.string.share_disconnected
            target?.allowed != true -> R.string.share_not_allowed
            else -> R.string.share_reconnected
        }, target?.name ?: app.getString(R.string.share_device))
        val next = before.send(macs.value, unavailable)
        mutableProgress.value = null
        mutableCanLeave.value = false
        mutableFlow.value = next
        if (next.phase != SharePhase.SENDING || before.phase == SharePhase.SENDING) return
        val id = next.target ?: return
        val session = next.sessionId ?: return
        val name = target?.name ?: app.getString(R.string.share_device)
        viewModelScope.launch {
            var parked = false
            val (success, message) = try { when {
                shared.link != null -> {
                    val (outcome, reason) = pairing.quickActions.sendSharedLink(shared.link!!, id, session)
                    when (outcome) {
                        LinkSendResult.Outcome.OPENED -> true to app.getString(R.string.open_on_mac_opened, name)
                        LinkSendResult.Outcome.QUEUED -> { parked = true; true to app.getString(R.string.share_parked, name) }
                        LinkSendResult.Outcome.NOT_CONFIRMED -> false to app.getString(R.string.share_unconfirmed, name)
                        else -> false to app.getString(when (reason) {
                            "rate_limited" -> R.string.share_rate_limited
                            "browser_failed" -> R.string.share_browser_failed
                            "links_disabled" -> R.string.share_links_off
                            else -> R.string.share_unavailable
                        }, name)
                    }
                }
                shared.files.isNotEmpty() -> sendFiles(id, session, name) { parked = true }
                else -> {
                    val result = CompletableDeferred<ClipboardSendResult>()
                    pairing.sendSharedText(shared.text.orEmpty(), id, session) { result.complete(it) }
                    when (withTimeoutOrNull(10_000) { result.await() }) {
                        ClipboardSendResult.DELIVERED -> true to app.getString(R.string.share_copied, name)
                        ClipboardSendResult.TOO_LARGE -> false to app.getString(R.string.share_text_large)
                        ClipboardSendResult.DISABLED -> false to app.getString(R.string.share_clipboard_off, name)
                        ClipboardSendResult.NO_ACKNOWLEDGEMENT, null -> false to app.getString(R.string.share_unconfirmed, name)
                        else -> false to app.getString(R.string.share_unavailable, name)
                    }
                }
            }
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                false to app.getString(R.string.share_file_failed, name)
            }
            if (success) sentTo(id)
            mutableFlow.value = flow.value.finish(success, message, parked)
        }
    }

    /** Send when it reconnects: the files join the queue that waits for this computer. */
    private fun keepForLater(next: ShareFlow) {
        val mac = macs.value.firstOrNull { it.id == next.target } ?: return
        mutableProgress.value = null
        mutableCanLeave.value = false
        mutableFlow.value = next
        keepRunning()
        viewModelScope.launch {
            val waiting = pairing.waitingFiles
            val (success, message) = try {
                when (val held = waiting.sources.hold(remainingFiles, lasting = true, own = ownFiles)) {
                    is HoldResult.Held -> if (withContext(NonCancellable + Dispatchers.IO) { waiting.add(mac.id, mac.name, held.files) }) {
                        dismissFailed()
                        true to app.getString(R.string.ux_share_will_send, mac.name)
                    } else {
                        waiting.sources.release(held.files.map { it.uri })
                        false to app.getString(R.string.ux_share_too_many)
                    }
                    HoldResult.NoSpace -> false to app.getString(R.string.ux_share_no_space)
                    HoldResult.Unreadable -> false to app.getString(R.string.file_status_unreadable)
                }
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                false to app.getString(R.string.share_file_failed, mac.name)
            }
            mutableFlow.value = flow.value.finish(success, message, parked = true)
        }
    }

    private fun dismissFailed() {
        failedRows.forEach(pairing::dismissTransfer)
        failedRows = emptyList()
    }

    private suspend fun sendFiles(id: String, session: String, name: String, parked: () -> Unit): Pair<Boolean, String> {
        val files = remainingFiles
        keepRunning()
        val sources = pairing.waitingFiles.sources
        // When Bridgey cannot keep them, the files still go, but only while this sheet is open.
        val held = (sources.hold(files, lasting = false, own = ownFiles) as? HoldResult.Held)?.files?.map { it.uri }
        val uris = held ?: files
        var ids = emptyList<String>()
        val queued = pairing.sendSharedFiles(uris, id, session) { ids = it }
        sources.release(uris)
        if (!queued) return false to app.getString(R.string.share_unavailable, name)
        dismissFailed()
        batch = ids
        mutableCanLeave.value = held != null
        // Retain terminal results as they arrive, even when the normal transfer history is pruned.
        val ended = mutableMapOf<String, FileTransferState?>()
        pairing.fileTransfers.first { states ->
            ids.filterNot(ended::containsKey).forEach { transfer ->
                val row = states[transfer]
                if (row == null || !row.active) ended[transfer] = row
            }
            mutableProgress.value = shareProgress(ids, states, ended)
            ended.size == ids.size
        }
        batch = emptyList()
        val unsent = ids.indices.filter { ended[ids[it]]?.outcome != TransferEnd.SENT }
        val resuming = unsent.filter { ended[ids[it]]?.outcome == TransferEnd.INTERRUPTED && pairing.resumesByItself(ids[it]) }
        // The sheet offers these again itself, so they must not also go on reconnect.
        if (held == null) resuming.forEach { pairing.cancelFileTransfer(ids[it]) }
        val failed = if (held == null) unsent else unsent - resuming.toSet()
        remainingFiles = failed.map { files[it] }
        failedRows = failed.map { ids[it] }
        return when {
            unsent.isEmpty() -> true to app.getString(R.string.share_files_sent, name)
            failed.isEmpty() -> { parked(); true to app.getString(R.string.ux_share_resumes, name) }
            else -> false to (ended[ids[failed.first()]]?.status ?: app.getString(R.string.share_file_failed, name))
        }
    }
}

class SendToMacActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        if (!(application as BridgeyApplication).isPrimaryUser) { finish(); return }
        // A direct factory keeps the release path independent of reflective constructor retention.
        val factory = object : androidx.lifecycle.ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : androidx.lifecycle.ViewModel> create(modelClass: Class<T>): T = SendToMacModel(application) as T
        }
        val model = ViewModelProvider(this, factory)[SendToMacModel::class.java]
        model.initialize(intent, savedInstanceState != null)
        setContent {
            BridgeyTheme {
                val flow by model.flow.collectAsStateWithLifecycle()
                val macs by model.macs.collectAsStateWithLifecycle()
                val progress by model.progress.collectAsStateWithLifecycle()
                val canLeave by model.canLeave.collectAsStateWithLifecycle()
                CompositionLocalProvider(LocalMotion provides resolveMotion(rememberAnimatorScale())) {
                    SendToMacSheet(
                        flow, macs, model.host, model.isFileShare, model::choose, model::send, model::change,
                        cancel = {
                            model.cancel()
                            finish()
                        },
                        extras = ShareExtras(
                            feature = model.feature, progress = progress, canLeave = canLeave,
                            leave = {
                                model.leave()
                                finish()
                            },
                            turnOnFeature = model::turnOnFeature, turnOnBridgey = model::turnOnBridgey,
                        ),
                    )
                }
            }
        }
        // Hidden or backgrounded activities cannot finish the automatic countdown.
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.RESUMED) {
                // Count only after the sheet can actually paint, including slow cold starts.
                kotlinx.coroutines.suspendCancellableCoroutine<Unit> { ready ->
                    val listener = OneShotPreDrawListener.add(window.decorView) { if (ready.isActive) ready.resume(Unit) }
                    ready.invokeOnCancellation { listener.removeListener() }
                    window.decorView.invalidate()
                }
                model.flow.map { it.phase }.distinctUntilChanged().collectLatest { phase ->
                    when (phase) {
                        SharePhase.GRACE -> { delay(1_500); model.send() }
                        SharePhase.SUCCEEDED -> { delay(1_600); finish() }
                        SharePhase.CANCELLED -> finish()
                        else -> Unit
                    }
                }
            }
        }
    }

    companion object {
        /**
         * The send sheet for files already on this phone, which Bridgey can read itself. With [deviceId] it is aimed at that
         * device; without, it shows the list. A server is only ever selected, never sent to by the countdown.
         */
        fun sendUris(context: Context, uris: List<Uri>, deviceId: String? = null): Intent {
            val intent = Intent(if (uris.size == 1) Intent.ACTION_SEND else Intent.ACTION_SEND_MULTIPLE)
                .setClass(context, SendToMacActivity::class.java)
                .setType("*/*")
                .putExtra(EXTRA_SHARE_DEVICE_ID, deviceId)
                .putExtra(EXTRA_SHARE_CHOOSE, deviceId == null)
                .putExtra(EXTRA_SHARE_OWN_FILES, true)
            if (uris.size == 1) intent.putExtra(Intent.EXTRA_STREAM, uris.single())
            else intent.putParcelableArrayListExtra(Intent.EXTRA_STREAM, ArrayList(uris))
            if (context !is Activity) intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            return intent
        }
    }
}
