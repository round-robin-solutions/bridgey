import Combine
import Foundation

/// The send bar's status line: the newest message wins, whatever it is about, and leaves after six seconds.
struct PanelStatusFeed: Equatable {
    static let seconds: TimeInterval = 6

    enum Source: Equatable { case discovery, alerts, clipboard, call, ping, link, camera, screen, files, panel }

    struct Line: Equatable {
        /// Counts up, so a timer clears only the line it was started for.
        let id: Int
        let source: Source
        let text: String
    }

    private(set) var line: Line?
    private var lastID = 0

    /// Nil takes back only that source's own line.
    mutating func receive(_ text: String?, from source: Source) {
        if let text {
            lastID += 1
            line = Line(id: lastID, source: source, text: text)
        } else if line?.source == source {
            line = nil
        }
    }

    mutating func expire(_ id: Int) {
        if line?.id == id { line = nil }
    }
}

/// What the panel keeps between redraws: the status line with its Undo, and the failed transfers dismissed here (they
/// stay in the Transfers window, with Retry).
@MainActor
final class PanelLiveState: ObservableObject {
    @Published private(set) var status: PanelStatusFeed.Line?
    @Published private(set) var dismissedTransfers: Set<String> = []
    private(set) var undo: (() -> Void)?

    private var feed = PanelStatusFeed()
    private var subscriptions: Set<AnyCancellable> = []

    init() {}

    convenience init(pairing: PairingCoordinator) {
        self.init()
        follow(pairing.$rediscoverStatus, .discovery)
        follow(pairing.$notificationAppStatus, .alerts)
        follow(pairing.$clipboardStatus, .clipboard)
        follow(pairing.$callStatus, .call)
        follow(pairing.$pingStatus, .ping)
        follow(pairing.quickActions.$status, .link)
        follow(pairing.camera.$status, .camera)
        follow(pairing.phoneScreen.$status, .screen)
        // While files move their cards say how far they are; the line is for how it ended.
        pairing.$fileTransferStatus.combineLatest(pairing.$fileTransferActive.removeDuplicates())
            .sink { [weak self] text, active in if !active { self?.receive(text, from: .files) } }
            .store(in: &subscriptions)
        pairing.$fileTransfers.sink { [weak self] rows in self?.keepDismissals(in: rows) }.store(in: &subscriptions)
    }

    private func follow(_ publisher: Published<String?>.Publisher, _ source: PanelStatusFeed.Source) {
        publisher.sink { [weak self] text in self?.receive(text, from: source) }.store(in: &subscriptions)
    }

    func receive(_ text: String?, from source: PanelStatusFeed.Source, undo: (() -> Void)? = nil) {
        let before = feed.line
        feed.receive(text, from: source)
        guard feed.line != before else { return }
        self.undo = feed.line == nil ? nil : undo
        status = feed.line
        guard let id = feed.line?.id else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + PanelStatusFeed.seconds) { [weak self] in self?.expire(id) }
    }

    /// A line of the panel's own: "WhatsApp muted", with Undo.
    func show(_ text: String, undo: (() -> Void)? = nil) { receive(text, from: .panel, undo: undo) }

    func performUndo() {
        let action = undo
        if let id = status?.id { expire(id) }
        action?()
    }

    private func expire(_ id: Int) {
        guard feed.line?.id == id else { return }
        feed.expire(id)
        undo = nil
        status = nil
    }

    func dismissTransfers(_ ids: [String]) { dismissedTransfers.formUnion(ids) }

    /// A dismissed transfer that runs again (Resume keeps its ID) shows again.
    func keepDismissals(in rows: [String: FileTransferRow]) {
        guard !dismissedTransfers.isEmpty else { return }
        let kept = dismissedTransfers.filter { id in rows[id].map { !$0.active } ?? false }
        if kept != dismissedTransfers { dismissedTransfers = kept }
    }
}
