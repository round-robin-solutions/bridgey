package dev.bridgey.android.ui

import android.content.ContentUris
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.net.Uri
import android.os.Build
import android.provider.DocumentsContract
import android.provider.MediaStore
import android.util.LruCache
import android.util.Size
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import dev.bridgey.android.activity.ActivityItem
import dev.bridgey.android.activity.ActivityKind
import dev.bridgey.android.files.ReceivedFileActions
import java.io.FileNotFoundException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext

/** App icons and small pictures for the timeline's 40 dp tiles: decoded small, off the main thread, two at a time, and kept. */
internal object TimelineImages {
    /** 40 dp at the densest screens (4x). */
    private const val EDGE = 160
    private const val CACHE_BYTES = 6 * 1024 * 1024

    private val cache = object : LruCache<String, ImageBitmap>(CACHE_BYTES) {
        override fun sizeOf(key: String, value: ImageBitmap): Int = (value.width * value.height * 4).coerceAtLeast(1)
    }
    private val gate = Semaphore(2)

    fun appKey(packageName: String) = "app:$packageName"
    fun fileKey(uri: String) = "file:$uri"

    fun cached(key: String?): ImageBitmap? = key?.let(cache::get)

    suspend fun load(context: Context, key: String): ImageBitmap? = cached(key) ?: withContext(Dispatchers.IO) {
        gate.withPermit {
            cached(key) ?: runCatching {
                if (key.startsWith("app:")) appIcon(context, key.removePrefix("app:")) else thumbnail(context, Uri.parse(key.removePrefix("file:")))
            }.getOrNull()?.asImageBitmap()?.also { cache.put(key, it) }
        }
    }

    private fun appIcon(context: Context, packageName: String): Bitmap {
        val icon = context.packageManager.getApplicationIcon(packageName)
        return Bitmap.createBitmap(EDGE, EDGE, Bitmap.Config.ARGB_8888).also { bitmap ->
            icon.setBounds(0, 0, EDGE, EDGE)
            icon.draw(Canvas(bitmap))
        }
    }

    private fun thumbnail(context: Context, uri: Uri): Bitmap? =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) context.contentResolver.loadThumbnail(uri, Size(EDGE, EDGE), null) else null
}

/** Whether what a row received is still where it was saved. Off the main thread only. */
internal object SavedPlaces {
    fun check(context: Context, item: ActivityItem): SavedPlace {
        val target = item.target
        if (item.kind != ActivityKind.FILE_RECEIVED) {
            return if (target == null) SavedPlace(null, SavedState.UNKNOWN) else SavedPlace(target, folderState(context, Uri.parse(target)))
        }
        if (target != null) {
            return SavedPlace(target, if (ReceivedFileActions.exists(context, Uri.parse(target))) SavedState.HERE else SavedState.GONE)
        }
        val found = runCatching { findByName(context, item) }.getOrNull()
        return SavedPlace(found?.toString(), if (found != null) SavedState.HERE else SavedState.UNKNOWN)
    }

    private fun folderState(context: Context, uri: Uri): SavedState = runCatching {
        context.contentResolver.query(uri, arrayOf(DocumentsContract.Document.COLUMN_DOCUMENT_ID), null, null, null)?.use { it.moveToFirst() }
    }.fold(
        onSuccess = { found ->
            when (found) {
                true -> SavedState.HERE
                false -> SavedState.GONE
                null -> SavedState.UNKNOWN
            }
        },
        // The storage provider answers a missing folder with one of these; anything else says nothing about the folder.
        onFailure = { if (it is IllegalArgumentException || it is FileNotFoundException) SavedState.GONE else SavedState.UNKNOWN },
    )

    /** A row from before addresses were stored: the one file of that name saved in Download/Bridgey around then. */
    private fun findByName(context: Context, item: ActivityItem): Uri? {
        val name = item.fileName ?: return null
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return null
        val collection = MediaStore.Downloads.EXTERNAL_CONTENT_URI
        val seconds = item.atMillis / 1000
        return context.contentResolver.query(
            collection,
            arrayOf(MediaStore.MediaColumns._ID),
            "${MediaStore.MediaColumns.RELATIVE_PATH} LIKE ? AND ${MediaStore.MediaColumns.DISPLAY_NAME} = ? AND " +
                "${MediaStore.MediaColumns.DATE_ADDED} BETWEEN ? AND ?",
            // Added when the transfer started, which can be hours before the row for a large file.
            arrayOf("Download/Bridgey/%", name, (seconds - 24 * 60 * 60).toString(), (seconds + 60).toString()),
            null,
        )?.use { cursor -> if (cursor.count == 1 && cursor.moveToFirst()) ContentUris.withAppendedId(collection, cursor.getLong(0)) else null }
    }
}
