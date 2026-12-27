import AppKit
import SwiftUI

@MainActor
final class FileDropWindowController: NSWindowController {
    init(pairing: PairingCoordinator) {
        let model = FileDropModel(pairing: pairing)
        let window = FilePastePanel(contentRect: NSRect(x: 0, y: 0, width: 460, height: 320), styleMask: [.titled, .closable, .miniaturizable],
                                    backing: .buffered, defer: false)
        window.contentViewController = NSHostingController(rootView: FileDropView(model: model, pairing: pairing))
        window.title = L10n.text("drop.window.title", fallback: "Bridgey File Drop")
        window.setContentSize(NSSize(width: 460, height: 320))
        window.minSize = NSSize(width: 400, height: 280)
        window.isReleasedWhenClosed = false
        window.hidesOnDeactivate = false
        window.level = .floating
        window.collectionBehavior.insert(.canJoinAllSpaces)
        window.setFrameAutosaveName("BridgeyFileDropWindow")
        window.center()
        window.onPaste = { model.paste() }
        super.init(window: window)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func show() {
        NSApp.activate(ignoringOtherApps: true)
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
    }
}

@MainActor
private final class FileDropModel: ObservableObject {
    /// The device picked here; nil follows the last one used.
    @Published var picked: String? { didSet { failure = nil } }
    @Published private(set) var failure: String?
    private let pairing: PairingCoordinator

    init(pairing: PairingCoordinator) { self.pairing = pairing }

    func target(in targets: [SendTarget]) -> String? {
        SendTargetChoice.pick(targets, current: picked) {
            SendPreferences.shared.defaultDevice(connected: $0, selected: pairing.selectedDeviceID)
        }
    }

    /// As from the Tray and the menu bar: the same optimisation step, and Undo.
    @discardableResult
    func send(_ payloads: [DropPayload]) -> Bool {
        guard !payloads.isEmpty, let target = target(in: allSendTargets(pairing)) else { return false }
        picked = target
        guard let handle = SendDispatcher.send(payloads, to: target, pairing: pairing) else {
            failure = SendDispatcher.failure(payloads, to: target, pairing: pairing)
            return false
        }
        SendPreferences.shared.rememberDevice(target)
        MenuBarDropController.shared.showSentToast(handle)
        return true
    }

    /// Command-V: copied files, or a copied picture. False when there is neither.
    func paste() -> Bool {
        let payloads = DropPayload.copied().filter { payload in
            switch payload {
            case .files, .image: return true
            case .text, .link: return false
            }
        }
        guard !payloads.isEmpty else { return false }
        send(payloads)
        return true
    }
}

private struct FileDropView: View {
    @ObservedObject var model: FileDropModel
    @ObservedObject var pairing: PairingCoordinator
    @State private var isTargeted = false

    var body: some View {
        let targets = allSendTargets(pairing)
        let target = model.target(in: targets)
        BrandRoot(reduceMotion: UserDefaults.standard.bool(forKey: "settings.reduceMotion")) {
            VStack(alignment: .leading, spacing: 16) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(L10n.text("drop.title", fallback: "Drop files or folders here to send"))
                        .font(.title2.weight(.semibold))
                    Text(L10n.text("drop.detail", fallback: "This window stays open while you switch to Finder."))
                        .foregroundStyle(.secondary)
                }
                if !targets.isEmpty { SendTargetChips(targets: targets, selected: target) { model.picked = $0 } }
                area(canSend: target != nil)
            }
            .padding(24)
            .frame(minWidth: 400, minHeight: 280)
        }
    }

    private func area(canSend: Bool) -> some View {
        VStack(spacing: 10) {
            Image(systemName: isTargeted ? "arrow.down.doc.fill" : "doc.badge.arrow.up")
                .font(.system(size: 36))
                .foregroundStyle(canSend ? Color.accentColor : Color.secondary)
            Text(model.failure ?? (canSend
                 ? L10n.text("drop.ready", fallback: "Drop files or folders anywhere in this area. They are sent one after another; a folder keeps its subfolders.")
                 : L10n.text("drop.unavailable", fallback: "Pair a device and turn on File transfer first.")))
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(24)
        .background(
            (isTargeted ? Color.accentColor.opacity(0.16) : Color.accentColor.opacity(0.07)),
            in: RoundedRectangle(cornerRadius: 16, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(
                    Color.accentColor.opacity(canSend ? 0.6 : 0.25),
                    style: StrokeStyle(lineWidth: 2, dash: [7])
                )
        )
        .dropDestination(for: URL.self) { urls, _ in
            let files = urls.filter(\.isFileURL)
            return !files.isEmpty && model.send([.files(files)])
        } isTargeted: { isTargeted = $0 }
        .accessibilityLabel(L10n.text("drop.area", fallback: "File drop area"))
        .accessibilityHint(L10n.text("drop.hint", fallback: "Drop files or folders to send them to the chosen device one after another"))
    }
}
