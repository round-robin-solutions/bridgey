import AppKit
import Combine
import SwiftUI

// The Clipboard History window: the text and images Bridgey sent or received in the last 7 days (ClipboardHistory.swift),
// set up and drawn like the Transfers window. Typing searches, Up and Down move, Return pastes into the app that was in
// front, Command-Return copies. Opened from the panel's File menu and from Settings > Clipboard.

/// The app in front before Bridgey: where Return pastes.
@MainActor
final class ClipboardPasteTarget {
    static let shared = ClipboardPasteTarget()
    private(set) var app: NSRunningApplication?
    private var observer: NSObjectProtocol?

    func start() {
        guard observer == nil else { return }
        remember(NSWorkspace.shared.frontmostApplication)
        observer = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main
        ) { [weak self] notification in
            let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
            MainActor.assumeIsolated { self?.remember(app) }
        }
    }

    private func remember(_ app: NSRunningApplication?) {
        guard let app, app.processIdentifier != ProcessInfo.processInfo.processIdentifier else { return }
        self.app = app
    }
}

enum ClipboardPaste {
    /// Command-V to the app in front, as if typed. Needs Accessibility, the permission remote control uses.
    static func postCommandV() {
        guard !TestInstance.enabled, AccessibilityAccess.isTrusted(), let source = CGEventSource(stateID: .combinedSessionState),
              let down = CGEvent(keyboardEventSource: source, virtualKey: 9, keyDown: true),
              let up = CGEvent(keyboardEventSource: source, virtualKey: 9, keyDown: false) else { return }
        down.flags = .maskCommand
        up.flags = .maskCommand
        down.post(tap: .cghidEventTap)
        up.post(tap: .cghidEventTap)
    }
}

@MainActor
final class ClipboardHistoryWindowController: NSWindowController {
    static let autosaveName = "BridgeyClipboardHistoryWindow"
    private static var shared: ClipboardHistoryWindowController?
    private let model: ClipboardHistoryWindowModel

    static func show(pairing: PairingCoordinator) {
        if shared == nil { shared = ClipboardHistoryWindowController(pairing: pairing) }
        shared?.present()
    }

    private init(pairing: PairingCoordinator) {
        let model = ClipboardHistoryWindowModel(pairing: pairing)
        self.model = model
        let window = ClipboardHistoryNSWindow(contentRect: NSRect(origin: .zero, size: ClipboardHistoryView.size),
                                              styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
                                              backing: .buffered, defer: false)
        let hosting = NSHostingController(rootView: ClipboardHistoryRoot(model: model, history: pairing.clipboardHistory))
        hosting.sizingOptions = []
        window.contentViewController = hosting
        window.title = L10n.text("cliphistory.title", fallback: "Clipboard History")
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.isReleasedWhenClosed = false
        window.minSize = NSSize(width: ClipboardHistoryView.minimumSize.width, height: ClipboardHistoryView.minimumSize.height)
        window.setContentSize(ClipboardHistoryView.size)
        if !window.setFrameUsingName(Self.autosaveName) { window.center() }
        window.setFrameAutosaveName(Self.autosaveName)
        window.onArrow = { [weak model] step in model?.moveSelection(by: step) ?? false }
        window.onReturn = { [weak model] copyOnly in model?.activateSelection(copyOnly: copyOnly) ?? false }
        window.onEscape = { [weak model] in model?.escape() ?? false }
        window.onBecomeKey = { [weak model] in model?.focusToken += 1 }
        model.window = window
        super.init(window: window)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func present() {
        NSApp.activate(ignoringOtherApps: true)
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
        model.didShow()
    }
}

enum ClipboardHistoryNotice: Equatable {
    case copied
    /// Copied, but pasting needs Accessibility.
    case needsAccessibility
}

/// The selected item's whole text or full-size image.
struct ClipboardHistoryPreview {
    let id: String
    var text: String?
    var image: NSImage?
}

/// The window's own state: search, selection, the Clear History dialog, and the pictures it shows.
@MainActor
final class ClipboardHistoryWindowModel: ObservableObject {
    @Published var query = "" {
        didSet { if query != oldValue { selection = nil } }
    }
    /// The item chosen with a click or the arrow keys; nil follows the first one shown.
    @Published var selection: String?
    @Published var confirmClear = false
    @Published var removePinned = false
    @Published private(set) var notice: ClipboardHistoryNotice?
    @Published var focusToken = 0
    @Published private(set) var thumbnails: [String: NSImage] = [:]
    @Published private(set) var preview: ClipboardHistoryPreview?
    let history: ClipboardHistory
    weak var window: NSWindow?
    private weak var pairing: PairingCoordinator?
    private var loadingThumbnails: Set<String> = []
    private var noticeWork: DispatchWorkItem?

    /// The longest text the preview draws.
    static let previewLength = 100_000

    init(pairing: PairingCoordinator) {
        self.pairing = pairing
        history = pairing.clipboardHistory
    }

    var shown: [ClipboardHistoryEntry] { ClipboardHistoryRules.ordered(history.entries, query: query) }

    var selected: ClipboardHistoryEntry? {
        let list = shown
        return list.first { $0.id == selection } ?? list.first
    }

    /// The window came forward: expired items go and the search field takes the keyboard.
    func didShow() {
        history.prune()
        notice = nil
        focusToken += 1
    }

    // MARK: Keys

    func moveSelection(by step: Int) -> Bool {
        guard !confirmClear else { return false }
        let ids = shown.map(\.id)
        guard !ids.isEmpty else { return false }
        let current = selected.flatMap { ids.firstIndex(of: $0.id) } ?? 0
        selection = ids[min(ids.count - 1, max(0, current + step))]
        return true
    }

    func activateSelection(copyOnly: Bool) -> Bool {
        guard !confirmClear, let entry = selected else { return false }
        if copyOnly { copy(entry) } else { paste(entry) }
        return true
    }

    /// Escape closes the dialog, then clears the search, then closes the window.
    func escape() -> Bool {
        if confirmClear {
            confirmClear = false
        } else if !query.isEmpty {
            query = ""
        } else {
            window?.close()
        }
        return true
    }

    // MARK: Actions

    /// Back to the app that was in front, the item on the pasteboard, then Command-V. Without Accessibility it is
    /// copied and the window says so.
    func paste(_ entry: ClipboardHistoryEntry) {
        guard pairing?.copyFromClipboardHistory(entry) == true else { return }
        guard AccessibilityAccess.isTrusted() else {
            show(.needsAccessibility)
            return
        }
        let target = ClipboardPasteTarget.shared.app.flatMap { $0.isTerminated ? nil : $0 }
        window?.close()
        if let target { target.activate(options: []) } else { NSApp.hide(nil) }
        Self.pasteWhenInFront(target, tries: 10)
    }

    /// Waits up to half a second for the app to come forward, so the keys reach it and not Bridgey.
    private static func pasteWhenInFront(_ target: NSRunningApplication?, tries: Int) {
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) {
            let front = NSWorkspace.shared.frontmostApplication?.processIdentifier
            if tries > 0, let target, front != target.processIdentifier {
                pasteWhenInFront(target, tries: tries - 1)
                return
            }
            ClipboardPaste.postCommandV()
        }
    }

    func copy(_ entry: ClipboardHistoryEntry) {
        guard pairing?.copyFromClipboardHistory(entry) == true else { return }
        show(.copied)
    }

    func togglePin(_ entry: ClipboardHistoryEntry) {
        history.setPinned(entry.id, !entry.pinned)
    }

    /// The selection moves to the next item.
    func delete(_ entry: ClipboardHistoryEntry) {
        let ids = shown.map(\.id)
        if selected?.id == entry.id, let index = ids.firstIndex(of: entry.id) {
            let rest = ids.filter { $0 != entry.id }
            selection = rest.isEmpty ? nil : rest[min(index, rest.count - 1)]
        }
        history.delete(entry.id)
    }

    func clear() {
        history.clear(keepPinned: !removePinned)
        confirmClear = false
        removePinned = false
        selection = nil
    }

    private func show(_ notice: ClipboardHistoryNotice) {
        noticeWork?.cancel()
        self.notice = notice
        guard notice == .copied else { return }
        let work = DispatchWorkItem { [weak self] in self?.notice = nil }
        noticeWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 3, execute: work)
    }

    // MARK: Pictures and text

    func loadThumbnail(_ entry: ClipboardHistoryEntry) {
        guard entry.kind == .image, thumbnails[entry.id] == nil, !loadingThumbnails.contains(entry.id), let disk = history.disk else { return }
        loadingThumbnails.insert(entry.id)
        disk.thumbnail(entry.file, maximumPixels: 136) { [weak self] image in
            self?.loadingThumbnails.remove(entry.id)
            if let image { self?.thumbnails[entry.id] = NSImage(cgImage: image, size: .zero) }
        }
    }

    func loadPreview(_ entry: ClipboardHistoryEntry) {
        guard preview?.id != entry.id else { return }
        switch entry.kind {
        case .text:
            preview = ClipboardHistoryPreview(id: entry.id, text: history.text(of: entry).map { String($0.prefix(Self.previewLength)) })
        case .image:
            preview = ClipboardHistoryPreview(id: entry.id, image: history.data(of: entry).flatMap(NSImage.init(data:)))
        }
    }
}

/// Arrows, Return and Escape act on the list even while the search field has the keyboard, so typing searches and
/// the keys still move, paste and close. The window's buttons sit centred in the header, as in Transfers.
@MainActor
final class ClipboardHistoryNSWindow: NSWindow {
    /// Up is -1, Down +1.
    var onArrow: ((Int) -> Bool)?
    /// Return pastes; Command-Return (true) copies.
    var onReturn: ((Bool) -> Bool)?
    var onEscape: (() -> Bool)?
    var onBecomeKey: (() -> Void)?
    private var placingButtons = false

    override func sendEvent(_ event: NSEvent) {
        if event.type == .keyDown, !((firstResponder as? NSTextView)?.hasMarkedText() ?? false) {
            let flags = event.modifierFlags.intersection([.command, .option, .control, .shift])
            switch event.keyCode {
            case 125 where flags.isEmpty:
                if onArrow?(1) == true { return }
            case 126 where flags.isEmpty:
                if onArrow?(-1) == true { return }
            case 36, 76:
                if flags.isEmpty || flags == .command, onReturn?(flags == .command) == true { return }
            case 53:
                if onEscape?() == true { return }
            default:
                break
            }
        }
        super.sendEvent(event)
    }

    override func becomeKey() {
        super.becomeKey()
        placeWindowButtons()
        onBecomeKey?()
    }

    override func resignKey() {
        super.resignKey()
        placeWindowButtons()
    }

    override func setFrame(_ frameRect: NSRect, display flag: Bool) {
        super.setFrame(frameRect, display: flag)
        placeWindowButtons()
    }

    override func layoutIfNeeded() {
        super.layoutIfNeeded()
        placeWindowButtons()
    }

    /// Makes the title bar as tall as the header and centres the buttons in it, 18 pt from the edge.
    private func placeWindowButtons() {
        guard !placingButtons, !styleMask.contains(.fullScreen),
              let close = standardWindowButton(.closeButton), let titlebar = close.superview, let container = titlebar.superview else { return }
        placingButtons = true
        defer { placingButtons = false }
        let height = ClipboardHistoryView.headerHeight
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
}

private struct ClipboardHistoryRoot: View {
    @ObservedObject var model: ClipboardHistoryWindowModel
    @ObservedObject var history: ClipboardHistory
    @AppStorage("settings.reduceMotion") private var reduceMotion = false

    var body: some View {
        BrandRoot(reduceMotion: reduceMotion) {
            ClipboardHistoryView(model: model, history: history)
        }
        .ignoresSafeArea()
    }
}

// MARK: - Views

struct ClipboardHistoryView: View {
    @ObservedObject var model: ClipboardHistoryWindowModel
    @ObservedObject var history: ClipboardHistory
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    static let size = CGSize(width: 780, height: 560)
    static let minimumSize = CGSize(width: 580, height: 400)
    static let headerHeight: CGFloat = 58
    static let inset: CGFloat = 18
    static let listWidth: CGFloat = 320

    var body: some View {
        let shown = model.shown
        let selected = model.selected
        VStack(spacing: 0) {
            ClipboardHistoryHeader(query: $model.query, focusToken: model.focusToken, paused: history.paused,
                                   setPaused: { history.setPaused($0) })
            if history.entries.isEmpty {
                empty
            } else if shown.isEmpty {
                Text(L10n.text("history.noMatch", fallback: "Nothing matches"))
                    .font(BrandFont.body(13))
                    .foregroundStyle(c.on2)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                HStack(spacing: 0) {
                    list(shown, selected: selected?.id)
                        .frame(width: Self.listWidth)
                    Rectangle().fill(c.panelBorder).frame(width: 1)
                    if let selected { detail(selected) } else { Spacer() }
                }
            }
            footer
        }
        .background(c.bg)
        .overlay { if model.confirmClear { clearDialog.transition(.opacity) } }
        .animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce), value: model.confirmClear)
    }

    // MARK: List

    private func list(_ shown: [ClipboardHistoryEntry], selected: String?) -> some View {
        let now = Date()
        let sections = ClipboardHistorySection.make(shown, now: now)
        return ScrollViewReader { proxy in
            ScrollView(.vertical) {
                LazyVStack(alignment: .leading, spacing: 2) {
                    ForEach(sections) { section in
                        Text(section.title)
                            .font(BrandFont.body(12, .medium))
                            .foregroundStyle(c.on2)
                            .padding(.leading, 8)
                            .padding(.top, 10)
                            .padding(.bottom, 4)
                            .accessibilityAddTraits(.isHeader)
                        ForEach(section.entries) { entry in
                            ClipboardHistoryRow(entry: entry, selected: entry.id == selected, thumbnail: model.thumbnails[entry.id],
                                                time: ActivityText.time(entry.at, now: now, section: daySection(entry.at, now: now, calendar: .current)),
                                                select: { model.selection = entry.id }, paste: { model.paste(entry) },
                                                copy: { model.copy(entry) }, togglePin: { model.togglePin(entry) },
                                                delete: { model.delete(entry) }, clear: { model.confirmClear = true })
                                .id(entry.id)
                                .onAppear { model.loadThumbnail(entry) }
                        }
                    }
                }
                .padding(.horizontal, 10)
                .padding(.bottom, 16)
            }
            .onChange(of: selected) { id in
                guard let id else { return }
                withAnimation(BrandMotion.animation(BrandMotion.small, reduce: reduce)) { proxy.scrollTo(id) }
            }
        }
    }

    // MARK: Detail

    private func detail(_ entry: ClipboardHistoryEntry) -> some View {
        let preview = model.preview?.id == entry.id ? model.preview : nil
        return VStack(alignment: .leading, spacing: 12) {
            Group {
                switch entry.kind {
                case .text:
                    ScrollView(.vertical) {
                        Text(preview?.text ?? entry.snippet ?? "")
                            .font(BrandFont.body(13))
                            .foregroundStyle(c.on)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(14)
                    }
                case .image:
                    if let image = preview?.image {
                        Image(nsImage: image)
                            .resizable()
                            .scaledToFit()
                            .padding(12)
                            .accessibilityLabel(ClipboardHistoryText.title(entry))
                    } else {
                        Image(systemName: "photo")
                            .font(.system(size: 24, weight: .medium))
                            .foregroundStyle(c.on2)
                            .accessibilityLabel(ClipboardHistoryText.title(entry))
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(c.s1))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(c.panelBorder, lineWidth: 1))
            meta(entry)
            actionRow(entry)
        }
        .padding(Self.inset)
        .onAppear { model.loadPreview(entry) }
        .onChange(of: entry) { model.loadPreview($0) }
    }

    private func meta(_ entry: ClipboardHistoryEntry) -> some View {
        let section = daySection(entry.at, now: Date(), calendar: .current)
        var parts = [ClipboardHistoryText.device(entry), ActivityText.section(section), ActivityText.time(entry.at, now: Date(), section: section)]
        if entry.automatic { parts.append(L10n.text("stream.automatic", fallback: "Automatic")) }
        if entry.kind == .image { parts.insert(ClipboardHistoryText.title(entry), at: 0) }
        return HStack(spacing: 6) {
            Image(systemName: entry.direction == .received ? "arrow.down.left" : "arrow.up.right")
                .font(.system(size: 11, weight: .medium))
                .accessibilityHidden(true)
            Text(parts.joined(separator: " \u{00B7} "))
                .lineLimit(1)
                .truncationMode(.middle)
        }
        .font(BrandFont.body(12).monospacedDigit())
        .foregroundStyle(c.on2)
    }

    private func actionRow(_ entry: ClipboardHistoryEntry) -> some View {
        let pinTitle = entry.pinned ? L10n.text("cliphistory.unpin", fallback: "Unpin") : L10n.text("cliphistory.pin", fallback: "Pin")
        let deleteTitle = L10n.text("cliphistory.delete", fallback: "Delete")
        return HStack(spacing: 8) {
            Button { model.paste(entry) } label: {
                HStack(spacing: 7) {
                    Text(L10n.text("cliphistory.paste", fallback: "Paste")).font(BrandFont.body(13, .semibold))
                    Text("\u{21A9}").font(BrandFont.body(12)).opacity(0.7)
                }
                .foregroundStyle(c.onpri)
                .padding(.horizontal, 14)
                .frame(height: 30)
                .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(c.pri))
                .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
            .buttonStyle(TransfersPressStyle())
            Button { model.copy(entry) } label: {
                HStack(spacing: 7) {
                    Text(L10n.text("phonefiles.copy", fallback: "Copy")).font(BrandFont.body(13, .medium))
                    Text("\u{2318}\u{21A9}").font(BrandFont.body(12)).opacity(0.6)
                }
                .foregroundStyle(c.on)
                .padding(.horizontal, 13)
                .frame(height: 30)
                .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(c.s2))
                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(c.ol, lineWidth: 1))
                .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
            .buttonStyle(TransfersPressStyle())
            Spacer(minLength: 8)
            Button { model.togglePin(entry) } label: {
                Image(systemName: entry.pinned ? "pin.slash" : "pin")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(c.on2)
                    .frame(width: 30, height: 30)
                    .contentShape(Rectangle())
            }
            .buttonStyle(TransfersPressStyle(hover: true))
            .help(pinTitle)
            .accessibilityLabel(pinTitle)
            Button { model.delete(entry) } label: {
                Image(systemName: "trash")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(c.on2)
                    .frame(width: 30, height: 30)
                    .contentShape(Rectangle())
            }
            .buttonStyle(TransfersPressStyle(hover: true))
            .help(deleteTitle)
            .accessibilityLabel(deleteTitle)
        }
    }

    // MARK: Empty, footer and dialog

    private var empty: some View {
        VStack(spacing: 14) {
            Image(systemName: "doc.on.clipboard").font(.system(size: 24, weight: .medium)).foregroundStyle(c.on2)
            Text(L10n.text("cliphistory.empty", fallback: "Text and images you send or receive with Bridgey show here for 7 days."))
                .font(BrandFont.body(13, .medium))
                .foregroundStyle(c.on2)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 24)
        }
        .frame(maxWidth: 380, maxHeight: 180)
        .background(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(c.ol, style: StrokeStyle(lineWidth: 1.5, dash: [6, 5])))
        .padding(.horizontal, Self.inset)
        .padding(.vertical, 24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var footer: some View {
        HStack(spacing: 12) {
            Button { model.confirmClear = true } label: {
                HStack(spacing: 7) {
                    Image(systemName: "trash").font(.system(size: 13, weight: .medium))
                    Text(L10n.text("transfers.window.clear", fallback: "Clear History…")).font(BrandFont.body(13, .medium))
                }
                .foregroundStyle(c.on2)
                .padding(.horizontal, 8)
                .frame(height: 30)
                .contentShape(Rectangle())
            }
            .buttonStyle(TransfersPressStyle(hover: true))
            .disabled(history.entries.isEmpty)
            Spacer(minLength: 8)
            notice
        }
        .padding(.leading, 10)
        .padding(.trailing, 14)
        .frame(height: 46)
        .overlay(alignment: .top) { Rectangle().fill(c.panelBorder).frame(height: 1) }
    }

    @ViewBuilder private var notice: some View {
        switch model.notice {
        case .copied:
            Text(L10n.text("cliphistory.copied", fallback: "Copied"))
                .font(BrandFont.body(12))
                .foregroundStyle(c.on2)
                .transition(.opacity)
        case .needsAccessibility:
            HStack(spacing: 10) {
                Text(L10n.text("cliphistory.copied.noAccess", fallback: "Copied. To paste into apps, allow Bridgey in Accessibility."))
                    .font(BrandFont.body(12))
                    .foregroundStyle(c.on2)
                    .lineLimit(2)
                Button(L10n.text("panel.notifications.settings", fallback: "Open Settings")) {
                    NSWorkspace.shared.open(AccessibilityAccess.settingsURL)
                }
                .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
            }
            .transition(.opacity)
        case nil:
            EmptyView()
        }
    }

    private var clearDialog: some View {
        TransfersDialog(dismiss: { model.confirmClear = false }) {
            VStack(alignment: .leading, spacing: 12) {
                Text(L10n.text("cliphistory.clear.title", fallback: "Clear clipboard history?"))
                    .font(BrandFont.heading(16))
                    .foregroundStyle(c.on)
                if history.entries.contains(where: \.pinned) {
                    Toggle(L10n.text("cliphistory.clear.pinned", fallback: "Also remove pinned items"), isOn: $model.removePinned)
                        .toggleStyle(.checkbox)
                        .font(BrandFont.body(13))
                        .foregroundStyle(c.on)
                }
                HStack(spacing: 8) {
                    Spacer()
                    Button(L10n.text("action.cancel", fallback: "Cancel")) { model.confirmClear = false }
                        .buttonStyle(PillButtonStyle(kind: .neutral, height: 30))
                        .keyboardShortcut(.cancelAction)
                    Button(L10n.text("history.clear", fallback: "Clear History")) { model.clear() }
                        .buttonStyle(PillButtonStyle(kind: .danger, height: 30))
                        .keyboardShortcut(.defaultAction)
                }
                .padding(.top, 4)
            }
        }
    }
}

/// The list's groups: Pinned, then Today, Yesterday and Earlier this week.
struct ClipboardHistorySection: Identifiable {
    let id: String
    let title: String
    let entries: [ClipboardHistoryEntry]

    static func make(_ ordered: [ClipboardHistoryEntry], now: Date, calendar: Calendar = .current) -> [ClipboardHistorySection] {
        var sections: [ClipboardHistorySection] = []
        let pinned = ordered.filter(\.pinned)
        if !pinned.isEmpty {
            sections.append(ClipboardHistorySection(id: "pinned", title: L10n.text("cliphistory.pinned", fallback: "Pinned"), entries: pinned))
        }
        var current: DaySection?
        var group: [ClipboardHistoryEntry] = []
        func close() {
            if let current, !group.isEmpty {
                sections.append(ClipboardHistorySection(id: "day:\(current.rawValue)", title: ActivityText.section(current), entries: group))
            }
            group = []
        }
        for entry in ordered where !entry.pinned {
            let section = daySection(entry.at, now: now, calendar: calendar)
            if section != current {
                close()
                current = section
            }
            group.append(entry)
        }
        close()
        return sections
    }
}

private struct ClipboardHistoryHeader: View {
    @Binding var query: String
    let focusToken: Int
    let paused: Bool
    let setPaused: (Bool) -> Void
    @FocusState private var searching: Bool
    @Environment(\.brand) private var c
    @Environment(\.snapshotRendering) private var snapshot
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        HStack(spacing: 14) {
            // The window's own close, minimise and zoom buttons sit here (ClipboardHistoryNSWindow places them).
            Color.clear.frame(width: 58, height: 1)
            Text(L10n.text("cliphistory.title", fallback: "Clipboard History"))
                .font(BrandFont.heading(18))
                .tracking(-0.18)
                .foregroundStyle(c.on)
                .lineLimit(1)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 8)
            search
            record
        }
        .padding(.horizontal, ClipboardHistoryView.inset)
        .frame(height: ClipboardHistoryView.headerHeight)
        .background { if !snapshot { WindowDragArea() } }
        .onAppear { searching = true }
        .onChange(of: focusToken) { _ in searching = true }
    }

    private var search: some View {
        HStack(spacing: 7) {
            Image(systemName: "magnifyingglass").font(.system(size: 13, weight: .medium)).foregroundStyle(c.on2)
            TextField(L10n.text("transfers.window.search", fallback: "Search"), text: $query)
                .textFieldStyle(.plain)
                .focused($searching)
            if !query.isEmpty {
                Button { query = "" } label: {
                    Image(systemName: "xmark.circle.fill").font(.system(size: 12)).foregroundStyle(c.on2)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(L10n.text("action.clear", fallback: "Clear"))
            }
        }
        .font(BrandFont.body(13))
        .lineLimit(1)
        .padding(.horizontal, 10)
        .frame(minWidth: 150, maxWidth: 220)
        .frame(height: 30)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(c.s2))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(searching ? c.pri : c.ol, lineWidth: searching ? 1.5 : 1))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).stroke(c.pri.opacity(searching ? 0.25 : 0), lineWidth: 3).padding(-2))
        .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: searching)
    }

    /// The pause switch: on records new clips, off keeps what is there and adds nothing.
    private var record: some View {
        Toggle(isOn: Binding(get: { !paused }, set: { setPaused(!$0) })) {
            Text(L10n.text("cliphistory.keep", fallback: "Keep new clips"))
                .font(BrandFont.body(13, .medium))
                .foregroundStyle(c.on2)
                .lineLimit(1)
        }
        .toggleStyle(BrandSwitchStyle())
        .fixedSize()
    }
}

private struct ClipboardHistoryRow: View {
    let entry: ClipboardHistoryEntry
    let selected: Bool
    let thumbnail: NSImage?
    let time: String
    let select: () -> Void
    let paste: () -> Void
    let copy: () -> Void
    let togglePin: () -> Void
    let delete: () -> Void
    let clear: () -> Void
    @State private var hovering = false
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        Button(action: select) {
            HStack(spacing: 10) {
                thumb
                VStack(alignment: .leading, spacing: 2) {
                    Text(ClipboardHistoryText.title(entry))
                        .font(BrandFont.body(13, .medium))
                        .foregroundStyle(c.on)
                        .lineLimit(1)
                    HStack(spacing: 5) {
                        Image(systemName: entry.direction == .received ? "arrow.down.left" : "arrow.up.right")
                            .font(.system(size: 10, weight: .medium))
                            .accessibilityHidden(true)
                        Text(ClipboardHistoryText.device(entry)).lineLimit(1)
                        Text("\u{00B7}")
                        Text(time).fixedSize()
                    }
                    .font(BrandFont.body(11.5).monospacedDigit())
                    .foregroundStyle(c.on2)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if entry.pinned {
                    Image(systemName: "pin.fill")
                        .font(.system(size: 10, weight: .medium))
                        .foregroundStyle(c.on2)
                        .accessibilityLabel(L10n.text("cliphistory.pinned.item", fallback: "Pinned"))
                }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 6)
            .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(selected ? c.tb : (hovering ? c.s2 : Color.clear)))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: hovering)
        .simultaneousGesture(TapGesture(count: 2).onEnded { paste() })
        .contextMenu {
            Button(L10n.text("cliphistory.paste", fallback: "Paste"), action: paste)
            Button(L10n.text("phonefiles.copy", fallback: "Copy"), action: copy)
            Button(entry.pinned ? L10n.text("cliphistory.unpin", fallback: "Unpin") : L10n.text("cliphistory.pin", fallback: "Pin"), action: togglePin)
            Button(L10n.text("cliphistory.delete", fallback: "Delete"), action: delete)
            Divider()
            Button(L10n.text("transfers.window.clear", fallback: "Clear History…"), action: clear)
        }
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    @ViewBuilder private var thumb: some View {
        if entry.kind == .image {
            ZStack {
                RoundedRectangle(cornerRadius: 7, style: .continuous).fill(c.s2)
                if let thumbnail {
                    Image(nsImage: thumbnail).resizable().scaledToFill()
                } else {
                    Image(systemName: "photo").font(.system(size: 13, weight: .medium)).foregroundStyle(c.on2)
                }
            }
            .frame(width: 34, height: 34)
            .clipShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
            .accessibilityHidden(true)
        } else {
            IconTile(symbol: "text.alignleft", tint: .blue, size: 34, corner: 7)
                .accessibilityHidden(true)
        }
    }
}
