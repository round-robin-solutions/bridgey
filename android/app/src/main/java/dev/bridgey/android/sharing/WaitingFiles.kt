package dev.bridgey.android.sharing

import android.content.Context
import android.net.Uri
import dev.bridgey.android.FileTransferState
import dev.bridgey.android.R
import dev.bridgey.android.ResumeRecordFile
import dev.bridgey.android.isPhotoName
import dev.bridgey.android.leaveBatch
import dev.bridgey.android.outgoingBatch
import java.io.File
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** Waiting files that will not be sent, and why; the person is told once. */
data class WaitingEnd(val reason: Reason, val deviceId: String, val deviceName: String, val names: List<String>) {
    enum class Reason {
        /** The computer did not come back within 24 hours. */
        EXPIRED,

        /** The other app deleted the file or took back its access. */
        UNREADABLE,

        /** Bridgey stopped just as the computer was saving it, so it may have arrived. */
        UNSURE,
    }
}

/**
 * Send when it reconnects: files for a computer that is away. Each one is a row in the coordinator's transfers from the
 * start (waiting, with Cancel), and joins the normal send queue once the computer is back with Files on. A private file
 * remembers them, so they survive Bridgey's process ([WaitingLedger] has the rules). Holds names and URIs: never logged,
 * never backed up.
 */
internal class WaitingFiles(
    private val context: Context,
    private val scope: CoroutineScope,
    private val rows: MutableStateFlow<Map<String, FileTransferState>>,
    private val host: Host,
    private val clock: () -> Long = System::currentTimeMillis,
    val sources: SharedSources = SharedSources(context),
) {
    interface Host {
        /** Connected, with Files on at both ends. */
        fun ready(deviceId: String): Boolean

        /** Puts the files in the device's send queue. Returns the IDs it could not, because the device just left. */
        fun start(deviceId: String, files: List<Pair<String, Uri>>): Set<String>

        /** A transfer row still sends, or may retry, this file. */
        fun sends(uri: Uri): Boolean

        /** The file is done: Android's lasting read grant goes back, unless something else in Bridgey needs it. */
        fun releaseRead(uri: Uri)

        /** The attach sheet may now let go of grants these files used. */
        fun ownersChanged()
    }

    /** Set before [start]. Runs on a background thread. */
    @Volatile var onEnded: ((WaitingEnd) -> Unit)? = null

    private val file = ResumeRecordFile(File(context.noBackupFilesDir, FILE_NAME))
    private val lock = Any()
    private val fileLock = Any()
    @Volatile private var ledger = WaitingLedger()
    @Volatile private var opened = false
    private val started = AtomicBoolean(false)
    private var expiry: Job? = null

    fun start() {
        if (!started.compareAndSet(false, true)) return
        scope.launch {
            open()
            // Progress changes a row several times a second and settles nothing.
            rows.map { all -> all.mapValues { (_, row) -> Triple(row.active, row.retryable, row.outcome) } }
                .distinctUntilChanged().collect { settle() }
        }
    }

    /** Files that wait for, or are being sent to, a computer that was away keep their read access. */
    fun owns(uri: Uri): Boolean {
        open()
        val wanted = uri.toString()
        return ledger.files.any { it.uri == wanted }
    }

    /** False when too many files are waiting already; then nothing was added. */
    fun add(deviceId: String, deviceName: String, files: List<HeldSource>): Boolean {
        open()
        val now = clock()
        val added = files.map {
            WaitingFile(UUID.randomUUID().toString(), deviceId, deviceName, it.uri.toString(), it.name, now, ownsRead = it.ownsRead)
        }
        synchronized(lock) {
            ledger = ledger.add(added) ?: return false
            show(added)
            armExpiry()
        }
        save()
        sources.release(files.map { it.uri })
        // It may have come back while the person was choosing.
        deviceReady(deviceId)
        return true
    }

    /** [deviceId] is connected and said what it can do: its files go now, in the order they were sent. */
    fun deviceReady(deviceId: String) {
        open()
        expire()
        if (!host.ready(deviceId)) return
        val (readable, gone) = ledger.due(deviceId, clock()).partition { sources.readable(Uri.parse(it.uri)) }
        if (gone.isNotEmpty()) end(gone, WaitingEnd.Reason.UNREADABLE)
        val going = synchronized(lock) {
            // Cancelled, or taken by another call, while the files were checked.
            val waiting = ledger.due(deviceId, clock()).mapTo(HashSet()) { it.id }
            readable.filter { it.id in waiting && rows.value[it.id]?.let { row -> row.active && row.waiting } == true }
                .also { files -> ledger = ledger.moved(files.mapTo(HashSet()) { it.id }, WaitingFile.Stage.SENDING) }
        }
        if (going.isEmpty()) return
        // Written before the first byte goes, so a restart knows they were on their way.
        save()
        val returned = host.start(deviceId, going.map { it.id to Uri.parse(it.uri) })
        if (returned.isEmpty()) return
        synchronized(lock) {
            ledger = ledger.moved(returned, WaitingFile.Stage.WAITING)
            show(going.filter { it.id in returned && rows.value[it.id]?.active == true })
            armExpiry()
        }
        save()
    }

    /**
     * A dropped connection stopped these sends, which go again by themselves: remembered here too, so a restart does not
     * lose them. [confirming]: every byte had gone. Their rows and their resend stay the coordinator's.
     */
    fun interrupted(files: List<Pair<FileTransferState, Uri>>, confirming: (String) -> Boolean) {
        if (files.isEmpty()) return
        open()
        val now = clock()
        synchronized(lock) {
            ledger = ledger.interrupted(files.map { (row, uri) ->
                WaitingFile(
                    row.id, row.deviceId.orEmpty(), row.deviceName, uri.toString(), row.name, now,
                    if (confirming(row.id)) WaitingFile.Stage.CONFIRMING else WaitingFile.Stage.SENDING,
                )
            })
        }
        save()
        // One may have arrived or been cancelled just now.
        scope.launch { settle() }
    }

    /**
     * Files on their way to a connected computer. They stay on the list until they end, so a killed process sends the rest
     * once both are back. Android's lasting read grant is taken where the other app offers one.
     */
    fun tracked(files: List<Pair<FileTransferState, Uri>>) {
        if (files.isEmpty()) return
        open()
        val now = clock()
        val added = files.map { (row, uri) ->
            WaitingFile(row.id, row.deviceId.orEmpty(), row.deviceName, uri.toString(), row.name, now, WaitingFile.Stage.SENDING, ownsRead = sources.keepReading(uri))
        }
        synchronized(lock) { ledger = ledger.interrupted(added) }
        save()
        // One may have arrived or been cancelled just now.
        settle()
    }

    /** Every byte of [id] went; the computer is about to be asked to save it. */
    fun confirming(id: String) {
        synchronized(lock) {
            if (ledger.files.none { it.id == id }) return
            ledger = ledger.moved(setOf(id), WaitingFile.Stage.CONFIRMING)
        }
        save()
    }

    /** A retry goes on under a new ID. Call before the old row goes. */
    fun replaced(oldId: String, newId: String) {
        synchronized(lock) {
            if (ledger.files.none { it.id == oldId }) return
            ledger = ledger.replaced(oldId, newId)
        }
        scope.launch {
            save()
            settle()
        }
    }

    /** The device was forgotten: its files go with it, without a word, also those a restart would have sent again. */
    fun forget(deviceId: String) {
        open()
        val own = synchronized(lock) {
            ledger.files.filter { it.deviceId == deviceId }.also { files ->
                ledger = ledger.without(files.mapTo(HashSet()) { it.id })
                armExpiry()
            }
        }
        if (own.isEmpty()) return
        val ids = own.mapTo(HashSet()) { it.id }
        rows.update { all -> all.filterNot { (id, row) -> id in ids && row.waiting } }
        scope.launch {
            save()
            free(own)
        }
    }

    /** Erase everything: nothing in memory may write the list back after its file is deleted. */
    fun erase() {
        open()
        val ids = synchronized(lock) {
            val gone = ledger.files.mapTo(HashSet()) { it.id }
            ledger = WaitingLedger()
            armExpiry()
            gone
        }
        rows.update { all -> all.filterNot { (id, row) -> id in ids && row.waiting } }
    }

    /** Reads what an earlier process left. Every entry point calls it, so nothing is lost or let go before it is known. */
    private fun open() {
        if (opened) return
        val restart = synchronized(lock) {
            if (opened) return
            WaitingLedger.decode(file.read()).restarted(clock()) { UUID.randomUUID().toString() }.also {
                ledger = it.ledger
                show(it.ledger.files)
                armExpiry()
                opened = true
            }
        }
        scope.launch {
            if (restart.ledger.files.isNotEmpty() || restart.dropped.isNotEmpty()) save()
            free(restart.dropped)
            tell(restart.unsure, WaitingEnd.Reason.UNSURE)
            expire()
        }
    }

    /** Follows the rows: a file that arrived, was cancelled or was put away is done. */
    private fun settle() {
        val (before, after) = synchronized(lock) {
            val before = ledger
            ledger = before.settled(rows.value)
            if (ledger !== before) armExpiry()
            before to ledger
        }
        if (after !== before) {
            save()
            val left = after.files.mapTo(HashSet()) { it.id }
            free(before.files.filter { it.id !in left })
        }
        sources.sweep { uri -> ledger.files.any { it.uri == uri } || host.sends(Uri.parse(uri)) }
    }

    private fun expire() {
        val late = ledger.expired(clock())
        if (late.isNotEmpty()) end(late, WaitingEnd.Reason.EXPIRED)
    }

    /** Ends files that never started. The row goes, and [onEnded] tells the person. */
    private fun end(files: List<WaitingFile>, reason: WaitingEnd.Reason) {
        val ended = synchronized(lock) {
            val still = ledger.files.filter { it.stage == WaitingFile.Stage.WAITING }.mapTo(HashSet()) { it.id }
            files.filter { it.id in still && rows.value[it.id]?.active == true }.also { gone ->
                val ids = gone.mapTo(HashSet()) { it.id }
                ledger = ledger.without(ids)
                rows.update { all -> ids.fold(all) { left, id -> leaveBatch(left, id) } - ids }
                armExpiry()
            }
        }
        if (ended.isEmpty()) return
        save()
        free(ended)
        tell(ended, reason)
    }

    private fun tell(files: List<WaitingFile>, reason: WaitingEnd.Reason) {
        files.groupBy { it.deviceId }.forEach { (deviceId, own) ->
            onEnded?.invoke(WaitingEnd(reason, deviceId, own.first().deviceName, own.map { it.name }))
        }
    }

    private fun free(files: List<WaitingFile>) {
        if (files.isEmpty()) return
        files.filter { it.ownsRead }.map { it.uri }.distinct().forEach { host.releaseRead(Uri.parse(it)) }
        host.ownersChanged()
    }

    private fun show(files: List<WaitingFile>) {
        if (files.isEmpty()) return
        // Files sent together wait on one card, also after a restart.
        val batches = files.groupBy { it.deviceId to it.createdAtMillis }.values.flatMap { sent ->
            val batch = outgoingBatch(sent.map { it.id })?.copy(photos = sent.all { isPhotoName(it.name) })
            sent.mapNotNull { file -> batch?.let { file.id to it } }
        }.toMap()
        rows.update { current ->
            current + files.mapIndexed { index, file ->
                file.id to FileTransferState(
                    id = file.id,
                    name = file.name,
                    status = context.getString(R.string.ux_share_waiting, file.deviceName),
                    active = true,
                    progressPercent = null,
                    startedAtMillis = file.createdAtMillis + index,
                    deviceId = file.deviceId,
                    deviceName = file.deviceName,
                    queued = true,
                    waiting = true,
                    outgoing = true,
                    batch = current[file.id]?.batch ?: batches[file.id],
                )
            }
        }
    }

    /** Call with [lock] held. */
    private fun armExpiry() {
        expiry?.cancel()
        expiry = null
        if (ledger.nextExpiry() == null) return
        expiry = scope.launch {
            while (true) {
                val next = ledger.nextExpiry() ?: break
                // A sleeping phone stops this timer, so it looks at the clock again now and then.
                delay((next - clock()).coerceIn(1_000, EXPIRY_CHECK_MILLIS))
                expire()
            }
        }
    }

    /** Always the latest ledger, whichever thread writes last. */
    private fun save() = synchronized(fileLock) { file.write(ledger.encode()) }

    companion object {
        const val FILE_NAME = "waiting-files.json"
        private const val EXPIRY_CHECK_MILLIS = 15L * 60 * 1000
    }
}
