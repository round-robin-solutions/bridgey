package dev.bridgey.android

/**
 * Files that move together and share one card: everything picked in one send, or files arriving one after another from
 * the same device. [id] is the first file's transfer ID, so its card keeps its place when a second file joins. [total]
 * counts the files that arrived, are still moving or can be retried; a cancelled or lost file leaves it. An arriving
 * batch grows, because the sender never says how many files it has.
 */
data class TransferBatch(val id: String, val total: Int, val photos: Boolean = false)

/** An arriving file joins the last batch from its device while this little time has passed since its last file. */
internal const val INCOMING_BATCH_GAP_MILLIS = 10_000L

/** A guard only: this many files can wait for Retry at once. */
private const val MAX_RETRYABLE_TRANSFERS = 500

private val PhotoExtensions = setOf("jpg", "jpeg", "png", "heic", "heif", "webp", "gif", "avif", "dng", "bmp")

internal fun isPhotoName(name: String): Boolean = name.substringAfterLast('.', "").lowercase() in PhotoExtensions

/** The batch of one send: none for a single file. */
internal fun outgoingBatch(ids: List<String>): TransferBatch? = if (ids.size > 1) TransferBatch(ids.first(), ids.size) else null

/** After [id]'s row changed: a file that starts to arrive joins its batch, one that ended for good leaves it. */
internal fun batched(transfers: Map<String, FileTransferState>, id: String, nowMillis: Long): Map<String, FileTransferState> {
    val row = transfers[id] ?: return transfers
    if (row.active) return if (row.outgoing == false && row.batch == null && row.kind == TransferKind.FILE) joinIncoming(transfers, row, nowMillis) else transfers
    val arrived = row.outcome == TransferEnd.SENT || row.outcome == TransferEnd.RECEIVED
    return if (arrived || row.retryable) transfers else leaveBatch(transfers, id)
}

private fun joinIncoming(transfers: Map<String, FileTransferState>, row: FileTransferState, nowMillis: Long): Map<String, FileTransferState> {
    val current = transfers.values.filter {
        it.outgoing == false && it.batch != null && it.deviceId == row.deviceId &&
            (it.active || (it.outcome == TransferEnd.RECEIVED && nowMillis - it.lastProgressAtMillis in 0 until INCOMING_BATCH_GAP_MILLIS))
    }.maxByOrNull(FileTransferState::startedAtMillis)?.batch
    val photo = isPhotoName(row.name)
    val joined = current?.let { it.copy(total = it.total + 1, photos = it.photos && photo) } ?: TransferBatch(row.id, 1, photo)
    return transfers.mapValues { (id, other) -> if (id == row.id || other.batch?.id == joined.id) other.copy(batch = joined) else other }
}

/** [id] no longer counts in its batch: "4 of 30" becomes "4 of 29". */
internal fun leaveBatch(transfers: Map<String, FileTransferState>, id: String): Map<String, FileTransferState> {
    val batch = transfers[id]?.batch ?: return transfers
    return transfers.mapValues { (otherId, other) ->
        when {
            otherId == id -> other.copy(batch = null)
            other.batch != null && other.batch.id == batch.id -> other.copy(batch = other.batch.copy(total = other.batch.total - 1))
            else -> other
        }
    }
}

/** One send turned out to hold photos only, once the names are known. */
internal fun markPhotos(transfers: Map<String, FileTransferState>, batchId: String): Map<String, FileTransferState> =
    transfers.mapValues { (_, row) -> if (row.batch != null && row.batch.id == batchId) row.copy(batch = row.batch.copy(photos = true)) else row }

/**
 * The rows to keep: those still running, every one that can be retried (a dropped connection can interrupt a hundred
 * at once, and each must go again) and the newest [MAX_TRANSFER_HISTORY] of the rest.
 */
internal fun retainedTransfers(transfers: Map<String, FileTransferState>): Map<String, FileTransferState> {
    val (active, ended) = transfers.values.partition(FileTransferState::active)
    val (retryable, history) = ended.sortedByDescending(FileTransferState::startedAtMillis).partition(FileTransferState::retryable)
    return (active + retryable.take(MAX_RETRYABLE_TRANSFERS) + history.take(MAX_TRANSFER_HISTORY)).associateBy(FileTransferState::id)
}
