import AppKit
import Combine
import SwiftUI
import UniformTypeIdentifiers

/*
 * The two account windows: this Mac's own way onto a list (sign-in, the code, the recovery key), and the question about
 * another device. Each is one panel that shows the step it is at. Neither is ever in a screen capture: both show codes, and
 * one the recovery key.
 */

@MainActor
final class AccountWindows: NSObject, NSWindowDelegate {
    static let shared = AccountWindows()

    private var account: AccountController?
    private var settings: BridgeySettings?
    private var own: NSWindow?
    private var question: NSWindow?
    private var cancellables: Set<AnyCancellable> = []

    func start(account: AccountController, settings: BridgeySettings) {
        self.account = account
        self.settings = settings
        account.$step.map { $0 != nil }.removeDuplicates().receive(on: DispatchQueue.main)
            .sink { [weak self] in self?.showOwn($0) }.store(in: &cancellables)
        account.$ask.map { $0 != nil }.removeDuplicates().receive(on: DispatchQueue.main)
            .sink { [weak self] in self?.showQuestion($0) }.store(in: &cancellables)
    }

    private func showOwn(_ shown: Bool) {
        guard shown else {
            BridgeyWindows.close(own)
            own = nil
            return
        }
        if own == nil { own = make { LiveAccountStep(account: $0) } }
        NSApp.activate(ignoringOtherApps: true)
        own?.makeKeyAndOrderFront(nil)
    }

    /// In front without taking the keyboard from what the person is typing: a yes has to be a deliberate click.
    private func showQuestion(_ shown: Bool) {
        guard shown else {
            BridgeyWindows.close(question)
            question = nil
            return
        }
        if question == nil {
            question = make { LiveAccountAsk(account: $0) }
            question?.level = .floating
        }
        question?.orderFrontRegardless()
        NSApp.requestUserAttention(.informationalRequest)
    }

    private func make<Content: View>(_ content: (AccountController) -> Content) -> NSWindow? {
        guard let account else { return nil }
        let host = NSHostingController(rootView: BrandRoot(reduceMotion: settings?.reduceMotion ?? false) { content(account) })
        host.sizingOptions = .preferredContentSize
        let window = NSWindow(contentViewController: host)
        window.title = AccountText.title
        window.styleMask = [.titled, .closable, .fullSizeContentView]
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.isReleasedWhenClosed = false
        window.sharingType = .none
        window.delegate = self
        window.setContentSize(host.view.fittingSize)
        window.center()
        return window
    }

    /// The close button does what Cancel does; the step it leaves closes the window.
    func windowShouldClose(_ sender: NSWindow) -> Bool {
        if sender === own { account?.finish() } else if sender === question { account?.closeAsk() }
        return false
    }
}

struct AccountStepActions {
    var form = AccountActions()
    var submitCode: (_ code: String, _ email: String) -> Void = { _, _ in }
    var resendCode: (String) -> Void = { _ in }
    var openTailscale: () -> Void = {}
    /// False when those are not the key's last four.
    var keySaved: (String) -> Bool = { _ in true }
    var savePDF: (String) -> Void = { _ in }
    var makeKey: (_ old: String) -> Void = { _ in }
    var addPaired: ([String]) -> Void = { _ in }
    var confirmCode: (PairingPrompt) -> Void = { _ in }
    var rejectCode: (PairingPrompt) -> Void = { _ in }
    var submitKey: (String) -> Void = { _ in }
    var accept: (AccountReview) -> Void = { _ in }
    var deleteAccount: (String) -> Void = { _ in }
    var retry: () -> Void = {}
    var turnOnConnect: () -> Void = {}
    var close: () -> Void = {}
}

private struct LiveAccountStep: View {
    @ObservedObject var account: AccountController

    var body: some View {
        if let step = account.step { AccountStepView(step: step, display: display, actions: actions) }
    }

    /// What stopped the last try shows here, not in Settings behind.
    private var display: AccountDisplay {
        var display = AccountDisplay(account)
        display.problem = account.problem
        return display
    }

    private var actions: AccountStepActions {
        AccountStepActions(form: account.actions, submitCode: { account.submitCode($0, email: $1) }, resendCode: { account.resendCode($0) },
                           openTailscale: { account.openTailscale() }, keySaved: { account.keySaved(lastFour: $0) }, savePDF: { RecoveryKeyPDF.save($0) },
                           makeKey: { account.newKey(old: $0) }, addPaired: { account.addPaired($0) }, confirmCode: { account.confirmCode($0) },
                           rejectCode: { account.rejectCode($0) }, submitKey: { account.submitKey($0) }, accept: { account.acceptReview($0) },
                           deleteAccount: { account.deleteAccount(password: $0) }, retry: { account.retry() }, turnOnConnect: { account.turnOnConnect() },
                           close: { account.finish() })
    }
}

private struct LiveAccountAsk: View {
    @ObservedObject var account: AccountController

    var body: some View {
        if let ask = account.ask {
            AccountAskView(ask: ask, busy: account.busy, actions: AccountAskActions(
                meet: { account.meetRequest() }, approveCode: { account.approveCode($0, scope: $1) }, approveJoin: { account.approveJoin(scope: $0) },
                accept: { account.acceptInvitation() }, turnOnConnect: { account.turnOnConnectForRequest() }, notMe: { account.notMe() },
                close: { account.closeAsk() }))
                .id(ask.identity)
        }
    }
}

// MARK: - The frame every screen shares

struct AccountFrame<Content: View>: View {
    static var width: CGFloat { 480 }
    let symbol: String?
    var tint = TileTint.blue
    let title: String
    /// Only a fact the title does not have.
    var detail: String?
    @ViewBuilder let content: Content
    @Environment(\.brand) private var c

    var body: some View {
        VStack(spacing: 0) {
            if let symbol {
                IconTile(symbol: symbol, tint: tint, size: 56, corner: 16).padding(.bottom, 18)
            } else {
                TailscaleTile().padding(.bottom, 18)
            }
            Text(title)
                .font(BrandFont.heading(23))
                .foregroundStyle(c.on)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
            if let detail {
                Text(detail)
                    .font(BrandFont.body(14))
                    .foregroundStyle(c.on2)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 8)
            }
            VStack(spacing: 10) { content }.padding(.top, 24)
        }
        .padding(.horizontal, 40)
        .padding(.top, 46)
        .padding(.bottom, 34)
        .frame(width: Self.width)
        .background(AccountBackdrop())
    }
}

private struct AccountBackdrop: View {
    @Environment(\.brand) private var c

    var body: some View {
        ZStack {
            c.isDark ? Color(hex: 0x0A101D) : c.bg
            RadialGradient(colors: [BrandPalette.auroraPurple.opacity(c.isDark ? 0.22 : 0.12), .clear], center: .topLeading, startRadius: 0, endRadius: 360)
            RadialGradient(colors: [BrandPalette.auroraBlue.opacity(c.isDark ? 0.14 : 0.12), .clear], center: .bottomTrailing, startRadius: 0, endRadius: 360)
        }
    }
}

private struct TailscaleTile: View {
    var body: some View {
        RoundedRectangle(cornerRadius: 16, style: .continuous)
            .fill(Color(hex: 0x1F1F1F))
            .frame(width: 56, height: 56)
            .overlay(TailscaleMark(color: .white).frame(width: 30, height: 30))
            .accessibilityHidden(true)
    }
}

/// The one main action, full width.
private struct AccountMainButton: View {
    let title: String
    var busy = false
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                if busy { ProgressView().controlSize(.small).environment(\.colorScheme, .light) }
                Text(title)
            }
            .frame(maxWidth: .infinity)
        }
        .buttonStyle(PillButtonStyle(kind: .gradient, height: 38))
        .disabled(busy)
    }
}

/// A quieter answer beside the main one.
private struct AccountPair<Main: View>: View {
    let other: String
    var danger = false
    let act: () -> Void
    @ViewBuilder let main: Main

    var body: some View {
        HStack(spacing: 10) {
            Button(action: act) { Text(other).frame(maxWidth: .infinity) }
                .buttonStyle(PillButtonStyle(kind: danger ? .danger : .outline, height: 38))
            main
        }
    }
}

private struct AccountLink: View {
    let title: String
    let action: () -> Void
    @Environment(\.brand) private var c

    var body: some View {
        Button(title, action: action).buttonStyle(.plain).font(BrandFont.body(13, .semibold)).foregroundStyle(c.pri).padding(.top, 6)
    }
}

/// The six digits, large and read digit by digit.
private struct AccountCode: View {
    let code: String
    @Environment(\.brand) private var c

    var body: some View {
        Text(formattedPairingCode(code))
            .font(BrandFont.heading(60))
            .monospacedDigit()
            .foregroundStyle(c.on)
            .lineLimit(1)
            .minimumScaleFactor(0.7)
            .padding(.vertical, 6)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(pairingCodeSpokenLabel(code))
    }
}

// MARK: - This Mac's own steps

struct AccountStepView: View {
    let step: AccountStep
    let display: AccountDisplay
    let actions: AccountStepActions
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        ZStack {
            content
                .id(key)
                .transition(reduce ? .opacity : .asymmetric(insertion: .offset(x: 20).combined(with: .opacity), removal: .opacity))
        }
        .animation(BrandMotion.animation(BrandMotion.page, reduce: reduce), value: key)
    }

    /// One per screen: a change within a screen does not move it.
    private var key: String {
        switch step {
        case .signIn: "signIn"
        case .verify: "verify"
        case .resetSent: "reset"
        case .tailscale: "tailscale"
        case .key: "key"
        case .replaceKey: "replace"
        case .addPaired: "paired"
        case .waiting: "waiting"
        case .code: "code"
        case .finishing: "finishing"
        case .enterKey: "enter"
        case let .review(review): review.clean ? "clean" : "review"
        case .unchecked: "unchecked"
        case .done: "done"
        case .deleteAccount: "delete"
        case .failed: "failed"
        }
    }

    @ViewBuilder private var content: some View {
        switch step {
        case let .signIn(mode): SignInStep(mode: mode, display: display, actions: actions)
        case let .verify(email): VerifyStep(email: email, display: display, actions: actions)
        case let .resetSent(email):
            AccountFrame(symbol: "envelope", title: L10n.text("account.reset.title", fallback: "Open the link we sent"), detail: email) {
                AccountMainButton(title: AccountText.signIn) { actions.form.open(.join) }
            }
        case let .tailscale(found): TailscaleStep(found: found, actions: actions)
        case let .key(key): KeyStep(key: key, actions: actions)
        case .replaceKey: ReplaceKeyStep(display: display, actions: actions)
        case let .addPaired(devices): AddPairedStep(devices: devices, display: display, actions: actions)
        case let .waiting(via):
            AccountFrame(symbol: "laptopcomputer.and.iphone", title: L10n.text("account.waiting.title", fallback: "Open Bridgey on one of your devices")) {
                PairingLiveDots().padding(.bottom, 8)
                AccountPair(other: AccountText.cancel, act: actions.close) { EmptyView() }
                if via == .account { AccountLink(title: AccountText.useKey, action: actions.form.useKey) }
            }
        case let .code(prompt):
            AccountFrame(symbol: "laptopcomputer.and.iphone", tint: .green,
                         title: String(format: L10n.text("account.code.title", fallback: "Does %@ show this code?"), prompt.peerName)) {
                AccountCode(code: prompt.code)
                AccountPair(other: AccountText.cancel, act: { actions.rejectCode(prompt) }) {
                    AccountMainButton(title: AccountText.codesMatch) { actions.confirmCode(prompt) }
                }
                if display.signedIn { AccountLink(title: AccountText.useKey, action: actions.form.useKey) }
            }
        case let .finishing(name):
            AccountFrame(symbol: "laptopcomputer.and.iphone", tint: .green, title: PairingCopy.waitingTitle(name)) {
                PairingLiveDots().padding(.bottom, 8)
                AccountPair(other: AccountText.cancel, act: actions.close) { EmptyView() }
            }
        case .enterKey: EnterKeyStep(display: display, actions: actions)
        case let .review(review): ReviewStep(review: review, display: display, actions: actions)
        case .unchecked:
            AccountFrame(symbol: nil, title: L10n.text("account.state.waiting", fallback: "Open Bridgey on one of your computers")) {
                AccountMainButton(title: PairingCopy.done, action: actions.close)
            }
        case let .done(onlyOne):
            AccountFrame(symbol: "checkmark", tint: .green, title: onlyOne ? L10n.text("account.state.device", fallback: "Only one device trusts this Mac")
                         : L10n.text("account.done.title", fallback: "This Mac is on your list")) {
                AccountMainButton(title: PairingCopy.done, action: actions.close)
            }
        case .deleteAccount: DeleteAccountStep(display: display, actions: actions)
        case let .failed(problem):
            AccountFrame(symbol: "exclamationmark.triangle.fill", tint: .purple, title: problem.text) {
                switch problem.fix {
                case .tryAgain: AccountMainButton(title: AccountText.tryAgain, busy: display.busy, action: actions.retry)
                case .turnOnConnect: AccountMainButton(title: L10n.text("account.connect.on", fallback: "Turn On"), busy: display.busy, action: actions.turnOnConnect)
                case .signOut: AccountMainButton(title: AccountText.signOut, busy: display.busy, action: actions.form.signOut)
                case .useKey: AccountMainButton(title: AccountText.useKey, action: actions.form.useKey)
                case nil: AccountMainButton(title: PairingCopy.close, action: actions.close)
                }
            }
        }
    }
}

private struct SignInStep: View {
    @State private var mode: AccountMode
    let display: AccountDisplay
    let actions: AccountStepActions
    @State private var showsStored = false

    init(mode: AccountMode, display: AccountDisplay, actions: AccountStepActions) {
        _mode = State(initialValue: mode)
        self.display = display
        self.actions = actions
    }

    var body: some View {
        AccountSignInForm(display: display, actions: actions.form, mode: $mode) { showsStored = true }
            .padding(.horizontal, 60)
            .padding(.top, 50)
            .padding(.bottom, 30)
            .frame(width: AccountFrame<EmptyView>.width)
            .background(AccountBackdrop())
            .sheet(isPresented: $showsStored) { AccountStoredSheet(hasServices: display.hasServices) { showsStored = false } }
    }
}

private struct VerifyStep: View {
    let email: String
    let display: AccountDisplay
    let actions: AccountStepActions
    @State private var code = ""

    var body: some View {
        AccountFrame(symbol: "envelope", title: L10n.text("account.verify.title", fallback: "Enter the code we sent"), detail: email) {
            AccountField(title: L10n.text("account.verify.field", fallback: "Six digits"), text: $code, content: .oneTimeCode, monospaced: true, submit: submit)
            AccountProblemLine(problem: display.problem)
            AccountMainButton(title: AccountText.continueTitle, busy: display.busy, action: submit).disabled(digits.count != 6)
            AccountLink(title: L10n.text("account.verify.again", fallback: "Send Again")) { actions.resendCode(email) }.disabled(display.busy)
        }
    }

    private var digits: String { code.filter(\.isNumber) }
    private func submit() { if digits.count == 6 { actions.submitCode(digits, email) } }
}

private struct TailscaleStep: View {
    let found: TailscaleSetupDisplay
    let actions: AccountStepActions

    var body: some View {
        AccountFrame(symbol: nil, title: title) {
            AccountMainButton(title: tailscaleActionTitle(found), action: actions.openTailscale)
        }
    }

    private var title: String {
        switch found.state {
        case .notInstalled: L10n.text("account.tailscale.missing", fallback: "Tailscale is not installed")
        case .checking, .starting: tailscaleStatusText(found)
        case .needsApproval: tailscaleStatusText(found)
        default: L10n.text("account.tailscale.off", fallback: "Tailscale is not connected")
        }
    }
}

/// Shown once. Done works only with the last four characters typed, so a key nobody saved is noticed here.
private struct KeyStep: View {
    let key: String
    let actions: AccountStepActions
    @State private var typed = ""
    @State private var wrong = false
    @State private var copied = false
    @Environment(\.brand) private var c

    var body: some View {
        AccountFrame(symbol: "key", tint: .purple, title: L10n.text("account.key.title", fallback: "Save your recovery key"),
                     detail: L10n.text("account.key.detail", fallback: "We cannot recover it for you.")) {
            VStack(spacing: 16) {
                LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 8, alignment: .leading), count: 4), alignment: .leading, spacing: 12) {
                    ForEach(Array(RecoveryKeyText.groups(key).enumerated()), id: \.offset) { _, group in
                        Text(group).font(BrandFont.heading(24)).foregroundStyle(c.on).lineLimit(1).minimumScaleFactor(0.7)
                    }
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(RecoveryKeyText.spoken(key))
                HStack(spacing: 10) {
                    Button(action: copy) { Text(copied ? L10n.text("invite.copied", fallback: "Copied") : L10n.text("phonefiles.copy", fallback: "Copy")).frame(maxWidth: .infinity) }
                        .buttonStyle(PillButtonStyle(kind: .outline, height: 34))
                    Button { actions.savePDF(key) } label: { Text(L10n.text("account.key.pdf", fallback: "Save as PDF")).frame(maxWidth: .infinity) }
                        .buttonStyle(PillButtonStyle(kind: .outline, height: 34))
                }
            }
            .padding(20)
            .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(c.s1))
            .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(c.olv, lineWidth: 1))
            .padding(.bottom, 8)
            AccountField(title: L10n.text("account.key.last", fallback: "Last four characters"), text: $typed, monospaced: true, submit: done)
            if wrong {
                Text(L10n.text("account.key.last.wrong", fallback: "Those are not its last four characters."))
                    .font(BrandFont.body(13)).foregroundStyle(c.warn).transition(.opacity)
            }
            AccountMainButton(title: PairingCopy.done, action: done).disabled(typed.isEmpty)
        }
    }

    private func done() { wrong = !actions.keySaved(typed) }

    /// Marked concealed, so clipboard managers, the history and Bridgey's own clipboard sync leave it alone.
    private func copy() {
        let board = NSPasteboard.general
        board.clearContents()
        board.setString(RecoveryKeyText.formatted(key), forType: .string)
        board.setString("", forType: codeConcealedPasteboardType)
        copied = true
    }
}

private struct ReplaceKeyStep: View {
    let display: AccountDisplay
    let actions: AccountStepActions
    @State private var old = ""

    var body: some View {
        AccountFrame(symbol: "key", tint: .purple, title: AccountText.newKey,
                     detail: L10n.text("account.key.new.detail", fallback: "The old one works for 7 more days.")) {
            AccountField(title: L10n.text("account.key.old", fallback: "Old key, to stop it now"), text: $old, monospaced: true, submit: { actions.makeKey(old) })
            AccountProblemLine(problem: display.problem)
            AccountPair(other: AccountText.cancel, act: actions.close) {
                AccountMainButton(title: L10n.text("account.key.make", fallback: "Make a New Key"), busy: display.busy) { actions.makeKey(old) }
            }
        }
    }
}

private struct AddPairedStep: View {
    let devices: [AccountPaired]
    let display: AccountDisplay
    let actions: AccountStepActions
    @State private var left: Set<String> = []
    @Environment(\.brand) private var c

    var body: some View {
        AccountFrame(symbol: "laptopcomputer.and.iphone", title: L10n.text("account.paired.title", fallback: "Add your paired devices")) {
            VStack(spacing: 0) {
                ForEach(devices) { device in
                    Toggle(isOn: Binding(get: { !left.contains(device.id) }, set: { if $0 { left.remove(device.id) } else { left.insert(device.id) } })) {
                        HStack(spacing: 10) {
                            IconTile(symbol: AccountText.symbol(device.platform), tint: .blue)
                            Text(device.name).font(BrandFont.body(14, .medium)).foregroundStyle(c.on).lineLimit(1)
                        }
                    }
                    .toggleStyle(BrandSwitchStyle())
                    .frame(minHeight: 46)
                }
            }
            .padding(.horizontal, 16)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(c.s1))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(c.olv, lineWidth: 1))
            .padding(.bottom, 8)
            AccountProblemLine(problem: display.problem)
            AccountPair(other: L10n.text("account.notNow", fallback: "Not Now"), act: actions.close) {
                AccountMainButton(title: AccountText.add, busy: display.busy) { actions.addPaired(chosen) }.disabled(chosen.isEmpty)
            }
        }
    }

    private var chosen: [String] { devices.map(\.id).filter { !left.contains($0) } }
}

private struct EnterKeyStep: View {
    let display: AccountDisplay
    let actions: AccountStepActions
    @State private var key = ""

    var body: some View {
        AccountFrame(symbol: "key", tint: .purple, title: L10n.text("account.key.enter", fallback: "Enter your recovery key")) {
            AccountField(title: "XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX", text: $key, monospaced: true, submit: submit)
                .accessibilityLabel(L10n.text("account.key.enter", fallback: "Enter your recovery key"))
            AccountProblemLine(problem: display.problem)
            AccountPair(other: AccountText.cancel, act: actions.close) {
                AccountMainButton(title: AccountText.continueTitle, busy: display.busy, action: submit).disabled(key.isEmpty)
            }
        }
    }

    private func submit() { if !key.isEmpty { actions.submitKey(key) } }
}

private struct ReviewStep: View {
    let review: AccountReview
    let display: AccountDisplay
    let actions: AccountStepActions
    @Environment(\.brand) private var c

    var body: some View {
        AccountFrame(symbol: "laptopcomputer", tint: .green,
                     title: review.clean ? L10n.text("account.clean.title", fallback: "Start your list again with this Mac?")
                         : L10n.text("account.restore.title", fallback: "Join these devices?"),
                     detail: review.clean ? L10n.text("account.clean.detail", fallback: "Your other devices have to join again.") : nil) {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(Array(review.devices.enumerated()), id: \.offset) { _, name in
                    Text(name).font(BrandFont.body(14, .medium)).foregroundStyle(c.on).lineLimit(1)
                }
                if let date = review.lastChange {
                    Text(String(format: L10n.text("account.lastChange", fallback: "Last changed on %@"), AccountText.day(date)))
                        .font(BrandFont.body(12)).foregroundStyle(c.on2)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(16)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(c.s1))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(c.olv, lineWidth: 1))
            .padding(.bottom, 8)
            AccountProblemLine(problem: display.problem)
            AccountPair(other: AccountText.cancel, act: actions.close) {
                AccountMainButton(title: review.clean ? L10n.text("account.clean.action", fallback: "Start Again") : L10n.text("account.restore.action", fallback: "Join"),
                                  busy: display.busy) { actions.accept(review) }
            }
        }
    }
}

private struct DeleteAccountStep: View {
    let display: AccountDisplay
    let actions: AccountStepActions
    @State private var password = ""

    var body: some View {
        AccountFrame(symbol: "trash", tint: .purple, title: L10n.text("account.delete.title", fallback: "Delete your account?"),
                     detail: L10n.text("account.delete.detail", fallback: "This cannot be undone.")) {
            AccountField(title: L10n.text("account.password", fallback: "Password"), text: $password, secure: true, content: .password)
            AccountProblemLine(problem: display.problem)
            HStack(spacing: 10) {
                Button(action: actions.close) { Text(AccountText.cancel).frame(maxWidth: .infinity) }.buttonStyle(PillButtonStyle(kind: .outline, height: 38))
                Button { actions.deleteAccount(password) } label: { Text(AccountText.delete).frame(maxWidth: .infinity) }
                    .buttonStyle(PillButtonStyle(kind: .danger, height: 38))
                    .disabled(password.isEmpty || display.busy)
            }
        }
    }
}

// MARK: - A question about another device

struct AccountAskActions {
    var meet: () -> Void = {}
    var approveCode: (PairingPrompt, AccountScope) -> Void = { _, _ in }
    var approveJoin: (AccountScope) -> Void = { _ in }
    var accept: () -> Void = {}
    var turnOnConnect: () -> Void = {}
    var notMe: () -> Void = {}
    var close: () -> Void = {}
}

struct AccountAskView: View {
    let ask: AccountAsk
    var busy = false
    let actions: AccountAskActions
    @State private var scope = AccountScope.all

    var body: some View {
        switch ask {
        case let .request(_, platform):
            AccountFrame(symbol: AccountText.symbol(platform), title: add(AccountText.kind(platform))) {
                AccountPair(other: AccountText.notMe, danger: true, act: actions.notMe) { AccountMainButton(title: AccountText.continueTitle, busy: busy, action: actions.meet) }
            }
        case let .code(prompt):
            AccountFrame(symbol: prompt.invitedPlatform.map(AccountText.symbol) ?? "laptopcomputer.and.iphone", title: add(prompt.peerName)) {
                AccountCode(code: prompt.code)
                AccountScopePicker(scope: $scope).padding(.bottom, 8)
                AccountPair(other: AccountText.notMe, danger: true, act: actions.notMe) {
                    AccountMainButton(title: AccountText.codesMatch, busy: busy) { actions.approveCode(prompt, scope) }
                }
            }
        case let .join(_, name, platform, _):
            AccountFrame(symbol: AccountText.symbol(platform), title: add(name)) {
                AccountScopePicker(scope: $scope).padding(.bottom, 8)
                AccountPair(other: AccountText.notMe, danger: true, act: actions.notMe) { AccountMainButton(title: AccountText.add, busy: busy) { actions.approveJoin(scope) } }
            }
        case let .invited(_, name, _):
            AccountFrame(symbol: "laptopcomputer.and.iphone", title: String(format: L10n.text("account.invited.title", fallback: "Add this Mac to the devices on %@?"), name)) {
                AccountPair(other: AccountText.notMe, danger: true, act: actions.notMe) { AccountMainButton(title: AccountText.add, action: actions.accept) }
            }
        case let .finishing(name):
            AccountFrame(symbol: "laptopcomputer.and.iphone", tint: .green, title: PairingCopy.waitingTitle(name)) {
                PairingLiveDots().padding(.bottom, 8)
                AccountPair(other: AccountText.cancel, act: actions.close) { EmptyView() }
            }
        case let .failed(problem):
            AccountFrame(symbol: "exclamationmark.triangle.fill", tint: .purple, title: problem.text) {
                if problem.fix == .turnOnConnect {
                    AccountMainButton(title: L10n.text("account.connect.on", fallback: "Turn On"), action: actions.turnOnConnect)
                } else {
                    AccountMainButton(title: PairingCopy.close, action: actions.close)
                }
            }
        }
    }

    private func add(_ name: String) -> String { String(format: L10n.text("account.add.title", fallback: "Add %@ to your devices?"), name) }
}

/// All my devices, or only this Mac. All is the default.
struct AccountScopePicker: View {
    @Binding var scope: AccountScope
    @Namespace private var space
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        HStack(spacing: 0) {
            part(.all, L10n.text("account.scope.all", fallback: "All my devices"))
            part(.device, L10n.text("account.scope.device", fallback: "Only this Mac"))
        }
        .padding(3)
        .background(Capsule().fill(c.s3))
        .fixedSize()
        .accessibilityElement(children: .contain)
    }

    private func part(_ value: AccountScope, _ title: String) -> some View {
        Button { withAnimation(BrandMotion.animation(BrandMotion.small, reduce: reduce)) { scope = value } } label: {
            Text(title)
                .font(BrandFont.body(13, .semibold))
                .foregroundStyle(scope == value ? c.on : c.on2)
                .padding(.horizontal, 20)
                .frame(height: 30)
                .background { if scope == value { Capsule().fill(c.s1).matchedGeometryEffect(id: "chosen", in: space) } }
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(scope == value ? [.isButton, .isSelected] : .isButton)
    }
}

// MARK: - The recovery key on paper

enum RecoveryKeyText {
    /// Seven groups of four, however the shared code writes it.
    static func groups(_ key: String) -> [String] {
        let plain = Array(key.filter { !$0.isWhitespace && $0 != "-" })
        return stride(from: 0, to: plain.count, by: 4).map { String(plain[$0..<min($0 + 4, plain.count)]) }
    }

    static func formatted(_ key: String) -> String { groups(key).joined(separator: "-") }
    static func spoken(_ key: String) -> String { groups(key).map { $0.map(String.init).joined(separator: " ") }.joined(separator: ", ") }
}

@MainActor
enum RecoveryKeyPDF {
    static func save(_ key: String) {
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.pdf]
        panel.nameFieldStringValue = L10n.text("account.key.file", fallback: "Bridgey recovery key") + ".pdf"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        guard let data = data(key), (try? data.write(to: url, options: .atomic)) != nil else {
            let alert = NSAlert()
            alert.messageText = AccountProblem.notSaved.text
            alert.runModal()
            return
        }
    }

    /// One A4 page with the title, the key and the day it was made. Nothing on it says whose it is.
    static func data(_ key: String, date: Date = Date()) -> Data? {
        let out = NSMutableData()
        var page = CGRect(x: 0, y: 0, width: 595, height: 842)
        guard let consumer = CGDataConsumer(data: out), let context = CGContext(consumer: consumer, mediaBox: &page, nil) else { return nil }
        context.beginPDFPage(nil)
        let before = NSGraphicsContext.current
        NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
        func draw(_ text: String, _ font: NSFont, y: CGFloat, color: NSColor = .black) {
            NSAttributedString(string: text, attributes: [.font: font, .foregroundColor: color]).draw(at: CGPoint(x: 64, y: y))
        }
        draw(L10n.text("account.key.file", fallback: "Bridgey recovery key"), .systemFont(ofSize: 26, weight: .semibold), y: 730)
        let groups = RecoveryKeyText.groups(key)
        draw(groups.prefix(4).joined(separator: "  "), .monospacedSystemFont(ofSize: 26, weight: .semibold), y: 664)
        draw(groups.dropFirst(4).joined(separator: "  "), .monospacedSystemFont(ofSize: 26, weight: .semibold), y: 626)
        draw(AccountText.day(date), .systemFont(ofSize: 13), y: 588, color: .darkGray)
        NSGraphicsContext.current = before
        context.endPDFPage()
        context.closePDF()
        return out as Data
    }
}
