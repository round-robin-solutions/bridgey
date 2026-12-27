package dev.bridgey.android.ui.attach

import dev.bridgey.android.browse.MediaItem

/**
 * The photos and videos behind the picks. The grid holds only the pages loaded so far and starts again at the first one
 * when a new photo arrives, so a pick is looked up by its ID when the grid does not show it.
 */
object MediaPicks {
    fun mediaId(key: String): Long? = key.takeIf { it.startsWith(AttachKeys.MEDIA) }?.removePrefix(AttachKeys.MEDIA)?.toLongOrNull()

    /** Every picked item by key. Missing from the result: deleted, or no longer shared with Bridgey. [lookUp] reads storage. */
    fun resolve(selection: List<String>, known: Collection<MediaItem>, lookUp: (Long) -> MediaItem?): Map<String, MediaItem> {
        val ids = selection.mapNotNull { key -> mediaId(key)?.let { key to it } }
        if (ids.isEmpty()) return emptyMap()
        val byId = known.associateBy { it.mediaId }
        val found = LinkedHashMap<String, MediaItem>()
        ids.forEach { (key, id) -> (byId[id] ?: lookUp(id))?.let { found[key] = it } }
        return found
    }
}
