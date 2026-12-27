package dev.bridgey.android

import android.content.ContentResolver
import android.content.ContentUris
import android.database.Cursor
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.MediaStore
import kotlin.math.abs
import kotlinx.coroutines.delay

/*
 * Send last screenshot or recording, the small button in the connection notification: finds the newest screenshot or
 * screen recording on this phone, at any age. Matching and the choice are pure ([isShot], [pickLastShot],
 * [LastShotFinder]) so they are unit tested with a fake MediaStore. [LastShotSender] sends what is found.
 */

internal enum class ShotKind(
    /** How long a tap waits for one that is still being written. A recording is finalised after it stops. */
    val waitMillis: Long,
    /** One still unwritten this long after it appeared was abandoned, and may not hide the ones before it. */
    val abandonedMillis: Long,
) {
    SCREENSHOT(waitMillis = 1_000L, abandonedMillis = 60_000L),
    RECORDING(waitMillis = 10_000L, abandonedMillis = 24 * 60 * 60_000L),
}

internal const val SHOT_POLL_MILLIS = 200L

/** The phone clock and MediaStore can disagree a little. */
private const val CLOCK_SKEW_MILLIS = 5_000L

/** DATE_TAKEN is used (it has milliseconds) only when it agrees with DATE_ADDED this closely. */
private const val DATE_TAKEN_AGREEMENT_MILLIS = 5_000L

/** One MediaStore image or video row, only the columns the choice needs. */
internal data class ShotRow(
    val kind: ShotKind,
    val id: Long,
    /** RELATIVE_PATH (Android 10+), for example "DCIM/Screenshots/". */
    val relativePath: String?,
    /** BUCKET_DISPLAY_NAME, for example "Screenshots". */
    val bucket: String?,
    /** DATA (Android 9 and older), the file path. */
    val dataPath: String?,
    val dateAddedSeconds: Long,
    val dateModifiedSeconds: Long,
    val dateTakenMillis: Long,
    val size: Long,
    val pending: Boolean,
    val mime: String?,
    val name: String?,
) {
    /** A screenshot among the images, or a screen recording among the videos. */
    val isShot: Boolean
        get() = when (kind) {
            ShotKind.SCREENSHOT -> isScreenshot(relativePath, bucket, dataPath)
            ShotKind.RECORDING -> isScreenRecording(relativePath, bucket, dataPath, name)
        }

    /** When it appeared: DATE_TAKEN when it agrees with DATE_ADDED (EXIF can carry a wrong zone), else DATE_ADDED. */
    val addedMillis: Long
        get() {
            val added = dateAddedSeconds * 1000
            return when {
                added <= 0 -> dateTakenMillis
                dateTakenMillis > 0 && abs(dateTakenMillis - added) <= DATE_TAKEN_AGREEMENT_MILLIS -> dateTakenMillis
                else -> added
            }
        }

    /**
     * When it was made. A recording is made when it stops, but some recorders add the file when they start: its last
     * change is the later of the two. A file dated in the future says nothing.
     */
    fun madeMillis(nowMillis: Long): Long {
        val changed = dateModifiedSeconds * 1000
        return if (kind == ShotKind.RECORDING && changed in addedMillis..nowMillis + CLOCK_SKEW_MILLIS) changed else addedMillis
    }

    /** Written: not pending and has bytes. */
    val ready: Boolean get() = !pending && size > 0

    fun abandoned(nowMillis: Long): Boolean = !ready && nowMillis - addedMillis > kind.abandonedMillis
}

private const val SCREENSHOTS = "screenshots"

/** What makers call the folder, without case, spaces, hyphens and underscores. */
private val RECORDING_FOLDERS = setOf("screenrecord", "screenrecorder", "screenrecording", "screenrecordings", "screencast")

/**
 * Recorders that save straight into Movies: Screen_Recording_2026..., Screenrecorder-2026..., screen-20261227-101500.mp4,
 * and OnePlus's Record_2026-12-27-10-15-00.mp4, with its whole date and time.
 */
private val RECORDING_NAME =
    Regex("^(screen_recording_|screenrecorder-|screen-20\\d{2}|record_20\\d{2}-\\d{2}-\\d{2}-\\d{2}-\\d{2})", RegexOption.IGNORE_CASE)

/** The folders a file is in, lower case: the segments of its path, and its bucket. DATA ends with the file name. */
private fun folders(relativePath: String?, bucket: String?, dataPath: String?): List<String> {
    fun segments(path: String?) = path.orEmpty().split('/', '\\').filter(String::isNotEmpty)
    return (segments(relativePath) + segments(dataPath).dropLast(1) + listOfNotNull(bucket?.trim())).map(String::lowercase)
}

/** Download holds what other people and devices sent, Bridgey's own received files included: never made on this phone. */
private fun List<String>.received(): Boolean = "download" in this

/** DCIM/Screenshots, Pictures/Screenshots (OxygenOS uses either), any folder or bucket named "Screenshots". */
internal fun isScreenshot(relativePath: String?, bucket: String?, dataPath: String?): Boolean =
    folders(relativePath, bucket, dataPath).let { SCREENSHOTS in it && !it.received() }

/**
 * A video in a screen recorder's folder or in Screenshots, or one with a recorder's file name. A name that says less,
 * such as Record_1.mp4, counts only through its folder.
 */
internal fun isScreenRecording(relativePath: String?, bucket: String?, dataPath: String?, name: String?): Boolean {
    val folders = folders(relativePath, bucket, dataPath)
    if (folders.received()) return false
    return folders.any { it == SCREENSHOTS || it.filterNot { c -> c == ' ' || c == '-' || c == '_' } in RECORDING_FOLDERS } ||
        name != null && RECORDING_NAME.containsMatchIn(name)
}

internal sealed interface ShotPick {
    /** No screenshot and no recording on this phone. */
    data object None : ShotPick

    data class Ready(val row: ShotRow) : ShotPick

    /** The newest one is still being written. */
    data class Writing(val row: ShotRow) : ShotPick
}

/** The newest of all screenshots and recordings. While it is being written an older one never goes instead. */
internal fun pickLastShot(rows: List<ShotRow>, nowMillis: Long): ShotPick {
    val newest = rows.filter { it.isShot && !it.abandoned(nowMillis) }
        .maxWithOrNull(compareBy<ShotRow>({ it.madeMillis(nowMillis) }, { it.id })) ?: return ShotPick.None
    return if (newest.ready) ShotPick.Ready(newest) else ShotPick.Writing(newest)
}

/** Where screenshots and recordings are listed: MediaStore on the phone, a fake in tests. */
internal fun interface ShotSource {
    /** The newest rows of [kind] that are shots, pending ones included where Android shows them. */
    fun newest(kind: ShotKind): List<ShotRow>
}

/** Finds the one to send, waiting for the newest while it is being written ([ShotKind.waitMillis]). */
internal class LastShotFinder(
    private val source: ShotSource,
    private val now: () -> Long = System::currentTimeMillis,
    private val sleep: suspend (Long) -> Unit = { delay(it) },
) {
    /** [ShotPick.Writing] when it was not finished in time. [onWaiting] runs once, when a wait starts. */
    suspend fun find(onWaiting: (ShotKind) -> Unit = {}): ShotPick {
        var waited = 0L
        while (true) {
            // Listed again each time: a recorder may replace the row when it finishes the file.
            val rows = ShotKind.entries.flatMap { kind -> runCatching { source.newest(kind) }.getOrDefault(emptyList()) }
            val pick = pickLastShot(rows, now())
            if (pick !is ShotPick.Writing || waited >= pick.row.kind.waitMillis) return pick
            if (waited == 0L) onWaiting(pick.row.kind)
            sleep(SHOT_POLL_MILLIS)
            waited += SHOT_POLL_MILLIS
        }
    }
}

internal fun ShotRow.uri(): Uri = ContentUris.withAppendedId(collection(kind), id)

/** A screenshot as a clip for the clipboard-files offer path, so it pastes on the computer as an image. */
internal fun ShotRow.asClip(): LocalClip.Items {
    val mime = mime?.takeIf { validMime(it) && it.startsWith("image/", ignoreCase = true) } ?: "image/png"
    return LocalClip.Items(listOf(LocalClipItem(uri().toString(), mime, name, size)), sensitive = false)
}

private fun collection(kind: ShotKind): Uri = when (kind) {
    ShotKind.SCREENSHOT -> MediaStore.Images.Media.EXTERNAL_CONTENT_URI
    ShotKind.RECORDING -> MediaStore.Video.Media.EXTERNAL_CONTENT_URI
}

/**
 * What MediaStore is asked for, as columns and LIKE patterns, so years of camera photos are never read. Wider than
 * [ShotRow.isShot], which decides: every folder and name that counts has "screen" in it, except OnePlus's Record_20....
 */
internal fun shotTerms(kind: ShotKind, pathColumn: String): List<Pair<String, String>> = buildList {
    listOf(pathColumn, MediaStore.Images.Media.BUCKET_DISPLAY_NAME, MediaStore.Images.Media.DISPLAY_NAME).forEach { add(it to "%screen%") }
    if (kind == ShotKind.RECORDING) add(MediaStore.Images.Media.DISPLAY_NAME to "record_20%")
}

/** MediaStore images and videos, newest first; pending rows included on Android 10+ where the provider shows them. */
internal class MediaStoreShotSource(private val resolver: ContentResolver) : ShotSource {
    // The image and video tables name these columns the same.
    private val projection: Array<String> = buildList {
        add(MediaStore.Images.Media._ID)
        add(MediaStore.Images.Media.DATE_ADDED)
        add(MediaStore.Images.Media.DATE_MODIFIED)
        add(MediaStore.Images.Media.DATE_TAKEN)
        add(MediaStore.Images.Media.SIZE)
        add(MediaStore.Images.Media.MIME_TYPE)
        add(MediaStore.Images.Media.DISPLAY_NAME)
        add(MediaStore.Images.Media.BUCKET_DISPLAY_NAME)
        if (Build.VERSION.SDK_INT >= 29) {
            add(MediaStore.Images.Media.RELATIVE_PATH)
            add(MediaStore.Images.Media.IS_PENDING)
        } else {
            @Suppress("DEPRECATION")
            add(MediaStore.Images.Media.DATA)
        }
    }.toTypedArray()

    override fun newest(kind: ShotKind): List<ShotRow> {
        val collection = collection(kind)
        @Suppress("DEPRECATION")
        val path = if (Build.VERSION.SDK_INT >= 29) MediaStore.Images.Media.RELATIVE_PATH else MediaStore.Images.Media.DATA
        val terms = shotTerms(kind, path)
        val selection = terms.joinToString(" OR ") { (column, _) -> "$column LIKE ?" }
        val args = terms.map { (_, pattern) -> pattern }.toTypedArray()
        val order = "${MediaStore.Images.Media.DATE_ADDED} DESC, ${MediaStore.Images.Media._ID} DESC"
        val cursor = if (Build.VERSION.SDK_INT >= 30) {
            resolver.query(
                collection,
                projection,
                Bundle().apply {
                    putString(ContentResolver.QUERY_ARG_SQL_SELECTION, selection)
                    putStringArray(ContentResolver.QUERY_ARG_SQL_SELECTION_ARGS, args)
                    putString(ContentResolver.QUERY_ARG_SQL_SORT_ORDER, order)
                    putInt(MediaStore.QUERY_ARG_MATCH_PENDING, MediaStore.MATCH_INCLUDE)
                },
                null,
            )
        } else {
            @Suppress("DEPRECATION")
            val uri = if (Build.VERSION.SDK_INT == 29) MediaStore.setIncludePending(collection) else collection
            resolver.query(uri, projection, selection, args, order)
        }
        val rows = ArrayList<ShotRow>()
        cursor?.use { c ->
            while (rows.size < NEWEST_ROWS && c.moveToNext()) {
                val row = c.row(kind)
                if (row.isShot) rows += row
            }
        }
        return rows
    }

    private fun Cursor.row(kind: ShotKind): ShotRow {
        fun long(column: String): Long = getColumnIndex(column).takeIf { it >= 0 && !isNull(it) }?.let { getLong(it) } ?: 0L
        fun string(column: String): String? = getColumnIndex(column).takeIf { it >= 0 && !isNull(it) }?.let { getString(it) }
        @Suppress("DEPRECATION")
        val data = if (Build.VERSION.SDK_INT < 29) string(MediaStore.Images.Media.DATA) else null
        return ShotRow(
            kind = kind,
            id = long(MediaStore.Images.Media._ID),
            relativePath = if (Build.VERSION.SDK_INT >= 29) string(MediaStore.Images.Media.RELATIVE_PATH) else null,
            bucket = string(MediaStore.Images.Media.BUCKET_DISPLAY_NAME),
            dataPath = data,
            dateAddedSeconds = long(MediaStore.Images.Media.DATE_ADDED),
            dateModifiedSeconds = long(MediaStore.Images.Media.DATE_MODIFIED),
            dateTakenMillis = long(MediaStore.Images.Media.DATE_TAKEN),
            size = long(MediaStore.Images.Media.SIZE),
            pending = Build.VERSION.SDK_INT >= 29 && long(MediaStore.Images.Media.IS_PENDING) != 0L,
            mime = string(MediaStore.Images.Media.MIME_TYPE),
            name = string(MediaStore.Images.Media.DISPLAY_NAME),
        )
    }

    private companion object {
        /** More than one, since the last one added need not be the last one finished. */
        const val NEWEST_ROWS = 20
    }
}
