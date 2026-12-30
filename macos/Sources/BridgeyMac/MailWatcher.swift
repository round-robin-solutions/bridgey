import Combine
import Foundation

/*
 * Codes from email accounts: starts the mailbox part (MailLibrary.swift) while there is an account to watch, turns its
 * events into states for Settings, and hands each mail that may hold a code to the code reader (Pairing.swift,
 * `readMail`). Mail text passes through and is not kept here.
 */

/// What an account is doing. The raw values are rust/mail's words, plus the ones only this Mac knows.
enum MailAccountState: String, Equatable, CaseIterable {
    case connecting, connected, offline, busy, blocked, certificate
    case wrongPassword = "wrong_password"
    case appPasswordNeeded = "app_password_needed"
    case notAMailServer = "not_a_mail_server"
    case signInAgain = "sign_in_again"
    /// The saved password cannot be opened on this Mac.
    case passwordMissing = "password_missing"
    case paused
    /// Codes from messages, or Also read codes in email, is off.
    case off

    /// The person has to do something.
    var needsPerson: Bool {
        switch self {
        case .wrongPassword, .appPasswordNeeded, .signInAgain, .passwordMissing: true
        default: false
        }
    }

    var isWarning: Bool {
        switch self {
        case .connecting, .connected, .paused, .off: false
        default: true
        }
    }

    var text: String {
        switch self {
        case .connecting: L10n.text("codes.mail.state.connecting", fallback: "Connecting")
        case .connected: L10n.text("codes.mail.state.connected", fallback: "Connected")
        case .offline: L10n.text("codes.mail.state.offline", fallback: "Offline")
        case .busy: L10n.text("codes.mail.state.busy", fallback: "The provider is busy")
        case .blocked: L10n.text("codes.mail.state.blocked", fallback: "Blocked by the provider")
        case .certificate: L10n.text("codes.mail.state.certificate", fallback: "The server\u{2019}s certificate is not valid")
        case .wrongPassword: L10n.text("codes.mail.state.wrongPassword", fallback: "Wrong address or app password")
        case .appPasswordNeeded: L10n.text("codes.mail.state.appPassword", fallback: "Use an app password, not your usual one")
        case .notAMailServer: L10n.text("codes.mail.state.notServer", fallback: "No mail server answers there")
        case .signInAgain: L10n.text("codes.mail.state.signIn", fallback: "Signed out")
        case .passwordMissing: L10n.text("codes.mail.state.passwordMissing", fallback: "Enter the app password again")
        case .paused: L10n.text("codes.mail.state.paused", fallback: "Paused")
        case .off: L10n.text("codes.mail.state.off", fallback: "Off")
        }
    }
}

/// The sheet that adds an account or changes its password.
enum MailSetupState: Equatable {
    case idle
    case checking
    /// Microsoft: the page to open and the code to type there.
    case code(url: URL, code: String)
    case failed(MailAccountState)
    case notSaved
    /// Saved; the sheet closes.
    case done
}

/// A mail that may hold a code: in memory only, for as long as the read takes.
struct FoundMail {
    let account: MailAccount
    /// The provider's name for the card ("Gmail"), or the server's for Other.
    let source: String
    let sender: String
    let address: String
    let text: String
    /// When the mail server got it (Unix ms).
    let at: Int64
}

/// What the person typed.
struct MailDraft: Equatable {
    var provider: MailProvider
    var user = ""
    var password = ""
    var host = ""
    var port = ""

    /// Ready to check, or nil while something is missing or cannot be right.
    func account(id: String) -> (account: MailAccount, secret: String)? {
        let user = user.trimmingCharacters(in: .whitespacesAndNewlines)
        var secret = password.trimmingCharacters(in: .whitespacesAndNewlines)
        if provider.stripSpaces { secret.removeAll(where: \.isWhitespace) }
        let host = provider.isOther ? self.host.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() : provider.host
        let port = provider.isOther && !self.port.isEmpty ? Int(self.port.trimmingCharacters(in: .whitespaces)) : provider.port
        guard !user.isEmpty, provider.isOther || user.contains("@"), !secret.isEmpty,
              host.contains("."), host.range(of: "^[a-z0-9.-]+$", options: .regularExpression) != nil,
              let port, (1...65_535).contains(port) else { return nil }
        return (MailAccount(id: id, provider: provider.id, user: user, host: host, port: port), secret)
    }
}

@MainActor
final class MailWatcher: ObservableObject {
    @Published private(set) var accounts: [MailAccount] = []
    @Published private(set) var setup: MailSetupState = .idle
    @Published private var reported: [String: MailAccountState] = [:]

    /// A mail that may hold a code.
    var onMail: ((FoundMail) -> Void)?
    /// An account's state word changed, for diagnostics: no address or server.
    var onState: ((String) -> Void)?

    let providers: [MailProvider]
    /// This Mac has no Secure Enclave, so a password is saved unencrypted.
    var savesPlainText: Bool { store.savesPlainText }
    private let core: MailCore?
    private let store: MailAccountStore
    private let microsoftClientID: String
    private lazy var clipboard = CodeClipboard()
    private var handle: UInt64?
    private var flag: MailPollFlag?
    private var enabled = false
    /// The check or sign-in the sheet waits for; answers to an older one are ignored.
    private var pending: (id: String, account: MailAccount, secret: String)?

    /// Edition setting: rr-edition.properties MICROSOFT_MAIL_CLIENT_ID, copied into Info.plist by build-app.sh. Empty
    /// until the app is registered with Microsoft; the option is hidden meanwhile.
    nonisolated static var editionClientID: String {
        (Bundle.main.object(forInfoDictionaryKey: "BridgeyMicrosoftMailClientID") as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    }

    init(core: MailCore? = MailLibrary.load(), store: MailAccountStore = MailAccountStore(), microsoftClientID: String = MailWatcher.editionClientID) {
        self.core = core
        self.store = store
        self.microsoftClientID = microsoftClientID
        providers = (core?.providers() ?? []).filter { $0.auth != .microsoft || !microsoftClientID.isEmpty }
        accounts = store.accounts
    }

    deinit {
        flag?.stop()
        if let core, let handle { core.stop(handle) }
    }

    /// This build has the mailbox part.
    var available: Bool { core != nil }

    func state(_ account: MailAccount) -> MailAccountState {
        if account.paused { return .paused }
        if !enabled { return .off }
        return reported[account.id] ?? .connecting
    }

    var states: [String: MailAccountState] { Dictionary(accounts.map { ($0.id, state($0)) }, uniquingKeysWith: { $1 }) }

    func isActive(_ id: String) -> Bool { enabled && accounts.contains { $0.id == id && !$0.paused } }

    /// Codes from messages and Also read codes in email are both on.
    func apply(enabled: Bool) {
        guard self.enabled != enabled else { return }
        self.enabled = enabled
        objectWillChange.send()
        refresh()
    }

    // MARK: The sheet

    /// Connects and signs in once with what was typed; the account is saved only when that works. `replacing`: the
    /// account whose password this is.
    func check(_ draft: MailDraft, replacing: MailAccount? = nil) {
        guard let typed = draft.account(id: UUID().uuidString.lowercased()) else { return }
        // Added twice, it is a new password for the one that is there.
        let known = replacing ?? accounts.first { $0.user.lowercased() == typed.account.user.lowercased() && $0.host == typed.account.host }
        let account = MailAccount(id: known?.id ?? typed.account.id, provider: typed.account.provider, user: typed.account.user,
                                  host: typed.account.host, port: typed.account.port)
        let secret = typed.secret
        let id = UUID().uuidString.lowercased()
        pending = (id, account, secret)
        setup = .checking
        guard start(), send(["c": "test", "test": id, "account": Self.wire(account, secret: secret, auth: .password)]) else { return fail(.offline) }
    }

    /// Microsoft: asks for a code to type on Microsoft's page.
    func signIn(_ provider: MailProvider, replacing: MailAccount? = nil) {
        let id = UUID().uuidString.lowercased()
        let account = replacing ?? MailAccount(id: UUID().uuidString.lowercased(), provider: provider.id, user: "", host: provider.host, port: provider.port)
        pending = (id, account, "")
        setup = .checking
        guard start(), send(["c": "signin", "signin": id]) else { return fail(.offline) }
    }

    /// The sheet closed: whatever it waited for is dropped.
    func endSetup() {
        if let pending { send(["c": "signin.cancel", "signin": pending.id]) }
        pending = nil
        setup = .idle
        refresh()
    }

    func copySignInCode(_ code: String) { clipboard.copy(code) }

    private func fail(_ state: MailAccountState) {
        pending = nil
        setup = .failed(state)
    }

    private func finish(_ account: MailAccount, secret: String) {
        pending = nil
        var account = account
        account.paused = false
        guard store.save(account, secret: secret) else {
            setup = .notSaved
            return
        }
        accounts = store.accounts
        reported[account.id] = .connecting
        setup = .done
        refresh()
    }

    // MARK: Accounts

    func setPaused(_ paused: Bool, id: String) {
        store.setPaused(paused, id: id)
        accounts = store.accounts
        reported[id] = nil
        refresh()
    }

    func remove(_ id: String) {
        store.remove(id)
        accounts = store.accounts
        reported[id] = nil
        refresh()
    }

    func retry(_ id: String) { send(["c": "retry", "id": id]) }

    /// The Mac woke or its network changed.
    func networkChanged() { send(["c": "network"]) }

    // MARK: Running

    /// Runs the mailbox part while there is something to watch or a sheet waits, and tells it what to watch.
    private func refresh() {
        let active = enabled ? accounts.filter { !$0.paused } : []
        var wire: [[String: Any]] = []
        for account in active {
            guard let secret = store.secret(account.id) else {
                reported[account.id] = .passwordMissing
                continue
            }
            let auth: MailProvider.Auth = account.provider == MailProvider.Auth.microsoft.rawValue ? .microsoft : .password
            // Without a client ID in this build nobody can sign in to Microsoft.
            if auth == .microsoft, microsoftClientID.isEmpty {
                reported[account.id] = .signInAgain
                continue
            }
            wire.append(Self.wire(account, secret: secret, auth: auth))
        }
        guard !wire.isEmpty || pending != nil else { return stop() }
        guard start() else { return }
        send(["c": "accounts", "accounts": wire])
    }

    private static func wire(_ account: MailAccount, secret: String, auth: MailProvider.Auth) -> [String: Any] {
        ["id": account.id, "auth": auth.rawValue, "host": account.host, "port": account.port, "user": account.user, "secret": secret]
    }

    @discardableResult
    private func send(_ command: [String: Any]) -> Bool {
        guard let core, let handle else { return false }
        return core.command(handle, command)
    }

    private func start() -> Bool {
        guard let core else { return false }
        if handle != nil { return true }
        guard let started = core.start(microsoftClientID: microsoftClientID) else { return false }
        handle = started
        let flag = MailPollFlag()
        self.flag = flag
        // A thread blocks on the event queue and hands each event, in order, to the main actor.
        let thread = Thread { [weak self] in
            while flag.running {
                guard let event = core.nextEvent(started, timeoutMs: 500) else { continue }
                let box = MailEventBox(event)
                DispatchQueue.main.async {
                    MainActor.assumeIsolated {
                        guard flag.running else { return }
                        self?.receive(box.event)
                    }
                }
            }
        }
        thread.name = "bridgey-mail-events"
        thread.start()
        return true
    }

    private func stop() {
        guard let core, let handle else { return }
        self.handle = nil
        flag?.stop()
        flag = nil
        core.stop(handle)
        reported = reported.filter { $0.value == .passwordMissing || $0.value == .signInAgain }
    }

    /// One event from the mailbox part. Internal for tests.
    func receive(_ event: [String: Any]) {
        let word = event["state"] as? String ?? event["result"] as? String ?? ""
        switch event["e"] as? String {
        case "status":
            guard let id = event["id"] as? String, let state = MailAccountState(rawValue: word), accounts.contains(where: { $0.id == id }) else { return }
            if reported[id] != state {
                reported[id] = state
                onState?(state.rawValue)
            }
        case "mail":
            guard let id = event["id"] as? String, isActive(id), let account = accounts.first(where: { $0.id == id }),
                  let text = event["text"] as? String else { return }
            let provider = providers.first { $0.id == account.provider && !$0.isOther }?.name
            onMail?(FoundMail(account: account, source: provider ?? account.host, sender: event["sender"] as? String ?? "",
                              address: event["address"] as? String ?? "", text: text, at: (event["at"] as? NSNumber)?.int64Value ?? 0))
        case "test":
            guard let pending, event["test"] as? String == pending.id else { return }
            if word == "ok" { finish(pending.account, secret: pending.secret) } else { fail(MailAccountState(rawValue: word) ?? .offline) }
        case "signin":
            guard let pending, event["signin"] as? String == pending.id else { return }
            switch word {
            case "code":
                guard let url = (event["url"] as? String).flatMap(URL.init(string:)), url.scheme == "https", let code = event["code"] as? String else { return fail(.blocked) }
                setup = .code(url: url, code: code)
            case "done":
                guard let secret = event["secret"] as? String, !secret.isEmpty else { return fail(.blocked) }
                var account = pending.account
                account.user = event["user"] as? String ?? account.user
                // The same mailbox signed in twice is one account.
                if let known = accounts.first(where: { $0.provider == account.provider && !account.user.isEmpty && $0.user.lowercased() == account.user.lowercased() }) {
                    account = known
                }
                finish(account, secret: secret)
            default:
                fail(MailAccountState(rawValue: word) ?? .offline)
            }
        case "secret":
            // Microsoft replaced the token: the old one stops working in time.
            guard let id = event["id"] as? String, let secret = event["secret"] as? String,
                  let account = accounts.first(where: { $0.id == id }) else { return }
            store.save(account, secret: secret)
        default:
            break
        }
    }
}

/// Tells the event thread to end; read from that thread, set on the main actor.
private final class MailPollFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = true

    var running: Bool {
        lock.lock()
        defer { lock.unlock() }
        return value
    }

    func stop() {
        lock.lock()
        value = false
        lock.unlock()
    }
}

/// Moves one event from the event thread to the main actor.
private final class MailEventBox: @unchecked Sendable {
    let event: [String: Any]
    init(_ event: [String: Any]) { self.event = event }
}
