import SwiftUI

/// Settings > Account, and Restore during setup: turning it on, the steps in between, and the list of devices.
struct AccountView: View {
    /// During setup: this device joins a list that is already there, and nobody is asked to make an account.
    var restoring = false
    @EnvironmentObject private var account: AccountModel
    @Environment(\.brandReduceMotion) private var reduce
    @Environment(\.scenePhase) private var phase
    @Environment(\.openURL) private var openURL
    /// Signing in from the list.
    @State private var signingIn = false

    var body: some View {
        ZStack {
            screen
                .id(screenID)
                .transition(BrandMotion.forward(reduce: reduce))
        }
        .animation(BrandMotion.animation(BrandMotion.page, reduce: reduce), value: screenID)
        .navigationTitle("Account")
        .navigationBarTitleDisplayMode(.inline)
        // From the key's screen there is one way on: showing that it is saved.
        .navigationBarBackButtonHidden(inStep || account.recoveryKey != nil)
        .interactiveDismissDisabled(account.recoveryKey != nil)
        .toolbar {
            if inStep, account.recoveryKey == nil {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Back", action: back).accessibilityIdentifier("account.back")
                }
            }
        }
        .onAppear {
            account.refresh()
            // Asked before Bridgey was closed, and not answered yet.
            if account.step == .overview, account.status.state == .joining || account.status.state == .waiting { account.step = .join }
        }
        .task {
            await account.loadOptions()
            await account.sync()
        }
        .onChange(of: account.signedIn) { signingIn = false }
        .onChange(of: phase) { if phase == .active { Task { await account.lookAtTailscale(joining: restoring) } } }
    }

    private var inStep: Bool { !account.status.mustSaveKey && (account.step != .overview || signingIn) }

    private var screenID: String {
        if account.unreadable != nil { return "unreadable" }
        if account.status.mustSaveKey { return "key" }
        switch account.step {
        case .overview: return signingIn ? "sign-in" : account.status.state == .on ? "list" : "start"
        case .code: return "code"
        case .emptyAccount: return "empty"
        case .tailscaleOff: return "tailscale-off"
        case .tailscaleStart: return "tailscale-start"
        case .newKey: return "new-key"
        case .newList: return "new-list"
        case .join: return "join"
        case .enterKey: return "enter-key"
        case .restore: return "restore"
        }
    }

    @ViewBuilder private var screen: some View {
        if let unreadable = account.unreadable {
            AccountPage(symbol: "exclamationmark.triangle", tint: .neutral, title: unreadable) {}
        } else if account.status.mustSaveKey {
            // Before everything else, also when Bridgey was closed on it.
            AccountKeyView()
        } else {
            switch account.step {
            case .overview:
                if signingIn {
                    AccountStartView(restoring: restoring, onList: true)
                } else if account.status.state == .on {
                    AccountListView(signingIn: $signingIn)
                } else if account.status.state == .device {
                    AccountPage(title: String(localized: "Only one of your devices trusts this \(ThisDevice.model)"), failure: account.failure) {
                        Button("Start again") { Task { await account.leave() } }
                            .buttonStyle(PillButtonStyle(kind: .tonal, fill: true))
                    }
                } else {
                    AccountStartView(restoring: restoring, onList: false)
                }
            case let .code(email): AccountCodeView(email: email)
            case .emptyAccount:
                AccountPage(title: String(localized: "Nothing is saved in this account"), failure: account.failure) {
                    Button { Task { await account.start(.account) } } label: { AccountBusyLabel("Start with this \(ThisDevice.model)", busy: account.busy) }
                        .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                        .accessibilityIdentifier("account.startHere")
                    Button("Use another account") { Task { await account.signOut() } }
                        .buttonStyle(PillButtonStyle(kind: .outline, fill: true))
                }
                .disabled(account.busy)
            case .tailscaleOff:
                AccountPage(tailscale: true, title: String(localized: "Tailscale isn’t connected"), failure: account.failure) {
                    // Whether it is installed can't be told, and this page has the right button either way.
                    Button("Get or open Tailscale") { openURL(TailscaleLink.storePage) }
                        .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                        .accessibilityIdentifier("account.getTailscale")
                }
                .task {
                    while !Task.isCancelled {
                        try? await Task.sleep(for: .seconds(2))
                        await account.lookAtTailscale(joining: restoring)
                    }
                }
            case .tailscaleStart:
                AccountPage(tailscale: true, title: String(localized: "Do your other devices use this already?"), failure: account.failure) {
                    Button("Yes, join them") { Task { await account.startJoining(.tailscale) } }
                        .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                        .accessibilityIdentifier("account.joinTailscale")
                    Button("No, start here") { Task { await account.start(.tailscale) } }
                        .buttonStyle(PillButtonStyle(kind: .outline, fill: true))
                        .accessibilityIdentifier("account.startTailscale")
                }
                .disabled(account.busy)
            case .newKey: AccountNewKeyView()
            case .newList: AccountNewListView()
            case .join: AccountJoinView()
            case let .enterKey(clean): AccountEnterKeyView(clean: clean)
            case let .restore(found): AccountRestoreView(found: found)
            }
        }
    }

    private func back() {
        account.failure = nil
        account.note = nil
        switch account.step {
        case .overview: signingIn = false
        case .newList: account.step = account.status.recovery == .none ? .overview : .newKey
        case .join: account.stopJoining()
        case let .enterKey(clean): account.step = clean ? .overview : .join
        case .restore: account.step = .enterKey(clean: account.status.state == .on)
        default: account.step = .overview
        }
    }
}

/// Google, Tailscale, or email and password. Without the account service only Tailscale is there.
private struct AccountStartView: View {
    let restoring: Bool
    /// This device is on a list already: an account joins it.
    let onList: Bool
    @EnvironmentObject private var account: AccountModel
    @Environment(\.brand) private var c
    @State private var hasAccount = false
    @State private var email = ""
    @State private var password = ""
    @FocusState private var focus: Field?

    private enum Field { case email, password }

    private var signIn: Bool { hasAccount || restoring || !account.options.signUp }

    var body: some View {
        AccountPage(title: title, failure: account.failure) {
            VStack(spacing: 14) {
                if account.service != nil, !account.signedIn {
                    if account.options.google { google }
                    if !onList { tailscale(.outline) }
                    form
                } else if let session = account.session {
                    Text(session.email).font(.body.weight(.medium)).foregroundStyle(c.on)
                    Button { Task { await account.goOn() } } label: { AccountBusyLabel("Continue", busy: account.busy) }
                        .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                        .accessibilityIdentifier("account.continue")
                    if !onList { tailscale(.outline) }
                    Button("Sign out") { Task { await account.signOut() } }.buttonStyle(PillButtonStyle(kind: .outline, fill: true))
                } else {
                    tailscale(.gradient)
                }
                NavigationLink("What we store") { AccountStoreView() }
                    .font(.subheadline)
                    .foregroundStyle(c.on2)
                    .frame(minHeight: 44)
                    .accessibilityIdentifier("account.whatWeStore")
            }
            .disabled(account.busy)
        } actions: {}
    }

    private var title: String {
        switch account.status.state {
        case .removed: String(localized: "This \(ThisDevice.model) was removed from your devices")
        case .reset: String(localized: "Your list of devices was started again. Join it from here.")
        default: String(localized: "Get your devices back on a new \(ThisDevice.model)")
        }
    }

    private var google: some View {
        Button { Task { await account.signInWithGoogle() } } label: {
            HStack(spacing: 10) {
                Image("GoogleG").resizable().frame(width: 20, height: 20).accessibilityHidden(true)
                Text("Continue with Google")
            }
        }
        .buttonStyle(PillButtonStyle(kind: .outline, fill: true))
        .accessibilityIdentifier("account.google")
    }

    private func tailscale(_ kind: PillKind) -> some View {
        Button { Task { await account.continueWithTailscale(joining: restoring) } } label: {
            HStack(spacing: 10) {
                // On the gradient the mark would lose its two shades.
                if kind == .outline { TailscaleMark() }
                Text("Continue with Tailscale")
            }
        }
        .buttonStyle(PillButtonStyle(kind: kind, fill: true))
        .accessibilityIdentifier("account.tailscale")
    }

    private var form: some View {
        VStack(spacing: 14) {
            TextField("Email", text: $email)
                .textContentType(.username)
                .keyboardType(.emailAddress)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .focused($focus, equals: .email)
                .submitLabel(.next)
                .onSubmit { focus = .password }
                .modifier(AccountField())
                .accessibilityIdentifier("account.email")
            SecureField("Password", text: $password)
                .textContentType(signIn ? .password : .newPassword)
                .focused($focus, equals: .password)
                .submitLabel(.go)
                .onSubmit(submit)
                .modifier(AccountField())
                .accessibilityIdentifier("account.password")
            Button(action: submit) { AccountBusyLabel(signIn ? "Sign in" : "Create account", busy: account.busy) }
                .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                .disabled(!AccountModel.isEmail(address) || password.isEmpty)
                .accessibilityIdentifier("account.submit")
            if let note = account.note { Text(note).font(.subheadline).foregroundStyle(c.on2).multilineTextAlignment(.center) }
            if signIn {
                Button("Forgot password") {
                    if AccountModel.isEmail(address) {
                        Task { await account.resetPassword(email: address) }
                    } else {
                        account.failure = String(localized: "Enter your email first.")
                        focus = .email
                    }
                }
                .frame(minHeight: 44)
                .accessibilityIdentifier("account.forgot")
            }
            if !restoring, account.options.signUp {
                Button(hasAccount ? "Create an account" : "I already have an account") {
                    account.failure = nil
                    hasAccount.toggle()
                }
                .frame(minHeight: 44)
                .accessibilityIdentifier("account.switch")
            }
        }
        .font(.body)
        .tint(c.pri)
    }

    private var address: String { email.trimmingCharacters(in: .whitespacesAndNewlines) }

    private func submit() {
        guard AccountModel.isEmail(address), !password.isEmpty else { return }
        focus = nil
        let mail = address, secret = password, existing = signIn
        Task {
            if existing { await account.signIn(email: mail, password: secret) } else { await account.createAccount(email: mail, password: secret) }
        }
    }
}

/// The six digits from the sign-up email.
private struct AccountCodeView: View {
    let email: String
    @EnvironmentObject private var account: AccountModel
    @Environment(\.brand) private var c
    @State private var code = ""
    @FocusState private var focused: Bool

    var body: some View {
        AccountPage(symbol: "envelope", title: String(localized: "Enter the code sent to \(email)"), failure: account.failure) {
            TextField("Six digits", text: $code)
                .keyboardType(.numberPad)
                .textContentType(.oneTimeCode)
                .multilineTextAlignment(.center)
                .font(.title2.monospacedDigit())
                .focused($focused)
                .modifier(AccountField())
                .accessibilityIdentifier("account.emailCode")
                .onChange(of: code) {
                    let digits = String(code.filter { $0.isASCII && $0.isNumber }.prefix(6))
                    if digits != code { code = digits }
                }
            if let note = account.note { Text(note).font(.subheadline).foregroundStyle(c.on2) }
        } actions: {
            Button { Task { await account.enterCode(code) } } label: { AccountBusyLabel("Continue", busy: account.busy) }
                .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                .disabled(code.count != 6)
                .accessibilityIdentifier("account.codeContinue")
            Button("Send it again") { Task { await account.sendCodeAgain() } }
                .buttonStyle(PillButtonStyle(kind: .outline, fill: true))
        }
        .disabled(account.busy)
        .onAppear { focused = true }
    }
}

/// What the service holds and what it can see.
struct AccountStoreView: View {
    @Environment(\.brand) private var c

    var body: some View {
        List {
            Section("With an account") {
                Text("Your email, sign-in times and IP addresses")
                Text("How many devices you have, and the size and times of the copy on your account")
                Text("Your devices and settings, locked with a key only your devices have")
            }
            .listRowBackground(c.s1)
            Section("With Tailscale") {
                Text("Nothing")
            }
            .listRowBackground(c.s1)
            Section("After you delete the account") {
                Text("Backups go within 14 days, and sign-in records after 90.")
            }
            .listRowBackground(c.s1)
        }
        .foregroundStyle(c.on)
        .scrollContentBackground(.hidden)
        .background(c.bg.ignoresSafeArea())
        .navigationTitle("What we store")
        .navigationBarTitleDisplayMode(.inline)
    }
}
