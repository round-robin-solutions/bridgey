import SwiftUI

/// A menu-bar window must report its content's size, not accept the window's: the previous connection state was often much
/// taller, and the other panel layout has another width. Each layout sets its own width (PanelLayout.swift).
struct MenuBarPanelSurface<Content: View>: View {
    private let content: Content

    init(@ViewBuilder content: () -> Content) {
        self.content = content()
    }

    var body: some View {
        content
            .fixedSize()
    }
}

struct FileTransfersSummaryButton: View {
    let count: Int
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            // Keep Spacer horizontal: a multi-view button label has no explicit
            // layout axis and must not participate in the panel's vertical sizing.
            HStack {
                Label(L10n.text("panel.fileTransfers", fallback: "File transfers"), systemImage: "arrow.left.arrow.right.circle")
                Spacer()
                Text("\(count)").foregroundStyle(.secondary)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}
