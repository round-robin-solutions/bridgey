package dev.bridgey.android.clipboard

import dev.bridgey.android.ClipItemKind
import dev.bridgey.android.ClipOffer
import dev.bridgey.android.ClipOfferItem
import dev.bridgey.android.ClipSource
import dev.bridgey.android.ClipSourceOpener
import dev.bridgey.android.LocalClip
import dev.bridgey.android.ReceivedClipOffer
import dev.bridgey.android.activity.joinDeviceNames
import java.io.ByteArrayOutputStream
import java.util.UUID

/**
 * Copies on their way to other devices. A copy is kept in the history once a device takes it, as one entry however many
 * devices it went to; each further device adds its name.
 */
internal class ClipHistorySends(
    private val store: ClipHistoryStore,
    /** " and ", in the app's language. */
    private val and: () -> String,
    /** Reads an image and records it off the session's thread. */
    private val background: (() -> Unit) -> Unit,
) {
    private class Held(var contents: List<() -> ClipContent?>) {
        val ids = contents.map { UUID.randomUUID().toString() }
        val devices = LinkedHashMap<String, String>()
        var started = false
    }

    private val held = LinkedHashMap<String, Held>()

    /** Send [groupId] starts; called again for another device of the same copy it changes nothing. */
    fun hold(groupId: String, sensitive: Boolean, contents: List<() -> ClipContent?>) {
        if (sensitive || contents.isEmpty() || store.paused.value) return
        synchronized(held) {
            if (groupId in held) return
            held[groupId] = Held(contents)
            while (held.size > KEPT_GROUPS) held.remove(held.keys.first())
        }
    }

    /** A device has the copy. */
    fun delivered(groupId: String, deviceId: String, deviceName: String) {
        val (copy, contents) = synchronized(held) {
            val copy = held[groupId] ?: return
            copy.devices[deviceId] = deviceName
            if (copy.started) return rename(copy)
            copy.started = true
            (copy to copy.contents).also { copy.contents = emptyList() }
        }
        background {
            contents.forEachIndexed { index, content ->
                content()?.let { store.record(it, ClipDirection.SENT, deviceId, names(copy), id = copy.ids[index]) }
            }
            // A device that answered while an image was being read.
            synchronized(held) { rename(copy) }
        }
    }

    private fun rename(copy: Held) = copy.ids.forEach { store.rename(it, names(copy)) }

    private fun names(copy: Held): String = synchronized(held) { joinDeviceNames(copy.devices.values.toList(), and()) }

    private companion object {
        const val KEPT_GROUPS = 16
    }
}

/** What the history may keep of a clip being sent: its text, or its images. Files never. Read only once a device has it. */
internal fun historyContents(clip: LocalClip, offer: ClipOffer, sources: List<ClipSource>, opener: ClipSourceOpener): List<() -> ClipContent?> =
    when (clip) {
        is LocalClip.Text -> listOf({ ClipContent.Text(clip.text) })
        is LocalClip.Items -> offer.items.zip(sources)
            .filter { (item, _) -> item.kind == ClipItemKind.IMAGE && item.size <= ClipHistoryRules.MAX_ITEM_BYTES }
            .map { (item, source) -> { readBounded(opener, source)?.let { ClipContent.Image(it, item.mime) } } }
        LocalClip.Own -> emptyList()
    }

/** Null when the app that owns the image took its access back, or it is larger than it said. */
private fun readBounded(opener: ClipSourceOpener, source: ClipSource): ByteArray? = runCatching {
    opener.open(source).use { input ->
        val output = ByteArrayOutputStream()
        val buffer = ByteArray(64 * 1024)
        while (true) {
            val count = input.read(buffer)
            if (count < 0) break
            if (output.size() + count > ClipHistoryRules.MAX_ITEM_BYTES) return@runCatching null
            output.write(buffer, 0, count)
        }
        output.toByteArray()
    }
}.getOrNull()

/** An item of a received offer that is here: an inline one with the offer, or a pushed or pasted one once it arrived whole. */
internal fun ClipHistoryStore.keepReceived(received: ReceivedClipOffer, item: ClipOfferItem, data: () -> ByteArray) {
    if (received.offer.sensitive || paused.value || item.size > ClipHistoryRules.MAX_ITEM_BYTES) return
    if (item.kind != ClipItemKind.TEXT && item.kind != ClipItemKind.IMAGE) return
    // Superseded this instant: nothing to keep.
    val bytes = runCatching(data).getOrNull() ?: return
    val content = if (item.kind == ClipItemKind.TEXT) ClipContent.Text(bytes.toString(Charsets.UTF_8)) else ClipContent.Image(bytes, item.mime)
    record(content, ClipDirection.RECEIVED, received.deviceId, received.peerName)
}
