import AppKit
import SwiftUI

/// What the invite rows and sheet need. Plain data, so screenshots render it.
struct MeshInviteDisplay: Equatable {
    /// An invite made here that still waits.
    var made: MeshInvite?
    var problem: MeshInviteProblem?
    /// A link that arrived or was typed, waiting for the person's Pair.
    var asking: MeshInvite?
}

/// Pair a new device > a device somewhere else: make an invite, or use one.
struct InviteRow: View {
    let model: SettingsModel
    let actions: SettingsActions
    @State private var link = ""
    @Environment(\.snapshotRendering) private var snapshot
    @Environment(\.brand) private var c

    var body: some View {
        SettingsRow(title: L10n.text("invite.title", fallback: "Pair by invite"), subtitle: model.invite.problem?.message, divider: true) {
            if !snapshot {
                TextField(L10n.text("invite.link", fallback: "Link"), text: $link)
                    .textFieldStyle(.roundedBorder)
                    .frame(width: 150)
                    .onSubmit(submit)
            }
            Button(L10n.text("action.pair", fallback: "Pair"), action: submit)
                .buttonStyle(PillButtonStyle(kind: .outline, height: 28))
                .disabled(link.trimmingCharacters(in: .whitespaces).isEmpty)
            Button(L10n.text("invite.make", fallback: "Make an invite")) { actions.makeInvite() }
                .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
        }
        .sheet(isPresented: Binding(get: { model.invite.made != nil }, set: { if !$0 { actions.cancelInvite() } })) {
            if let invite = model.invite.made { MadeInviteSheet(invite: invite, cancel: actions.cancelInvite) }
        }
        .confirmationDialog(
            String(format: L10n.text("invite.confirm.title", fallback: "Pair with %@?"), model.invite.asking?.name ?? ""),
            isPresented: Binding(get: { model.invite.asking != nil }, set: { if !$0 { actions.answerInvite(false) } })
        ) {
            Button(L10n.text("action.pair", fallback: "Pair")) { actions.answerInvite(true) }
        } message: {
            Text(L10n.text("invite.confirm.body", fallback: "Only if you made this invite yourself."))
        }
    }

    private func submit() {
        let typed = link.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !typed.isEmpty else { return }
        actions.openInvite(typed)
        link = ""
    }
}

/// The code, when it ends, the link to send, and Cancel.
struct MadeInviteSheet: View {
    let invite: MeshInvite
    let cancel: () -> Void
    @State private var copied = false
    @Environment(\.brand) private var c

    var body: some View {
        VStack(spacing: 14) {
            Text(L10n.text("invite.made.title", fallback: "Invite a device"))
                .font(BrandFont.heading(16))
                .accessibilityAddTraits(.isHeader)
            InviteQRCode(rows: invite.qr).frame(width: 240, height: 240)
            TimelineView(.periodic(from: .now, by: 1)) { context in
                Text(Self.left(invite.expiresAt, now: context.date))
                    .font(BrandFont.body(13).monospacedDigit())
                    .foregroundStyle(c.on2)
            }
            HStack(spacing: 8) {
                Button(L10n.text("action.cancel", fallback: "Cancel"), action: cancel)
                    .buttonStyle(PillButtonStyle(kind: .outline, height: 30))
                    .keyboardShortcut(.cancelAction)
                Button(copied ? L10n.text("invite.copied", fallback: "Copied") : L10n.text("invite.copy", fallback: "Copy link"), action: copy)
                    .buttonStyle(PillButtonStyle(kind: .tonal, height: 30))
            }
        }
        .padding(20)
        .frame(width: 300)
    }

    static func left(_ end: Date, now: Date) -> String {
        let seconds = max(0, Int(end.timeIntervalSince(now)))
        return String(format: L10n.text("invite.endsIn", fallback: "Ends in %@"), String(format: "%d:%02d", seconds / 60, seconds % 60))
    }

    /// Marked concealed, so clipboard managers and Bridgey's own clipboard sync leave the link alone.
    private func copy() {
        guard let link = invite.link else { return }
        let board = NSPasteboard.general
        board.clearContents()
        board.setString(link, forType: .string)
        board.setString("", forType: codeConcealedPasteboardType)
        copied = true
    }
}

/// Dark on white in every theme, with the four quiet modules a scanner needs.
struct InviteQRCode: View {
    let rows: [String]

    var body: some View {
        Canvas { context, size in
            context.fill(Path(CGRect(origin: .zero, size: size)), with: .color(.white))
            guard !rows.isEmpty else { return }
            let module = size.width / CGFloat(rows.count + 8)
            var dark = Path()
            for (y, row) in rows.enumerated() {
                for (x, bit) in row.enumerated() where bit == "1" {
                    dark.addRect(CGRect(x: CGFloat(x + 4) * module, y: CGFloat(y + 4) * module, width: module, height: module))
                }
            }
            context.fill(dark, with: .color(.black), style: FillStyle(antialiased: false))
        }
        .clipShape(RoundedRectangle(cornerRadius: 12))
        .accessibilityLabel(L10n.text("invite.qr", fallback: "QR code of the invite"))
    }
}
