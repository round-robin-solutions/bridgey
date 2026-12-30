import SwiftUI

/*
 * Settings > Phone > Codes from messages > More options > Email accounts: the mailboxes this Mac watches
 * itself, and the sheet that adds one. Views draw from plain state, as the rest of Settings does.
 */

struct MailAccountsDisplay: Equatable {
    /// This build has the mailbox part.
    var available = true
    var accounts: [MailAccount] = []
    var states: [String: MailAccountState] = [:]
    var providers: [MailProvider] = []
    var setup: MailSetupState = .idle
    /// This Mac has no Secure Enclave: the sheet says that the password is saved unencrypted.
    var savesPlainText = false

    func provider(_ account: MailAccount) -> MailProvider? { providers.first { $0.id == account.provider } }
}

struct MailAccountsActions {
    var check: (MailDraft, MailAccount?) -> Void = { _, _ in }
    var signIn: (MailProvider, MailAccount?) -> Void = { _, _ in }
    var endSetup: () -> Void = {}
    /// Microsoft's code: concealed and cleared, as one-time codes are, so it is not sent to paired devices.
    var copyCode: (String) -> Void = { _ in }
    var setPaused: (String, Bool) -> Void = { _, _ in }
    var retry: (String) -> Void = { _ in }
    var remove: (String) -> Void = { _ in }
}

/// Few words on purpose: how to make an app password with each provider is in the user guide.
enum MailAccountsText {
    static var title: String { L10n.text("codes.mail.title", fallback: "Email accounts") }
    static var add: String { L10n.text("codes.mail.add", fallback: "Add an email account") }
    static var addButton: String { L10n.text("codes.mail.addButton", fallback: "Add\u{2026}") }
    static var full: String { String(format: L10n.text("codes.mail.full", fallback: "Up to %d accounts"), MailAccount.maximum) }
    static var unavailable: String { L10n.text("codes.toggle.unavailable", fallback: "Not available in this build") }
    static var changePassword: String { L10n.text("codes.mail.changePassword", fallback: "Change app password") }
    static var signInAgain: String { L10n.text("codes.mail.signInAgain", fallback: "Sign in again") }
    static var signIn: String { L10n.text("codes.mail.signIn", fallback: "Sign in") }
    static var accountOptions: String { L10n.text("codes.mail.options", fallback: "Options for %@") }
    static var access: String { L10n.text("codes.mail.access", fallback: "An app password can open your whole mailbox.") }
    static var unencrypted: String { L10n.text("codes.mail.unencrypted", fallback: "This Mac saves the password unencrypted.") }
}

struct MailAccountsCard: View {
    let display: MailAccountsDisplay
    /// Codes from messages and Also read codes in email are on.
    let enabled: Bool
    let actions: MailAccountsActions
    let openURL: (URL) -> Void
    @State private var sheet: Sheet?
    @State private var removing: MailAccount?

    private struct Sheet: Identifiable {
        let id = UUID()
        /// Nil: a new account.
        var account: MailAccount?
    }

    private var full: Bool { display.accounts.count >= MailAccount.maximum }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SettingsRow(title: MailAccountsText.title,
                        subtitle: !display.available ? MailAccountsText.unavailable : full ? MailAccountsText.full : nil) {
                Button(MailAccountsText.addButton) { sheet = Sheet() }
                    .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                    .disabled(!enabled || !display.available || full)
                    .accessibilityLabel(MailAccountsText.add)
            }
            ForEach(display.accounts) { account in
                row(account, state: display.states[account.id] ?? .connecting)
            }
            .settingsSearchSkip()
        }
        .sheet(item: $sheet, onDismiss: actions.endSetup) { shown in
            MailAccountSheet(display: display, account: shown.account, actions: actions, openURL: openURL) { sheet = nil }
        }
        .confirmationDialog(String(format: L10n.text("codes.mail.remove.title", fallback: "Remove %@?"), removing?.user ?? ""),
                            isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }), presenting: removing) { account in
            Button(L10n.text("action.remove", fallback: "Remove"), role: .destructive) { actions.remove(account.id) }
        }
    }

    private func row(_ account: MailAccount, state: MailAccountState) -> some View {
        SettingsRow(title: account.user, subtitle: state.text, subtitleIsWarning: state.isWarning) {
            if state.needsPerson {
                Button(fixTitle(account)) { sheet = Sheet(account: account) }
                    .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
            }
            PopUpMenuButton(items: { items(account, state: state) }) {
                Image(systemName: "ellipsis.circle")
                    .font(.system(size: 15, weight: .medium))
                    .frame(width: 28, height: 28)
                    .contentShape(Rectangle())
            }
            .accessibilityLabel(String(format: MailAccountsText.accountOptions, account.user))
        }
    }

    private func microsoft(_ account: MailAccount) -> Bool { account.provider == MailProvider.Auth.microsoft.rawValue }

    private func fixTitle(_ account: MailAccount) -> String { microsoft(account) ? MailAccountsText.signInAgain : MailAccountsText.changePassword }

    private func items(_ account: MailAccount, state: MailAccountState) -> [PopUpMenuItem] {
        var items: [PopUpMenuItem] = []
        if state.isWarning, state != .passwordMissing, state != .signInAgain {
            items.append(PopUpMenuItem(title: L10n.text("codes.mail.retry", fallback: "Try again")) { actions.retry(account.id) })
        }
        if display.provider(account) != nil {
            items.append(PopUpMenuItem(title: fixTitle(account)) { sheet = Sheet(account: account) })
        }
        items.append(account.paused
            ? PopUpMenuItem(title: L10n.text("codes.mail.resume", fallback: "Resume")) { actions.setPaused(account.id, false) }
            : PopUpMenuItem(title: L10n.text("codes.mail.pause", fallback: "Pause")) { actions.setPaused(account.id, true) })
        items.append(.separator)
        items.append(PopUpMenuItem(title: L10n.text("action.remove", fallback: "Remove"), destructive: true) { removing = account })
        return items
    }
}

/// Adds an account, or changes one's password. Saved only after Bridgey has connected with it once.
struct MailAccountSheet: View {
    let display: MailAccountsDisplay
    /// The account to sign in to again; nil adds one.
    let account: MailAccount?
    let actions: MailAccountsActions
    let openURL: (URL) -> Void
    let close: () -> Void
    @State private var draft: MailDraft?
    @Environment(\.brand) private var c

    static let width: CGFloat = 480

    init(display: MailAccountsDisplay, account: MailAccount?, actions: MailAccountsActions, openURL: @escaping (URL) -> Void, close: @escaping () -> Void) {
        self.display = display
        self.account = account
        self.actions = actions
        self.openURL = openURL
        self.close = close
        let provider = account.flatMap(display.provider) ?? display.providers.first
        _draft = State(initialValue: provider.map {
            MailDraft(provider: $0, user: account?.user ?? "", host: account?.host ?? "", port: account.map { String($0.port) } ?? "")
        })
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(title)
                .font(BrandFont.heading(20))
                .foregroundStyle(c.on)
                .accessibilityAddTraits(.isHeader)
            if let draft {
                if account == nil { providerRow(draft) }
                if draft.provider.auth == .microsoft { microsoft } else { password(draft) }
                if display.savesPlainText {
                    Text(MailAccountsText.unencrypted)
                        .font(BrandFont.body(12))
                        .foregroundStyle(c.warn)
                        .fixedSize(horizontal: false, vertical: true)
                }
                status
            }
            buttons
        }
        .padding(24)
        .frame(width: Self.width)
        .background(c.isDark ? Color(hex: 0x0A101D) : c.bg)
        .onChange(of: display.setup) { setup in if setup == .done { close() } }
    }

    private var title: String {
        guard let account else { return MailAccountsText.add }
        return account.provider == MailProvider.Auth.microsoft.rawValue ? MailAccountsText.signInAgain : MailAccountsText.changePassword
    }

    private var busy: Bool { display.setup == .checking }

    private func providerRow(_ draft: MailDraft) -> some View {
        HStack {
            Text(L10n.text("codes.mail.provider", fallback: "Provider")).font(BrandFont.body(13, .medium)).foregroundStyle(c.on)
            Spacer()
            ChoiceButton(value: draft.provider.title) {
                display.providers.map { provider in
                    PopUpMenuItem(title: provider.title, checked: provider == draft.provider) { self.draft?.provider = provider }
                }
            }
            .disabled(display.setup != .idle && !failed)
            .accessibilityLabel(L10n.text("codes.mail.provider", fallback: "Provider"))
            .accessibilityValue(draft.provider.title)
        }
    }

    private var failed: Bool {
        switch display.setup {
        case .failed, .notSaved: true
        default: false
        }
    }

    // MARK: App password

    @ViewBuilder private func password(_ draft: MailDraft) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            field(draft.provider.isOther ? L10n.text("codes.mail.user", fallback: "User name or address") : L10n.text("codes.mail.address", fallback: "Email address"),
                  text: \.user)
                .disabled(account != nil)
            VStack(alignment: .leading, spacing: 4) {
                label(L10n.text("codes.mail.password", fallback: "App password"))
                SecureField(L10n.text("codes.mail.password", fallback: "App password"), text: binding(\.password), prompt: Text(verbatim: ""))
                    .textFieldStyle(.roundedBorder)
                    .labelsHidden()
                    .onSubmit(submit)
            }
            if draft.provider.isOther {
                HStack(spacing: 10) {
                    field(L10n.text("codes.mail.server", fallback: "IMAP server"), text: \.host)
                    field(L10n.text("codes.mail.port", fallback: "Port"), text: \.port, prompt: String(draft.provider.port)).frame(width: 120)
                }
                .disabled(account != nil)
            }
        }
        .disabled(busy)
        HStack(spacing: 10) {
            Text(MailAccountsText.access)
                .font(BrandFont.body(12))
                .foregroundStyle(c.on2)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            if let url = draft.provider.helpURL {
                Button(L10n.text("codes.mail.makePassword", fallback: "Create an app password")) { openURL(url) }
                    .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
            }
        }
    }

    private func binding(_ path: WritableKeyPath<MailDraft, String>) -> Binding<String> {
        Binding(get: { draft?[keyPath: path] ?? "" }, set: { draft?[keyPath: path] = $0 })
    }

    private func field(_ name: String, text path: WritableKeyPath<MailDraft, String>, prompt: String = "") -> some View {
        VStack(alignment: .leading, spacing: 4) {
            label(name)
            TextField(name, text: binding(path), prompt: Text(verbatim: prompt))
                .textFieldStyle(.roundedBorder)
                .labelsHidden()
                .autocorrectionDisabled()
                .onSubmit(submit)
        }
    }

    private func label(_ text: String) -> some View {
        Text(text).font(BrandFont.body(12, .medium)).foregroundStyle(c.on2).accessibilityHidden(true)
    }

    // MARK: Microsoft

    /// The code to type on Microsoft's page, once there is one.
    @ViewBuilder private var microsoft: some View {
        if case let .code(url, code) = display.setup {
            HStack(spacing: 12) {
                Text(verbatim: code)
                    .font(.system(size: 22, weight: .semibold, design: .monospaced))
                    .foregroundStyle(c.on)
                    .textSelection(.enabled)
                Spacer()
                Button(L10n.text("codes.mail.microsoft.open", fallback: "Copy code and open page")) {
                    actions.copyCode(code)
                    openURL(url)
                }
                .buttonStyle(PillButtonStyle(kind: .tonal, height: 32))
            }
        }
    }

    // MARK: Status and buttons

    @ViewBuilder private var status: some View {
        switch display.setup {
        case .checking:
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text(L10n.text("codes.mail.checking", fallback: "Connecting\u{2026}")).font(BrandFont.body(13)).foregroundStyle(c.on2)
            }
            .accessibilityElement(children: .combine)
        case let .failed(state):
            problem(state == .offline ? L10n.text("codes.mail.failed.offline", fallback: "Could not reach the mail server") : state.text)
        case .notSaved:
            problem(L10n.text("codes.mail.failed.save", fallback: "Could not save the account"))
        case .idle, .code, .done:
            EmptyView()
        }
    }

    private func problem(_ text: String) -> some View {
        Label { Text(text).fixedSize(horizontal: false, vertical: true) } icon: { Image(systemName: "exclamationmark.triangle.fill") }
            .font(BrandFont.body(13))
            .foregroundStyle(c.warn)
    }

    private var buttons: some View {
        HStack(spacing: 10) {
            Spacer(minLength: 0)
            Button(L10n.text("action.cancel", fallback: "Cancel"), action: close)
                .buttonStyle(PillButtonStyle(kind: .neutral, height: 32))
                .keyboardShortcut(.cancelAction)
            if !waitingForMicrosoft {
                Button(submitTitle, action: submit)
                    .buttonStyle(PillButtonStyle(kind: .gradient, height: 32))
                    .keyboardShortcut(.defaultAction)
                    .disabled(busy || !ready)
            }
        }
    }

    private var waitingForMicrosoft: Bool {
        if case .code = display.setup { return true }
        return false
    }

    private var submitTitle: String {
        if draft?.provider.auth == .microsoft { return MailAccountsText.signIn }
        return account == nil ? L10n.text("codes.mail.addConfirm", fallback: "Add") : L10n.text("action.save", fallback: "Save")
    }

    private var ready: Bool {
        guard let draft else { return false }
        return draft.provider.auth == .microsoft || draft.account(id: "") != nil
    }

    private func submit() {
        guard let draft, ready, !busy else { return }
        if draft.provider.auth == .microsoft { actions.signIn(draft.provider, account) } else { actions.check(draft, account) }
    }
}
