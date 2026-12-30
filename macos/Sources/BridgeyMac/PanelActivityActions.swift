import AppKit
import SwiftUI

/*
 * What an activity row in the panel does: a file or folder row opens the item, drags it out, shows it in Finder or
 * copies it; a call row opens the Calls window or calls back. The stream itself keeps no path and no number: the file
 * comes from the transfer history and the number from the phone's recent calls, when the row is used.
 */

extension ActivityItem {
    /// The history entry behind a file or folder row. Rows without a transfer ID (folders, and rows from before the stream
    /// kept one) match by device, direction, name and time; two different files that fit equally well match nothing.
    func transfer(in history: [TransferHistoryEntry]) -> TransferHistoryEntry? {
        if let transferID { return history.first { $0.id == transferID } }
        guard kind.hasFile, let fileName else { return nil }
        let direction: TransferHistoryEntry.Direction = kind == .fileSent || kind == .folderSent ? .sent : .received
        let matches = history.filter {
            $0.direction == direction && $0.deviceID == deviceID && $0.name == fileName && abs($0.date.timeIntervalSince(at)) <= 5
        }
        return Set(matches.map(\.localPath)).count == 1 ? matches.first : nil
    }

    /// The number to call back: the caller itself when the phone showed a number, else the one number its recent calls
    /// have for that name. Nil when it is not certain; the Calls window then opens on the name.
    func callBackNumber(recents: [RecentCall]) -> String? {
        guard kind == .callShown, let caller = preview else { return nil }
        if let number = normalizedPhoneNumber(caller) { return number }
        let calls = recents.filter { !$0.address.isEmpty && $0.name?.caseInsensitiveCompare(caller) == .orderedSame }
        if let same = calls.filter({ abs($0.at.timeIntervalSince(at)) <= 120 }).min(by: {
            abs($0.at.timeIntervalSince(at)) < abs($1.at.timeIntervalSince(at))
        }) { return same.address }
        return Set(calls.map { dialerDigits($0.address) }).count == 1 ? calls.first?.address : nil
    }
}

@MainActor
struct PanelActivityActions {
    let pairing: PairingCoordinator
    let live: PanelLiveState

    /// The row's file or folder, while it is where the transfer left it.
    func file(_ item: ActivityItem) -> URL? {
        guard let url = item.transfer(in: pairing.transferHistory.entries)?.localURL,
              FileManager.default.fileExists(atPath: url.path) else { return nil }
        return url
    }

    func open(_ item: ActivityItem) {
        switch item.kind {
        case .callShown, .callStarted: openCalls(item)
        // Why it stopped, and Retry.
        case .fileFailed, .folderIncomplete: pairing.showFileTransferWindow(history: true)
        default: withFile(item) { ReceivedNotificationAction.open($0).perform() }
        }
    }

    func reveal(_ item: ActivityItem) {
        withFile(item) { ReceivedNotificationAction.reveal([$0]).perform() }
    }

    func copy(_ item: ActivityItem) {
        withFile(item) { url in
            let pasteboard = AppPasteboard.current
            pasteboard.clearContents()
            pasteboard.writeObjects([url as NSURL])
        }
    }

    func callBack(_ item: ActivityItem) {
        guard let deviceID = item.deviceID else { return }
        // A caller the phone sent as a number shows the kept contact's name, so the contact answers when no recent call does.
        let known = item.callBackNumber(recents: pairing.knownRecents(deviceID))
        if let number = known ?? item.preview.flatMap({ pairing.phonebook.onlyNumber(of: $0, phoneID: deviceID) }) {
            pairing.startCall(number: number, deviceID: deviceID)
        } else {
            openCalls(item)
        }
    }

    private func openCalls(_ item: ActivityItem) {
        guard let deviceID = item.deviceID else { return }
        CallsWindowController.show(pairing: pairing, phoneID: deviceID)
        guard item.kind == .callShown, let caller = item.preview, pairing.observedSettings.showActivityPreviews else { return }
        CallsWindowController.selection.query = caller
        CallsWindowController.selection.selection = nil
        pairing.phoneCalls.search(caller, phoneID: deviceID)
    }

    private func withFile(_ item: ActivityItem, _ action: (URL) -> Void) {
        if let url = file(item) { return action(url) }
        live.show(String(format: L10n.text("stream.file.gone", fallback: "Can\u{2019}t find %@ on this Mac"),
                         item.fileName ?? L10n.text("stream.file", fallback: "File")))
    }
}

/// Lies over a file row's words: a click opens the file, a drag takes it to Finder, Mail or any other app. A SwiftUI
/// button takes the mouse for itself, so a drag cannot start from it; the button stays underneath for the keyboard and
/// VoiceOver. Left out while ImageRenderer draws.
struct FileRowDrag: NSViewRepresentable {
    let file: () -> URL?
    let click: () -> Void

    func makeNSView(context: Context) -> FileRowDragView {
        let view = FileRowDragView()
        view.file = file
        view.click = click
        return view
    }

    func updateNSView(_ view: FileRowDragView, context: Context) {
        view.file = file
        view.click = click
    }
}

final class FileRowDragView: NSView, NSDraggingSource {
    var file: () -> URL? = { nil }
    var click: () -> Void = {}
    private var down: NSEvent?

    /// Only a plain press of the main button: right-clicks, Control-clicks, hovering and scrolling go to the row.
    override func hitTest(_ point: NSPoint) -> NSView? {
        guard let event = NSApp.currentEvent, event.type == .leftMouseDown, !event.modifierFlags.contains(.control) else { return nil }
        return super.hitTest(point)
    }

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    override func mouseDown(with event: NSEvent) { down = event }

    override func mouseDragged(with event: NSEvent) {
        guard let start = down?.locationInWindow else { return }
        guard hypot(event.locationInWindow.x - start.x, event.locationInWindow.y - start.y) > 4 else { return }
        down = nil
        guard let url = file() else { return }
        let item = NSDraggingItem(pasteboardWriter: url as NSURL)
        let icon = NSWorkspace.shared.icon(forFile: url.path)
        icon.size = NSSize(width: 48, height: 48)
        let origin = convert(event.locationInWindow, from: nil)
        item.setDraggingFrame(NSRect(x: origin.x - 24, y: origin.y - 24, width: 48, height: 48), contents: icon)
        beginDraggingSession(with: [item], event: event, source: self)
    }

    override func mouseUp(with event: NSEvent) {
        guard down != nil else { return }
        down = nil
        if bounds.contains(convert(event.locationInWindow, from: nil)) { click() }
    }

    /// A copy: the file stays where Bridgey saved it.
    func draggingSession(_ session: NSDraggingSession, sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation { .copy }
}
