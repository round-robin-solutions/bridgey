import AppKit
import Combine
import SwiftUI

// The Tray window (Files 2.0): a small floating shelf. Drop files, folders, images, text and links on it,
// see them with thumbnails and a total size, open or drag them out, remove what you do not want, pick the device
// and the optimisation chip, then Send. After sending the Tray clears, with an Undo that stops the send and puts the
// items back.

/// The line above the Tray's footer after Send or Clear.
struct TrayBanner: Equatable {
    enum Kind { case sending, waiting, sent, notSent, cleared }
    let kind: Kind
    let text: String

    /// There is something to take back: the send is still going or waiting, or the Tray was cleared.
    var canUndo: Bool { kind == .sending || kind == .waiting || kind == .cleared }

    static func of(_ progress: SendHandle.Progress, count: Int, device: String, reason: WaitingReason = .away) -> TrayBanner {
        let one = count == 1
        switch progress {
        case .waiting:
            return TrayBanner(kind: .waiting, text: WaitingText.line(device, reason))
        case .sending:
            return TrayBanner(kind: .sending, text: one
                ? String(format: L10n.text("drop.toast.sentOne", fallback: "Sending 1 item to %@"), device)
                : String(format: L10n.text("drop.toast.sent", fallback: "Sending %d items to %@"), count, device))
        case .sent:
            return TrayBanner(kind: .sent, text: one
                ? String(format: L10n.text("tray.sentOne", fallback: "Sent 1 item to %@"), device)
                : String(format: L10n.text("tray.sent", fallback: "Sent %d items to %@"), count, device))
        case .notSent:
            return TrayBanner(kind: .notSent, text: one ? L10n.text("tray.notSent.one", fallback: "The item was not sent")
                : L10n.text("tray.notSent", fallback: "Not everything was sent"))
        }
    }
}

struct TrayViewState {
    var items: [TrayItem] = []
    var targets: [SendTarget] = []
    var targetID: String?
    var optimization: SendOptimization?
    var defaults = SendOptimization.default
    var saving: Double?
    /// "Sending 4 items to OnePlus 11", with Undo, until it has gone; then "Sent" for a few seconds.
    var banner: TrayBanner?
    var dropTargeted = false
    var status: String?
    var freeSpace: FreeSpaceGate = .send

    var totalBytes: Int64 { items.reduce(0) { $0 + $1.size } }
    var canSend: Bool { targetID != nil && !items.isEmpty && !freeSpace.refuses }
    /// Bytes that land as files on the phone (text and links go to the clipboard), optimised when known.
    var neededBytes: Int64 {
        SendSizing.needed(original: items.filter { $0.kind != .text && $0.kind != .link }.reduce(0) { $0 + $1.size },
                          saving: optimization?.isOriginal == true ? nil : saving)
    }
}

struct TrayActions {
    var remove: (String) -> Void = { _ in }
    var selectTarget: (String) -> Void = { _ in }
    var send: () -> Void = {}
    var undo: () -> Void = {}
    /// The Transfers window, where what was not sent has Retry.
    var showTransfers: () -> Void = {}
    var open: (TrayItem) -> Void = { _ in }
    var showInFinder: (TrayItem) -> Void = { _ in }
    var clear: () -> Void = {}
    var changeOptimization: (SendOptimization) -> Void = { _ in }
}

struct TrayView: View {
    let state: TrayViewState
    let actions: TrayActions
    var thumbnail: ((TrayItem) -> NSImage?)?
    var url: ((TrayItem) -> URL?)?
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    static let width: CGFloat = 340

    var body: some View {
        VStack(spacing: 0) {
            header
            if state.items.isEmpty {
                empty
            } else {
                BoundedScroll {
                    VStack(spacing: 4) {
                        ForEach(state.items) { item in
                            TrayRow(item: item, thumbnail: thumbnail?(item), url: url?(item), open: { actions.open(item) },
                                    showInFinder: { actions.showInFinder(item) }) { actions.remove(item.id) }
                        }
                    }
                    .padding(8)
                }
            }
            if let banner = state.banner {
                HStack(spacing: 8) {
                    Image(systemName: bannerSymbol(banner.kind)).foregroundStyle(banner.kind == .notSent ? c.warn : c.tgi)
                    Text(banner.text)
                        .font(BrandFont.body(12, .medium))
                        .foregroundStyle(c.on)
                        .lineLimit(2)
                        .minimumScaleFactor(0.85)
                    Spacer(minLength: 4)
                    if banner.canUndo {
                        Button(L10n.text("drop.toast.undo", fallback: "Undo"), action: actions.undo)
                            .buttonStyle(PillButtonStyle(kind: .tonal, height: 24))
                    } else if banner.kind == .notSent {
                        Button(L10n.text("transfers.window.title", fallback: "Transfers"), action: actions.showTransfers)
                            .buttonStyle(PillButtonStyle(kind: .tonal, height: 24))
                    }
                }
                .padding(.horizontal, 12)
                .frame(height: 40)
                .background(banner.kind == .notSent ? c.warn.opacity(c.isDark ? 0.12 : 0.08) : c.tg.opacity(0.6))
                .transition(.opacity)
            }
            footer
        }
        .frame(width: Self.width)
        .frame(minHeight: 300)
        .background(c.panel)
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(c.pri, lineWidth: 2)
                .opacity(state.dropTargeted ? 1 : 0)
                .padding(3)
                .allowsHitTesting(false)
        )
        .animation(BrandMotion.animation(BrandMotion.fade, reduce: reduce), value: state.banner)
    }

    private func bannerSymbol(_ kind: TrayBanner.Kind) -> String {
        switch kind {
        case .sending: "arrow.up.circle.fill"
        case .waiting: "clock.fill"
        case .sent, .cleared: "checkmark.circle.fill"
        case .notSent: "exclamationmark.triangle.fill"
        }
    }

    private var header: some View {
        HStack(spacing: 8) {
            IconTile(symbol: "tray.full", tint: .purple, size: 28)
            VStack(alignment: .leading, spacing: 1) {
                Text(L10n.text("tray.title", fallback: "Tray"))
                    .font(BrandFont.heading(15))
                    .foregroundStyle(c.on)
                Text(state.items.isEmpty
                     ? L10n.text("tray.subtitle.empty", fallback: "Collect now, send together")
                     : String(format: L10n.text("tray.subtitle", fallback: "%d items, %@"), state.items.count,
                              ByteCountFormatter.string(fromByteCount: state.totalBytes, countStyle: .file)))
                    .font(BrandFont.body(11))
                    .foregroundStyle(c.on2)
            }
            Spacer()
            if !state.items.isEmpty {
                Button(L10n.text("tray.clear", fallback: "Clear"), action: actions.clear)
                    .buttonStyle(PillButtonStyle(kind: .neutral, height: 24))
            }
        }
        .padding(.horizontal, 14)
        .padding(.top, 30)
        .padding(.bottom, 10)
        .overlay(alignment: .bottom) { Rectangle().fill(c.olv).frame(height: 1) }
    }

    private var empty: some View {
        VStack(spacing: 10) {
            Image(systemName: "arrow.down.to.line.compact")
                .font(.system(size: 26, weight: .medium))
                .foregroundStyle(c.tpi)
            Text(L10n.text("tray.empty", fallback: "Drop files, folders, images, text or links here. They wait until you send them."))
                .font(BrandFont.body(12))
                .foregroundStyle(c.on2)
                .multilineTextAlignment(.center)
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var footer: some View {
        VStack(spacing: 8) {
            if !state.targets.isEmpty {
                SendTargetChips(targets: state.targets, selected: state.targetID, select: actions.selectTarget)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            HStack(spacing: 8) {
                if let options = state.optimization {
                    OptimizationChipButton(options: options, defaults: state.defaults, saving: state.saving, change: actions.changeOptimization)
                }
                Spacer(minLength: 0)
                if let status = state.status ?? state.freeSpace.message {
                    Text(status).font(BrandFont.body(11, .medium)).foregroundStyle(c.warn).lineLimit(2)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Button(L10n.text("sendsheet.send", fallback: "Send"), action: actions.send)
                    .buttonStyle(PillButtonStyle(kind: .gradient, height: 30))
                    .disabled(!state.canSend)
            }
        }
        .padding(12)
        .overlay(alignment: .top) { Rectangle().fill(c.olv).frame(height: 1) }
    }
}

private struct TrayRow: View {
    let item: TrayItem
    let thumbnail: NSImage?
    let url: URL?
    let open: () -> Void
    let showInFinder: () -> Void
    let remove: () -> Void
    @State private var loaded: NSImage?
    @Environment(\.brand) private var c
    @Environment(\.snapshotRendering) private var snapshot

    var body: some View {
        HStack(spacing: 10) {
            preview
                .frame(width: 36, height: 36)
                .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            VStack(alignment: .leading, spacing: 1) {
                Text(item.name)
                    .font(BrandFont.body(12, .medium))
                    .foregroundStyle(c.on)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(detail)
                    .font(BrandFont.body(10))
                    .foregroundStyle(c.on2)
                    .lineLimit(1)
            }
            Spacer(minLength: 4)
            // Room for the remove button, which sits above the layer that takes clicks and drags.
            Color.clear.frame(width: 22, height: 22)
        }
        .padding(.horizontal, 8)
        .frame(height: 48)
        .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(c.s2))
        .overlay {
            if !snapshot {
                FileItemLayer(actions: FileItemActions(activate: open, dragItems: { dragItem.map { [$0] } ?? [] }, menu: { menu }))
                    .accessibilityHidden(true)
            }
        }
        .overlay(alignment: .trailing) { removeButton.padding(.trailing, 8) }
        .accessibilityElement(children: .contain)
        .accessibilityAction(named: Text(L10n.text("action.open", fallback: "Open"))) { if canOpen { open() } }
        .task(id: url) {
            guard !snapshot, thumbnail == nil, let url else { return }
            loaded = await SendThumbnails.shared.image(for: url, size: 72)
        }
    }

    private var removeButton: some View {
        Button(action: remove) {
            Image(systemName: "xmark")
                .font(.system(size: 10, weight: .bold))
                .foregroundStyle(c.on2)
                .frame(width: 22, height: 22)
                .background(Circle().fill(c.s3))
        }
        .buttonStyle(PressScaleStyle())
        .help(L10n.text("tray.remove", fallback: "Remove from the Tray"))
        .accessibilityLabel(L10n.text("tray.remove", fallback: "Remove from the Tray"))
    }

    /// Text has nothing to open it with; the rest opens in its app or the browser.
    private var canOpen: Bool { url != nil || item.kind == .link }

    private var dragItem: FileDragItem? {
        if let url { return .file(url) }
        guard let text = item.text else { return nil }
        if item.kind == .link, let link = URL(string: text) { return .link(link) }
        return .text(text)
    }

    private var menu: [PopUpMenuItem] {
        var items: [PopUpMenuItem] = []
        if canOpen { items.append(PopUpMenuItem(title: L10n.text("action.open", fallback: "Open"), symbol: "arrow.up.forward.app", action: open)) }
        if url != nil { items.append(PopUpMenuItem(title: L10n.text("phonefiles.showInFinder", fallback: "Show in Finder"), symbol: "magnifyingglass", action: showInFinder)) }
        items.append(PopUpMenuItem(title: L10n.text("tray.remove", fallback: "Remove from the Tray"), symbol: "minus.circle", action: remove))
        return items
    }

    @ViewBuilder private var preview: some View {
        if let picture = thumbnail ?? loaded {
            Image(nsImage: picture).resizable().aspectRatio(contentMode: .fill)
        } else {
            IconTile(symbol: symbol, tint: item.kind == .link ? .blue : (item.kind == .text ? .green : .neutral), size: 36, corner: 8)
        }
    }

    private var symbol: String {
        switch item.kind {
        case .file, .data: "doc"
        case .folder: "folder.fill"
        case .text: "text.alignleft"
        case .link: "link"
        }
    }

    private var detail: String {
        switch item.kind {
        case .file, .data: ByteCountFormatter.string(fromByteCount: item.size, countStyle: .file)
        case .folder: String(format: L10n.text("tray.folder", fallback: "Folder, %@"), ByteCountFormatter.string(fromByteCount: item.size, countStyle: .file))
        case .text: L10n.text("tray.text", fallback: "Text, sent to the clipboard")
        case .link: item.text ?? ""
        }
    }
}

// MARK: - Live model and window

@MainActor
final class TrayModel: ObservableObject {
    @Published var state = TrayViewState()
    let store: TrayStore
    private let pairing: PairingCoordinator
    private let preferences = SendPreferences.shared
    private var subscriptions: [AnyCancellable] = []
    private var undoItems: [TrayItem] = []
    /// What each item of the last send went as. Neither: there was nothing left to send.
    private var carried: [String: (url: URL?, text: String?)] = [:]
    /// The send the banner follows, how many items it carried and where it went.
    private var sending: (handle: SendHandle, count: Int, device: String)?
    private let estimator = SendEstimator()
    private var override: SendOptimization?
    private var bannerWork: DispatchWorkItem?

    init(pairing: PairingCoordinator, store: TrayStore? = nil) {
        self.pairing = pairing
        let store = store ?? .shared
        self.store = store
        store.$items.sink { [weak self] items in
            self?.state.items = items
            DispatchQueue.main.async { self?.refreshOptimization() }
        }.store(in: &subscriptions)
        estimator.$saving.sink { [weak self] value in
            self?.state.saving = value
            DispatchQueue.main.async { self?.refreshFreeSpace() }
        }.store(in: &subscriptions)
        preferences.$optimization.sink { [weak self] _ in DispatchQueue.main.async { self?.refreshOptimization() } }.store(in: &subscriptions)
        pairing.objectWillChange.sink { [weak self] _ in
            DispatchQueue.main.async {
                self?.refreshTargets()
                self?.followSend()
            }
        }.store(in: &subscriptions)
        pairing.waitingSends.objectWillChange.sink { [weak self] _ in
            DispatchQueue.main.async { self?.followSend() }
        }.store(in: &subscriptions)
        refreshTargets()
    }

    private func refreshOptimization() {
        state.defaults = preferences.optimization
        let options = override ?? preferences.optimization
        state.optimization = options
        estimator.update(urls: store.items.filter { $0.kind != .text && $0.kind != .link }.compactMap { store.url(for: $0) }, options: options)
        refreshFreeSpace()
    }

    private func refreshFreeSpace() {
        guard let target = state.targetID else {
            state.freeSpace = .send
            return
        }
        let gate = pairing.freeSpaceGate(needed: state.neededBytes, deviceID: target)
        if gate != state.freeSpace { state.freeSpace = gate }
    }

    /// The window opened: ask the phone for fresh numbers.
    func opened() {
        refreshTargets(opening: true)
        if let target = state.targetID { pairing.refreshPhoneFreeSpace(target) }
        refreshFreeSpace()
    }

    private func refreshTargets(opening: Bool = false) {
        let targets = allSendTargets(pairing)
        if targets != state.targets { state.targets = targets }
        let picked = SendTargetChoice.pick(targets, current: state.targetID, opening: opening) {
            preferences.defaultDevice(connected: $0, selected: pairing.selectedDeviceID)
        }
        if picked != state.targetID {
            state.targetID = picked
            if let target = state.targetID { pairing.refreshPhoneFreeSpace(target) }
        }
        refreshFreeSpace()
    }

    var actions: TrayActions {
        var actions = TrayActions()
        actions.remove = { [weak self] id in self?.store.remove(id) }
        actions.selectTarget = { [weak self] id in
            guard let self else { return }
            state.targetID = id
            pairing.refreshPhoneFreeSpace(id)
            refreshFreeSpace()
        }
        actions.send = { [weak self] in self?.send() }
        actions.undo = { [weak self] in self?.undo() }
        actions.showTransfers = { [weak self] in self?.pairing.showFileTransferWindow(history: true) }
        actions.open = { [weak self] item in
            if let url = self?.store.url(for: item) ?? (item.kind == .link ? item.text.flatMap { URL(string: $0) } : nil) { NSWorkspace.shared.open(url) }
        }
        actions.showInFinder = { [weak self] item in
            if let url = self?.store.url(for: item) { NSWorkspace.shared.activateFileViewerSelecting([url]) }
        }
        actions.changeOptimization = { [weak self] options in
            self?.override = options
            self?.refreshOptimization()
        }
        actions.clear = { [weak self] in
            guard let self else { return }
            self.sending = nil
            self.undoItems = self.store.clear()
            self.show(TrayBanner(kind: .cleared, text: L10n.text("tray.cleared", fallback: "Tray cleared")))
        }
        return actions
    }

    func drop(_ payloads: [DropPayload]) {
        store.add(payloads)
        state.status = nil
    }

    private func send() {
        guard let target = state.targetID, !store.isEmpty, !state.freeSpace.refuses else { return }
        var urls: [URL] = [], texts: [String] = []
        carried = [:]
        for item in store.items {
            let parts = store.sendables([item], forSending: true)
            urls += parts.urls
            texts += parts.texts
            carried[item.id] = (parts.urls.first, parts.texts.first)
        }
        let payloads: [DropPayload] = (urls.isEmpty ? [] : [.files(urls)]) + texts.map { DropPayload.text($0) }
        guard let handle = SendDispatcher.send(payloads, to: target, pairing: pairing, optimization: state.optimization) else {
            state.status = SendDispatcher.failure(payloads, to: target, pairing: pairing)
            return
        }
        preferences.rememberDevice(target)
        let name = state.targets.first { $0.id == target }?.name ?? ""
        let count = carried.values.filter { $0.url != nil || $0.text != nil }.count
        undoItems = store.clear()
        override = nil
        sending = (handle, count, name)
        keepRefused()
        show(.of(handle.progress(in: pairing), count: count, device: name, reason: pairing.waitingReason(target)))
    }

    /// What the device does not take comes back at once, instead of going with the rest.
    private func keepRefused() {
        guard let handle = sending?.handle else { return }
        let kept = undoItems.filter { item in
            guard let part = carried[item.id] else { return false }
            if let url = part.url { return handle.refused(url) }
            if let text = part.text { return handle.refused(text) }
            return true
        }
        guard !kept.isEmpty else { return }
        let ids = Set(kept.map(\.id))
        undoItems.removeAll { ids.contains($0.id) }
        store.restore(kept)
    }

    /// Follows the send in the banner: Sending until every item has gone, then Sent.
    private func followSend() {
        guard let sending else { return }
        if sending.handle.hasRefused { keepRefused() }
        let banner = TrayBanner.of(sending.handle.progress(in: pairing), count: sending.count, device: sending.device,
                                   reason: pairing.waitingReason(sending.handle.deviceID))
        if banner != state.banner { show(banner) }
    }

    /// A banner stays while something is being sent, and a few seconds otherwise.
    private func show(_ banner: TrayBanner) {
        state.banner = banner
        state.status = nil
        bannerWork?.cancel()
        guard banner.kind != .sending else { return }
        let work = DispatchWorkItem { [weak self] in self?.dismissBanner() }
        bannerWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 6, execute: work)
    }

    private func dismissBanner() {
        bannerWork?.cancel()
        state.banner = nil
        undoItems = []
        carried = [:]
        sending = nil
        store.purge()
    }

    /// Stops the send, then puts back what has not arrived: nothing calls the rest back, and it must not go twice.
    private func undo() {
        let stopped = sending?.handle.cancel(in: pairing) ?? true
        if stopped {
            let handle = sending?.handle
            let completed: Set<String> = handle == nil ? [] : SendHandle.completed(in: pairing)
            store.restore(undoItems.filter { item in
                guard let handle, let part = carried[item.id] else { return true }
                if let url = part.url { return !handle.delivered(url, completed: completed) }
                return part.text.map { !handle.delivered($0) } ?? true
            })
        }
        dismissBanner()
        if !stopped { state.status = L10n.text("drop.toast.tooLate", fallback: "Already delivered") }
    }
}

@MainActor
enum TrayController {
    private static var window: TrayWindowController?

    static func show(pairing: PairingCoordinator) {
        let controller = window ?? TrayWindowController(pairing: pairing)
        window = controller
        controller.show()
    }
}

@MainActor
final class TrayWindowController: NSWindowController {
    private let model: TrayModel

    init(pairing: PairingCoordinator) {
        model = TrayModel(pairing: pairing)
        let panel = FilePastePanel(contentRect: NSRect(x: 0, y: 0, width: TrayView.width, height: 420),
                                   styleMask: [.titled, .closable, .fullSizeContentView, .resizable, .utilityWindow, .nonactivatingPanel],
                                   backing: .buffered, defer: false)
        panel.hidesOnEscape = true
        panel.titlebarAppearsTransparent = true
        panel.titleVisibility = .hidden
        panel.title = L10n.text("tray.title", fallback: "Tray")
        panel.isFloatingPanel = true
        panel.level = .floating
        panel.isMovableByWindowBackground = true
        panel.hidesOnDeactivate = false
        panel.isReleasedWhenClosed = false
        panel.collectionBehavior.insert(.canJoinAllSpaces)
        // Ordered in and out at once, as the other Bridgey panels: no AppKit ordering animation to wait on.
        panel.animationBehavior = .none
        panel.minSize = NSSize(width: TrayView.width, height: 300)
        panel.setFrameAutosaveName("BridgeyTray")
        super.init(window: panel)
        panel.contentViewController = NSHostingController(rootView: TrayRoot(model: model))
        panel.onPaste = { [weak model] in
            let payloads = DropPayload.copied()
            model?.drop(payloads)
            return !payloads.isEmpty
        }
        if panel.frame.origin == .zero, let screen = NSScreen.main {
            panel.setFrameOrigin(NSPoint(x: screen.visibleFrame.maxX - TrayView.width - 24, y: screen.visibleFrame.maxY - 460))
        }
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func show() {
        model.opened()
        showWindow(nil)
        window?.orderFrontRegardless()
        window?.makeKey()
    }
}

private struct TrayRoot: View {
    @ObservedObject var model: TrayModel

    var body: some View {
        BrandRoot(reduceMotion: UserDefaults.standard.bool(forKey: "settings.reduceMotion")) {
            TrayView(state: model.state, actions: model.actions, url: { model.store.url(for: $0) })
                .onDrop(of: [.fileURL, .url, .image, .utf8PlainText],
                        isTargeted: Binding(get: { model.state.dropTargeted }, set: { model.state.dropTargeted = $0 })) { providers in
                    DropPayload.load(providers) { payloads in model.drop(payloads) }
                    return true
                }
        }
    }
}
