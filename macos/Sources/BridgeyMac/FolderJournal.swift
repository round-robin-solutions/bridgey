import Foundation

// Section 4.7 and 7.4, sender side: one small journal per folder transfer, so an interrupted folder resumes
// after a reconnect or an app restart without sending finished files again. Owner-only files (0600) in an
// owner-only folder (0700). Folder names and paths stay on this Mac, like the activity stream.

struct FolderJournal: Codable, Equatable {
    var version = 1
    let folderTransferId: String
    let deviceID: String
    var deviceName: String
    /// The folder on this Mac, and bookmark data so a moved folder is still found.
    let rootPath: String
    let bookmark: Data?
    let displayName: String
    let rootName: String
    let options: FolderScanOptions
    let destination: FolderDestination?
    var destinationLabel: String?
    var manifestSha256: String
    var fileCount: Int
    var totalSize: Int64
    let createdAt: Date
    var lastProgressAt: Date
    /// Entries whose files.complete.ack arrived.
    var completed: [Int]
    /// Files 2.0 browse: an upload of several items (`into`): their paths, scanned again on resume.
    var roots: [String]? = nil
    var into: Bool? = nil

    func canResume(now: Date) -> Bool { FolderTimeouts.canResume(lastProgress: lastProgressAt, now: now) }

    /// The folder as it is now: the bookmark first (it follows a move), else the stored path.
    func resolveRoot() -> URL {
        if let bookmark {
            var stale = false
            if let url = try? URL(resolvingBookmarkData: bookmark, options: [.withoutUI], relativeTo: nil, bookmarkDataIsStale: &stale) {
                return url
            }
        }
        return URL(fileURLWithPath: rootPath, isDirectory: true)
    }
}

final class FolderJournalStore {
    let directory: URL

    init(directory: URL = FolderJournalStore.defaultDirectory()) {
        self.directory = directory
    }

    static func defaultDirectory() -> URL {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Application Support", isDirectory: true)
        return base.appendingPathComponent("\(Edition.supportFolderName)/FolderTransfers", isDirectory: true)
    }

    private func fileURL(_ id: String) -> URL? {
        guard FolderJSON.isWireID(id) else { return nil }
        return directory.appendingPathComponent("\(id).json")
    }

    func save(_ journal: FolderJournal) {
        guard let target = fileURL(journal.folderTransferId) else { return }
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .millisecondsSince1970
        guard let data = try? encoder.encode(journal) else { return }
        let manager = FileManager.default
        try? manager.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try? manager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)
        let temporary = directory.appendingPathComponent(".\(journal.folderTransferId).\(UUID().uuidString).tmp")
        guard manager.createFile(atPath: temporary.path, contents: data, attributes: [.posixPermissions: 0o600]) else { return }
        if rename(temporary.path, target.path) != 0 {
            try? manager.removeItem(at: temporary)
            return
        }
        try? manager.setAttributes([.posixPermissions: 0o600], ofItemAtPath: target.path)
    }

    private func entriesURL(_ id: String) -> URL? {
        guard FolderJSON.isWireID(id) else { return nil }
        return directory.appendingPathComponent("\(id).\(Self.entriesExtension)")
    }

    private static let entriesExtension = "entries"
    private static let maximumEntriesBytes = 16 * 1024 * 1024

    /// One entry of the manifest and the file behind it; `source` is relative to the folder where it can be, so a folder that
    /// moved is still found.
    private struct StoredEntry: Codable {
        let path: String
        var size: Int64?
        var sha256: String?
        var modified: Int64?
        let source: String
    }

    /// The manifest the phone accepted, so the folder goes on after a restart without reading every file again: names,
    /// sizes, change times and hashes, never contents. `root` is nil for an upload of several items, which has no folder of
    /// its own.
    func saveEntries(_ id: String, scan: FolderScan, root: URL?) {
        guard let target = entriesURL(id) else { return }
        let prefix = root.map { $0.path + "/" }
        let stored = zip(scan.entries, scan.sources).map { entry, source in
            StoredEntry(path: entry.path, size: entry.size, sha256: entry.sha256, modified: entry.modified,
                        source: prefix.flatMap { source.path.hasPrefix($0) ? String(source.path.dropFirst($0.count)) : nil } ?? source.path)
        }
        if let data = try? JSONEncoder().encode(stored) { TrayStore.writeOwnerOnly(data, to: target) }
    }

    /// The accepted manifest of `journal` with its files where they are now, or nil when it was not kept (a journal from
    /// before 1.2) or does not belong to it.
    func loadEntries(_ journal: FolderJournal, root: URL) -> FolderScan? {
        guard let url = entriesURL(journal.folderTransferId), let data = try? Data(contentsOf: url), data.count <= Self.maximumEntriesBytes,
              let stored = try? JSONDecoder().decode([StoredEntry].self, from: data) else { return nil }
        var scan = FolderScan(root: root, displayName: journal.displayName, rootName: journal.rootName, options: journal.options)
        for entry in stored {
            guard FolderPaths.isValidManifestPath(entry.path) else { return nil }
            scan.entries.append(ManifestEntry(type: entry.size == nil ? .dir : .file, path: entry.path, size: entry.size, sha256: entry.sha256, modified: entry.modified))
            scan.sources.append(entry.source.hasPrefix("/") ? URL(fileURLWithPath: entry.source) : root.appendingPathComponent(entry.source))
        }
        scan.fileCount = scan.entries.filter { !$0.isDirectory }.count
        scan.folderCount = scan.entries.count - scan.fileCount
        scan.totalSize = scan.entries.reduce(Int64(0)) { $0 + ($1.size ?? 0) }
        scan.hashed = true
        return scan.manifestDigest == journal.manifestSha256 ? scan : nil
    }

    /// Every journal that can still resume. Expired, unreadable and foreign files are deleted.
    func load(now: Date) -> [FolderJournal] {
        let manager = FileManager.default
        guard let names = try? manager.contentsOfDirectory(atPath: directory.path) else { return [] }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .millisecondsSince1970
        var journals: [FolderJournal] = []
        for name in names where !name.hasSuffix(".\(Self.entriesExtension)") {
            let url = directory.appendingPathComponent(name)
            guard name.hasSuffix(".json"),
                  let data = try? Data(contentsOf: url),
                  data.count <= 1024 * 1024,
                  let journal = try? decoder.decode(FolderJournal.self, from: data),
                  journal.version == 1,
                  name == "\(journal.folderTransferId).json",
                  journal.canResume(now: now) else {
                try? manager.removeItem(at: url)
                continue
            }
            journals.append(journal)
        }
        let known = Set(journals.map { "\($0.folderTransferId).\(Self.entriesExtension)" })
        for name in names where name.hasSuffix(".\(Self.entriesExtension)") && !known.contains(name) {
            try? manager.removeItem(at: directory.appendingPathComponent(name))
        }
        return journals.sorted { $0.createdAt < $1.createdAt }
    }

    func delete(_ id: String) {
        guard let target = fileURL(id), let entries = entriesURL(id) else { return }
        try? FileManager.default.removeItem(at: target)
        try? FileManager.default.removeItem(at: entries)
    }

    /// Forget device.
    func deleteAll(deviceID: String, now: Date = Date()) {
        for journal in load(now: now) where journal.deviceID == deviceID { delete(journal.folderTransferId) }
    }
}

/// `folders.lastDestination.<deviceId>`: the place and path last chosen for each phone. Mac only, never synced.
struct FolderDestinationMemory {
    let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    static func key(_ deviceID: String) -> String { "folders.lastDestination.\(deviceID)" }

    func last(for deviceID: String) -> FolderDestination? {
        guard let value = defaults.dictionary(forKey: Self.key(deviceID)),
              let placeId = value["placeId"] as? String, FolderJSON.isPlaceID(placeId),
              let path = value["path"] as? String, FolderPaths.isValidExistingPath(path) else { return nil }
        return FolderDestination(placeId: placeId, path: path)
    }

    func remember(_ destination: FolderDestination, for deviceID: String) {
        defaults.set(["placeId": destination.placeId, "path": destination.path], forKey: Self.key(deviceID))
    }

    func forget(_ deviceID: String) { defaults.removeObject(forKey: Self.key(deviceID)) }
}
