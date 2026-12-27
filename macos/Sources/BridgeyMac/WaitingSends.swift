import Combine
import Foundation
import UserNotifications

// Sends to a paired device that is away. They wait here, across restarts, go once when the device is back, and end
// with a notice after 24 hours. Listed and cancelled in the Transfers window. Files and folders are kept as bookmarks,
// never copied. The list is app-private: an owner-only file beside the Tray's, never logged.

/// One file, folder or text that waits.
struct WaitingSend: Codable, Equatable, Identifiable {
    enum Kind: String, Codable { case file, folder, text }

    let id: String
    /// What was sent together goes together.
    let group: String
    let deviceID: String
    let deviceName: String
    let kind: Kind
    let name: String
    let size: Int64
    let addedAt: Date
    var bookmark: Data?
    var path: String?
    var text: String?
    /// How it was asked to be sent (Before sending), applied when it goes.
    var optimization: SendOptimization?
}

@MainActor
final class WaitingSends: ObservableObject {
    nonisolated static let fileName = "waiting-sends.json"
    nonisolated static let lifetime: TimeInterval = 24 * 60 * 60

    @Published private(set) var items: [WaitingSend]
    /// What waited 24 hours and leaves the list.
    var onExpired: ([WaitingSend]) -> Void = { _ in }

    private final class Handle {
        weak var value: SendHandle?
        init(_ value: SendHandle) { self.value = value }
    }

    private let fileURL: URL?
    private let clock: () -> Date
    /// The sends whose Undo may still be on screen, by group.
    private var handles: [String: Handle] = [:]
    private var timer: Timer?

    /// `fileURL` nil keeps the list in memory only (tests).
    init(fileURL: URL? = WaitingSends.defaultFileURL(), clock: @escaping () -> Date = Date.init) {
        self.fileURL = fileURL
        self.clock = clock
        items = Self.load(fileURL)
        arm()
    }

    func contains(_ id: String) -> Bool { items.contains { $0.id == id } }

    /// Adds what a send carried. Returns the new items' IDs; what cannot be read is left out.
    @discardableResult
    func add(files: [URL], texts: [String] = [], deviceID: String, deviceName: String, optimization: SendOptimization, handle: SendHandle? = nil) -> [String] {
        // Whole milliseconds, as stored, so an item reads back equal.
        let now = Date(timeIntervalSince1970: (clock().timeIntervalSince1970 * 1000).rounded() / 1000)
        let group = UUID().uuidString.lowercased()
        var added: [WaitingSend] = files.compactMap { url in
            guard let item = TrayStore.fileItem(url, now: now) else { return nil }
            return WaitingSend(id: item.id, group: group, deviceID: deviceID, deviceName: deviceName, kind: item.kind == .folder ? .folder : .file,
                               name: item.name, size: item.size, addedAt: now, bookmark: item.bookmark, path: item.path, optimization: optimization)
        }
        added += texts.map { text in
            WaitingSend(id: UUID().uuidString.lowercased(), group: group, deviceID: deviceID, deviceName: deviceName, kind: .text,
                        name: ActivityHistory.preview(text) ?? "", size: Int64(text.utf8.count), addedAt: now, text: text)
        }
        guard !added.isEmpty else { return [] }
        if let handle { handles[group] = Handle(handle) }
        change(items + added)
        return added.map(\.id)
    }

    /// Cancelled. True when any of them was still waiting.
    @discardableResult
    func remove(_ ids: Set<String>) -> Bool {
        let left = items.filter { !ids.contains($0.id) }
        guard left.count != items.count else { return false }
        change(left)
        return true
    }

    func removeAll() { change([]) }

    /// Forget device: nothing waits for it any more.
    func forget(deviceID: String) { change(items.filter { $0.deviceID != deviceID }) }

    /// The device is back: what is `ready` leaves the list, and the disk, before any of it is sent, so nothing goes twice.
    /// `handles`: the sends they came from, by group, while their Undo may still be on screen.
    func take(for deviceID: String, where ready: (WaitingSend) -> Bool) -> (items: [WaitingSend], handles: [String: SendHandle]) {
        let taken = items.filter { $0.deviceID == deviceID && ready($0) }
        guard !taken.isEmpty else { return ([], [:]) }
        let ids = Set(taken.map(\.id))
        var found: [String: SendHandle] = [:]
        for item in taken { found[item.group] = handles[item.group]?.value }
        change(items.filter { !ids.contains($0.id) })
        return (taken, found)
    }

    /// The device went away again before these were sent.
    func putBack(_ returned: [WaitingSend]) { change(returned + items) }

    /// Drops what has waited 24 hours, and says so.
    func expire() {
        let now = clock()
        let gone = items.filter { now.timeIntervalSince($0.addedAt) >= Self.lifetime }
        guard !gone.isEmpty else {
            arm()
            return
        }
        let ids = Set(gone.map(\.id))
        change(items.filter { !ids.contains($0.id) })
        onExpired(gone)
    }

    /// Where the file or folder is now, moved or renamed included. Nil when it is gone.
    static func url(of item: WaitingSend) -> URL? {
        if let bookmark = item.bookmark {
            var stale = false
            if let url = try? URL(resolvingBookmarkData: bookmark, options: [.withoutUI], relativeTo: nil, bookmarkDataIsStale: &stale),
               FileManager.default.isReadableFile(atPath: url.path) { return url }
        }
        return item.path.flatMap { FileManager.default.isReadableFile(atPath: $0) ? URL(fileURLWithPath: $0) : nil }
    }

    // MARK: Storage

    private func change(_ next: [WaitingSend]) {
        guard next != items else { return }
        items = next
        let groups = Set(next.map(\.group))
        handles = handles.filter { $0.value.value != nil && groups.contains($0.key) }
        save()
        arm()
    }

    /// Looks again when the oldest item is due, and at least hourly, as a Mac that slept wakes up late.
    private func arm() {
        timer?.invalidate()
        timer = nil
        guard let oldest = items.map(\.addedAt).min() else { return }
        let due = oldest.addingTimeInterval(Self.lifetime).timeIntervalSince(clock())
        timer = Timer.scheduledTimer(withTimeInterval: min(max(due, 1), 3_600), repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.expire() }
        }
    }

    private func save() {
        guard let fileURL else { return }
        guard !items.isEmpty else {
            try? FileManager.default.removeItem(at: fileURL)
            return
        }
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .millisecondsSince1970
        guard let data = try? encoder.encode(items) else { return }
        TrayStore.writeOwnerOnly(data, to: fileURL)
    }

    private static func load(_ fileURL: URL?) -> [WaitingSend] {
        guard let fileURL, let data = try? Data(contentsOf: fileURL) else { return [] }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .millisecondsSince1970
        return ((try? decoder.decode([LenientElement<WaitingSend>].self, from: data)) ?? []).compactMap(\.value)
    }

    nonisolated static func defaultFileURL() -> URL {
        TrayStore.defaultDirectory().deletingLastPathComponent().appendingPathComponent(fileName)
    }
}

enum WaitingText {
    /// "Sends when OnePlus 11 is back".
    static func whenBack(_ device: String) -> String {
        String(format: L10n.text("waiting.whenBack", fallback: "Sends when %@ is back"), device)
    }

    static func notSentTitle(_ device: String) -> String {
        String(format: L10n.text("waiting.notSent.title", fallback: "Not sent to %@"), device)
    }

    /// Texts are counted, never quoted.
    static func notSentBody(_ items: [WaitingSend], expired: Bool) -> String {
        if items.count == 1, let item = items.first {
            let name = item.kind == .text ? L10n.text("waiting.text", fallback: "Text") : item.name
            return String(format: expired ? L10n.text("waiting.expired.one", fallback: "%@ waited 24 hours")
                : L10n.text("waiting.failed.one", fallback: "%@ could not be sent"), name)
        }
        return String(format: expired ? L10n.text("waiting.expired", fallback: "%d items waited 24 hours")
            : L10n.text("waiting.failed", fallback: "%d items could not be sent"), items.count)
    }
}

/// On a notification that opens the Transfers window when it is clicked.
let openTransfersUserInfoKey = "bridgeyOpenTransfers"

extension PairingCoordinator {
    /// A paired device that takes files but is not connected now.
    func isAway(_ deviceID: String) -> Bool { awaySendTargets(self).contains { $0.id == deviceID } }

    /// Keeps a send for a device that is away. False when the device is not away or nothing could be kept.
    @discardableResult
    func hold(_ payloads: [DropPayload], for deviceID: String, optimization: SendOptimization, handle: SendHandle? = nil) -> Bool {
        guard isAway(deviceID) else { return false }
        var files: [URL] = []
        var texts: [String] = []
        for payload in payloads {
            switch payload {
            case let .files(urls): files += urls.filter(\.isFileURL)
            case let .image(data, ext): if let url = DroppedData.write(data, ext: ext) { files.append(url) }
            case let .text(text): if clipboardTextFits(text) { texts.append(text) }
            case let .link(url): texts.append(url.absoluteString)
            }
        }
        let ids = waitingSends.add(files: files, texts: texts, deviceID: deviceID, deviceName: phoneName(deviceID), optimization: optimization, handle: handle)
        handle?.waits(ids)
        return !ids.isEmpty
    }

    /// The device sent its features: what waits for it goes now, without bringing any window forward.
    func sendWaiting(to deviceID: String) {
        waitingSends.expire()
        let files = isFeatureAvailable(.files, for: deviceID), clipboard = isFeatureAvailable(.clipboard, for: deviceID)
        let (taken, handles) = waitingSends.take(for: deviceID) { $0.kind == .text ? clipboard : files }
        guard !taken.isEmpty else { return }
        var failed: [WaitingSend] = []
        var order: [String] = []
        for item in taken where !order.contains(item.group) { order.append(item.group) }
        for group in order {
            let items = taken.filter { $0.group == group }
            // Folders go one by one, so a device that takes none still gets the files.
            var batches = items.filter { $0.kind != .file }.map { [$0] }
            let single = items.filter { $0.kind == .file }
            if !single.isEmpty { batches.insert(single, at: 0) }
            for batch in batches {
                var payloads: [DropPayload] = []
                var going: [WaitingSend] = []
                for item in batch {
                    if item.kind == .text {
                        payloads.append(.text(item.text ?? ""))
                    } else if let url = WaitingSends.url(of: item) {
                        payloads.append(.files([url]))
                    } else {
                        failed.append(item)
                        continue
                    }
                    going.append(item)
                }
                guard !going.isEmpty else { continue }
                if let sent = SendDispatcher.send(payloads, to: deviceID, pairing: self, optimization: batch[0].optimization, returning: true) {
                    handles[group]?.wentOut(sent)
                } else if isAway(deviceID) {
                    waitingSends.putBack(going)
                } else {
                    failed += going
                }
            }
        }
        if !failed.isEmpty { waitingEnded(failed, expired: false) }
    }

    /// What was never sent: one notice for each device, and an entry with Retry in the Transfers window.
    func waitingEnded(_ items: [WaitingSend], expired: Bool) {
        for item in items where item.kind != .text {
            var entry = TransferHistoryEntry(id: item.id, date: Date(), direction: .sent, deviceID: item.deviceID, deviceName: phoneName(item.deviceID),
                                             name: item.name, isFolder: item.kind == .folder, bytes: 0, outcome: .failed,
                                             localPath: WaitingSends.url(of: item)?.path ?? item.path)
            entry.waited = expired
            transferHistory.record(entry)
        }
        for (deviceID, group) in Dictionary(grouping: items, by: \.deviceID) {
            let content = UNMutableNotificationContent()
            content.title = WaitingText.notSentTitle(phoneName(deviceID))
            content.body = WaitingText.notSentBody(group, expired: expired)
            content.userInfo = [openTransfersUserInfoKey: true]
            UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: "bridgey.waiting.\(UUID().uuidString.lowercased())", content: content, trigger: nil))
        }
    }

    // MARK: The Transfers window

    /// The window's Cancel: a transfer, or something that waits for its device.
    func cancelTransferOrWaiting(id: String) {
        if !waitingSends.remove([id]) { cancelFileTransfer(id: id) }
    }

    /// The window's Cancel All: what moves, what is being prepared and what waits.
    func cancelEverything() {
        fileTransfers.values.filter { $0.active && SendPreparation.isRow($0.id) }.forEach { cancelFileTransfer(id: $0.id) }
        cancelFileTransfer()
        waitingSends.removeAll()
    }

    /// Retry on a history item. After a restart there is no row left, so the file itself goes again.
    func retryTransfer(_ item: TransferItem) {
        if fileTransfers[item.id] != nil {
            retryFileTransfer(id: item.id)
            return
        }
        guard item.canRetry, let url = item.localURL, FileManager.default.isReadableFile(atPath: url.path) else { return }
        // As a row's Retry, what went out before is sent as it is.
        if SendDispatcher.send(urls: [url], to: item.deviceID, pairing: self, optimization: .original) != nil { transferHistory.remove(item.id) }
    }
}
