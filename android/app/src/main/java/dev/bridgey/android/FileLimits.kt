package dev.bridgey.android

/**
 * Files over 10 GiB (draft files_large_draft1; docs/protocol.md "Large files"). Between two peers that show the key on
 * a protocol 2 session a single file may be up to 256 GiB; clipboard items and folder entries keep 10 GiB, and so does
 * every peer without the key. Senders check the size before hashing a file; receivers check every offer. The session
 * client (rust/client/src/transfer.rs) is the reference and the Mac has the same rules in FileLimits.swift. Checked
 * against protocol/test-vectors/files-large-v1.json.
 */
internal const val FILES_LARGE_FEATURE_KEY = "files_large_draft1"

internal object FileLimits {
    private const val GIB = 1024L * 1024 * 1024
    const val STANDARD = 10 * GIB
    const val LARGE = 256 * GIB

    fun maximum(large: Boolean): Long = if (large) LARGE else STANDARD

    fun allows(size: Long, large: Boolean): Boolean = size in 0..maximum(large)

    /** Large files with a peer: the session is on protocol 2 and its latest features.update shows the key as JSON true. */
    fun largeOn(protocol2: Boolean, featuresPlaintext: ByteArray): Boolean =
        protocol2 && decodeFeatureFlag(featuresPlaintext, FILES_LARGE_FEATURE_KEY)

    /** A limit in whole GB, as the messages say it: 10 for 10 GiB. */
    fun gigabytes(limit: Long): Long = limit / GIB
}
