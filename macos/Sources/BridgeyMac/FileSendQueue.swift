import Foundation

/// Parallel files (draft files_parallel_draft1; docs/protocol.md "Parallel files"). Between two peers that both show
/// the key, up to 4 single files to one peer are in progress at once, offered in queue order; peers without it keep one
/// at a time. Folder entries and clipboard files keep their own rules. Under files_fast_draft1 the files in progress
/// share the peer's one byte window (Session.sharedFilePacer). The key is read with decodeFeatureFlag, outside
/// knownDraftFeatureKeys, so the golden vectors stay as they are.
enum ParallelFiles {
    static let featureKey = "files_parallel_draft1"
    /// Single files in progress to one peer, and from one peer, at once.
    static let limit = 4

    /// On unless turned off for a test (`defaults write in.roundrobin.bridgey transfers.parallelOff -bool true`):
    /// then this Mac advertises the key false and sends one file at a time.
    static var enabled: Bool { !UserDefaults.standard.bool(forKey: "transfers.parallelOff") }
}

/// Orders outgoing files. Up to `capacity` are in progress at once (1, one after another, unless parallel files are on
/// with the peer), started in queue order; the next starts when one completes, fails, or is cancelled. An item queued
/// `alone` (a folder) starts only when nothing else is in progress and nothing starts beside it. Each file still uses
/// its own `files.offer`.
struct FileSendQueue<Item> {
    /// How many may be in progress at once; at least 1. Lowering it stops nothing already running.
    var capacity = 1
    private var current: [(id: String, alone: Bool)] = []
    private var pending: [(id: String, item: Item, alone: Bool)] = []

    /// The files in progress, oldest first.
    var currentIDs: [String] { current.map(\.id) }
    /// The oldest file in progress.
    var currentID: String? { current.first?.id }
    var pendingIDs: [String] { pending.map(\.id) }
    var isEmpty: Bool { current.isEmpty && pending.isEmpty }

    func isCurrent(_ id: String) -> Bool { current.contains { $0.id == id } }

    mutating func enqueue(id: String, item: Item, alone: Bool = false) {
        guard !isCurrent(id), !pending.contains(where: { $0.id == id }) else { return }
        pending.append((id, item, alone))
    }

    /// Returns the next file to start, or nil while the queue is full, an item that runs alone is in progress or is
    /// next and others are running, or nothing is waiting. Call it until it returns nil.
    mutating func startNext() -> (id: String, item: Item)? {
        guard let next = pending.first, current.count < max(1, capacity),
              !current.contains(where: \.alone), !(next.alone && !current.isEmpty) else { return nil }
        pending.removeFirst()
        current.append((next.id, next.alone))
        return (next.id, next.item)
    }

    /// Marks a file in progress as done. Returns false when the ID is not in progress.
    @discardableResult
    mutating func finish(id: String) -> Bool {
        guard let index = current.firstIndex(where: { $0.id == id }) else { return false }
        current.remove(at: index)
        return true
    }

    /// Removes a file that has not started yet.
    @discardableResult
    mutating func removePending(id: String) -> Bool {
        guard let index = pending.firstIndex(where: { $0.id == id }) else { return false }
        pending.remove(at: index)
        return true
    }

    /// Removes every file that has not started yet and returns their IDs in queue order.
    mutating func removeAllPending() -> [String] {
        let ids = pendingIDs
        pending.removeAll()
        return ids
    }

    /// Forgets the files in progress and waiting and returns their IDs, those in progress first.
    mutating func removeAll() -> [String] {
        let ids = currentIDs + pendingIDs
        current.removeAll()
        pending.removeAll()
        return ids
    }
}

/// One item of a phone's send queue: a file, or a whole folder (owned by `FolderSender` under the same ID).
enum OutgoingQueueItem: Equatable {
    case file(URL)
    case folder
}
