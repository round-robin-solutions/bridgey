import Foundation

/// The panel's cards for transfers: one for each batch that moves, however many files it has, and one for what failed.
enum PanelTransferCard: Identifiable, Equatable {
    /// One transfer on its own, moving or failed.
    case single(FileTransferRow)
    case moving(TransferBatch)
    case failed([FileTransferRow])

    var id: String {
        switch self {
        case let .single(row): row.id
        case let .moving(batch): "batch:\(batch.incoming ? "from" : "to"):\(batch.deviceID ?? "")"
        case .failed: "failed"
        }
    }
}

/// Everything on its way to, or from, one device.
struct TransferBatch: Equatable {
    let deviceID: String?
    let incoming: Bool
    /// Moving first, then waiting in the order they will be sent.
    let rows: [FileTransferRow]
    /// Files of this run that have arrived.
    let done: Int

    var total: Int { done + rows.count }
    var hasFolders: Bool { rows.contains { $0.folder != nil } }
    var current: FileTransferRow? { rows.first { !$0.queued } ?? rows.first }

    var fraction: Double {
        let moving = rows.reduce(0.0) { $0 + Self.fraction($1) }
        return min(1, (Double(done) + moving) / Double(max(total, 1)))
    }

    private static func fraction(_ row: FileTransferRow) -> Double {
        let bytesDone = row.folder?.progress.bytesDone ?? row.bytesDone ?? 0
        let bytesTotal = row.folder?.progress.bytesTotal ?? row.bytesTotal ?? 0
        return bytesTotal > 0 ? min(1, max(0, Double(bytesDone) / Double(bytesTotal))) : 0
    }
}

private struct TransferBatchKey: Hashable {
    let deviceID: String?
    let incoming: Bool

    init(_ row: FileTransferRow) {
        deviceID = row.deviceID
        incoming = row.incoming || row.folder?.incoming == true
    }
}

/// `rows` from `liveTransfers`. `history` (newest first) says how many files of a run are done.
func panelTransferCards(_ rows: [FileTransferRow], history: [TransferHistoryEntry]) -> [PanelTransferCard] {
    let active = rows.filter(\.active)
    var order: [TransferBatchKey] = []
    var groups: [TransferBatchKey: [FileTransferRow]] = [:]
    for row in active {
        let key = TransferBatchKey(row)
        if groups[key] == nil { order.append(key) }
        groups[key, default: []].append(row)
    }
    var cards: [PanelTransferCard] = order.compactMap { key -> PanelTransferCard? in
        guard let group = groups[key], let first = group.first else { return nil }
        if group.count == 1 { return .single(first) }
        return .moving(TransferBatch(deviceID: key.deviceID, incoming: key.incoming, rows: group,
                                     done: finishedCount(of: group, key: key, history: history)))
    }
    let failed = rows.filter { !$0.active }
    if failed.count > 1 { cards.append(.failed(failed)) } else { cards += failed.map(PanelTransferCard.single) }
    return cards
}

private func finishedCount(of group: [FileTransferRow], key: TransferBatchKey, history: [TransferHistoryEntry]) -> Int {
    guard let start = transferRunStart(group) else { return 0 }
    return history.prefix(while: { $0.date >= start }).filter {
        $0.outcome == .completed && !$0.download && $0.deviceID == key.deviceID && ($0.direction == .received) == key.incoming
    }.count
}

/// When the run these rows belong to began. Queued files are stamped a millisecond apart, so the first ones may have
/// finished a moment before the stamp of the earliest one left.
func transferRunStart(_ active: [FileTransferRow]) -> Date? {
    active.map(\.startedAt).min()?.addingTimeInterval(-2)
}

/// What waits for one device: it is away, was disconnected here, or does not take it now (WaitingSends.swift).
struct PanelWaiting: Identifiable, Equatable {
    let deviceID: String
    let device: String
    let reason: WaitingReason
    let itemIDs: [String]
    /// The item's name when it is the only one. A text is never quoted.
    let name: String?
    let onlyFiles: Bool
    let onlyTexts: Bool
    /// All of them were on their way once.
    var stopped = false

    var id: String { "waiting:\(deviceID)" }

    /// One for each device, in the order the sends were made.
    static func cards(_ items: [WaitingSend], deviceName: (String) -> String, reason: (String) -> WaitingReason) -> [PanelWaiting] {
        var order: [String] = []
        for item in items where !order.contains(item.deviceID) { order.append(item.deviceID) }
        return order.map { deviceID in
            let own = items.filter { $0.deviceID == deviceID }
            return PanelWaiting(deviceID: deviceID, device: deviceName(deviceID), reason: reason(deviceID), itemIDs: own.map(\.id),
                                name: own.count == 1 ? own.first.map(WaitingText.name) : nil,
                                onlyFiles: own.allSatisfy { $0.kind == .file }, onlyTexts: own.allSatisfy { $0.kind == .text }, stopped: own.allSatisfy { $0.stoppedID != nil })
        }
    }

    var title: String { name ?? PanelTransferText.count(itemIDs.count, files: onlyFiles, to: device) }
    var line: String { WaitingText.line(device, reason, texts: onlyTexts, stopped: stopped) }
}

enum PanelTransferText {
    /// "12 files to OnePlus 11".
    static func title(_ batch: TransferBatch, device: String) -> String {
        guard batch.incoming else { return count(batch.total, files: !batch.hasFolders, to: device) }
        return String(format: batch.hasFolders ? L10n.text("panel.batch.itemsFrom", fallback: "%1$d items from %2$@")
            : L10n.text("panel.batch.filesFrom", fallback: "%1$d files from %2$@"), batch.total, device)
    }

    static func count(_ count: Int, files: Bool, to device: String) -> String {
        String(format: files ? L10n.text("panel.batch.filesTo", fallback: "%1$d files to %2$@")
            : L10n.text("panel.batch.itemsTo", fallback: "%1$d items to %2$@"), count, device)
    }

    /// Says what it covers: other cards may be moving or waiting too.
    static func cancel(_ count: Int, files: Bool) -> String {
        if count == 1 { return L10n.text("action.cancel", fallback: "Cancel") }
        return String(format: files ? L10n.text("panel.batch.cancelFiles", fallback: "Cancel %d files")
            : L10n.text("panel.batch.cancelItems", fallback: "Cancel %d items"), count)
    }

    /// "3 done · holiday.zip · Sending, 42% (18.4 MB of 43.7 MB)".
    static func detail(_ batch: TransferBatch, now: Date) -> String {
        var parts: [String] = []
        if batch.done > 0 { parts.append(String(format: L10n.text("panel.batch.done", fallback: "%d done"), batch.done)) }
        if let row = batch.current {
            parts.append(row.name)
            parts.append(row.folder.map { FolderText.status($0, now: now) } ?? StatusText.localized(transferDetail(row)))
        }
        return parts.joined(separator: " \u{00B7} ")
    }

    static func failedTitle(_ rows: [FileTransferRow]) -> String {
        String(format: rows.contains(where: { $0.folder != nil })
            ? L10n.text("panel.batch.failedItems", fallback: "%d items not delivered")
            : L10n.text("panel.batch.failedFiles", fallback: "%d files not delivered"), rows.count)
    }

    /// "photo.jpg, notes.pdf and 3 more".
    static func names(_ rows: [FileTransferRow]) -> String {
        let shown = rows.prefix(2).map(\.name).joined(separator: ", ")
        guard rows.count > 2 else { return shown }
        return String(format: L10n.text("received.items.more", fallback: "%1$@ and %2$@ more"), shown, FolderText.number(rows.count - 2))
    }
}
