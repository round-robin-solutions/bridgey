import AppKit
import ImageIO
import QuickLookUI
import UniformTypeIdentifiers

/*
 * Pictures in text messages: opening one in Quick Look, saving it and dragging it out. The phone's pictures stay in
 * memory (TextMessages); Quick Look and a drag need a file, so only a picture someone opens or drags is written, to an
 * owner-only temporary folder that goes when the Messages window closes, when Text messages is turned off or the phone
 * forgotten, and when Bridgey quits or starts.
 */
enum SmsPictureFiles {
    static var directory: URL {
        FileManager.default.temporaryDirectory.appendingPathComponent("\(Edition.identifier).message-pictures", isDirectory: true)
    }

    /// The picture as a file, written once.
    static func file(_ data: Data, phoneID: String, partID: String, sentAt: Date) -> URL? {
        let target = folder(phoneID).appendingPathComponent(safe(partID), isDirectory: true).appendingPathComponent(name(data, sentAt: sentAt))
        if FileManager.default.fileExists(atPath: target.path) { return target }
        return TrayStore.writeOwnerOnly(data, to: target) ? target : nil
    }

    static func clear() { try? FileManager.default.removeItem(at: directory) }
    static func clear(phoneID: String) { try? FileManager.default.removeItem(at: folder(phoneID)) }

    /// "Picture 2026-12-27 09.41.05.jpg", from when the message was sent.
    static func name(_ data: Data, sentAt: Date) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd HH.mm.ss"
        let title = String(format: L10n.text("sms.image.file", fallback: "Picture %@"), formatter.string(from: sentAt))
        return title + "." + (type(data).preferredFilenameExtension ?? "jpg")
    }

    /// What the bytes are, whatever the message called them.
    static func type(_ data: Data) -> UTType {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil), let identifier = CGImageSourceGetType(source) else { return .jpeg }
        return UTType(identifier as String) ?? .jpeg
    }

    private static func folder(_ phoneID: String) -> URL { directory.appendingPathComponent(safe(phoneID), isDirectory: true) }

    private static func safe(_ id: String) -> String {
        let kept = String(id.filter { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") }.prefix(64))
        return kept.isEmpty ? "picture" : kept
    }
}

/// The Messages window: its own class so Quick Look can show a message's picture.
@MainActor
final class MessagesNSWindow: NSWindow {
    /// How long a dragged or opened picture stays after the window closes: the app it was dropped on may still read it.
    private static let pictureGrace: TimeInterval = 60
    private let quickLookSource = PhoneQuickLookSource()

    func showQuickLook(_ url: URL) {
        quickLookSource.items = [url]
        guard let panel = QLPreviewPanel.shared() else { return }
        if QLPreviewPanel.sharedPreviewPanelExists(), panel.isVisible, panel.dataSource === quickLookSource {
            panel.reloadData()
        } else {
            makeKeyAndOrderFront(nil)
            panel.makeKeyAndOrderFront(nil)
        }
    }

    /// Closes the panel when it shows this window's picture; true when it did.
    func closeQuickLook() -> Bool {
        guard QLPreviewPanel.sharedPreviewPanelExists(), let panel = QLPreviewPanel.shared(), panel.isVisible,
              panel.dataSource === quickLookSource else { return false }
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
        // The panel keeps a pointer to the data source; let it go before the window does.
        if QLPreviewPanel.sharedPreviewPanelExists(), let panel = QLPreviewPanel.shared(), panel.dataSource === quickLookSource {
            panel.orderOut(nil)
            panel.dataSource = nil
            panel.delegate = nil
        }
        super.close()
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.pictureGrace) { [weak self] in
            MainActor.assumeIsolated {
                if self?.isVisible != true { SmsPictureFiles.clear() }
            }
        }
    }
}
