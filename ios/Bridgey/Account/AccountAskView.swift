import SwiftUI

extension View {
    /// Shows a question about a device over this screen. One screen at a time may show it: the one in front.
    func accountQuestions(when inFront: Bool = true) -> some View { modifier(AccountQuestions(inFront: inFront)) }
}

private struct AccountQuestions: ViewModifier {
    let inFront: Bool
    @EnvironmentObject private var account: AccountModel

    func body(content: Content) -> some View {
        content.sheet(item: Binding(get: { inFront ? account.shown : nil }, set: { if $0 == nil, inFront { account.closeAsk() } })) { ask in
            AccountAskView(ask: ask)
        }
    }
}

/// Approving a new device, or joining the list of one this device is paired with.
struct AccountAskView: View {
    let ask: AccountAsk
    @EnvironmentObject private var account: AccountModel
    @Environment(\.brand) private var c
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
                        Button("Close") { account.closeAsk() }.accessibilityIdentifier("account.askClose")
                    }
                }
            }
        }
        .interactiveDismissDisabled(!canClose)
        .presentationDetents([.large])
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

    /// Only a question not answered yet can be left for later.
    private var canClose: Bool { account.approval.phase == .asking || account.approval.phase == .needsConnect }

    @ViewBuilder private var page: some View {
        switch account.approval.phase {
        case .asking:
            AccountPage(symbol: DeviceRingView.symbol(ask.platform), title: question, detail: from) {
                if ask.kind == .join { scope }
            } actions: {
                HStack(spacing: 10) {
                    notMe
                    Button { Task { if ask.kind == .request { await account.continueRequest() } else { await account.approve() } } } label: {
                        Text(ask.kind == .request ? "Continue" : "Add")
                    }
                    .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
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
    private var from: String? { ask.kind == .invited ? ask.name.map { String(localized: "\($0) asks.") } : nil }

    private func done(_ waiting: Bool) -> String {
        if ask.kind == .invited { return waiting ? String(localized: "A computer has to check this \(ThisDevice.model)") : String(localized: "This \(ThisDevice.model) is on your list") }
        if waiting { return String(localized: "A computer has to check \(name)") }
        return account.approval.scope == .device ? String(localized: "Only this \(ThisDevice.model) trusts \(name)") : String(localized: "\(name) is on your list")
    }
}
