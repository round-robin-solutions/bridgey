import AppKit
import SwiftUI

// The AppKit layer over an item in the Transfers, Tray and Clipboard History windows: clicks with Command and Shift,
// double clicks, hover, the context menu, and dragging the item (or the selection it is in) out to another app.
// Phone files has its own (PhoneFilesInteraction.swift), which promises files that are still on the phone.

/// What one dragged item puts on the pasteboard, and the picture under the pointer.
struct FileDragItem {
    let writer: NSPasteboardWriting
    let image: NSImage

    static func file(_ url: URL) -> FileDragItem {
        FileDragItem(writer: url as NSURL, image: NSWorkspace.shared.icon(forFile: url.path))
    }

    static func text(_ text: String) -> FileDragItem {
        FileDragItem(writer: text as NSString, image: symbol("text.alignleft"))
    }

    static func link(_ url: URL) -> FileDragItem {
        FileDragItem(writer: url as NSURL, image: symbol("link"))
    }

    private static func symbol(_ name: String) -> NSImage {
        NSImage(systemSymbolName: name, accessibilityDescription: nil) ?? NSImage()
    }
}

struct FileItemActions {
    var click: (_ command: Bool, _ shift: Bool) -> Void = { _, _ in }
    var activate: () -> Void = {}
    var hover: (Bool) -> Void = { _ in }
    var isSelected: () -> Bool = { false }
    /// Read when a drag starts, so it carries the selection as it is then.
    var dragItems: () -> [FileDragItem] = { [] }
    var menu: () -> [PopUpMenuItem] = { [] }
}

/// Transparent, over a cell. Left out while screenshots render (ImageRenderer cannot draw it).
struct FileItemLayer: NSViewRepresentable {
    let actions: FileItemActions
    /// A click takes the keyboard from the window's search field, so Command-C and Delete act on the items. Clipboard
    /// History leaves it there, where typing searches.
    var takesKeyboard = false

    func makeNSView(context: Context) -> LayerView {
        let view = LayerView()
        view.actions = actions
        view.takesKeyboard = takesKeyboard
        return view
    }

    func updateNSView(_ view: LayerView, context: Context) {
        view.actions = actions
        view.takesKeyboard = takesKeyboard
    }

    final class LayerView: NSView, NSDraggingSource {
        var actions = FileItemActions()
        var takesKeyboard = false
        private var downEvent: NSEvent?
        private var tracking: NSTrackingArea?
        private var deferredClick = false

        override func updateTrackingAreas() {
            super.updateTrackingAreas()
            if let tracking { removeTrackingArea(tracking) }
            let area = NSTrackingArea(rect: bounds, options: [.mouseEnteredAndExited, .activeInActiveApp, .inVisibleRect], owner: self)
            addTrackingArea(area)
            tracking = area
        }

        override func mouseEntered(with event: NSEvent) { actions.hover(true) }
        override func mouseExited(with event: NSEvent) { actions.hover(false) }

        override func mouseDown(with event: NSEvent) {
            if RightClickView.asksForMenu(event) { return rightMouseDown(with: event) }
            if takesKeyboard { window?.makeFirstResponder(nil) }
            downEvent = event
            let flags = event.modifierFlags.intersection([.command, .shift])
            // A third click is not another opening.
            if event.clickCount == 2, flags.isEmpty {
                downEvent = nil
                deferredClick = false
                actions.activate()
                return
            }
            // A click on a selected item may start a drag of the whole selection: it counts as a click on mouse up.
            deferredClick = flags.isEmpty && actions.isSelected()
            if !deferredClick { actions.click(flags.contains(.command), flags.contains(.shift)) }
        }

        override func mouseDragged(with event: NSEvent) {
            guard let down = downEvent else { return }
            let start = down.locationInWindow, now = event.locationInWindow
            guard hypot(now.x - start.x, now.y - start.y) > 4 else { return }
            deferredClick = false
            downEvent = nil
            let dragged = actions.dragItems()
            guard !dragged.isEmpty else { return }
            let origin = convert(event.locationInWindow, from: nil)
            let items: [NSDraggingItem] = dragged.enumerated().map { index, entry in
                let item = NSDraggingItem(pasteboardWriter: entry.writer)
                let step = CGFloat(min(index, 8) * 6)
                item.setDraggingFrame(NSRect(x: origin.x - 24 + step, y: origin.y - 24 - step, width: 48, height: 48), contents: entry.image)
                return item
            }
            beginDraggingSession(with: items, event: event, source: self)
        }

        override func mouseUp(with event: NSEvent) {
            if deferredClick, downEvent != nil { actions.click(false, false) }
            deferredClick = false
            downEvent = nil
        }

        override func rightMouseDown(with event: NSEvent) {
            if takesKeyboard { window?.makeFirstResponder(nil) }
            if !actions.isSelected() { actions.click(false, false) }
            PopUpMenuPresenter.show(actions.menu(), for: event)
        }

        /// Always a copy: the file stays where it is. Nothing inside Bridgey takes the drag, so a slip does not send it.
        func draggingSession(_ session: NSDraggingSession, sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation {
            context == .outsideApplication ? .copy : []
        }

        override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
        /// The Tray moves by its background; a drag that starts on an item is the item's.
        override var mouseDownCanMoveWindow: Bool { false }
    }
}

/// The send sheet's and the Tray's panels: Command-V adds what was copied.
final class FilePastePanel: NSPanel {
    /// True when something was added.
    var onPaste: (() -> Bool)?
    /// The Tray goes with Escape, as Bridgey's other panels do.
    var hidesOnEscape = false

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if event.modifierFlags.intersection([.command, .option, .control, .shift]) == .command,
           event.types("v"), !(firstResponder is NSTextView), let onPaste {
            if !onPaste() { NSSound.beep() }
            return true
        }
        return super.performKeyEquivalent(with: event)
    }

    override func cancelOperation(_ sender: Any?) {
        if hidesOnEscape { BridgeyWindows.orderOut(self) } else { super.cancelOperation(sender) }
    }
}

extension DropPayload {
    /// What Command-V adds. Nothing for a copied password: the Tray and a waiting send are kept on disk.
    static func copied(_ pasteboard: NSPasteboard = AppPasteboard.current) -> [DropPayload] {
        clipboardTypesAreSecret((pasteboard.types ?? []).map(\.rawValue)) ? [] : from(pasteboard: pasteboard)
    }
}
