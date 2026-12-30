import CryptoKit
import Foundation
import ImageIO

/*
 * Clipboard history: the text and images Bridgey moved between this Mac and a device, sent or received,
 * automatic or by hand, for 7 days. Pinned items stay until unpinned. Never what the person copies here
 * without it being sent, never clips marked concealed, transient or generated, one-time codes, files, or
 * anything over 10 MB.
 *
 * Kept in an owner-only folder (0700) under the edition's Application Support folder: index.json and one
 * file per item beside it (0600). Nothing here syncs, nothing writes to the log or to diagnostics, and
 * nothing else reads the folder. A unit test guards both.
 */

enum ClipboardHistoryDirection: String, Codable {
    case sent, received
}

enum ClipboardHistoryKind: String, Codable {
    case text, image
}

/// One clip. These fields are the whole record in the index; the content is in `file`.
struct ClipboardHistoryEntry: Codable, Equatable, Identifiable {
    let id: String
    let kind: ClipboardHistoryKind
    let direction: ClipboardHistoryDirection
    let deviceID: String?
    let deviceName: String
    let at: Date
    /// Text: the start of it, for the list and search. The whole text is in the file.
    var snippet: String?
    /// The item's file in the history folder ("<id>.txt", "<id>.png").
    let file: String
    /// Images: "image/png", "image/jpeg", "image/heic" or "image/tiff".
    var mime: String?
    let bytes: Int64
    var width: Int?
    var height: Int?
    /// SHA-256 of the content: the same clip again replaces the older entry.
    let hash: String
    var pinned: Bool
    var automatic: Bool
}

/// What Bridgey moved, as the history sees it.
enum ClipboardHistoryContent: Equatable {
    case text(String)
    case image(Data, mime: String)
    case files
}

/// Why a clip is not kept.
enum ClipboardHistorySkip: Equatable {
    case paused, concealed, code, file, tooLarge, empty
}

enum ClipboardHistoryRules {
    static let maximumAge: TimeInterval = 7 * 24 * 60 * 60
    /// Decimal megabytes, as people read sizes.
    static let maximumItemBytes: Int64 = 10_000_000
    static let maximumTotalBytes: Int64 = 200_000_000
    static let maximumEntries = 500
    static let snippetLength = 4_000

    /// Why `content` is not kept, or nil to keep it. `types` are the pasteboard types it was copied with, when known.
    static func skip(_ content: ClipboardHistoryContent, types: [String] = [], sensitive: Bool = false, paused: Bool = false) -> ClipboardHistorySkip? {
        if paused { return .paused }
        if sensitive || types.contains(where: skippedClipboardTypes.contains) { return .concealed }
        switch content {
        case .files:
            return .file
        case let .text(text):
            guard text.contains(where: { !$0.isWhitespace }) else { return .empty }
            if Int64(text.utf8.count) > maximumItemBytes { return .tooLarge }
            if isOneTimeCode(text) { return .code }
        case let .image(data, _):
            if data.isEmpty { return .empty }
            if Int64(data.count) > maximumItemBytes { return .tooLarge }
        }
        return nil
    }

    /// A clip that is a one-time code and nothing else ("482913", "G-482913", "482 913"), by the rule that accepts
    /// codes from messages (CodeGuard).
    static func isOneTimeCode(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= 24 else { return false }
        return CodeGuard.accept(trimmed, in: trimmed) != nil
    }

    /// Newest first: the last 7 days and every pinned item, then at most 500 unpinned items and 200 MB in all,
    /// dropping the oldest unpinned items first. Pinned items are never dropped.
    static func prune(_ entries: [ClipboardHistoryEntry], now: Date) -> [ClipboardHistoryEntry] {
        let oldest = now.addingTimeInterval(-maximumAge)
        var kept = entries.filter { $0.pinned || $0.at >= oldest }.sorted { $0.at > $1.at }
        var total = kept.reduce(Int64(0)) { $0 + $1.bytes }
        var unpinned = kept.filter { !$0.pinned }.count
        while total > maximumTotalBytes || unpinned > maximumEntries, let index = kept.lastIndex(where: { !$0.pinned }) {
            total -= kept[index].bytes
            unpinned -= 1
            kept.remove(at: index)
        }
        return kept
    }

    static func hash(_ data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    /// Pixel width and height, read from the header without decoding the image.
    static func imageSize(_ data: Data) -> (width: Int, height: Int)? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = (properties[kCGImagePropertyPixelWidth] as? NSNumber)?.intValue,
              let height = (properties[kCGImagePropertyPixelHeight] as? NSNumber)?.intValue,
              width > 0, height > 0 else { return nil }
        return (width, height)
    }

    /// Every word of `query` is in the text or the device's name, ignoring case and accents.
    static func matches(_ entry: ClipboardHistoryEntry, query: String) -> Bool {
        let words = query.split(whereSeparator: { $0.isWhitespace })
        guard !words.isEmpty else { return true }
        let haystack = (entry.snippet ?? "") + "\n" + entry.deviceName
        return words.allSatisfy { haystack.range(of: String($0), options: [.caseInsensitive, .diacriticInsensitive]) != nil }
    }

    /// The order the window lists them in: pinned first, then newest first.
    static func ordered(_ entries: [ClipboardHistoryEntry], query: String) -> [ClipboardHistoryEntry] {
        let shown = entries.filter { matches($0, query: query) }
        return shown.filter(\.pinned) + shown.filter { !$0.pinned }
    }

    static func encode(_ entries: [ClipboardHistoryEntry]) throws -> Data {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .millisecondsSince1970
        return try encoder.encode(entries)
    }

    /// Lenient: malformed entries and entries naming a path instead of a file are dropped.
    static func decode(_ data: Data) -> [ClipboardHistoryEntry] {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .millisecondsSince1970
        guard let raw = try? decoder.decode([LenientEntry].self, from: data) else { return [] }
        return raw.compactMap(\.value).filter { isPlainFileName($0.file) && $0.bytes >= 0 }
    }

    static func isPlainFileName(_ name: String) -> Bool {
        !name.isEmpty && !name.hasPrefix(".") && !name.contains("/") && !name.contains("\\") && name.count <= 80
    }

    private struct LenientEntry: Decodable {
        let value: ClipboardHistoryEntry?
        init(from decoder: Decoder) throws { value = try? ClipboardHistoryEntry(from: decoder) }
    }
}

/// The history's folder: owner-only and out of Time Machine, writes in order on one queue, the index replaced atomically.
final class ClipboardHistoryDisk {
    static let folderName = "ClipboardHistory"
    static let indexName = "index.json"
    static let maximumIndexBytes = 8 * 1024 * 1024

    let folder: URL
    private let queue = DispatchQueue(label: "in.roundrobin.bridgey.clipboard-history")

    init(folder: URL = ClipboardHistoryDisk.defaultFolder()) {
        self.folder = folder
        // A folder made before 1.2 is still in backups.
        PairingFile.excludeFromBackup(folder)
    }

    var indexURL: URL { folder.appendingPathComponent(Self.indexName) }

    func url(for file: String) -> URL { folder.appendingPathComponent(file) }

    /// The entries whose files are there; files no entry names are removed.
    func load() -> [ClipboardHistoryEntry] {
        queue.sync {
            let manager = FileManager.default
            let data = (try? Data(contentsOf: indexURL)).flatMap { $0.count <= Self.maximumIndexBytes ? $0 : nil }
            let entries = data.map(ClipboardHistoryRules.decode)?.filter { manager.fileExists(atPath: url(for: $0.file).path) } ?? []
            let named = Set(entries.map(\.file) + [Self.indexName])
            for name in (try? manager.contentsOfDirectory(atPath: folder.path)) ?? [] where !named.contains(name) && !name.hasPrefix(".") {
                try? manager.removeItem(at: url(for: name))
            }
            return entries
        }
    }

    /// Writes a new item's file, removes the files of items that went, then writes the index.
    func save(_ entries: [ClipboardHistoryEntry], adding item: (file: String, data: Data)? = nil, removing files: [String] = []) {
        guard let index = try? ClipboardHistoryRules.encode(entries) else { return }
        let folder = self.folder
        queue.async {
            if let item { Self.write(item.data, to: folder.appendingPathComponent(item.file)) }
            for file in files where ClipboardHistoryRules.isPlainFileName(file) {
                try? FileManager.default.removeItem(at: folder.appendingPathComponent(file))
            }
            Self.write(index, to: folder.appendingPathComponent(Self.indexName))
        }
    }

    /// An item's content, once the writes before it are done.
    func read(_ file: String) -> Data? {
        guard ClipboardHistoryRules.isPlainFileName(file) else { return nil }
        let target = url(for: file)
        return queue.sync { try? Data(contentsOf: target) }
    }

    /// A small image for the list, made off the main thread.
    func thumbnail(_ file: String, maximumPixels: Int, completion: @escaping (CGImage?) -> Void) {
        guard ClipboardHistoryRules.isPlainFileName(file) else { completion(nil); return }
        let target = url(for: file)
        queue.async {
            var image: CGImage?
            if let source = CGImageSourceCreateWithURL(target as CFURL, nil) {
                let options: [CFString: Any] = [kCGImageSourceCreateThumbnailFromImageAlways: true,
                                                kCGImageSourceCreateThumbnailWithTransform: true,
                                                kCGImageSourceThumbnailMaxPixelSize: maximumPixels]
                image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
            }
            DispatchQueue.main.async { completion(image) }
        }
    }

    /// Waits for pending writes; used by tests.
    func flush() {
        queue.sync {}
    }

    private static func write(_ data: Data, to target: URL) {
        let manager = FileManager.default
        let directory = target.deletingLastPathComponent()
        try? manager.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try? manager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)
        PairingFile.excludeFromBackup(directory)
        let temporary = directory.appendingPathComponent(".\(target.lastPathComponent).\(UUID().uuidString).tmp")
        guard manager.createFile(atPath: temporary.path, contents: data, attributes: [.posixPermissions: 0o600]) else { return }
        if rename(temporary.path, target.path) != 0 {
            try? manager.removeItem(at: temporary)
            return
        }
        try? manager.setAttributes([.posixPermissions: 0o600], ofItemAtPath: target.path)
    }

    static func defaultFolder() -> URL {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Application Support", isDirectory: true)
        return base.appendingPathComponent("\(Edition.supportFolderName)/\(folderName)", isDirectory: true)
    }
}

/// The history in memory, kept through a `ClipboardHistoryDisk`. Paused from the window or Settings > Clipboard.
@MainActor
final class ClipboardHistory: ObservableObject {
    static let pausedKey = "settings.clipboardHistory.paused"

    @Published private(set) var entries: [ClipboardHistoryEntry]
    /// Recording is paused: nothing new is kept. What is kept stays.
    @Published private(set) var paused: Bool

    let disk: ClipboardHistoryDisk?
    private let defaults: UserDefaults
    private let clock: () -> Date

    init(disk: ClipboardHistoryDisk?, defaults: UserDefaults = .standard, clock: @escaping () -> Date = Date.init) {
        self.disk = disk
        self.defaults = defaults
        self.clock = clock
        paused = defaults.bool(forKey: Self.pausedKey)
        let loaded = disk?.load() ?? []
        let pruned = ClipboardHistoryRules.prune(loaded, now: clock())
        entries = pruned
        if pruned != loaded { disk?.save(pruned, removing: Self.files(leaving: loaded, for: pruned)) }
    }

    func setPaused(_ paused: Bool) {
        defaults.set(paused, forKey: Self.pausedKey)
        self.paused = paused
    }

    /// Keeps one clip Bridgey moved. Returns why it was not kept, or nil when it was.
    @discardableResult
    func record(_ content: ClipboardHistoryContent, direction: ClipboardHistoryDirection, deviceID: String?, deviceName: String,
                automatic: Bool = false, types: [String] = [], sensitive: Bool = false) -> ClipboardHistorySkip? {
        if let skip = ClipboardHistoryRules.skip(content, types: types, sensitive: sensitive, paused: paused) { return skip }
        let id = UUID().uuidString.lowercased()
        let data: Data
        let kind: ClipboardHistoryKind
        var entryMime: String?
        var snippet: String?
        var size: (width: Int, height: Int)?
        let fileExtension: String
        switch content {
        case .files:
            return .file
        case let .text(text):
            kind = .text
            data = Data(text.utf8)
            snippet = String(text.prefix(ClipboardHistoryRules.snippetLength))
            fileExtension = "txt"
        case let .image(bytes, mime):
            kind = .image
            data = bytes
            entryMime = mime.lowercased()
            size = ClipboardHistoryRules.imageSize(bytes)
            fileExtension = clipboardFileExtension(forMime: mime)
        }
        let hash = ClipboardHistoryRules.hash(data)
        let same: (ClipboardHistoryEntry) -> Bool = { $0.hash == hash && $0.kind == kind }
        let entry = ClipboardHistoryEntry(
            id: id, kind: kind, direction: direction, deviceID: deviceID.map { String($0.prefix(64)) },
            deviceName: String(deviceName.trimmingCharacters(in: .whitespacesAndNewlines).prefix(128)), at: clock(),
            snippet: snippet, file: "\(id).\(fileExtension)", mime: entryMime, bytes: Int64(data.count),
            width: size?.width, height: size?.height, hash: hash, pinned: entries.contains { same($0) && $0.pinned }, automatic: automatic
        )
        // The same clip again moves to the top, keeping its pin.
        let updated = ClipboardHistoryRules.prune([entry] + entries.filter { !same($0) }, now: clock())
        let kept = updated.contains { $0.id == id }
        let removed = Self.files(leaving: entries, for: updated)
        entries = updated
        disk?.save(updated, adding: kept ? (entry.file, data) : nil, removing: removed)
        return kept ? nil : .tooLarge
    }

    func setPinned(_ id: String, _ pinned: Bool) {
        guard let index = entries.firstIndex(where: { $0.id == id }), entries[index].pinned != pinned else { return }
        entries[index].pinned = pinned
        update(entries)
    }

    func delete(_ id: String) {
        update(entries.filter { $0.id != id })
    }

    /// Undo of a delete: the item goes back where it was, unless the same clip came again meanwhile.
    func restore(_ entry: ClipboardHistoryEntry, data: Data) {
        guard !entries.contains(where: { $0.id == entry.id || ($0.hash == entry.hash && $0.kind == entry.kind) }) else { return }
        let updated = ClipboardHistoryRules.prune(entries + [entry], now: clock())
        let kept = updated.contains { $0.id == entry.id }
        let removed = Self.files(leaving: entries, for: updated)
        entries = updated
        disk?.save(updated, adding: kept ? (entry.file, data) : nil, removing: removed)
    }

    /// Clear History: pinned items stay unless `keepPinned` is false.
    func clear(keepPinned: Bool) {
        update(keepPinned ? entries.filter(\.pinned) : [])
    }

    /// Drops what is past 7 days or over the limits; called when the window shows.
    func prune() {
        update(ClipboardHistoryRules.prune(entries, now: clock()))
    }

    /// The whole text of a text item.
    func text(of entry: ClipboardHistoryEntry) -> String? {
        guard entry.kind == .text else { return nil }
        return disk?.read(entry.file).map { String(decoding: $0, as: UTF8.self) } ?? entry.snippet
    }

    /// The web address, when the whole text is one.
    func link(of entry: ClipboardHistoryEntry) -> URL? {
        guard entry.kind == .text, let text = entry.snippet, Int64(text.utf8.count) == entry.bytes else { return nil }
        return validatedWebLink(text).flatMap { URL(string: $0) }
    }

    /// The item's content as stored.
    func data(of entry: ClipboardHistoryEntry) -> Data? {
        if let data = disk?.read(entry.file) { return data }
        return entry.kind == .text ? entry.snippet.map { Data($0.utf8) } : nil
    }

    private func update(_ updated: [ClipboardHistoryEntry]) {
        guard updated != entries else { return }
        let removed = Self.files(leaving: entries, for: updated)
        entries = updated
        disk?.save(updated, removing: removed)
    }

    private static func files(leaving old: [ClipboardHistoryEntry], for new: [ClipboardHistoryEntry]) -> [String] {
        let kept = Set(new.map(\.file))
        return old.map(\.file).filter { !kept.contains($0) }
    }
}

/// Words the window and Settings show for an entry.
enum ClipboardHistoryText {
    /// The row's title: the text's first words, or "Image · 1.2 MB · 1920 × 1080".
    static func title(_ entry: ClipboardHistoryEntry) -> String {
        switch entry.kind {
        case .text:
            return ActivityHistory.preview(entry.snippet) ?? ""
        case .image:
            let size = TransfersText.bytes(entry.bytes)
            guard let dimensions = dimensions(entry) else {
                return String(format: L10n.text("cliphistory.image.size", fallback: "Image \u{00B7} %@"), size)
            }
            return String(format: L10n.text("cliphistory.image.title", fallback: "Image \u{00B7} %1$@ \u{00B7} %2$@"), size, dimensions)
        }
    }

    /// "1920 × 1080".
    static func dimensions(_ entry: ClipboardHistoryEntry) -> String? {
        guard let width = entry.width, let height = entry.height else { return nil }
        return String(format: L10n.text("cliphistory.dimensions", fallback: "%1$d \u{00D7} %2$d"), width, height)
    }

    /// "From OnePlus 11", "To Rahul's MacBook Pro".
    static func device(_ entry: ClipboardHistoryEntry) -> String {
        let name = entry.deviceName.isEmpty ? L10n.text("stream.device.unknown", fallback: "your device") : entry.deviceName
        return TransfersText.device(name, incoming: entry.direction == .received)
    }
}
