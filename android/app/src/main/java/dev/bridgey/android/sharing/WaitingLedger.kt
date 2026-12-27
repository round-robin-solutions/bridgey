package dev.bridgey.android.sharing

import dev.bridgey.android.FileTransferState
import dev.bridgey.android.TransferEnd
import org.json.JSONArray
import org.json.JSONObject

/** One file for a computer that was away when it was sent, or left in the middle. Its [id] is the ID of its transfer row. */
internal data class WaitingFile(
    val id: String,
    val deviceId: String,
    val deviceName: String,
    val uri: String,
    val name: String,
    val createdAtMillis: Long,
    val stage: Stage = Stage.WAITING,
    /** Bridgey took Android's lasting read grant for this file, so it gives it back when the file is done. */
    val ownsRead: Boolean = false,
) {
    enum class Stage {
        /** The computer is away; nothing was offered to it. */
        WAITING,

        /** In the send queue, or on its way. */
        SENDING,

        /** Every byte went and the computer was asked to save it: from here it may have arrived. */
        CONFIRMING,

        /** It failed where the person saw it, with Retry. Never sent again by itself. */
        FAILED,
    }
}

/**
 * The files that wait for their computer (Send when it reconnects), in the order they were sent. Pure, so the rules are
 * tested without Android: a file goes once, waits at most 24 hours, and a restart in the middle of a send only starts it
 * again when the computer cannot have it yet.
 */
internal data class WaitingLedger(val files: List<WaitingFile> = emptyList()) {
    /** Null when it would hold more than [MAX_FILES]. */
    fun add(more: List<WaitingFile>): WaitingLedger? =
        if (files.size + more.size > MAX_FILES) null else WaitingLedger(files + more)

    /** Sends a dropped connection stopped. Never refused for want of room; one that waited for its computer is here already. */
    fun interrupted(more: List<WaitingFile>): WaitingLedger {
        val known = files.mapTo(HashSet()) { it.id }
        return WaitingLedger(files + more.filter { it.id !in known })
    }

    fun due(deviceId: String, now: Long): List<WaitingFile> =
        files.filter { it.deviceId == deviceId && it.stage == WaitingFile.Stage.WAITING && !isExpired(it, now) }

    fun expired(now: Long): List<WaitingFile> = files.filter { it.stage == WaitingFile.Stage.WAITING && isExpired(it, now) }

    fun nextExpiry(): Long? = files.filter { it.stage == WaitingFile.Stage.WAITING }.minOfOrNull { it.createdAtMillis + LIFETIME_MILLIS }

    fun moved(ids: Set<String>, stage: WaitingFile.Stage): WaitingLedger =
        WaitingLedger(files.map { if (it.id in ids) it.copy(stage = stage) else it })

    /** Retry, by hand or on reconnect, gives a file a new transfer. */
    fun replaced(oldId: String, newId: String): WaitingLedger =
        WaitingLedger(files.map { if (it.id == oldId) it.copy(id = newId, stage = WaitingFile.Stage.SENDING) else it })

    fun without(ids: Set<String>): WaitingLedger = WaitingLedger(files.filterNot { it.id in ids })

    /** After the transfer rows changed: what arrived, was cancelled or was put away is done. */
    fun settled(rows: Map<String, FileTransferState>): WaitingLedger {
        val next = files.mapNotNull { file ->
            val row = rows[file.id]
            when {
                row == null -> null
                // An interrupted file goes again by itself, or with Retry.
                row.active || row.outcome == TransferEnd.INTERRUPTED -> file
                row.outcome == TransferEnd.FAILED && row.retryable -> file.copy(stage = WaitingFile.Stage.FAILED)
                else -> null
            }
        }
        return if (next == files) this else WaitingLedger(next)
    }

    /** What a new process does with what the last one left. */
    data class Restart(val ledger: WaitingLedger, val unsure: List<WaitingFile>, val dropped: List<WaitingFile>)

    fun restarted(now: Long, newId: () -> String): Restart {
        val waiting = files.filter { it.stage == WaitingFile.Stage.WAITING || it.stage == WaitingFile.Stage.SENDING }.map {
            // A clock set back must not keep a file for longer than a day.
            val created = it.createdAtMillis.coerceAtMost(now)
            if (it.stage == WaitingFile.Stage.SENDING) it.copy(id = newId(), stage = WaitingFile.Stage.WAITING, createdAtMillis = created)
            else it.copy(createdAtMillis = created)
        }
        return Restart(
            WaitingLedger(waiting),
            unsure = files.filter { it.stage == WaitingFile.Stage.CONFIRMING },
            dropped = files.filter { it.stage == WaitingFile.Stage.CONFIRMING || it.stage == WaitingFile.Stage.FAILED },
        )
    }

    fun encode(): ByteArray = JSONObject().put("v", 1).put(
        "files",
        JSONArray().apply {
            files.forEach {
                put(
                    JSONObject().put("id", it.id).put("device", it.deviceId).put("deviceName", it.deviceName).put("uri", it.uri)
                        .put("name", it.name).put("created", it.createdAtMillis).put("stage", it.stage.name).put("ownsRead", it.ownsRead),
                )
            }
        },
    ).toString().toByteArray(Charsets.UTF_8)

    companion object {
        const val LIFETIME_MILLIS = 24L * 60 * 60 * 1000
        const val MAX_FILES = 1_000

        fun isExpired(file: WaitingFile, now: Long): Boolean = now - file.createdAtMillis >= LIFETIME_MILLIS

        /** A damaged file or row is left out; the rest still loads. */
        fun decode(bytes: ByteArray?): WaitingLedger = runCatching {
            val array = JSONObject(String(bytes ?: return WaitingLedger(), Charsets.UTF_8)).getJSONArray("files")
            WaitingLedger(
                (0 until array.length()).mapNotNull { index ->
                    runCatching {
                        val json = array.getJSONObject(index)
                        WaitingFile(
                            json.getString("id"), json.getString("device"), json.optString("deviceName"), json.getString("uri"),
                            json.optString("name"), json.getLong("created"),
                            WaitingFile.Stage.entries.first { it.name == json.getString("stage") }, json.optBoolean("ownsRead"),
                        )
                    }.getOrNull()
                }.distinctBy { it.id },
            )
        }.getOrDefault(WaitingLedger())
    }
}
