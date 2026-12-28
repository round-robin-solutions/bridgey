package dev.bridgey.android.clipboard

import android.content.SharedPreferences
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.os.Build
import dev.bridgey.android.codes.CodeGuard
import dev.bridgey.android.imageExtension
import dev.bridgey.android.isUuid
import dev.bridgey.android.ui.UiPreferences
import java.io.File
import java.security.MessageDigest
import java.text.Normalizer
import java.util.Locale
import java.util.UUID
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

/*
 * Clipboard history: the text and images Bridgey moved between this phone and another device, sent or received,
 * automatic or by hand, for 7 days. Pinned items stay until unpinned. Never what the person copies here without it
 * being sent, never clips marked sensitive, one-time codes, files, or anything over 10 MB. The Mac keeps the same
 * things by the same rules (ClipboardHistory.swift).
 *
 * Kept in an owner-only folder in no-backup storage: index.json and one file per item beside it. Nothing here syncs,
 * is logged or reaches diagnostics.
 */

enum class ClipDirection(val key: String) { SENT("sent"), RECEIVED("received") }

enum class ClipKind(val key: String) { TEXT("text"), IMAGE("image") }

/** One clip. These fields are the whole record in the index; the content is in [file]. */
data class ClipEntry(
    val id: String,
    val kind: ClipKind,
    val direction: ClipDirection,
    val deviceId: String?,
    /** One name, or "Work Mac and Mac mini" for one copy to several devices. */
    val deviceName: String,
    val atMillis: Long,
    /** Text: the start of it, for the list and search. The whole text is in the file. */
    val snippet: String?,
    /** The item's file in the history folder ("<id>.txt", "<id>.png"). */
    val file: String,
    val mime: String?,
    val bytes: Long,
    val width: Int?,
    val height: Int?,
    /** SHA-256 of the content: the same clip again replaces the older entry. */
    val hash: String,
    val pinned: Boolean,
)

/** What Bridgey moved, as the history sees it. Files never get this far. */
sealed interface ClipContent {
    data class Text(val text: String) : ClipContent
    class Image(val data: ByteArray, val mime: String) : ClipContent
}

/** Why a clip is not kept. */
enum class ClipSkip { PAUSED, SENSITIVE, CODE, TOO_LARGE, EMPTY }

object ClipHistoryRules {
    const val MAX_AGE_MILLIS = 7L * 24 * 60 * 60 * 1000
    const val MAX_ITEM_BYTES = 10_000_000L
    const val MAX_TOTAL_BYTES = 200_000_000L
    const val MAX_ENTRIES = 500
    const val SNIPPET_LENGTH = 4_000
    private const val MAX_NAME_LENGTH = 128
    private val marks = Regex("\\p{Mn}+")
    private val spaces = Regex("\\s+")

    /** Why [content] is not kept, or null to keep it. */
    fun skip(content: ClipContent, sensitive: Boolean, paused: Boolean): ClipSkip? {
        if (paused) return ClipSkip.PAUSED
        if (sensitive) return ClipSkip.SENSITIVE
        return when (content) {
            is ClipContent.Text -> when {
                content.text.isBlank() -> ClipSkip.EMPTY
                content.text.length > MAX_ITEM_BYTES || content.text.toByteArray(Charsets.UTF_8).size > MAX_ITEM_BYTES -> ClipSkip.TOO_LARGE
                isOneTimeCode(content.text) -> ClipSkip.CODE
                else -> null
            }
            is ClipContent.Image -> when {
                content.data.isEmpty() -> ClipSkip.EMPTY
                content.data.size > MAX_ITEM_BYTES -> ClipSkip.TOO_LARGE
                else -> null
            }
        }
    }

    /** A clip that is a one-time code and nothing else ("482913", "G-482913"), by the rule that accepts codes from messages. */
    fun isOneTimeCode(text: String): Boolean {
        val trimmed = text.trim()
        return trimmed.length in 1..24 && CodeGuard.accept(trimmed, trimmed) != null
    }

    /**
     * Newest first: the last 7 days and every pinned item, then at most 500 unpinned items and 200 MB in all, dropping
     * the oldest unpinned items first. Pinned items are never dropped.
     */
    fun prune(entries: List<ClipEntry>, now: Long): List<ClipEntry> {
        val kept = entries.filter { it.pinned || it.atMillis >= now - MAX_AGE_MILLIS }.sortedByDescending { it.atMillis }.toMutableList()
        var total = kept.sumOf { it.bytes }
        var unpinned = kept.count { !it.pinned }
        while (total > MAX_TOTAL_BYTES || unpinned > MAX_ENTRIES) {
            val index = kept.indexOfLast { !it.pinned }
            if (index < 0) break
            total -= kept[index].bytes
            unpinned -= 1
            kept.removeAt(index)
        }
        return kept
    }

    fun hash(data: ByteArray): String =
        MessageDigest.getInstance("SHA-256").digest(data).joinToString("") { "%02x".format(it) }

    fun cleanName(name: String): String = name.trim().take(MAX_NAME_LENGTH)

    /** [text] without case or accents, for search. */
    internal fun folded(text: String): String =
        Normalizer.normalize(text, Normalizer.Form.NFD).replace(marks, "").lowercase(Locale.ROOT)

    internal fun words(query: String): List<String> = folded(query).split(spaces).filter { it.isNotEmpty() }

    fun encode(entries: List<ClipEntry>): String = JSONArray().apply {
        entries.forEach { entry ->
            put(
                JSONObject()
                    .put("id", entry.id)
                    .put("kind", entry.kind.key)
                    .put("direction", entry.direction.key)
                    .put("deviceId", entry.deviceId ?: JSONObject.NULL)
                    .put("deviceName", entry.deviceName)
                    .put("at", entry.atMillis)
                    .put("snippet", entry.snippet ?: JSONObject.NULL)
                    .put("file", entry.file)
                    .put("mime", entry.mime ?: JSONObject.NULL)
                    .put("bytes", entry.bytes)
                    .put("width", entry.width ?: JSONObject.NULL)
                    .put("height", entry.height ?: JSONObject.NULL)
                    .put("hash", entry.hash)
                    .put("pinned", entry.pinned),
            )
        }
    }.toString()

    /** Lenient: malformed entries, entries naming a path instead of a file and repeated ids are dropped one by one. */
    fun decode(json: String): List<ClipEntry> {
        val array = runCatching { JSONArray(json) }.getOrNull() ?: return emptyList()
        return (0 until array.length()).mapNotNull { index ->
            val value = array.optJSONObject(index) ?: return@mapNotNull null
            fun text(key: String): String? = if (value.isNull(key)) null else value.optString(key).takeIf { it.isNotEmpty() }
            fun size(key: String): Int? = if (value.isNull(key)) null else value.optInt(key, 0).takeIf { it > 0 }
            ClipEntry(
                id = text("id")?.takeIf(::isUuid) ?: return@mapNotNull null,
                kind = ClipKind.entries.firstOrNull { it.key == text("kind") } ?: return@mapNotNull null,
                direction = ClipDirection.entries.firstOrNull { it.key == text("direction") } ?: return@mapNotNull null,
                deviceId = text("deviceId")?.take(64),
                deviceName = cleanName(text("deviceName").orEmpty()),
                atMillis = value.optLong("at", -1L).takeIf { it >= 0 } ?: return@mapNotNull null,
                snippet = text("snippet")?.take(SNIPPET_LENGTH),
                file = text("file")?.takeIf(::isPlainFileName) ?: return@mapNotNull null,
                mime = text("mime"),
                bytes = value.optLong("bytes", -1L).takeIf { it in 0..MAX_ITEM_BYTES } ?: return@mapNotNull null,
                width = size("width"),
                height = size("height"),
                hash = text("hash") ?: return@mapNotNull null,
                pinned = value.optBoolean("pinned", false),
            )
        }.distinctBy { it.id }.distinctBy { it.file }
    }

    fun isPlainFileName(name: String): Boolean =
        name.isNotEmpty() && name.length <= 80 && !name.startsWith(".") && name != ClipHistoryStore.INDEX && '/' !in name && '\\' !in name
}

/** Finds clips by every word of a query, in the text or the device's name, ignoring case and accents. One per screen. */
class ClipHistorySearch {
    private val folded = HashMap<Pair<String, String>, String>()

    /** Off the main thread; a search that was replaced may still be finishing. */
    @Synchronized
    fun filter(entries: List<ClipEntry>, query: String): List<ClipEntry> {
        val words = ClipHistoryRules.words(query)
        if (words.isEmpty()) return entries
        return entries.filter { entry ->
            val text = folded.getOrPut(entry.id to entry.deviceName) { ClipHistoryRules.folded(entry.snippet.orEmpty() + "\n" + entry.deviceName) }
            words.all { it in text }
        }
    }
}

/**
 * The history in memory and on disk. Every change runs on [io], one at a time and in order, starting with the load, so
 * nothing waits on the disk and a clip that arrives during start-up is not lost.
 */
class ClipHistoryStore(
    private val folder: File,
    /** Copies handed to other apps (Share) or to a send, in the cache folder; removed after a day. */
    private val exports: File,
    private val preferences: SharedPreferences,
    private val io: Executor = Executors.newSingleThreadExecutor { Thread(it, "bridgey-clip-history").apply { isDaemon = true } },
    private val clock: () -> Long = System::currentTimeMillis,
) {
    private val dispatcher = io.asCoroutineDispatcher()
    private val index = File(folder, INDEX)
    private val mutableEntries = MutableStateFlow<List<ClipEntry>?>(null)

    /** Newest first; null until loaded. */
    val entries: StateFlow<List<ClipEntry>?> = mutableEntries.asStateFlow()

    private val mutablePaused = MutableStateFlow(startsPaused())

    /** Keep new clips is off: nothing new is kept. What is kept stays. */
    val paused: StateFlow<Boolean> = mutablePaused.asStateFlow()

    init {
        later(::load)
    }

    /** The first time, someone who had activity previews off starts paused: until then no text of their clips was stored. */
    private fun startsPaused(): Boolean {
        if (!preferences.contains(KEY_PAUSED)) {
            preferences.edit().putBoolean(KEY_PAUSED, !preferences.getBoolean(UiPreferences.KEY_SHOW_PREVIEWS, true)).apply()
        }
        return preferences.getBoolean(KEY_PAUSED, false)
    }

    fun setPaused(paused: Boolean) {
        preferences.edit().putBoolean(KEY_PAUSED, paused).apply()
        mutablePaused.value = paused
    }

    /** Keeps one clip Bridgey moved, unless [ClipHistoryRules.skip] says why not. The same clip again moves to the top, keeping its pin. */
    fun record(
        content: ClipContent,
        direction: ClipDirection,
        deviceId: String?,
        deviceName: String,
        sensitive: Boolean = false,
        id: String = UUID.randomUUID().toString(),
    ) {
        if (ClipHistoryRules.skip(content, sensitive, paused.value) != null) return
        later {
            val data: ByteArray
            val kind: ClipKind
            var snippet: String? = null
            var mime: String? = null
            var size: Pair<Int, Int>? = null
            when (content) {
                is ClipContent.Text -> {
                    kind = ClipKind.TEXT
                    data = content.text.toByteArray(Charsets.UTF_8)
                    snippet = content.text.take(ClipHistoryRules.SNIPPET_LENGTH)
                }
                is ClipContent.Image -> {
                    kind = ClipKind.IMAGE
                    data = content.data
                    mime = content.mime.lowercase(Locale.ROOT)
                    size = imageSize(data)
                }
            }
            val hash = ClipHistoryRules.hash(data)
            val current = mutableEntries.value.orEmpty()
            fun same(entry: ClipEntry) = entry.hash == hash && entry.kind == kind
            val entry = ClipEntry(
                id = id, kind = kind, direction = direction, deviceId = deviceId?.take(64), deviceName = ClipHistoryRules.cleanName(deviceName),
                atMillis = clock(), snippet = snippet, file = "$id.${mime?.let(::imageExtension) ?: "txt"}", mime = mime,
                bytes = data.size.toLong(), width = size?.first, height = size?.second, hash = hash, pinned = current.any { same(it) && it.pinned },
            )
            val updated = ClipHistoryRules.prune(listOf(entry) + current.filterNot(::same), clock())
            // No room beside the pinned items.
            if (updated.none { it.id == id }) return@later
            write(File(folder, entry.file), data)
            commit(updated)
        }
    }

    /** One copy reached another device too: its entry names them all. */
    fun rename(id: String, deviceName: String) = change { entries ->
        entries.map { if (it.id == id) it.copy(deviceName = ClipHistoryRules.cleanName(deviceName)) else it }
    }

    fun setPinned(id: String, pinned: Boolean) = change { entries -> entries.map { if (it.id == id) it.copy(pinned = pinned) else it } }

    /** Takes an item off the list. Its file stays until [discard], so [restore] can undo it. */
    fun delete(id: String) = later { commit(mutableEntries.value.orEmpty().filter { it.id != id }, keepFiles = true) }

    fun restore(entry: ClipEntry) = later {
        val current = mutableEntries.value.orEmpty()
        // The same clip came again meanwhile, or the file went with Clear or a reset.
        if (current.any { it.hash == entry.hash && it.kind == entry.kind } || !File(folder, entry.file).isFile) return@later
        commit(ClipHistoryRules.prune(current + entry, clock()))
    }

    /** Undo is over: the deleted item's file goes. An item that was restored keeps it. */
    fun discard(entry: ClipEntry) = later {
        if (mutableEntries.value.orEmpty().any { it.file == entry.file }) return@later
        File(folder, entry.file).delete()
        File(exports, entry.id).deleteRecursively()
    }

    /** Clear history: pinned items stay unless [keepPinned] is false. */
    fun clear(keepPinned: Boolean) = later {
        commit(if (keepPinned) mutableEntries.value.orEmpty().filter { it.pinned } else emptyList())
        exports.deleteRecursively()
    }

    /** Drops what is past 7 days or over the limits. */
    fun prune() = change { ClipHistoryRules.prune(it, clock()) }

    /** Reset: everything goes, the folder too. */
    fun erase() = later {
        mutableEntries.value = emptyList()
        folder.deleteRecursively()
        exports.deleteRecursively()
    }

    /** An item's content, once the changes before it are done; null when it is gone. */
    suspend fun read(entry: ClipEntry): ByteArray? = withContext(dispatcher) {
        runCatching { File(folder, entry.file).takeIf { it.isFile && it.length() <= ClipHistoryRules.MAX_ITEM_BYTES }?.readBytes() }.getOrNull()
    }

    /** A copy of the item another app may read through the FileProvider; null when it is gone. */
    suspend fun export(entry: ClipEntry): File? = withContext(dispatcher) {
        runCatching {
            removeOldExports()
            val name = if (entry.kind == ClipKind.IMAGE) "image.${imageExtension(entry.mime.orEmpty())}" else "clipboard.txt"
            val target = File(File(exports, entry.id).apply { mkdirs() }, name)
            File(folder, entry.file).copyTo(target, overwrite = true)
        }.getOrNull()
    }

    /** A small image for the list, at most about [pixels] on its longer side; null when it cannot be drawn. */
    suspend fun thumbnail(entry: ClipEntry, pixels: Int): Bitmap? = withContext(Dispatchers.IO) {
        val file = File(folder, entry.file)
        fun sample(width: Int, height: Int): Int {
            var sample = 1
            while (maxOf(width, height) / (sample * 2) >= pixels) sample *= 2
            return sample
        }
        runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                // Turned the right way up, which BitmapFactory does not do.
                ImageDecoder.decodeBitmap(ImageDecoder.createSource(file)) { decoder, info, _ ->
                    decoder.setTargetSampleSize(sample(info.size.width, info.size.height))
                    decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                }
            } else {
                val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
                BitmapFactory.decodeFile(file.path, bounds)
                BitmapFactory.decodeFile(file.path, BitmapFactory.Options().apply { inSampleSize = sample(bounds.outWidth, bounds.outHeight) })
            }
        }.getOrNull()
    }

    private fun later(work: () -> Unit) = io.execute { runCatching(work) }

    private fun change(update: (List<ClipEntry>) -> List<ClipEntry>) = later { commit(update(mutableEntries.value.orEmpty())) }

    /** The entries whose files are there; files no entry names are removed. */
    private fun load() {
        val stored = runCatching {
            index.takeIf { it.isFile && it.length() <= MAX_INDEX_BYTES }?.let { ClipHistoryRules.decode(it.readText(Charsets.UTF_8)) }
        }.getOrNull().orEmpty().filter { File(folder, it.file).isFile }
        val kept = ClipHistoryRules.prune(stored, clock())
        mutableEntries.value = kept
        if (kept != stored) writeIndex(kept)
        val named = kept.mapTo(hashSetOf(INDEX)) { it.file }
        folder.listFiles()?.filter { it.name !in named }?.forEach { it.deleteRecursively() }
        removeOldExports()
    }

    private fun commit(updated: List<ClipEntry>, keepFiles: Boolean = false) {
        val before = mutableEntries.value.orEmpty()
        if (updated == before) return
        mutableEntries.value = updated
        writeIndex(updated)
        if (keepFiles) return
        val named = updated.mapTo(HashSet()) { it.file }
        before.filter { it.file !in named }.forEach { File(folder, it.file).delete() }
    }

    private fun removeOldExports() {
        exports.listFiles()?.filter { clock() - it.lastModified() > EXPORT_MAX_AGE_MILLIS }?.forEach { it.deleteRecursively() }
    }

    private fun writeIndex(entries: List<ClipEntry>) = write(index, ClipHistoryRules.encode(entries).toByteArray(Charsets.UTF_8))

    /** Replaces [target] in one step, readable by this app only. */
    private fun write(target: File, data: ByteArray) {
        folder.mkdirs()
        ownerOnly(folder, directory = true)
        val temporary = File(folder, ".${target.name}.tmp")
        try {
            temporary.writeBytes(data)
            ownerOnly(temporary, directory = false)
            if (!temporary.renameTo(target)) throw java.io.IOException("not replaced")
        } finally {
            temporary.delete()
        }
    }

    private fun ownerOnly(target: File, directory: Boolean) {
        target.setReadable(false, false)
        target.setReadable(true, true)
        target.setWritable(false, false)
        target.setWritable(true, true)
        target.setExecutable(false, false)
        if (directory) target.setExecutable(true, true)
    }

    /** Pixel width and height, read from the header without decoding the image. */
    private fun imageSize(data: ByteArray): Pair<Int, Int>? = runCatching {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(data, 0, data.size, bounds)
        (bounds.outWidth to bounds.outHeight).takeIf { it.first > 0 && it.second > 0 }
    }.getOrNull()

    companion object {
        /** Under noBackupFilesDir. */
        const val DIRECTORY = "clipboard-history"

        /** Under cacheDir; res/xml/file_paths.xml shares it. */
        const val EXPORTS = "clips"
        const val INDEX = "index.json"

        /** In `bridgey.ui`. Never synced. */
        const val KEY_PAUSED = "clipboard_history_paused"
        private const val MAX_INDEX_BYTES = 16L * 1024 * 1024
        private const val EXPORT_MAX_AGE_MILLIS = 24L * 60 * 60 * 1000
    }
}
