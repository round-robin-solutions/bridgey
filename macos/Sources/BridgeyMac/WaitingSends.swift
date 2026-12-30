import Combine
import Foundation

// Sends to a paired device that is away. They wait here, across restarts, go once when the device is back, and end
// with a notice after 24 hours. Listed and cancelled in the Transfers window and the panel. Files and folders are kept as
// bookmarks, never copied. The list is app-private: an owner-only file beside the Tray's, never logged.
//
// A file or folder stays on disk while it is being sent, so a crash or a quit in the middle loses nothing: at the next
// launch it waits again, unless its last byte had gone. Then the device may have it, and the person decides (Android's
// WaitingLedger has the same rules). The same goes for a connection that drops, or Files going off, in the middle.
// Texts have no transfer to follow, so they leave the list before they are sent.

/// One file, folder or text that waits.
struct WaitingSend: Codable, Equatable, Identifiable {
    enum Kind: String, Codable { case file, folder, text }

    enum Stage: String, Codable {
        /// In the send queue, or on its way.
        case sending
        /// Every byte went and the device was asked to save it: from here it may have arrived.
        case confirming
    }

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
    /// Nil while it waits.
    var stage: Stage?
    /// The transfer it became.
    var transferID: String?
    /// How often it was started without an end.
    var starts: Int?
    /// It was on its way once and stopped: the transfer it was, whose part the device may keep.
    var stoppedID: String?
}

/// Why something still waits.
enum WaitingReason: Equatable {
    /// The device is not connected; it goes when the device is back.
    case away
    /// The person disconnected the device, which holds until Connect (DisconnectHold.swift).
    case held
    /// The device is connected, but Files or Clipboard is off on it.
    case off
}

/// Why something that waited was not sent.
enum WaitingEnd: Equatable {
    /// The device stayed away for 24 hours.
    case expired
    case failed
    /// Bridgey stopped, or the connection dropped, just as the device was saving it, so it may have arrived.
    case unsure
}

@MainActor
final class WaitingSends: ObservableObject {
    nonisolated static let fileName = "waiting-sends.json"
    nonisolated static let lifetime: TimeInterval = 24 * 60 * 60
    /// A file that takes Bridgey down with it is not tried for ever.
    nonisolated static let maximumStarts = 3

    @Published private(set) var items: [WaitingSend]
    /// What went to the send queue and has not ended. At launch: what the last run left, until `recover`.
    private(set) var going: [WaitingSend]
    /// What waited 24 hours and leaves the list.
    var onExpired: ([WaitingSend]) -> Void = { _ in }
    /// Cancelled while it waited to go on, so its device drops the part it kept.
    var onGivenUp: ([WaitingSend]) -> Void = { _ in }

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
        let stored = Self.load(fileURL)
        items = stored.filter { $0.stage == nil }
        going = stored.filter { $0.stage != nil }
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
        let gone = items.filter { ids.contains($0.id) && $0.stoppedID != nil }
        change(left)
        if !gone.isEmpty { onGivenUp(gone) }
        return true
    }

    func removeAll() { remove(Set(items.map(\.id))) }

    /// Files and folders that go to a connected device now, by the transfer each became. They stay here until they end, so a
    /// dropped connection, a quit or a crash in the middle loses nothing.
    func track(_ files: [(url: URL, transferID: String)], deviceID: String, deviceName: String) {
        let now = Date(timeIntervalSince1970: (clock().timeIntervalSince1970 * 1000).rounded() / 1000)
        let group = UUID().uuidString.lowercased()
        let added = files.compactMap { file -> WaitingSend? in
            guard let item = TrayStore.fileItem(file.url, now: now) else { return nil }
            // What went out is sent again as it is.
            return WaitingSend(id: item.id, group: group, deviceID: deviceID, deviceName: deviceName, kind: item.kind == .folder ? .folder : .file,
                               name: item.name, size: item.size, addedAt: now, bookmark: item.bookmark, path: item.path, optimization: .original,
                               stage: .sending, transferID: file.transferID, starts: 1)
        }
        if !added.isEmpty { change(items, going: going + added) }
    }

    /// Forget device: nothing waits for it any more.
    func forget(deviceID: String) { change(items.filter { $0.deviceID != deviceID }, going: going.filter { $0.deviceID != deviceID }) }

    /// The device is back: what is `ready` leaves the list before any of it is sent, so nothing goes twice. Files and
    /// folders are kept as being sent, until `settle` or `end`.
    /// `handles`: the sends they came from, by group, while their Undo may still be on screen.
    func take(for deviceID: String, where ready: (WaitingSend) -> Bool) -> (items: [WaitingSend], handles: [String: SendHandle]) {
        let taken = items.filter { $0.deviceID == deviceID && ready($0) }
        guard !taken.isEmpty else { return ([], [:]) }
        let ids = Set(taken.map(\.id))
        var found: [String: SendHandle] = [:]
        for item in taken { found[item.group] = handles[item.group]?.value }
        let started = taken.filter { $0.kind != .text }.map { item -> WaitingSend in
            var next = item
            next.stage = .sending
            next.starts = (item.starts ?? 0) + 1
            return next
        }
        change(items.filter { !ids.contains($0.id) }, going: going + started)
        return (taken, found)
    }

    /// The device went away again before these, as `take` gave them, were sent.
    func putBack(_ returned: [WaitingSend], handle: SendHandle? = nil) {
        guard let group = returned.first?.group else { return }
        if let handle { handles[group] = Handle(handle) }
        let ids = Set(returned.map(\.id))
        change(returned + items, going: going.filter { !ids.contains($0.id) })
    }

    // MARK: Being sent

    /// `transfers`: the transfer each item became.
    func follow(_ transfers: [String: String]) {
        change(items, going: going.map { item in
            guard let transferID = transfers[item.id] else { return item }
            var next = item
            next.transferID = transferID
            return next
        })
    }

    /// Every byte of a file went; the device is about to be asked to save it. Written first, so a restart never sends it again.
    func confirming(transferID: String) {
        guard going.contains(where: { $0.transferID == transferID }) else { return }
        change(items, going: going.map { item in
            guard item.transferID == transferID else { return item }
            var next = item
            next.stage = .confirming
            return next
        })
    }

    /// The connection dropped, or Files went off, while these transfers ran: their items wait again, for the time they have
    /// left. Returns the transfers that end here, and what may have arrived, which does not wait. An item without a
    /// transfer is still being prepared, and SendPreparation puts it back.
    func interrupted(_ transferIDs: Set<String>) -> (ended: Set<String>, unsure: [WaitingSend]) {
        let stopped = going.filter { item in item.transferID.map(transferIDs.contains) ?? false }
        guard !stopped.isEmpty else { return ([], []) }
        let again = stopped.filter { $0.stage != .confirming }.map { item -> WaitingSend in
            var next = item
            next.stage = nil
            next.stoppedID = item.transferID
            next.transferID = nil
            // Bridgey did not stop with it, so it does not count as a failed start.
            next.starts = item.starts.map { max($0 - 1, 0) }
            return next
        }
        let ids = Set(stopped.map(\.id)), ended = Set(stopped.compactMap(\.transferID))
        change(again + items, going: going.filter { !ids.contains($0.id) })
        for group in Set(again.map(\.group)) { handles[group]?.value?.waitsAgain(ended) }
        return (ended, stopped.filter { $0.stage == .confirming })
    }

    /// The transfers under way to this device that waited for it.
    func transfers(to deviceID: String) -> Set<String> { Set(going.filter { $0.deviceID == deviceID }.compactMap(\.transferID)) }

    /// Follows the transfer rows: what arrived, stopped or was cancelled is done here, and its row and the history have it.
    /// So is a folder once it is `journalled`, which resumes from its journal after a restart.
    func settle(_ rows: [String: FileTransferRow], journalled: (String) -> Bool) {
        guard !going.isEmpty else { return }
        change(items, going: going.filter { item in
            guard let transferID = item.transferID else { return true }
            return rows[transferID]?.active == true && !journalled(transferID)
        })
    }

    /// These will not be sent. Returns the ones that were still to go.
    @discardableResult
    func end(_ ids: Set<String>) -> [WaitingSend] {
        let ended = going.filter { ids.contains($0.id) }
        change(items, going: going.filter { !ids.contains($0.id) })
        return ended
    }

    /// Whether a restart finds this transfer here.
    func follows(transferID: String) -> Bool { going.contains { $0.transferID == transferID } }

    /// Once, at launch: what the last run was sending waits again. Returned instead: what may have arrived, and what never
    /// got through in several starts. A folder that was `journalled` resumes by itself.
    func recover(journalled: (String) -> Bool) -> (unsure: [WaitingSend], failed: [WaitingSend]) {
        let left = going.filter { item in !(item.transferID.map(journalled) ?? false) }
        let unsure = left.filter { $0.stage == .confirming }
        let sending = left.filter { $0.stage == .sending }
        let failed = sending.filter { ($0.starts ?? 0) >= Self.maximumStarts }
        let again = sending.filter { ($0.starts ?? 0) < Self.maximumStarts }.map { item -> WaitingSend in
            var next = item
            next.stage = nil
            next.stoppedID = item.transferID
            next.transferID = nil
            return next
        }
        change(again + items, going: [])
        return (unsure, failed)
    }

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

    /// `left` nil: what is being sent stays as it is.
    private func change(_ next: [WaitingSend], going left: [WaitingSend]? = nil) {
        let left = left ?? going
        guard next != items || left != going else { return }
        going = left
        if next != items {
            items = next
            let groups = Set((next + left).map(\.group))
            handles = handles.filter { $0.value.value != nil && groups.contains($0.key) }
            arm()
        }
        save()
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
        let all = going + items
        guard !all.isEmpty else {
            try? FileManager.default.removeItem(at: fileURL)
            return
        }
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .millisecondsSince1970
        guard let data = try? encoder.encode(all) else { return }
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

    /// The whole line, by why it waits. `texts`: only texts wait, so it is Clipboard that is off.
    /// `stopped`: everything it speaks of was on its way once.
    static func line(_ device: String, _ reason: WaitingReason, texts: Bool = false, stopped: Bool = false) -> String {
        switch reason {
        case .away: stopped ? FolderText.waiting : whenBack(device)
        case .held: String(format: L10n.text("waiting.held", fallback: "Sends once you connect %@"), device)
        case .off: String(format: texts ? L10n.text("stream.clip.off", fallback: "Clipboard is off on %@")
                                  : L10n.text("transfers.window.reason.filesOff", fallback: "Files is off on %@"), device)
        }
    }

    /// Beside a device's name, where a send to it would wait. `held`: until Connect.
    static func short(held: Bool) -> String {
        held ? L10n.text("sendsheet.held", fallback: "Sends once you connect it") : L10n.text("sendsheet.away", fallback: "Sends when it\u{2019}s back")
    }

    /// The same device in a menu.
    static func menuTitle(_ device: String, held: Bool) -> String {
        String(format: held ? L10n.text("transfers.window.sendTo.held", fallback: "%@, once you connect it")
            : L10n.text("transfers.window.sendTo.away", fallback: "%@, when it\u{2019}s back"), device)
    }

    /// Texts are counted or named "Text", never quoted.
    static func name(_ item: WaitingSend) -> String { item.kind == .text ? L10n.text("waiting.text", fallback: "Text") : item.name }

    /// The notice's title and body.
    static func ended(_ items: [WaitingSend], _ end: WaitingEnd, device: String) -> (title: String, body: String) {
        let one = items.count == 1 ? items.first.map(name) : nil
        switch end {
        case .unsure:
            return (one.map { String(format: L10n.text("waiting.unsure.one", fallback: "%@ may not have been sent"), $0) }
                        ?? String(format: L10n.text("waiting.unsure", fallback: "%d items may not have been sent"), items.count),
                    String(format: L10n.text("waiting.unsure.body", fallback: "The connection ended while %@ was saving. Check there before you send again."), device))
        case .expired:
            return (SendFailures.title(device), one.map { String(format: L10n.text("waiting.expired.one", fallback: "%@ waited 24 hours"), $0) }
                        ?? String(format: L10n.text("waiting.expired", fallback: "%d items waited 24 hours"), items.count))
        case .failed:
            return (SendFailures.title(device), one.map { String(format: L10n.text("waiting.failed.one", fallback: "%@ could not be sent"), $0) }
                        ?? String(format: L10n.text("waiting.failed", fallback: "%d items could not be sent"), items.count))
        }
    }
}

extension PairingCoordinator {
    /// A paired device that takes files but is not connected now.
    func isAway(_ deviceID: String) -> Bool { awaySendTargets(self).contains { $0.id == deviceID } }

    /// Why what waits for a device has not gone.
    func waitingReason(_ deviceID: String) -> WaitingReason {
        // Connected for a moment before it says what it takes: still on its way back.
        if let phone = connectedPhones.first(where: { $0.id == deviceID }) {
            guard phone.state.featureStateReceived else { return .away }
            // Everything is on: its transfer stopped moving, and it goes when the device connects again.
            return isFeatureAvailable(.files, for: deviceID) && isFeatureAvailable(.clipboard, for: deviceID) ? .away : .off
        }
        return disconnectHold.holds(deviceID) ? .held : .away
    }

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
            case let .text(text): if clipboardTextFits(text) { texts.append(text) } else { handle?.text(text, sent: false) }
            case let .link(url): texts.append(url.absoluteString)
            }
        }
        handle?.refuse(files.filter { (try? $0.checkResourceIsReachable()) != true })
        let ids = waitingSends.add(files: files, texts: texts, deviceID: deviceID, deviceName: phoneName(deviceID), optimization: optimization, handle: handle)
        handle?.waits(ids)
        return !ids.isEmpty
    }

    /// The device sent its features: what waits for it goes now, without bringing any window forward.
    func sendWaiting(to deviceID: String) {
        waitingSends.expire()
        let files = isFeatureAvailable(.files, for: deviceID), clipboard = isFeatureAvailable(.clipboard, for: deviceID)
        let (taken, handles) = waitingSends.take(for: deviceID) { item in
            // One that was cut off goes on by itself only while that is on.
            if item.stoppedID != nil, !observedSettings.autoResumeFiles { return false }
            return item.kind == .text ? clipboard : files
        }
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
                if let sent = SendDispatcher.send(payloads, to: deviceID, pairing: self, optimization: batch[0].optimization, returning: going) {
                    handles[group]?.wentOut(sent)
                } else if isAway(deviceID) {
                    waitingSends.putBack(going, handle: handles[group])
                } else {
                    failed += going
                }
            }
        }
        waitingSends.end(Set(failed.map(\.id)))
        waitingEnded(failed, .failed)
    }

    /// What waited is in the send queue: each item follows its transfer from here. `sent`: the file each one went as, in
    /// the same order (an optimised copy has a name of its own).
    func followWaiting(_ items: [WaitingSend], sent: [URL], transferIDs: Set<String>) {
        func path(_ url: URL) -> String { url.resolvingSymlinksInPath().path }
        var rows: [String: [String]] = [:]
        for id in transferIDs { if let url = fileTransfers[id]?.localURL { rows[path(url), default: []].append(id) } }
        var transfers: [String: String] = [:]
        for (item, url) in zip(items, sent) { transfers[item.id] = rows[path(url)]?.popLast() }
        waitingSends.follow(transfers)
        // One that found no place in the queue would otherwise be gone without a word.
        waitingEnded(waitingSends.end(Set(items.map(\.id)).subtracting(transfers.keys)), .failed)
        settleWaiting(fileTransfers)
    }

    /// At launch, before anything connects: what the last run was sending when it ended.
    func recoverWaiting(journalled: (String) -> Bool) {
        let left = waitingSends.recover(journalled: journalled)
        waitingEnded(left.unsure, .unsure)
        waitingEnded(left.failed, .failed)
    }

    /// What will not be sent by itself: one notice for each device, and an entry with Retry in the Transfers window.
    func waitingEnded(_ items: [WaitingSend], _ end: WaitingEnd) {
        for item in items where item.kind != .text {
            var entry = TransferHistoryEntry(id: item.transferID ?? item.id, date: Date(), direction: .sent, deviceID: item.deviceID, deviceName: phoneName(item.deviceID),
                                             name: item.name, isFolder: item.kind == .folder, bytes: 0, outcome: end == .unsure ? .incomplete : .failed,
                                             localPath: WaitingSends.url(of: item)?.path ?? item.path)
            entry.waited = end == .expired
            entry.unsure = end == .unsure
            transferHistory.record(entry)
        }
        for (deviceID, group) in Dictionary(grouping: items, by: \.deviceID) {
            let text = WaitingText.ended(group, end, device: phoneName(deviceID))
            BridgeyNotice.post(id: "bridgey.waiting.\(UUID().uuidString.lowercased())", kind: BridgeyNotice.transfers, title: text.title, body: text.body)
        }
    }

    // MARK: The Transfers window and the panel

    /// The window's Cancel: a transfer, or something that waits for its device.
    func cancelTransferOrWaiting(id: String) {
        if !waitingSends.remove([id]) { cancelFileTransfer(id: id) }
    }

    /// The window's Cancel All: what moves, what is being prepared and what waits.
    func cancelEverything() {
        cancelTransfers(fileTransfers.values.filter(\.active).map(\.id))
        waitingSends.removeAll()
    }

    /// Reset > Activity and logs. What is on its way goes on, with the picture it may be reading.
    func clearWaitingSends() {
        waitingSends.removeAll()
        let moving = fileTransfers.values.filter(\.active).compactMap(\.localURL) + waitingSends.going.compactMap(\.path).map { URL(fileURLWithPath: $0) }
        DroppedData.clear(except: moving)
    }

    /// Cancels these transfers, in this order, and nothing else.
    func cancelTransfers(_ ids: [String]) {
        // What is being optimised has no place in the queue yet, so stopping the queue does not stop it.
        for id in ids where SendPreparation.isRow(id) { cancelFileTransfer(id: id) }
        let moving = Set(fileTransfers.values.filter(\.active).map(\.id))
        guard !moving.isEmpty else { return }
        // Everything that moves is stopped in one step, so nothing queued starts in between.
        if moving.isSubset(of: ids) {
            cancelFileTransfer()
        } else {
            for id in ids where moving.contains(id) { cancelFileTransfer(id: id) }
        }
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
