package dev.bridgey.android.sharing

import android.content.ClipData
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.storage.StorageManager
import android.provider.OpenableColumns
import androidx.core.content.FileProvider
import dev.bridgey.android.BridgeyConnectionService
import java.io.File
import java.io.IOException
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext

/** A file Bridgey can still read once the screen it came from has closed. */
internal data class HeldSource(val uri: Uri, val name: String, val ownsRead: Boolean = false)

internal sealed interface HoldResult {
    data class Held(val files: List<HeldSource>) : HoldResult

    /** Only a copy would outlive the sheet, and the phone has no room for one. */
    data object NoSpace : HoldResult
    data object Unreadable : HoldResult
}

/**
 * Keeps shared files readable after the share sheet closes. Another app's file is readable only while the sheet that got
 * it is open, so the read grant goes to the connection service, which stays; where Android does not let it be passed on,
 * the file is copied into Bridgey's private storage, if there is room.
 */
internal class SharedSources(
    private val context: Context,
    private val freeBytes: () -> Long = {
        val storage = context.getSystemService(StorageManager::class.java)
        runCatching { storage.getAllocatableBytes(storage.getUuidForPath(context.filesDir)) }.getOrElse { context.filesDir.usableSpace }
    },
    private val passToService: (List<Uri>) -> Unit = { uris -> passReadGrants(context, uris) },
) {
    private val resolver get() = context.contentResolver
    private val directory = File(context.filesDir, DIRECTORY)
    private val authority = "${context.packageName}.fileprovider"

    /** Copies that belong to a send still being set up. */
    private val preparing = ConcurrentHashMap.newKeySet<String>()

    /** Folders of copies still being written. */
    private val writing = ConcurrentHashMap.newKeySet<String>()

    /**
     * [lasting]: the file may wait for hours, so Android's lasting grant is taken where the other app offers one. [own]:
     * the files are Bridgey's to read anyway (picked in Bridgey, or received). Ends with [release] once the send owns them.
     */
    suspend fun hold(uris: List<Uri>, lasting: Boolean, own: Boolean): HoldResult = withContext(Dispatchers.IO) {
        val described = uris.map { uri -> uri to (describe(uri) ?: return@withContext HoldResult.Unreadable) }
        if (own) return@withContext HoldResult.Held(described.map { (uri, file) -> HeldSource(uri, file.first) })
        val names = described.associate { (uri, file) -> uri to file.first }
        val kept = HashMap<Uri, HeldSource>()
        val persisted = resolver.persistedUriPermissions.filter { it.isReadPermission }.mapTo(HashSet()) { it.uri }
        described.forEach { (uri, file) ->
            if (uri in persisted) kept[uri] = HeldSource(uri, file.first)
            else if (lasting && takeLasting(uri)) kept[uri] = HeldSource(uri, file.first, ownsRead = true)
        }
        described.map { it.first }.filterNot(kept::containsKey).chunked(GRANT_BATCH).forEach { batch ->
            val passed = if (pass(batch)) batch else batch.filter { pass(listOf(it)) }
            passed.forEach { uri -> kept[uri] = HeldSource(uri, names.getValue(uri)) }
        }
        val copies = ArrayList<Uri>()
        var complete = false
        try {
            for ((uri, file) in described) {
                if (uri in kept) continue
                val copy = when (val result = copy(uri, file.first, file.second)) {
                    is CopyResult.Done -> result.uri
                    CopyResult.NoSpace -> return@withContext HoldResult.NoSpace
                    CopyResult.Failed -> return@withContext HoldResult.Unreadable
                }
                copies += copy
                kept[uri] = HeldSource(copy, file.first)
            }
            complete = true
        } finally {
            if (!complete) {
                release(copies)
                copies.forEach { copyFolder(it)?.deleteRecursively() }
                kept.values.filter { it.ownsRead }.forEach { giveBack(it.uri) }
            }
        }
        HoldResult.Held(described.map { kept.getValue(it.first) })
    }

    /** Takes Android's lasting read grant for [uri] where the other app offers one. True when it is Bridgey's to give back. */
    fun keepReading(uri: Uri): Boolean =
        uri.authority != authority && resolver.persistedUriPermissions.none { it.isReadPermission && it.uri == uri } && takeLasting(uri)

    fun release(uris: Collection<Uri>) { uris.forEach { preparing -= it.toString() } }

    /** Whether the file can be read now: its app may have taken it back or deleted it. */
    fun readable(uri: Uri): Boolean {
        // FileProvider answers for a file that is gone, so Bridgey's own copies are looked at directly.
        if (uri.authority == authority) return copyFolder(uri)?.listFiles().orEmpty().isNotEmpty()
        return describe(uri) != null
    }

    /** Deletes the copies no send needs any more. */
    fun sweep(inUse: (String) -> Boolean) {
        val folders = directory.listFiles().orEmpty()
        if (folders.isEmpty()) return
        folders.forEach { folder ->
            val uris = folder.listFiles().orEmpty().map { uriFor(it).toString() }
            if (uris.none { it in preparing || inUse(it) } && folder.name !in writing) folder.deleteRecursively()
        }
    }

    private sealed interface CopyResult {
        data class Done(val uri: Uri) : CopyResult
        data object NoSpace : CopyResult
        data object Failed : CopyResult
    }

    private suspend fun copy(uri: Uri, name: String, size: Long?): CopyResult {
        if ((size ?: 0) > freeBytes() - KEEP_FREE_BYTES) return CopyResult.NoSpace
        val folder = File(directory, UUID.randomUUID().toString())
        writing += folder.name
        var done = false
        try {
            if (!folder.mkdirs()) return CopyResult.Failed
            val target = File(folder, safeFileName(name))
            var full = false
            (resolver.openInputStream(uri) ?: return CopyResult.Failed).use { input ->
                target.outputStream().use { output ->
                    val buffer = ByteArray(256 * 1024)
                    var sinceCheck = 0L
                    while (true) {
                        currentCoroutineContext().ensureActive()
                        val count = input.read(buffer)
                        if (count < 0) break
                        output.write(buffer, 0, count)
                        // The size may be missing or wrong.
                        sinceCheck += count
                        if (sinceCheck >= SPACE_CHECK_EVERY) {
                            sinceCheck = 0
                            if (freeBytes() < KEEP_FREE_BYTES) { full = true; break }
                        }
                    }
                }
            }
            if (full) return CopyResult.NoSpace
            // The other app stopped early: a part must not go as the whole file.
            if (size != null && target.length() < size) return CopyResult.Failed
            val copy = uriFor(target)
            preparing += copy.toString()
            done = true
            return CopyResult.Done(copy)
        } catch (_: IOException) {
            return CopyResult.Failed
        } catch (_: SecurityException) {
            return CopyResult.Failed
        } finally {
            writing -= folder.name
            if (!done) folder.deleteRecursively()
        }
    }

    private fun uriFor(file: File): Uri = FileProvider.getUriForFile(context, authority, file)

    private fun copyFolder(uri: Uri): File? =
        uri.pathSegments.getOrNull(1)?.takeIf { runCatching { UUID.fromString(it) }.isSuccess }?.let { File(directory, it) }

    /** Name and size, or null when the file cannot be read. */
    private fun describe(uri: Uri): Pair<String, Long?>? = runCatching {
        resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { cursor ->
            if (!cursor.moveToFirst()) return@use null
            val name = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME).takeIf { it >= 0 }?.let(cursor::getString)
            val size = cursor.getColumnIndex(OpenableColumns.SIZE).takeIf { it >= 0 && !cursor.isNull(it) }?.let(cursor::getLong)
            name.orEmpty().take(255).ifBlank { "file" } to size
        }
    }.getOrNull()

    private fun takeLasting(uri: Uri): Boolean = runCatching {
        resolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION)
        resolver.persistedUriPermissions.any { it.isReadPermission && it.uri == uri }
    }.getOrDefault(false)

    private fun giveBack(uri: Uri) {
        runCatching { resolver.releasePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION) }
    }

    private fun pass(uris: List<Uri>): Boolean = runCatching { passToService(uris) }.isSuccess

    companion object {
        const val DIRECTORY = "shared-files"
        private const val GRANT_BATCH = 100
        private const val SPACE_CHECK_EVERY = 16L * 1024 * 1024

        /** Left free for the rest of the phone. */
        const val KEEP_FREE_BYTES = 256L * 1024 * 1024
        private const val ACTION_KEEP_READ = "dev.bridgey.android.KEEP_SHARED_READ"

        /** Android keeps a grant given to a service for as long as the service runs. */
        private fun passReadGrants(context: Context, uris: List<Uri>) {
            val clip = ClipData.newRawUri(null, uris.first())
            uris.drop(1).forEach { clip.addItem(ClipData.Item(it)) }
            val intent = Intent(ACTION_KEEP_READ)
                .setComponent(ComponentName(context, BridgeyConnectionService::class.java))
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            intent.clipData = clip
            context.startForegroundService(intent)
        }
    }
}

/** One path component made of another app's file name: no separators or control characters, at most 200 bytes. */
internal fun safeFileName(name: String): String {
    val cleaned = name.map { if (it == '/' || it == '\\' || it.isISOControl()) '_' else it }.joinToString("").trim().trimStart('.')
    val extension = cleaned.substringAfterLast('.', "").takeIf { it.length in 1..10 && it.toByteArray().size <= 20 }?.let { ".$it" }.orEmpty()
    var stem = cleaned.removeSuffix(extension)
    while (stem.toByteArray(Charsets.UTF_8).size + extension.toByteArray(Charsets.UTF_8).size > 200) {
        stem = stem.dropLast(if (stem.length > 1 && stem.last().isLowSurrogate()) 2 else 1)
    }
    return (stem + extension).ifBlank { "file" }
}
