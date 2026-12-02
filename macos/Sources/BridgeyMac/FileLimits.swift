import Foundation

// Files over 10 GiB (draft files_large_draft1; docs/protocol.md "Large files"). Between two peers that show the key on a
// protocol 2 session a single file may be up to 256 GiB; clipboard items and folder entries keep 10 GiB, and so does
// every peer without the key. Senders check the size before hashing a file; receivers check every offer. The session
// client (rust/client/src/transfer.rs) is the reference and Android has the same rules in FileLimits.kt. Checked
// against protocol/test-vectors/files-large-v1.json. The key is read with decodeFeatureFlag, outside
// knownDraftFeatureKeys, so the golden vectors stay as they are.

enum FileLimits {
    static let largeFeatureKey = "files_large_draft1"
    private static let gibibyte: Int64 = 1024 * 1024 * 1024
    static let standard: Int64 = 10 * gibibyte
    static let large: Int64 = 256 * gibibyte

    static func maximum(large: Bool) -> Int64 { large ? Self.large : standard }

    static func allows(size: Int64, large: Bool) -> Bool { (0...maximum(large: large)).contains(size) }

    /// Large files with a peer: the session is on protocol 2 and its latest features.update shows the key as JSON true.
    static func largeOn(protocol2: Bool, featuresPlaintext: Data) -> Bool {
        protocol2 && decodeFeatureFlag(featuresPlaintext, largeFeatureKey)
    }

    /// A limit in whole GB, as the messages say it: 10 for 10 GiB.
    static func gigabytes(_ limit: Int64) -> Int64 { limit / gibibyte }

    /// The row status for a file over `limit`, in English; StatusText shows it in the app's language and
    /// TransfersModel reads "too large" from it.
    static func tooLargeStatus(limit: Int64) -> String { "Too large: Bridgey sends files up to \(gigabytes(limit)) GB" }

    /// The row status for a file whose length changed while it was hashed.
    static let changedStatus = "The file changed while Bridgey was reading it. Try again when it has finished."
}

/// Why a file was not offered, so the Transfers window can say it plainly instead of "could not be read".
enum FileSendError: Error, Equatable {
    /// Over the device's limit (10 GiB, or 256 GiB with files_large_draft1); found before the file is read.
    case tooLarge(limit: Int64)
    /// Its length changed while it was hashed, as a download still running does.
    case changed

    var status: String {
        switch self {
        case let .tooLarge(limit): FileLimits.tooLargeStatus(limit: limit)
        case .changed: FileLimits.changedStatus
        }
    }
}
