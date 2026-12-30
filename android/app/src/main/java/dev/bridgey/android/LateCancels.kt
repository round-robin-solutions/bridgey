package dev.bridgey.android

import java.io.File
import java.util.UUID
import org.json.JSONArray
import org.json.JSONObject

/** A file or folder cancelled here while the other device was away. [id] is its transfer ID there. */
internal data class LateCancel(val peer: String, val folder: Boolean, val id: String, val atMillis: Long)

/**
 * Cancels the other device has not heard yet: it is told once when it is back, so the part of a file it kept goes at once
 * instead of after its 24 hours. A private file, so a restart does not lose them. IDs only, no names.
 */
internal class LateCancels(file: File, private val clock: () -> Long = System::currentTimeMillis) {
    private val file = ResumeRecordFile(file)
    private var list: List<LateCancel>? = null

    private fun loaded(): List<LateCancel> = list ?: decode(file.read()).also { list = it }

    private fun save(next: List<LateCancel>) {
        if (next == loaded()) return
        list = next
        file.write(encode(next))
    }

    @Synchronized fun add(peer: String, folder: Boolean, id: String) =
        save((loaded().filter { it.id != id } + LateCancel(peer, folder, id, clock())).takeLast(MAX))

    /** What [peer] has not heard yet; it leaves the list. */
    @Synchronized fun take(peer: String): List<LateCancel> {
        val now = clock()
        val fresh = loaded().filter { now - it.atMillis in 0 until FileResume.LIFETIME_MILLIS }
        val mine = fresh.filter { it.peer == peer }
        save(fresh - mine.toSet())
        return mine
    }

    @Synchronized fun forget(peer: String) = save(loaded().filter { it.peer != peer })

    companion object {
        const val FILE_NAME = "late-cancels.json"
        private const val MAX = 200

        fun encode(list: List<LateCancel>): ByteArray = JSONObject().put("version", 1).put("cancels", JSONArray(list.map {
            JSONObject().put("peer", it.peer).put("folder", it.folder).put("id", it.id).put("at", it.atMillis)
        })).toString().toByteArray(Charsets.UTF_8)

        /** A bad entry is left out on its own; a file this build cannot read is an empty list. */
        fun decode(bytes: ByteArray?): List<LateCancel> {
            val array = bytes?.let(::strictJsonObject)?.takeIf { jsonInteger(it.opt("version")) == 1L }?.optJSONArray("cancels") ?: return emptyList()
            return (0 until minOf(array.length(), MAX)).mapNotNull { index ->
                val o = array.optJSONObject(index) ?: return@mapNotNull null
                val id = (o.opt("id") as? String)?.takeIf { runCatching { UUID.fromString(it) }.isSuccess } ?: return@mapNotNull null
                LateCancel(o.opt("peer") as? String ?: return@mapNotNull null, o.opt("folder") as? Boolean ?: return@mapNotNull null, id,
                    jsonInteger(o.opt("at")) ?: return@mapNotNull null)
            }
        }
    }
}
