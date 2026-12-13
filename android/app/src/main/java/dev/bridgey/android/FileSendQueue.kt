package dev.bridgey.android

/**
 * Parallel files (draft files_parallel_draft1; docs/protocol.md "Draft: parallel files"). Between two peers that both
 * show the key a sender keeps up to [PARALLEL_FILES] single files in progress at once, offered in queue order, and their
 * binary chunks share the peer's one byte window. Peers without the key keep one file at a time. A capability, so the
 * app advertises it whenever it supports it. Folder entries and clipboard files keep their own rules.
 */
internal const val FILES_PARALLEL_FEATURE_KEY = "files_parallel_draft1"

/** Single files in progress at once to a peer with parallel files on. */
internal const val PARALLEL_FILES = 4

/**
 * Orders outgoing files: up to [capacity] are in progress at once (1, one after another, unless parallel files are on
 * with the peer), started in queue order. The next file starts once one in progress completes, fails, or is cancelled.
 * Each file still uses its own `files.offer`.
 */
internal class FileSendQueue<T>(capacity: Int = 1) {
    private val pending = ArrayDeque<Pair<String, T>>()
    private val current = LinkedHashSet<String>()

    /** How many files may be in progress at once. Lowering it ends no file; fewer start until the rest finish. */
    var capacity: Int = capacity.coerceAtLeast(1)
        @Synchronized get
        @Synchronized set(value) { field = value.coerceAtLeast(1) }

    /** The files in progress, in the order they started. */
    @Synchronized fun currentIds(): List<String> = current.toList()

    @Synchronized fun pendingIds(): List<String> = pending.map { it.first }

    @Synchronized fun isEmpty(): Boolean = current.isEmpty() && pending.isEmpty()

    @Synchronized fun enqueue(id: String, item: T) {
        if (id in current || pending.any { it.first == id }) return
        pending.addLast(id to item)
    }

    /** Returns the next file to start, or null while [capacity] files are in progress or nothing is waiting. */
    @Synchronized fun startNext(): Pair<String, T>? {
        if (current.size >= capacity) return null
        val next = pending.removeFirstOrNull() ?: return null
        current += next.first
        return next
    }

    /** Marks a file in progress as done. Returns false when the ID is not in progress. */
    @Synchronized fun finish(id: String): Boolean = current.remove(id)

    /** Removes a file that has not started yet. */
    @Synchronized fun removePending(id: String): Boolean = pending.removeAll { it.first == id }

    /** Removes every file that has not started yet and returns their IDs in queue order. */
    @Synchronized fun removeAllPending(): List<String> = pendingIds().also { pending.clear() }

    /** Forgets the files in progress and waiting and returns their IDs, those in progress first. */
    @Synchronized fun removeAll(): List<String> = (current.toList() + pendingIds()).also {
        current.clear()
        pending.clear()
    }
}

/** Transfers that get an ongoing notification: running ones only. Queued files wait silently until they start. */
internal fun notifiableTransfers(transfers: Map<String, FileTransferState>): List<FileTransferState> =
    transfers.values.filter { it.active && !it.queued }
