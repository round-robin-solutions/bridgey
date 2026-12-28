import AppKit
import Combine
import Quartz
import SwiftUI

// The Transfers window: what is moving now and the history, in one window (it replaced the File Transfer list and
// the separate History window). Views: TransfersWindowView.swift; pure parts: TransfersModel.swift.

@MainActor
final class FileTransferWindowController: NSWindowController {
    static let autosaveName = "BridgeyTransfersWindow"
    private let model: TransfersWindowModel
    private var autoShow = TransfersAutoShow()
    private var subscriptions: Set<AnyCancellable> = []

    init(pairing: PairingCoordinator) {
        let model = TransfersWindowModel()
        self.model = model
        let window = TransfersNSWindow(contentRect: NSRect(origin: .zero, size: TransfersWindowView.size),
                                       styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
                                       backing: .buffered, defer: false)
        let actions = TransfersLiveView.actions(pairing: pairing, history: pairing.transferHistory, model: model)
        let hosting = NSHostingController(rootView: TransfersLiveView(model: model, actions: actions))
        hosting.sizingOptions = []
        window.contentViewController = hosting
        window.title = L10n.text("transfers.window.title", fallback: "Transfers")
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.isReleasedWhenClosed = false
        window.minSize = NSSize(width: TransfersWindowView.minimumSize.width, height: TransfersWindowView.minimumSize.height)
        window.setContentSize(TransfersWindowView.size)
        if !window.setFrameUsingName(Self.autosaveName) { window.center() }
        window.setFrameAutosaveName(Self.autosaveName)
        window.onSpace = { [weak model, weak window] in
            if window?.toggleQuickLook() == true { return }
            guard let urls = model?.selectedURLs else { return }
            window?.showQuickLook(urls)
        }
        window.onEscape = { [weak model] in model?.escape() ?? false }
        window.onArrow = { [weak model] step, extending in model?.moveSelection(by: step, extending: extending) ?? false }
        window.onReturn = { [weak model] in model?.openSelection() ?? false }
        window.onCopy = { [weak model] in model?.copySelection() ?? false }
        window.onSelectAll = { [weak model] in model?.selectAll() ?? false }
        window.onDelete = { [weak model] in model?.removeSelection() ?? false }
        model.window = window
        super.init(window: window)
        model.connect(pairing)
        pairing.$fileTransferActive
            .sink { [weak self] active in self?.autoShow.activeChanged(active, at: ProcessInfo.processInfo.systemUptime) }
            .store(in: &subscriptions)
        // A closed window is not worked out while files move; showing it again catches up at once.
        NotificationCenter.default.publisher(for: NSWindow.willCloseNotification, object: window)
            .sink { [weak model] _ in model?.visible = false }
            .store(in: &subscriptions)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func show() { show(history: false) }

    /// Brings the window forward; `history` scrolls to the history (the History entry points).
    func show(history: Bool) {
        NSApp.activate(ignoringOtherApps: true)
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
        model.visible = true
        model.refreshMissing()
        if history { model.scrollToken += 1 }
    }

    /// A send started here. The first of a run of transfers brings the window (and Bridgey) forward; the rest of the
    /// run leave it where it is, closed included. True when it came forward.
    @discardableResult
    func transferStarted() -> Bool {
        guard autoShow.transferStarted(at: ProcessInfo.processInfo.systemUptime) else { return false }
        show()
        return true
    }
}

/// The window's own state (filters, selection, the device picker) and what it shows, worked out from the coordinator
/// at most five times a second. The live card's rows and speeds go to `feed`, which only the card observes, so
/// progress redraws the card alone; `state` (history, devices, routes, totals) is published only when it changes, and
/// the history is rebuilt only when its entries, the finished rows or the device names change.
@MainActor
final class TransfersWindowModel: ObservableObject {
    @Published var filter = TransfersFilter()
    @Published private(set) var selection = TransferSelection()
    @Published var pendingSend: [URL]?
    /// Several items Delete was pressed on, until that is confirmed.
    @Published var removing: [TransferItem]?
    @Published var scrollToken = 0
    /// Where the arrow keys or Delete took the selection, scrolled into view. A click needs no scrolling.
    @Published private(set) var revealed: String?
    @Published private(set) var state = TransfersWindowState()
    let feed = TransfersLiveFeed()
    let meter = TransferRollingSpeed()
    weak var window: TransfersNSWindow?
    /// On screen. A closed window is not worked out; showing it again refreshes at once.
    var visible = false {
        didSet {
            guard visible != oldValue else { return }
            if visible { refreshNow() } else { stopTicker() }
        }
    }

    private weak var pairing: PairingCoordinator?
    private weak var history: TransferHistoryStore?
    private lazy var coalescer = TransfersCoalescer { [weak self] in self?.refreshNow() }
    private var subscriptions: Set<AnyCancellable> = []
    private var ticker: Timer?
    private var tickerInterval: TimeInterval = 0
    /// What the history was last built from.
    private var built: (entries: [TransferHistoryEntry], finished: [FileTransferRow], names: [TransferDevice])?
    private var missingCheck = 0

    /// What the window lists, top to bottom, the filter applied. Keys and menus never act on an item it hides.
    private var shown: [TransferItem] { TransferDays.order(state.items.filter { filter.matches($0) }, now: state.now) }

    private var selectedItems: [TransferItem] { selection.isEmpty ? [] : shown.filter { selection.ids.contains($0.id) } }

    var selectedURLs: [URL] { urls(selectedItems) }

    /// The files of `items` that are still where they were.
    func urls(_ items: [TransferItem]) -> [URL] {
        items.compactMap { state.missing.contains($0.id) ? nil : $0.localURL }
    }

    /// What a drag or a menu on `item` acts on: the selection when the item is in it, else the item.
    func targets(for item: TransferItem) -> [TransferItem] {
        let selected = selectedItems
        return selected.contains { $0.id == item.id } ? selected : [item]
    }

    func click(_ id: String, command: Bool, shift: Bool) {
        revealed = nil
        selection.click(id, command: command, shift: shift, order: shown.map(\.id))
    }

    /// The arrow keys move the selection through the items shown, as in Finder, and extend it with Shift. False when
    /// nothing is shown.
    func moveSelection(by step: Int, extending: Bool) -> Bool {
        guard selection.move(by: step, extending: extending, order: shown.map(\.id)) else { return false }
        revealed = selection.focus
        return true
    }

    func selectAll() -> Bool {
        let ids = shown.map(\.id)
        guard !ids.isEmpty else { return false }
        selection.selectAll(ids)
        return true
    }

    /// Return opens the selected items, as a double-click does.
    func openSelection() -> Bool {
        let urls = selectedURLs
        urls.forEach { NSWorkspace.shared.open($0) }
        return !urls.isEmpty
    }

    func copySelection() -> Bool {
        let urls = selectedURLs
        guard !urls.isEmpty else { return false }
        Self.copy(urls)
        return true
    }

    static func copy(_ urls: [URL]) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.writeObjects(urls.map { $0 as NSURL })
    }

    /// The Delete key: off the list; the files stay. Several at once are asked about first, as there is no Undo. The item
    /// after the last one is selected, so Delete can go on.
    func removeSelection() -> Bool {
        let items = selectedItems
        guard !items.isEmpty else { return false }
        guard items.count == 1 else {
            removing = items
            return true
        }
        let ids = Set(items.map(\.id)), list = shown.map(\.id)
        let last = list.lastIndex { ids.contains($0) } ?? 0
        let next = list[(last + 1)...].first ?? list[..<last].last { !ids.contains($0) }
        remove(items)
        selection = TransferSelection()
        if let next { selection.click(next, command: false, shift: false, order: list) }
        revealed = next
        return true
    }

    func remove(_ items: [TransferItem]) {
        for item in items {
            if !item.sessionOnly { history?.remove(item.id) }
            pairing?.removeFinishedTransfer(id: item.id)
        }
        selection.keep(Set(state.items.map(\.id)).subtracting(items.map(\.id)))
    }

    func clearSelection() { selection = TransferSelection() }

    /// Escape closes the picker, then clears the selection.
    func escape() -> Bool {
        if pendingSend != nil { pendingSend = nil; return true }
        if removing != nil { removing = nil; return true }
        if !selection.isEmpty { clearSelection(); return true }
        return false
    }

    /// Follows the coordinator and the history. Any change asks for a refresh; refreshes are coalesced.
    func connect(_ pairing: PairingCoordinator) {
        self.pairing = pairing
        history = pairing.transferHistory
        pairing.objectWillChange.sink { [weak self] _ in self?.changed() }.store(in: &subscriptions)
        pairing.transferHistory.objectWillChange.sink { [weak self] _ in self?.changed() }.store(in: &subscriptions)
        pairing.waitingSends.objectWillChange.sink { [weak self] _ in self?.changed() }.store(in: &subscriptions)
    }

    func pruneHistory() { history?.prune() }

    private func changed() {
        guard visible else { return }
        coalescer.signal()
    }

    /// Works the window out from the coordinator now.
    func refreshNow() {
        guard visible, let pairing, let history else { return }
        let platforms = devicePlatforms(pairing)
        let connected = pairing.connectedPhones.map { TransferDevice(id: $0.id, name: $0.name, platform: platforms[$0.id]) }
        let away = awaySendTargets(pairing).map { TransferDevice(id: $0.id, name: $0.name, platform: $0.platform, away: true, held: $0.held) }
        let waiting = pairing.waitingSends.items.map {
            TransferLive.make($0, deviceName: pairing.phoneName($0.deviceID), reason: pairing.waitingReason($0.deviceID))
        }
        let trusted = pairing.trustedDevices.map { TransferDevice(id: $0.id, name: $0.name) }
        refresh(TransfersSource(rows: Array(pairing.fileTransfers.values), entries: history.entries, waiting: waiting, connected: connected, away: away, trusted: trusted,
                                route: { pairing.transferRouteChip(for: $0) }, fallbackName: { pairing.phoneName($0) }),
                now: Date())
        updateTicker()
    }

    /// Works the window out from `source`: the live card every time, the rest only when it changed.
    func refresh(_ source: TransfersSource, now: Date) {
        let ordered = TransferLiveList.ordered(source.rows)
        record(ordered, now: now)
        let live = ordered.map { TransferLive.make($0, deviceName: source.deviceName) } + source.waiting
        var speeds: [String: Double] = [:]
        for row in ordered { speeds[row.id] = meter.speed(row.id, now: now) }
        feed.update(live: live, speeds: speeds)

        var next = state
        // The rows history items read: finished ones (a failure's reason, Retry, Resume, or a failure history never saw).
        let finished = source.rows.filter { !$0.active }.sorted { $0.id < $1.id }
        let names = source.connected + source.trusted
        var rebuilt = false
        // A new day: Today and Yesterday move on, and today's totals start again.
        let newDay = built == nil || !Calendar.current.isDate(next.now, inSameDayAs: now)
        if newDay { next.now = now }
        if let built, built.entries == source.entries, built.finished == finished, built.names == names {
            if newDay { next.today = TransferTotals.text(source.entries, now: now) }
        } else {
            built = (source.entries, finished, names)
            next.items = TransferItems.make(entries: source.entries, rows: finished, deviceName: source.deviceName)
            next.today = TransferTotals.text(source.entries, now: now)
            var seen = Set<String>()
            next.devices = (source.trusted + next.items.map { TransferDevice(id: $0.deviceID, name: $0.deviceName) })
                .filter { !$0.id.isEmpty && seen.insert($0.id).inserted }
            rebuilt = next.items.map(\.id) != state.items.map(\.id)
        }
        next.hasLive = !live.isEmpty
        next.connected = source.connected
        next.away = source.away
        var routes: [String: TransferRouteChip] = [:]
        for id in Set(live.compactMap(\.deviceID)).union(source.connected.map(\.id)) { routes[id] = source.route(id) }
        next.routes = routes
        if next != state { state = next }
        if rebuilt {
            var kept = selection
            kept.keep(Set(next.items.map(\.id)))
            if kept != selection { selection = kept }
            refreshMissing()
        }
    }

    /// Records each transfer's bytes for the rolling speed.
    private func record(_ live: [FileTransferRow], now: Date) {
        var ids = Set<String>()
        for row in live {
            guard let bytes = row.bytesDone ?? (row.folder.map { $0.progress.bytesDone }) else { continue }
            meter.record(row.id, bytes: bytes, at: now)
            ids.insert(row.id)
        }
        meter.keep(ids)
    }

    /// Speeds and time left move on while nothing reports progress (every second), and Today becomes Yesterday at
    /// midnight (checked every minute while idle).
    private func updateTicker() {
        // What waits for a device that is away shows no speed.
        let interval: TimeInterval = feed.live.contains { !$0.away } ? 1 : 60
        guard ticker == nil || tickerInterval != interval else { return }
        ticker?.invalidate()
        tickerInterval = interval
        ticker = Timer.scheduledTimer(withTimeInterval: interval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.changed() }
        }
    }

    private func stopTicker() {
        ticker?.invalidate()
        ticker = nil
    }

    /// Which history files are no longer where they were (moved or deleted in Finder), checked off the main thread.
    func refreshMissing() {
        let paths = state.items.compactMap { item in item.localURL.map { (item.id, $0.path) } }
        missingCheck += 1
        let check = missingCheck
        Task.detached(priority: .utility) {
            let gone = Set(paths.filter { !FileManager.default.fileExists(atPath: $0.1) }.map(\.0))
            await MainActor.run { [weak self] in
                // A later check (the history changed meanwhile) has the last word.
                guard let self, check == self.missingCheck, self.state.missing != gone else { return }
                self.state.missing = gone
            }
        }
    }
}

/// What the window is worked out from, read from the coordinator at each refresh (tests build their own).
struct TransfersSource {
    var rows: [FileTransferRow]
    var entries: [TransferHistoryEntry]
    /// What waits for devices that are away.
    var waiting: [TransferLive] = []
    var connected: [TransferDevice] = []
    var away: [TransferDevice] = []
    var trusted: [TransferDevice] = []
    var route: (String) -> TransferRouteChip? = { _ in nil }
    var fallbackName: (String) -> String = { _ in "" }

    func deviceName(_ id: String) -> String {
        connected.first { $0.id == id }?.name ?? trusted.first { $0.id == id }?.name ?? fallbackName(id)
    }
}

/// The live card's rows and speeds. They change several times a second while files move, so only the live card
/// observes this; the rest of the window, the history above all, is not redrawn for them.
@MainActor
final class TransfersLiveFeed: ObservableObject {
    @Published private(set) var live: [TransferLive]
    @Published private(set) var speeds: [String: Double]

    init(live: [TransferLive] = [], speeds: [String: Double] = [:]) {
        self.live = live
        self.speeds = speeds
    }

    /// Publishes only what changed.
    func update(live: [TransferLive], speeds: [String: Double]) {
        if live != self.live { self.live = live }
        if speeds != self.speeds { self.speeds = speeds }
    }
}

private struct TransfersLiveView: View {
    @ObservedObject var model: TransfersWindowModel
    let actions: TransfersWindowActions
    @AppStorage("settings.reduceMotion") private var reduceMotion = false

    var body: some View {
        BrandRoot(reduceMotion: reduceMotion) {
            TransfersWindowView(state: model.state, live: model.feed, filter: $model.filter, selection: model.selection.ids,
                                pendingSend: $model.pendingSend, removing: $model.removing, scrollToken: model.scrollToken,
                                revealed: model.revealed, actions: actions)
        }
        .ignoresSafeArea()
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.didBecomeKeyNotification)) { note in
            if note.object as AnyObject? === model.window { model.refreshMissing() }
        }
        .onAppear { model.pruneHistory() }
    }

    static func actions(pairing: PairingCoordinator, history: TransferHistoryStore, model: TransfersWindowModel) -> TransfersWindowActions {
        var actions = TransfersWindowActions()
        actions.chooseFiles = { [weak pairing, weak model] in
            guard let pairing, let model else { return }
            TransfersSend.choose(pairing: pairing, model: model)
        }
        actions.send = { [weak pairing, weak model] urls, id in
            guard let pairing else { return }
            TransfersSend.send(urls, to: id, pairing: pairing, window: model?.window)
        }
        actions.cancel = { [weak pairing] in pairing?.cancelTransferOrWaiting(id: $0) }
        actions.cancelAll = { [weak pairing] in pairing?.cancelEverything() }
        actions.retry = { [weak pairing] items in items.forEach { pairing?.retryTransfer($0) } }
        actions.resume = { [weak pairing] in pairing?.resumeFolderTransfer(id: $0) }
        actions.click = { [weak model] in model?.click($0, command: $1, shift: $2) }
        actions.targets = { [weak model] in model?.targets(for: $0) ?? [$0] }
        actions.urls = { [weak model] in model?.urls($0) ?? [] }
        actions.open = { urls in urls.forEach { NSWorkspace.shared.open($0) } }
        actions.quickLook = { [weak model] urls in model?.window?.showQuickLook(urls) }
        actions.showInFinder = { NSWorkspace.shared.activateFileViewerSelecting($0) }
        actions.copy = { TransfersWindowModel.copy($0) }
        actions.remove = { [weak model] in model?.remove($0) }
        actions.clear = { [weak pairing, weak history, weak model] in
            history?.clear()
            pairing?.clearTransferHistory()
            model?.clearSelection()
        }
        actions.openFolder = {
            let folder = PhoneFilesPaths.receivedFolder()
            try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            NSWorkspace.shared.open(folder)
        }
        return actions
    }
}

/// Send Files…: the open panel as a sheet, then straight to the one connected device, or the picker, which also lists
/// the devices that are away.
@MainActor
enum TransfersSend {
    static func choose(pairing: PairingCoordinator, model: TransfersWindowModel) {
        let panel = NSOpenPanel()
        panel.title = L10n.text("files.panel.title", fallback: "Send Files or Folders")
        panel.prompt = L10n.text("folders.sheet.send", fallback: "Send")
        panel.canChooseFiles = true
        panel.canChooseDirectories = true
        panel.treatsFilePackagesAsDirectories = false
        panel.allowsMultipleSelection = true
        let finish: (NSApplication.ModalResponse) -> Void = { response in
            guard response == .OK, !panel.urls.isEmpty else { return }
            route(panel.urls, pairing: pairing, model: model)
        }
        if let window = model.window {
            panel.beginSheetModal(for: window, completionHandler: finish)
        } else {
            NSApp.activate(ignoringOtherApps: true)
            finish(panel.runModal())
        }
    }

    /// A send that cannot go says why.
    static func send(_ urls: [URL], to deviceID: String, pairing: PairingCoordinator, window: NSWindow?) {
        guard SendDispatcher.send(urls: urls, to: deviceID, pairing: pairing) == nil else { return }
        let alert = NSAlert()
        alert.messageText = SendFailures.title(pairing.phoneName(deviceID))
        alert.informativeText = SendDispatcher.failure([.files(urls)], to: deviceID, pairing: pairing)
        // Not from inside the drop that asked for it.
        DispatchQueue.main.async {
            if let window { alert.beginSheetModal(for: window) } else { _ = alert.runModal() }
        }
    }

    static func route(_ urls: [URL], pairing: PairingCoordinator, model: TransfersWindowModel) {
        let phones = pairing.connectedPhones
        if phones.count == 1 {
            send(urls, to: phones[0].id, pairing: pairing, window: model.window)
        } else if phones.count > 1 || !awaySendTargets(pairing).isEmpty {
            model.pendingSend = urls
        }
    }
}

/// The Transfers window: Quick Look for its files, Space and Escape, and the close, minimise and zoom buttons
/// centred in its 58 pt header.
@MainActor
final class TransfersNSWindow: NSWindow {
    let quickLookSource = PhoneQuickLookSource()
    var onSpace: (() -> Void)?
    var onEscape: (() -> Bool)?
    /// Left and Up are -1, Right and Down +1; true with Shift, which extends the selection.
    var onArrow: ((Int, Bool) -> Bool)?
    var onReturn: (() -> Bool)?
    /// Command-C, Command-A and Delete, on the selected items.
    var onCopy: (() -> Bool)?
    var onSelectAll: (() -> Bool)?
    var onDelete: (() -> Bool)?
    private var placingButtons = false

    private var textEditing: Bool { firstResponder is NSTextView || firstResponder is NSTextField }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if !textEditing, event.modifierFlags.intersection([.command, .option, .control, .shift]) == .command {
            if event.types("c"), onCopy?() == true { return true }
            if event.types("a"), onSelectAll?() == true { return true }
        }
        return super.performKeyEquivalent(with: event)
    }

    override func keyDown(with event: NSEvent) {
        if !textEditing {
            let flags = event.modifierFlags.intersection([.command, .option, .control, .shift])
            switch event.keyCode {
            case 49:
                if let onSpace { onSpace(); return }
            case 53:
                if onEscape?() == true { return }
            case 123, 126:
                if flags.isEmpty || flags == .shift, onArrow?(-1, flags == .shift) == true { return }
            case 124, 125:
                if flags.isEmpty || flags == .shift, onArrow?(1, flags == .shift) == true { return }
            case 51, 117:
                // Held down it stops after the first, so a long press does not empty the list.
                if flags.isEmpty || flags == .command, event.isARepeat || onDelete?() == true { return }
            case 36, 76:
                if onReturn?() == true { return }
            default:
                break
            }
        }
        super.keyDown(with: event)
    }

    override func cancelOperation(_ sender: Any?) {
        if onEscape?() == true { return }
        super.cancelOperation(sender)
    }

    // MARK: Window buttons

    override func setFrame(_ frameRect: NSRect, display flag: Bool) {
        super.setFrame(frameRect, display: flag)
        placeWindowButtons()
    }

    override func layoutIfNeeded() {
        super.layoutIfNeeded()
        placeWindowButtons()
    }

    override func becomeKey() {
        super.becomeKey()
        placeWindowButtons()
    }

    override func resignKey() {
        super.resignKey()
        placeWindowButtons()
    }

    /// Makes the title bar as tall as the header and centres the buttons in it, 18 pt from the edge. Skipped in
    /// full screen, where the system shows its own title bar.
    func placeWindowButtons() {
        guard !placingButtons, !styleMask.contains(.fullScreen),
              let close = standardWindowButton(.closeButton), let titlebar = close.superview, let container = titlebar.superview else { return }
        placingButtons = true
        defer { placingButtons = false }
        let height = TransfersWindowView.headerHeight
        let target = NSRect(x: 0, y: frame.height - height, width: frame.width, height: height)
        if container.frame != target { container.frame = target }
        let buttons = [NSWindow.ButtonType.closeButton, .miniaturizeButton, .zoomButton].compactMap { standardWindowButton($0) }
        guard let first = buttons.first else { return }
        let step = buttons.count > 1 ? buttons[1].frame.minX - first.frame.minX : 20
        for (index, button) in buttons.enumerated() {
            let origin = NSPoint(x: 18 + CGFloat(index) * max(step, 20), y: ((titlebar.frame.height - button.frame.height) / 2).rounded())
            if button.frame.origin != origin { button.setFrameOrigin(origin) }
        }
    }

    // MARK: Quick Look

    func showQuickLook(_ urls: [URL]) {
        guard !urls.isEmpty else { return }
        quickLookSource.items = urls
        guard let panel = QLPreviewPanel.shared() else { return }
        if QLPreviewPanel.sharedPreviewPanelExists(), panel.isVisible, panel.dataSource === quickLookSource {
            panel.reloadData()
        } else {
            makeKeyAndOrderFront(nil)
            panel.makeKeyAndOrderFront(nil)
        }
    }

    /// Closes the panel when it is open; true when it did.
    @discardableResult
    func toggleQuickLook() -> Bool {
        guard QLPreviewPanel.sharedPreviewPanelExists(), let panel = QLPreviewPanel.shared(), panel.isVisible else { return false }
        panel.orderOut(nil)
        return true
    }

    override func acceptsPreviewPanelControl(_ panel: QLPreviewPanel!) -> Bool { !quickLookSource.items.isEmpty }

    override func beginPreviewPanelControl(_ panel: QLPreviewPanel!) {
        panel.dataSource = quickLookSource
        panel.delegate = quickLookSource
    }

    override func endPreviewPanelControl(_ panel: QLPreviewPanel!) {
        if panel.dataSource === quickLookSource { panel.dataSource = nil }
        if panel.delegate === quickLookSource { panel.delegate = nil }
    }

    override func close() {
        if QLPreviewPanel.sharedPreviewPanelExists(), let panel = QLPreviewPanel.shared(), panel.dataSource === quickLookSource {
            panel.orderOut(nil)
            panel.dataSource = nil
            panel.delegate = nil
        }
        super.close()
    }
}
