import AppKit
import Foundation

// Every send from the send sheet, the Tray, the drop tiles and the menu-bar icon goes through here, so the
// optimisation step and Undo work the same everywhere.

/// One send in flight: the transfer rows it started, so Undo can cancel them.
@MainActor
final class SendHandle {
    let deviceID: String
    let payloads: [DropPayload]
    private(set) var transferIDs: Set<String> = []
    private(set) var cancelled = false
    /// Cancels work that has not reached the transfer queue yet (optimisation).
    var cancelPreparation: (() -> Void)?
    /// What waits for a device that is away (WaitingSends.swift), and the sends that went out once it was back.
    private(set) var waitingIDs: Set<String> = []
    private var followUps: [SendHandle] = []
    /// Nothing could be sent after all (the device refused what was prepared for it).
    private var failed = false

    init(deviceID: String, payloads: [DropPayload]) {
        self.deviceID = deviceID
        self.payloads = payloads
    }

    func started(_ ids: Set<String>) {
        transferIDs.formUnion(ids)
        if cancelled { ids.forEach(cancelTransfer) }
    }

    func waits(_ ids: [String]) { waitingIDs.formUnion(ids) }

    /// The device was back and `sent` carries what waited.
    func wentOut(_ sent: SendHandle) { followUps.append(sent) }

    func couldNotSend() { failed = true }

    private var cancelTransfer: (String) -> Void = { _ in }

    func bind(_ pairing: PairingCoordinator) {
        cancelTransfer = { [weak pairing] id in pairing?.cancelFileTransfer(id: id) }
    }

    /// True when something was still in flight to stop.
    @discardableResult
    func cancel(in pairing: PairingCoordinator) -> Bool {
        cancelled = true
        let preparing = cancelPreparation != nil
        cancelPreparation?()
        cancelPreparation = nil
        let live = transferIDs.filter { pairing.fileTransfers[$0]?.active == true }
        live.forEach { pairing.cancelFileTransfer(id: $0) }
        let waited = pairing.waitingSends.remove(waitingIDs)
        let later = followUps.map { $0.cancel(in: pairing) }.contains(true)
        return preparing || !live.isEmpty || waited || later
    }

    /// Kept for a device that is away, and not sent yet.
    var isWaiting: Bool { !waitingIDs.isEmpty && followUps.isEmpty }

    enum Progress: Equatable { case waiting, sending, sent, notSent }

    /// How far this send is, from the transfer rows and the history.
    func progress(in pairing: PairingCoordinator) -> Progress {
        if cancelPreparation != nil || transferIDs.contains(where: { pairing.fileTransfers[$0]?.active == true }) { return .sending }
        let parts = followUps.map { $0.progress(in: pairing) }
        if parts.contains(.sending) { return .sending }
        if pairing.waitingSends.items.contains(where: { waitingIDs.contains($0.id) }) || parts.contains(.waiting) { return .waiting }
        if failed || parts.contains(.notSent) { return .notSent }
        // Every item that arrives has a completed entry; one that failed, was cancelled or never left has none.
        let arrived = Set(pairing.transferHistory.entries.filter { $0.outcome == .completed }.map(\.id))
        return transferIDs.isSubset(of: arrived) ? .sent : .notSent
    }

    var itemCount: Int { payloads.reduce(0) { $0 + $1.itemCount } }
}

@MainActor
enum SendDispatcher {
    /// Files and folders to one device. Nil when nothing could be queued.
    @discardableResult
    static func send(urls: [URL], to deviceID: String, pairing: PairingCoordinator, optimization: SendOptimization? = nil) -> SendHandle? {
        send([.files(urls)], to: deviceID, pairing: pairing, optimization: optimization)
    }

    /// Whatever a drop carried: files and folders queue as transfers (after optimisation when the settings
    /// change any of them); images without a file are written to an owner-only folder first; text and links
    /// go as clipboard text. `optimization` nil uses Settings > Files > Before sending. For a paired device that is
    /// away it all waits until the device is back (WaitingSends.swift); `returning` is that later send, one item for each
    /// file or text in `payloads`, which brings no window forward.
    @discardableResult
    static func send(_ payloads: [DropPayload], to deviceID: String, pairing: PairingCoordinator,
                     optimization: SendOptimization? = nil, returning: [WaitingSend]? = nil) -> SendHandle? {
        let handle = SendHandle(deviceID: deviceID, payloads: payloads)
        handle.bind(pairing)
        if returning == nil, pairing.isAway(deviceID) {
            return pairing.hold(payloads, for: deviceID, optimization: optimization ?? SendPreferences.shared.optimization, handle: handle) ? handle : nil
        }
        var urls: [URL] = []
        var texts: [String] = []
        for payload in payloads {
            switch payload {
            case let .files(list): urls += list
            case let .image(data, ext): if let url = DroppedData.write(data, ext: ext) { urls.append(url) }
            case let .text(text): texts.append(text)
            case let .link(url): texts.append(url.absoluteString)
            }
        }
        var sent = false
        if !urls.isEmpty {
            let options = optimization ?? SendPreferences.shared.optimization
            if urls.contains(where: { SendOptimizer.mightChange($0, with: options) }) {
                guard pairing.connectedPhones.contains(where: { $0.id == deviceID }), pairing.isFeatureAvailable(.files, for: deviceID) else {
                    return texts.isEmpty ? nil : sendTexts(texts, handle: handle, pairing: pairing)
                }
                SendPreparation.start(urls, options: options, handle: handle, pairing: pairing, returning: returning)
                sent = true
            } else {
                let before = Set(pairing.fileTransfers.keys)
                if pairing.sendDroppedFiles(urls, to: deviceID, quietly: returning != nil) {
                    sent = true
                    let started = Set(pairing.fileTransfers.keys).subtracting(before)
                    handle.started(started)
                    if let returning { pairing.followWaiting(returning, sent: urls, transferIDs: started) }
                }
            }
        }
        for text in texts where pairing.sendText(text, to: deviceID) { sent = true }
        return sent ? handle : nil
    }

    private static func sendTexts(_ texts: [String], handle: SendHandle, pairing: PairingCoordinator) -> SendHandle? {
        var sent = false
        for text in texts where pairing.sendText(text, to: handle.deviceID) { sent = true }
        return sent ? handle : nil
    }

    /// Why `send` gave nil, in words for the window it was asked from.
    static func failure(_ payloads: [DropPayload], to deviceID: String, pairing: PairingCoordinator) -> String {
        let texts = payloads.compactMap { payload -> String? in if case let .text(text) = payload { return text } else { return nil } }
        let urls = payloads.flatMap { payload -> [URL] in if case let .files(list) = payload { return list } else { return [] } }
        let files = payloads.contains { payload in
            switch payload {
            case .files, .image: return true
            case .text, .link: return false
            }
        }
        let connected = pairing.connectedPhones.contains { $0.id == deviceID }
        if connected, files, !pairing.isFeatureAvailable(.files, for: deviceID) {
            return StatusText.localized("File transfer is turned off on one of your devices")
        }
        if connected, !files, !pairing.isFeatureAvailable(.clipboard, for: deviceID) {
            return StatusText.localized("Clipboard is turned off on one of your devices")
        }
        if texts.contains(where: { !clipboardTextFits($0) }) {
            return StatusText.localized("Clipboard exceeds 32 KiB. Send large text or diagnostics as a file.")
        }
        if !urls.isEmpty, !urls.contains(where: { FileManager.default.isReadableFile(atPath: $0.path) }) {
            return StatusText.localized("Could not read the selected file")
        }
        return L10n.text("sendsheet.failed", fallback: "Could not send. Check the connection.")
    }
}

/// The optimisation step before a send: one Stream row ("Optimising 3 of 12"), work off the main thread,
/// then the copies go to the transfer queue. Cancelling the row, or Undo, stops it.
@MainActor
enum SendPreparation {
    private static let rowPrefix = "prepare-"

    static func isRow(_ id: String) -> Bool { id.hasPrefix(rowPrefix) }

    static func start(_ urls: [URL], options: SendOptimization, handle: SendHandle, pairing: PairingCoordinator, returning: [WaitingSend]? = nil) {
        let rowID = rowPrefix + UUID().uuidString.lowercased()
        let work = urls.filter { SendOptimizer.mightChange($0, with: options) }
        let name = urls.count == 1 ? urls[0].lastPathComponent
            : String(format: L10n.text("optimize.row.items", fallback: "%d items"), urls.count)
        let cancel = OptimizerCancel()
        handle.cancelPreparation = { [weak pairing] in
            cancel.cancel()
            pairing?.removePreparationRow(id: rowID)
        }
        func status(_ done: Int) -> String {
            String(format: L10n.text("optimize.row.progress", fallback: "Optimising %d of %d"), min(done + 1, work.count), work.count)
        }
        pairing.showPreparationRow(id: rowID, name: name, status: status(0), active: true)
        let cache = SendOptimizer.cacheDirectory()
        Task.detached(priority: .userInitiated) {
            var outputs: [URL] = []
            var done = 0
            for url in urls {
                if cancel.isCancelled { break }
                guard SendOptimizer.mightChange(url, with: options) else {
                    outputs.append(url)
                    continue
                }
                let item = try? await SendOptimizer.optimize(url, with: options, cache: cache, cancel: cancel)
                outputs.append(item?.output ?? url)
                done += 1
                let step = done
                await MainActor.run {
                    // The row's Cancel in the Stream ends it; stop with it.
                    if pairing.fileTransfers[rowID]?.active == false { cancel.cancel() }
                    if !cancel.isCancelled, step < work.count { pairing.showPreparationRow(id: rowID, name: name, status: status(step), active: true) }
                }
            }
            SendOptimizer.trimCache(cache)
            let finished = outputs
            await MainActor.run {
                if pairing.fileTransfers[rowID]?.active == false { cancel.cancel() }
                pairing.removePreparationRow(id: rowID)
                handle.cancelPreparation = nil
                guard !cancel.isCancelled, !handle.cancelled else {
                    handle.couldNotSend()
                    if let returning { pairing.waitingSends.end(Set(returning.map(\.id))) }
                    return
                }
                let before = Set(pairing.fileTransfers.keys)
                if pairing.sendDroppedFiles(finished, to: handle.deviceID, quietly: returning != nil) {
                    let started = Set(pairing.fileTransfers.keys).subtracting(before)
                    handle.started(started)
                    if let returning { pairing.followWaiting(returning, sent: finished, transferIDs: started) }
                } else if let returning {
                    if pairing.isAway(handle.deviceID) {
                        pairing.waitingSends.putBack(returning, handle: handle)
                        handle.waits(returning.map(\.id))
                    } else {
                        handle.couldNotSend()
                        pairing.waitingEnded(pairing.waitingSends.end(Set(returning.map(\.id))), .failed)
                    }
                } else if !pairing.hold([.files(urls)], for: handle.deviceID, optimization: options, handle: handle) {
                    // Neither sent nor kept for a device that went away meanwhile.
                    handle.couldNotSend()
                }
            }
        }
    }
}

/// Images dragged in without a file (from a browser): written once, owner-only, cleared after a day.
enum DroppedData {
    static func directory() -> URL {
        TrayStore.defaultDirectory().deletingLastPathComponent().appendingPathComponent("Dropped", isDirectory: true)
    }

    static func write(_ data: Data, ext: String, name: String? = nil, now: Date = Date()) -> URL? {
        prune(now: now)
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd 'at' HH.mm.ss"
        let folder = directory().appendingPathComponent(UUID().uuidString.lowercased(), isDirectory: true)
        let url = folder.appendingPathComponent(name ?? "Image \(formatter.string(from: now)).\(ext)")
        return TrayStore.writeOwnerOnly(data, to: url) ? url : nil
    }

    static func prune(now: Date) {
        let manager = FileManager.default
        let folders = (try? manager.contentsOfDirectory(at: directory(), includingPropertiesForKeys: [.creationDateKey])) ?? []
        for folder in folders {
            let created = (try? folder.resourceValues(forKeys: [.creationDateKey]).creationDate) ?? now
            if now.timeIntervalSince(created) > 24 * 60 * 60 { try? manager.removeItem(at: folder) }
        }
    }
}
