import AppKit
import SwiftUI

// Files 2.0: the Phone files window (Photos and Videos, Files, Folders, Recent from phone) and its entries
// in the panel and on the Devices page.

@MainActor
enum PhoneFilesWindowController {
    private static var window: PhoneFilesNSWindow?
    private static var model: PhoneFilesModel?
    private static var promises: PhoneFilePromises?
    private static var closeObserver: NSObjectProtocol?

    /// Opens (or brings forward) the Phone files window on a phone; nil picks the last or selected phone.
    static func show(pairing: PairingCoordinator, phoneID: String?) {
        if let window, let model {
            if let phoneID { model.select(phone: phoneID) }
            NSApp.activate(ignoringOtherApps: true)
            window.makeKeyAndOrderFront(nil)
            return
        }
        let model = PhoneFilesModel(service: pairing.phoneFiles)
        let promises = PhoneFilePromises(model: model)
        let window = PhoneFilesNSWindow(contentRect: NSRect(origin: .zero, size: PhoneFilesWindowView.size),
                                        styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
                                        backing: .buffered, defer: false)
        let root = PhoneFilesLiveView(model: model, promises: promises,
                                      quickLook: { [weak window] entries in quickLook(entries, model: model, window: window) },
                                      showInFinder: { NSWorkspace.shared.activateFileViewerSelecting([$0]) },
                                      addFiles: { [weak window] in chooseFiles(model: model, window: window) })
        window.contentViewController = NSHostingController(rootView: root)
        window.title = L10n.text("phonefiles.window", fallback: "Phone files")
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.isReleasedWhenClosed = false
        window.minSize = PhoneFilesWindowView.minSize
        window.setContentSize(PhoneFilesWindowView.size)
        window.setFrameAutosaveName("BridgeyPhoneFilesWindow")
        if window.frame.origin == .zero { window.center() }
        // Space shows the selection in the viewer at once (the preview image, no download), as Photos does;
        // Quick Look of the original is a button in the viewer, Command Y, and the item's menu.
        window.onSpace = { [weak window] in
            if window?.toggleQuickLook() == true { return }
            model.togglePreview()
        }
        window.onEscape = {
            if model.preview != nil { model.closePreview(); return true }
            return model.clearSelection()
        }
        window.onSelectionKey = { event in model.selectionKey(event) }
        window.previewActive = { model.preview != nil }
        window.onArrow = { step in
            guard model.preview != nil else { return false }
            model.showAdjacent(step)
            return true
        }
        window.onCopy = { other in model.copySelection(other ? model.preferredQuality.other : nil) }
        window.onQuickLook = { [weak window] in
            let entries = model.preview.map { [$0.entry] } ?? model.selectedEntries
            quickLook(entries.filter(PhoneFilesText.quickLookable), model: model, window: window)
        }
        closeObserver = NotificationCenter.default.addObserver(forName: NSWindow.willCloseNotification, object: window, queue: .main) { _ in
            MainActor.assumeIsolated {
                PhoneFilesWindowController.model?.stop()
                if let observer = PhoneFilesWindowController.closeObserver { NotificationCenter.default.removeObserver(observer) }
                PhoneFilesWindowController.window = nil
                PhoneFilesWindowController.model = nil
                PhoneFilesWindowController.promises = nil
            }
        }
        self.window = window
        self.model = model
        self.promises = promises
        model.start(preferred: phoneID)
        NSApp.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
    }

    /// A forgotten phone does not come back: the window leaves it.
    static func forget(_ phoneID: String) {
        if let model, model.phoneID == phoneID { model.start(preferred: nil) }
    }

    /// Add: files and folders from this Mac.
    private static func chooseFiles(model: PhoneFilesModel, window: NSWindow?) {
        guard let window else { return }
        let panel = NSOpenPanel()
        panel.prompt = L10n.text("phonefiles.add.prompt", fallback: "Add")
        panel.canChooseFiles = true
        panel.canChooseDirectories = true
        panel.treatsFilePackagesAsDirectories = false
        panel.allowsMultipleSelection = true
        panel.beginSheetModal(for: window) { response in
            guard response == .OK else { return }
            model.add(panel.urls)
        }
    }

    /// Downloads the originals into the private preview folder (once per cache key), then opens Quick Look on the
    /// ones that arrived. A failure shows in the status strip; pressing again while it downloads joins that download.
    private static func quickLook(_ entries: [PhoneFileEntry], model: PhoneFilesModel, window: PhoneFilesNSWindow?) {
        let entries = Array(entries.prefix(20))
        guard !entries.isEmpty else { return }
        var urls = [URL?](repeating: nil, count: entries.count)
        var remaining = entries.count
        for (index, entry) in entries.enumerated() {
            model.loadOriginal(entry) { (result: Result<URL, PhoneFilesError>) in
                if case let .success(url) = result { urls[index] = url }
                remaining -= 1
                guard remaining == 0, window?.isVisible == true else { return }
                window?.showQuickLook(urls.compactMap { $0 })
            }
        }
    }
}

private struct PhoneFilesLiveView: View {
    @ObservedObject var model: PhoneFilesModel
    let promises: PhoneFilePromises
    let quickLook: ([PhoneFileEntry]) -> Void
    let showInFinder: (URL) -> Void
    let addFiles: () -> Void
    @AppStorage("settings.reduceMotion") private var reduceMotion = false

    var body: some View {
        BrandRoot(reduceMotion: reduceMotion) {
            PhoneFilesWindowView(model: model, promises: promises, quickLook: quickLook, showInFinder: showInFinder, addFiles: addFiles)
        }
        .ignoresSafeArea()
    }
}

/// The panel's entry to Phone files and History, under the quick actions.
struct PhoneFilesPanelEntry: View {
    let model: PanelModel
    let actions: PanelActions
    @Environment(\.brand) private var c

    var body: some View {
        if model.onboardingDone, model.isConnected || model.hasTransferHistory {
            HStack(spacing: 8) {
                if model.isConnected {
                    entry(symbol: "photo.on.rectangle.angled", title: L10n.text("phonefiles.entry", fallback: "Phone files"),
                          help: L10n.text("phonefiles.entry.help", fallback: "Browse photos, documents and folders on the phone")) {
                        actions.openPhoneFiles(model.targetDeviceID)
                    }
                    .disabled(!model.available.contains(.files))
                }
                entry(symbol: "clock.arrow.circlepath", title: L10n.text("history.entry", fallback: "History"),
                      help: L10n.text("history.entry.help", fallback: "Every file sent and received")) {
                    actions.openTransferHistory()
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)
        }
    }

    private func entry(symbol: String, title: String, help: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 6) {
                Image(systemName: symbol).font(.system(size: 12, weight: .medium))
                Text(title).font(BrandFont.body(12, .medium))
            }
            .foregroundStyle(c.on)
            .frame(maxWidth: .infinity)
            .frame(height: 30)
            .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(c.s2))
            .contentShape(Rectangle())
        }
        .buttonStyle(PressScaleStyle())
        .help(help)
    }
}

/// The Devices page's entry to Phone files, in each device card's header (connected phones only).
struct PhoneFilesDeviceEntry: View {
    let deviceID: String
    let model: SettingsModel
    let actions: SettingsActions

    var body: some View {
        if model.rings.first(where: { $0.deviceID == deviceID })?.state == .connected {
            Button(L10n.text("phonefiles.entry", fallback: "Phone files")) { actions.openPhoneFiles(deviceID) }
                .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                .help(L10n.text("phonefiles.entry.help", fallback: "Browse photos, documents and folders on the phone"))
        }
    }
}
