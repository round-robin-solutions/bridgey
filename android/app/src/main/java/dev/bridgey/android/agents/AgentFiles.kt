package dev.bridgey.android.agents

/**
 * Files the person sends to a server from this phone (files only, always on a tap). Everything else still follows
 * [phoneMaySendToAgent]: this phone starts nothing else towards an agent. A session carries the frames of a file only
 * for the transfers the person started on it, so no other path (clipboard files, folders, the camera) can use them.
 */
internal fun personsFileToAgent(kind: String, transferId: String?, sending: Set<String>): Boolean = when (kind) {
    "files.offer", "files.chunk" -> transferId != null && transferId in sending
    // Its transfer ID is inside the encrypted payload.
    "files.complete" -> sending.isNotEmpty()
    else -> false
}

/** A server's answers to those files. They count only for a transfer in progress on its session; late ones are dropped. */
internal val AGENT_FILE_ANSWER_KINDS = setOf("files.accept", "files.rejected", "files.chunk.ack", "files.complete.ack")

/** Why a server cannot take a file from this phone now. */
enum class ServerFilesBlock { OFFLINE, OFF_HERE, NEEDS_UPDATE }

/**
 * [inbox]: the server's `bridgey` saves files sent to it. Released commands up to 0.3.0 say `files` is on and then
 * never answer an offer; every command with the inbox also shows files_large_draft1, and none without it does.
 */
internal fun serverFilesBlock(connected: Boolean, filesOnHere: Boolean, inbox: Boolean): ServerFilesBlock? = when {
    !connected -> ServerFilesBlock.OFFLINE
    !filesOnHere -> ServerFilesBlock.OFF_HERE
    !inbox -> ServerFilesBlock.NEEDS_UPDATE
    else -> null
}
