import AppKit

/// Quit asks first only while files are moving. macOS logging out or shutting down is never held up, and neither is
/// Bridgey restarting itself for an update or a reset.
@MainActor
enum QuitConfirmation {
    /// Files or folders are moving now.
    static var filesAreMoving: () -> Bool = { false }
    /// An update is being installed.
    static var isUpdating: () -> Bool = { false }
    /// Set right before Bridgey quits to open again.
    static var isRestarting = false

    static func reply() -> NSApplication.TerminateReply {
        guard asks(moving: filesAreMoving(), restarting: isRestarting || isUpdating(), systemQuit: systemIsEnding) else { return .terminateNow }
        return confirmed() ? .terminateNow : .terminateCancel
    }

    nonisolated static func asks(moving: Bool, restarting: Bool, systemQuit: Bool) -> Bool { moving && !restarting && !systemQuit }

    /// The quit event macOS sends at logout, restart and shutdown carries a reason (kAEQuitReason, 'why?').
    private static var systemIsEnding: Bool {
        NSAppleEventManager.shared().currentAppleEvent?.attributeDescriptor(forKeyword: AEKeyword(0x7768_793F)) != nil
    }

    private static func confirmed() -> Bool {
        let alert = NSAlert()
        alert.messageText = L10n.text("quit.moving.title", fallback: "Files are still moving. Quit Bridgey?")
        alert.informativeText = L10n.text("quit.moving.detail", fallback: "They stop where they are. You can send what is missing again.")
        alert.addButton(withTitle: L10n.text("quit.moving.quit", fallback: "Quit"))
        alert.addButton(withTitle: L10n.text("action.cancel", fallback: "Cancel"))
        NSApp.activate(ignoringOtherApps: true)
        return alert.runModal() == .alertFirstButtonReturn
    }
}
