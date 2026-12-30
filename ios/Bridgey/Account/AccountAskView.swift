import SwiftUI

extension View {
    /// Shows a question about a device over this screen. One screen at a time may show it: the one in front.
    func accountQuestions(when inFront: Bool = true) -> some View { modifier(AccountQuestions(inFront: inFront)) }
}

private struct AccountQuestions: ViewModifier {
    let inFront: Bool
    @EnvironmentObject private var account: AccountModel

    func body(content: Content) -> some View {
        content.sheet(isPresented: Binding(get: { inFront && account.sheet != nil }, set: { if !$0, inFront { account.closeSheet() } })) { AccountSheetView() }
    }
}

/// The question in front: one sheet, whose content moves on from one to the next.
private struct AccountSheetView: View {
    @EnvironmentObject private var account: AccountModel
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        NavigationStack {
            ZStack {
                page.id(stage).transition(BrandMotion.forward(reduce: reduce))
            }
            .animation(BrandMotion.animation(BrandMotion.page, reduce: reduce), value: stage)
            .toolbar {
                if canClose {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Close") { account.closeSheet() }.accessibilityIdentifier("account.askClose")
                    }
                }
            }
        }
        .interactiveDismissDisabled(!canClose)
        .presentationDetents([.large])
    }

    @ViewBuilder private var page: some View {
        switch account.sheet {
        case .signInAgain: AccountSignInAgainView()
        case .removal: if let removal = account.removal { AccountRemovalView(removal: removal) }
        case .deleted: if let found = account.deleted { AccountDeletedView(found: found) }
        case let .ask(ask): if account.waitsForKey(ask) { AccountKeyView() } else { AccountAskView(ask: ask) }
        case nil: EmptyView()
        }
    }

    private var stage: String {
        switch account.sheet {
        case .signInAgain: "sign-in"
        case .removal: account.removal?.phase == .also ? "also" : "sign-out"
        case .deleted: "deleted"
        case let .ask(ask): account.waitsForKey(ask) ? "key" : ask.id
        case nil: "none"
        }
    }

    /// Only a question not answered yet can be left for later, and never the recovery key's own screen.
    private var canClose: Bool {
        guard case let .ask(ask) = account.sheet else { return !account.busy }
        if account.waitsForKey(ask) { return account.recoveryKey == nil }
        return account.approval.phase == .asking || account.approval.phase == .needsConnect
    }
}

/// The password, or Google, once more: the service asks before what a stolen device must not do by itself.
private struct AccountSignInAgainView: View {
    @EnvironmentObject private var account: AccountModel
    @State private var password = ""
    @FocusState private var focused: Bool

    private var google: Bool { account.session?.method == .google }

    var body: some View {
        AccountPage(symbol: "person.badge.key", title: String(localized: "Sign in again"), detail: account.session?.email, failure: account.failure) {
            if !google {
                SecureField("Password", text: $password)
                    .textContentType(.password)
                    .focused($focused)
                    .submitLabel(.go)
                    .onSubmit(submit)
                    .modifier(AccountField())
                    .accessibilityIdentifier("account.passwordAgain")
            }
        } actions: {
            Button(action: submit) { AccountBusyLabel(google ? "Continue with Google" : "Sign in", busy: account.busy) }
                .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                .disabled(!google && password.isEmpty)
                .accessibilityIdentifier("account.signInAgain")
        }
        .disabled(account.busy)
        .onAppear { focused = !google }
    }

    private func submit() {
        guard google || !password.isEmpty else { return }
        let given = google ? nil : password
        Task { await account.signInAgain(password: given) }
    }
}

/// What a device brought, and then the other sign-ins.
private struct AccountRemovalView: View {
    let removal: AccountRemoval
    @EnvironmentObject private var account: AccountModel

    var body: some View {
        switch removal.phase {
        case .also:
            AccountPage(title: String(localized: "\(removal.name) also added these. Remove them too?"), failure: account.failure) {
                AccountDeviceBox {
                    ForEach(removal.brought) { device in
                        AccountTick(device: device, on: removal.going.contains(device.id)) { account.removeAlso(device.id, $0) }
                    }
                }
            } actions: {
                Button { Task { await account.removeWithThose() } } label: { Text("Remove") }
                    .buttonStyle(PillButtonStyle(kind: .danger, fill: true))
                    .accessibilityIdentifier("account.removeThose")
            }
            .disabled(account.busy)
        case .signOutOthers:
            AccountPage(symbol: "rectangle.portrait.and.arrow.right", title: String(localized: "Sign out other devices?"),
                        detail: String(localized: "They sign in again and stay on your list."), failure: account.failure) {
                Button { Task { await account.signOutOthers() } } label: { AccountBusyLabel("Sign out other devices", busy: account.busy) }
                    .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                    .accessibilityIdentifier("account.signOutOthers")
                Button("Not now") { account.closeRemoval() }
                    .buttonStyle(PillButtonStyle(kind: .outline, fill: true))
                    .accessibilityIdentifier("account.signOutLater")
            }
            .disabled(account.busy)
        }
    }
}

/// A box somebody deleted. Put back only on a yes.
private struct AccountDeletedView: View {
    let found: AccountDeletedBox
    @EnvironmentObject private var account: AccountModel
    @Environment(\.brand) private var c

    var body: some View {
        AccountPage(symbol: "tray", tint: .purple, title: String(localized: "The copy on your account was deleted on \(found.deletedAt.formatted(date: .long, time: .omitted)). Put it back?"), failure: account.failure) {
            AccountDeviceBox {
                ForEach(Array(found.devices.enumerated()), id: \.offset) { _, name in
                    Text(name).font(.body).foregroundStyle(c.on).frame(maxWidth: .infinity, minHeight: 40, alignment: .leading)
                }
            }
        } actions: {
            Button { Task { await account.putBack() } } label: { AccountBusyLabel("Put it back", busy: account.busy) }
                .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                .accessibilityIdentifier("account.putBack")
            Button("No") { Task { await account.leaveDeleted() } }
                .buttonStyle(PillButtonStyle(kind: .outline, fill: true))
                .accessibilityIdentifier("account.leaveDeleted")
        }
        .disabled(account.busy)
    }
}

/// Approving a new device, or joining the list of one this device is paired with.
struct AccountAskView: View {
    let ask: AccountAsk
    @EnvironmentObject private var account: AccountModel
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        ZStack {
            page.id(stage).transition(BrandMotion.forward(reduce: reduce))
        }
        .animation(BrandMotion.animation(BrandMotion.page, reduce: reduce), value: stage)
    }

    private var stage: String {
        switch account.approval.phase {
        case .asking: "ask"
        case .connecting: "connect"
        case .needsConnect: "off"
        case .code: "code"
        case .adding: "add"
        case .done: "done"
        case .failed: "failed"
        }
    }

    @ViewBuilder private var page: some View {
        switch account.approval.phase {
        case .asking:
            AccountPage(symbol: DeviceRingView.symbol(ask.platform), title: question, detail: from) {
                if ask.kind == .join { scope }
                if ask.kind == .again, let found = account.deleted {
                    // A stolen device can ask so that this is not seen.
                    VStack(spacing: 10) {
                        Text("The copy on your account was deleted on \(found.deletedAt.formatted(date: .long, time: .omitted)).").font(.subheadline).foregroundStyle(c.on2)
                        Button("Put it back") { account.openDeleted() }.buttonStyle(PillButtonStyle(kind: .tonal)).accessibilityIdentifier("account.askPutBack")
                    }
                    .multilineTextAlignment(.center)
                }
            } actions: {
                HStack(spacing: 10) {
                    notMe
                    Button { Task { if ask.kind == .request { await account.continueRequest() } else { await account.approve() } } } label: {
                        Text(ask.kind == .request ? "Continue" : ask.kind == .again ? "Join" : "Add")
                    }
                    // Not the button to press without reading, where a yes leaves this list for another.
                    .buttonStyle(PillButtonStyle(kind: ask.kind == .again ? .outline : .gradient, fill: true))
                    .accessibilityIdentifier("account.askYes")
                }
            }
            .disabled(account.busy)
        case .connecting:
            wait(String(localized: "Connecting to the new device…"))
        case .needsConnect:
            AccountPage(symbol: "antenna.radiowaves.left.and.right", title: String(localized: "Turn on Connect away from home?"), detail: String(localized: "The new device needs it to reach this \(ThisDevice.model).")) {
                Button("Turn on") { Task { await account.turnOnConnect() } }
                    .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
            }
        case let .code(code):
            AccountPage(symbol: DeviceRingView.symbol(ask.platform), title: question) {
                AccountCode(code: code)
                scope
            } actions: {
                HStack(spacing: 10) {
                    notMe
                    Button("Codes match") { Task { await account.approve() } }
                        .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                        .accessibilityIdentifier("account.askMatch")
                }
            }
            .disabled(account.busy)
        case .adding:
            wait(String(localized: "Waiting for \(name)…"))
        case let .done(waiting):
            AccountPage(symbol: waiting ? "desktopcomputer" : "checkmark", tint: .green, title: done(waiting), detail: waiting ? String(localized: "Open Bridgey on a computer with Tailscale") : nil) {
                Button("Done") { account.finishAsk() }
                    .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                    .accessibilityIdentifier("account.askDone")
            }
        case let .failed(text):
            AccountPage(symbol: "exclamationmark.triangle", tint: .neutral, title: text) {
                Button("Close") { account.closeAsk() }
                    .buttonStyle(PillButtonStyle(kind: .tonal, fill: true))
            }
        }
    }

    private var notMe: some View {
        Button("Not me") { account.notMe() }
            .buttonStyle(PillButtonStyle(kind: .danger, fill: true))
            .accessibilityIdentifier("account.notMe")
    }

    private var scope: some View {
        Picker("Trusted by", selection: $account.approval.scope) {
            Text("All my devices").tag(AccountScope.all)
            Text("Only this \(ThisDevice.model)").tag(AccountScope.device)
        }
        .pickerStyle(.segmented)
        .accessibilityIdentifier("account.scope")
    }

    private func wait(_ title: String) -> some View {
        AccountPage(symbol: DeviceRingView.symbol(ask.platform), title: title, content: { ProgressView() }) {
            if account.approval.phase == .connecting {
                Button("Cancel") { account.closeAsk() }.buttonStyle(PillButtonStyle(kind: .outline, fill: true))
            }
        }
    }

    private var name: String { account.approval.name ?? ask.name ?? String(localized: "the new device") }

    private var question: String {
        if ask.kind == .again { return String(localized: "\(ask.name ?? String(localized: "One of your devices")) started your devices again. Join?") }
        if ask.kind == .invited { return String(localized: "Add this \(ThisDevice.model) to your devices?") }
        if let name = account.approval.name ?? ask.name { return String(localized: "Add \(name) to your devices?") }
        return switch ask.platform {
        case "android": String(localized: "Add a new Android phone to your devices?")
        case "ios": String(localized: "Add a new iPhone or iPad to your devices?")
        case "macos": String(localized: "Add a new Mac to your devices?")
        case "windows": String(localized: "Add a new Windows PC to your devices?")
        case "linux": String(localized: "Add a new Linux computer to your devices?")
        default: String(localized: "Add a new device to your devices?")
        }
    }

    /// Who asks, when the question is about this device.
    private var from: String? {
        if ask.kind == .again { return String(localized: "Only say yes if you did this yourself.") }
        return ask.kind == .invited ? ask.name.map { String(localized: "\($0) asks.") } : nil
    }

    private func done(_ waiting: Bool) -> String {
        if ask.kind == .invited || ask.kind == .again { return waiting ? String(localized: "A computer has to check this \(ThisDevice.model)") : String(localized: "This \(ThisDevice.model) is on your list") }
        if waiting { return String(localized: "A computer has to check \(name)") }
        return account.approval.scope == .device ? String(localized: "Only this \(ThisDevice.model) trusts \(name)") : String(localized: "\(name) is on your list")
    }
}
