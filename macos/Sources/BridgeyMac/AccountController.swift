import AppKit
import Combine
import Foundation
import LocalAuthentication

/*
 * Optional accounts and Continue with Tailscale on this Mac (docs/protocol.md "Accounts"). The shared code decides what
 * counts (AccountCore.swift); this puts its answers to work: stores them, changes the pairing records, sends, asks the person
 * and keeps the locked box at the service up to date. With no account and no Tailscale list it does nothing at all.
 */

/// What the account needs of the pairing coordinator.
@MainActor
protocol AccountHost: AnyObject {
    /// This Mac as it pairs; nil while the pairing file cannot be read.
    var accountMe: [String: Any]? { get }
    func accountSign(_ data: Data) -> String?
    /// Somebody controls this Mac now, and could press the buttons too.
    var accountControlled: Bool { get }
    var accountConnectReady: Bool { get }
    func accountTurnOnConnect()

    /// The device of a live session, with its pinned key. Never a server or a guest.
    func accountPeer(_ id: String) -> AccountPeer?
    func accountPath(_ id: String) -> AccountTailscale.Path?
    func accountName(_ id: String) -> String
    func accountSend(_ message: AccountMessage)
    /// Paired devices that may be offered the list, connected or not.
    func accountPaired() -> [AccountPaired]
    func accountTrustRecords() -> [MacTrustedDevice]
    /// Listed and trusted here, with no secret yet to find it away from home.
    func accountNeedsSecret(_ id: String) -> Bool
    func accountSetSecret(_ secret: Data, for id: String)
    /// Carries the plan out, removals first. False when a removal could not be written down.
    func accountApply(_ plan: AccountTrustPlan, waiting: [AccountPeer]) -> Bool
    /// The person said yes to a device paired with a code: it is no longer held back as a stranger's, and starts as a new
    /// device does.
    func accountWelcome(_ id: String)
    /// This Mac's features go out again.
    func accountShownChanged()

    func accountRefreshTailscale() async -> TailscaleSetupDisplay
    func accountOpenTailscale()
    func accountStart(_ invite: MeshInvite)
    func accountConfirm(_ token: String)
    func accountReject(_ token: String)
    func accountEndPairing()
    func accountHoldPairing(_ on: Bool)
    /// Not mine: forgotten, when it was paired only just now. A device paired before that stays as it was.
    func accountForget(_ id: String)
    /// A device of the same person on Tailscale that may be waiting to join.
    func accountLook(host: String, name: String)
    /// A device on the list, or waiting, at an address it may have.
    func accountDial(_ id: String, host: String)
    /// A waiting device that is connected on the local network: a second, short connection to a Tailscale address, which only
    /// proves who is there (`probed`). The first one goes on.
    func accountProbe(_ id: String, host: String)
}

@MainActor
final class AccountController: ObservableObject {
    @Published private(set) var status = AccountStatus()
    @Published private(set) var trust = AccountTrust()
    @Published private(set) var record: AccountRecord
    @Published private(set) var signedIn: Bool
    /// This Mac's own window, and the question on screen.
    @Published private(set) var step: AccountStep?
    @Published private(set) var ask: AccountAsk?
    /// Something is under way, and what stopped the last try: beside the form that is open.
    @Published private(set) var busy = false
    @Published var problem: AccountProblem?
    @Published private(set) var signInConfig = AccountSignInConfig()
    /// Listed with another key than the one confirmed here.
    @Published private(set) var differs: [AccountMember] = []
    /// The service has no box where there was one, or takes none from this Mac.
    @Published private(set) var boxGone = false
    @Published private(set) var boxRefused = false
    @Published private var invitedHere: Set<String> = []
    /// The notice about a replaced recovery key was closed; it is back the next time Bridgey starts, until the old key ends.
    @Published var keyNoticeClosed = false

    let store: AccountStore
    let core: AccountCore
    private let session: AccountSession?
    private weak var host: AccountHost?

    /// The list's settings, a device's own data or who is listed changed, also here. And this Mac has just joined.
    var onList: () -> Void = {}
    var onJoined: () -> Void = {}
    /// The shared code's last answer to `data`.
    private(set) var listData: [String: Any]?
    private var toldList: Data?
    /// This Mac joined to get its devices back, not as one more: an older Mac's own choices are its own.
    private(set) var restored = false
    /// Setup goes on once this Mac is on the list.
    var onRestored: (() -> Void)?

    private var mode = AccountMode.create
    private var password = ""
    private var work: Task<Void, Never>?
    // Joining.
    private var via = AccountVia.account
    private var requestID: String?
    private var approver: String?
    private var joinSent = false
    private var waiting: Task<Void, Never>?
    // Approving.
    private var approving = false
    private var asks: [AccountAsk] = []
    private var pending: (scope: AccountScope, id: String?, at: Date)?
    private var openRequest: (id: String, link: String)?
    private var seenRequest: String?
    // Restoring.
    private var typedKey = ""
    private var found: AccountBox?
    // The box.
    private var syncing = false
    private var syncAgain: DispatchWorkItem?
    private var syncNotBefore = Date.distantPast
    private var ticker: Timer?
    private var lastLook = Date.distantPast
    private var openedAt = Date.distantPast
    private var looks: [String: (tries: Int, next: Date)] = [:]
    private var vouching: Set<String> = []

    init(store: AccountStore = AccountStore(), services: AccountServices? = AccountServices.shared) {
        self.store = store
        core = AccountCore(store: store)
        session = services.map { AccountSession(services: $0, store: store) }
        record = store.record
        signedIn = session?.signedIn == true
        session?.onSignedOut = { [weak self] in self?.signedIn = false }
    }

    /// This build has the shared code.
    var available: Bool { AccountCore.available() }
    /// This build has the addresses of the account services: without them only Tailscale is offered.
    var hasServices: Bool { session != nil }
    var listed: Bool { status.state == .on }
    /// `account_draft1` in this Mac's features: only while it is on a list, joining or waiting.
    var shown: Bool { ![.off, .removed, .reset].contains(status.state) }
    /// What this Mac's features say about accounts; nil in a build without them, which leaves the key out.
    var advertised: Bool? { available ? shown : nil }
    /// The pairing on screen belongs to this Mac's joining or to an approval, so its own window shows it.
    var ownsPairing: Bool { approving || joining }
    private var joining: Bool {
        guard status.state == .joining, approver == nil else { return false }
        switch step {
        case .waiting, .code, .finishing: return true
        default: return false
        }
    }

    func attach(_ host: AccountHost) {
        self.host = host
        core.me = { [weak host] in host?.accountMe }
        core.sign = { [weak host] in host?.accountSign($0) }
        guard available, record.state != nil || signedIn else { return }
        take(core.run("status"))
        // A join does not outlive its window.
        if status.state == .joining { take(core.run("join.cancel")) }
        startTicking()
    }

    // MARK: Answers

    /// Puts an answer to work: trust first (removals before anything), then what to send, then what to show. Its state is on
    /// disk already.
    @discardableResult
    private func take(_ answer: AccountAnswer) -> AccountAnswer {
        guard answer.ok else { return answer }
        let wasShown = shown
        if let next = answer.status { status = next }
        if let next = answer.trust { apply(next) }
        for message in answer.send { host?.accountSend(message) }
        record = store.record
        if shown != wasShown { host?.accountShownChanged() }
        for item in answer.news { hear(item) }
        if status.state != .off { startTicking() }
        if status.write { syncSoon() }
        if readList() { onList() }
        return answer
    }

    /// Reads the settings and own data again. True when they, or who is listed, are not what was last told.
    private func readList() -> Bool {
        listData = nil
        if listed {
            let answer = core.run("data")
            guard answer.ok else { return false }
            listData = answer.json.filter { ["settings", "own", "pending"].contains($0.key) }
        }
        let now = try? JSONSerialization.data(withJSONObject: ["state": status.state.rawValue, "members": trust.members.map(\.id), "data": listData ?? [:]] as [String: Any],
                                              options: .sortedKeys)
        defer { toldList = now }
        return now != toldList
    }

    private func apply(_ next: AccountTrust) {
        trust = next
        guard let host else { return }
        let plan = AccountTrustPlan.make(next, records: host.accountTrustRecords(), done: Set(store.record.removals))
        if host.accountApply(plan, waiting: next.waiting), Set(store.record.removals) != plan.removals {
            store.update { $0.removals = plan.removals.sorted() }
        }
        if differs != plan.differs { differs = plan.differs }
        // Two listed devices that never met can still find each other: both work the same secret out of the list.
        for member in next.others where !plan.differs.contains(member) && host.accountNeedsSecret(member.id) {
            guard let text = core.run("pair.secret", ["deviceId": member.id]).json["pairSecret"] as? String,
                  let secret = Data(base64Encoded: text), secret.count == 32 else { continue }
            host.accountSetSecret(secret, for: member.id)
        }
        let listed = Set(next.members.map(\.id))
        if store.record.onlyHere.contains(where: listed.contains) { store.update { $0.onlyHere.removeAll(where: listed.contains) } }
        invitedHere.subtract(listed)
    }

    /// Signs and stores one op, puts its answer to work and says why it failed.
    private func perform(_ op: String, _ fields: [String: Any] = [:]) throws -> AccountAnswer {
        let answer = take(core.run(op, fields))
        guard answer.ok else { throw AccountProblem(core: answer.error) }
        return answer
    }

    private func hear(_ item: [String: Any]) {
        let id = (item["deviceId"] as? String)?.lowercased() ?? ""
        let elsewhere = jsonBool(item["here"]) == false
        switch item["what"] as? String {
        case "join_request": joinRequest(id, platform: item["platform"] as? String ?? "", via: AccountVia(rawValue: item["via"] as? String ?? "") ?? .account)
        case "invited":
            guard let peer = host?.accountPeer(id), let via = (item["via"] as? String).flatMap(AccountVia.init(rawValue:)) else { return }
            show(.invited(peer, name: host?.accountName(id) ?? "", via: via))
        case "joined": joined(onlyOne: item["scope"] as? String == "device", unchecked: jsonBool(item["waiting"]) == true)
        case "added" where elsewhere:
            let name = sanitizedPeerName(item["name"] as? String, fallback: "Bridgey device")
            let by = (item["by"] as? String).map { host?.accountName($0.lowercased()) ?? "" }
            notice(AccountNotice(id: item["entry"] as? String ?? UUID().uuidString, kind: .added, deviceID: id, name: name, by: by))
        case "recovery_changed":
            keyNoticeClosed = false
            guard let notice = status.notice else { return }
            BridgeyNotice.post(id: "bridgey.account.key", kind: BridgeyNotice.account, title: AccountText.keyReplaced(notice.name),
                               body: AccountText.keyEnds(notice.endsAt))
        default: break
        }
    }

    private func notice(_ notice: AccountNotice) {
        guard !store.record.notices.contains(where: { $0.id == notice.id }) else { return }
        store.update { $0.notices = Array(($0.notices + [notice]).suffix(20)) }
        record = store.record
        BridgeyNotice.post(id: "bridgey.account.\(notice.id.prefix(16))", kind: BridgeyNotice.account, title: AccountText.notice(notice), body: "")
    }

    func dismissNotice(_ id: String) {
        store.update { $0.notices.removeAll { $0.id == id } }
        record = store.record
    }

    // MARK: Asking for Touch ID or the password

    /// Right before each thing that changes who is trusted. False when the person said no.
    private func unlock(_ reason: String) async throws -> Bool {
        guard host?.accountControlled != true else { throw AccountProblem.controlled }
        let context = LAContext()
        var error: NSError?
        guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: &error) else { throw AccountProblem.noLock }
        return (try? await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)) == true
    }

    /// Runs one piece of work at a time; what stops it goes beside the open form, or in `failed` when given.
    private func start(_ failed: ((AccountProblem) -> Void)? = nil, _ body: @escaping @MainActor () async throws -> Void) {
        guard !busy else { return }
        busy = true
        problem = nil
        work = Task { [weak self] in
            var stopped: AccountProblem?
            do { try await body() } catch let known as AccountProblem {
                stopped = known
            } catch let fault as AccountFault {
                stopped = AccountProblem(fault)
            } catch is CancellationError {
            } catch { stopped = .other }
            guard let self else { return }
            self.busy = false
            self.signedIn = self.session?.signedIn == true
            self.record = self.store.record
            if let stopped { if let failed { failed(stopped) } else { self.problem = stopped } }
        }
    }

    private func fail(_ problem: AccountProblem) { step = .failed(problem) }

    // MARK: Signing in

    func open(_ mode: AccountMode) {
        self.mode = mode
        problem = nil
        step = .signIn(mode)
    }

    func loadConfig() {
        guard let session else { return }
        Task { signInConfig = await session.config() }
    }

    func submit(email: String, password: String, mode: AccountMode) {
        guard let session else { return }
        self.mode = mode
        let email = email.trimmingCharacters(in: .whitespacesAndNewlines)
        start { [self] in
            if mode == .create {
                try await session.sendCode(to: email)
                self.password = password
                step = .verify(email: email)
            } else {
                try await session.signIn(email: email, password: password)
                try await signedInNow()
            }
        }
    }

    func submitCode(_ code: String, email: String) {
        guard let session else { return }
        start { [self] in
            try await session.signIn(email: email, code: code, password: password)
            password = ""
            try await signedInNow()
        }
    }

    func resendCode(_ email: String) {
        guard let session else { return }
        start { try await session.sendCode(to: email) }
    }

    func resetPassword(_ email: String) {
        guard let session else { return }
        let email = email.trimmingCharacters(in: .whitespacesAndNewlines)
        start { [self] in
            try await session.resetPassword(email)
            step = .resetSent(email: email)
        }
    }

    func google(mode: AccountMode) {
        guard let session else { return }
        self.mode = mode
        start { [self] in
            try await session.signInWithGoogle()
            try await signedInNow()
        }
    }

    /// Google's page is still open in the browser: the person came back without it.
    func stopWaitingForBrowser() { work?.cancel() }

    /// Signed in: what the service has decides what comes next, never whether the person pressed Create or Sign In.
    private func signedInNow() async throws {
        guard let session else { return }
        signedIn = true
        record = store.record
        startTicking()
        let box: AccountBox?
        do { box = try await session.box() } catch AccountFault.noBox { box = nil }
        if listed {
            if let box {
                let answer = take(core.run("box.read", ["box": box.box, "revision": box.revision]))
                guard answer.ok else { return fail(AccountProblem(core: answer.error)) }
                keepRevision(box.revision)
                step = nil
            } else if status.recovery == "none" {
                // A list made with Tailscale gets an account: the same list, and a recovery key for it.
                guard try await unlock(AccountText.reasonKey) else { return }
                step = try perform("recovery.new", ["unlocked": true]).recoveryKey.map(AccountStep.key)
            } else {
                boxGone = true
                step = nil
            }
        } else if box == nil {
            // Setup restores, and never makes an account or a list for anyone.
            guard onRestored == nil else { return fail(.noBox) }
            step = try perform("start", ["via": "account"]).recoveryKey.map(AccountStep.key)
        } else {
            await joinAccount()
        }
    }

    /// Signed in, but not on the list yet: the window was closed half way.
    func resume() {
        start({ [weak self] in self?.fail($0) }) { [self] in try await signedInNow() }
    }

    // MARK: Tailscale

    func tailscale(mode: AccountMode) {
        self.mode = mode
        start { [self] in
            let found = await host?.accountRefreshTailscale() ?? TailscaleSetupDisplay(state: .unavailable)
            guard found.state == .running else {
                step = .tailscale(found)
                return
            }
            if mode == .create {
                _ = try perform("start", ["via": "tailscale"])
                offerPaired()
            } else {
                joinTailscale()
            }
        }
    }

    func openTailscale() { host?.accountOpenTailscale() }

    /// Back in Bridgey: whatever was missing may be there now.
    func becameActive() {
        if case .tailscale = step { tailscale(mode: mode) }
        wake(opened: true)
    }

    // MARK: The recovery key

    /// The last four characters show that it was written down.
    func keySaved(lastFour: String) -> Bool {
        guard case let .key(key) = step else { return false }
        let typed = lastFour.filter { !$0.isWhitespace && $0 != "-" }.uppercased()
        guard typed.count == 4, key.filter({ $0 != "-" }).uppercased().hasSuffix(typed) else { return false }
        take(core.run("recovery.saved"))
        syncSoon()
        offerPaired()
        return true
    }

    func askNewKey() {
        problem = nil
        step = .replaceKey
    }

    /// With the old key typed in, the old one stops at once; without it, in seven days.
    func newKey(old: String) {
        let old = old.trimmingCharacters(in: .whitespacesAndNewlines)
        start { [self] in
            if !old.isEmpty { _ = try perform("recovery.check", ["recoveryKey": old]) }
            guard try await unlock(AccountText.reasonKey) else { return }
            var fields: [String: Any] = ["unlocked": true]
            if !old.isEmpty { fields["oldKey"] = old }
            step = try perform("recovery.new", fields).recoveryKey.map(AccountStep.key)
        }
    }

    // MARK: Devices already paired

    /// Paired, but not on the list. Servers, guests and devices still held back are never among them.
    var unlisted: [AccountPaired] {
        guard listed, let host else { return [] }
        let there = Set(trust.members.map(\.id))
        return host.accountPaired().filter { !there.contains($0.id.lowercased()) }.map { device in
            var device = device
            device.onlyHere = record.onlyHere.contains(device.id)
            device.asked = invitedHere.contains(device.id)
            return device
        }
    }

    private func offerPaired() {
        let ready = unlisted.filter(\.connected)
        step = ready.isEmpty ? nil : .addPaired(ready)
        if step == nil { goOn() }
    }

    /// Setup hears it once.
    private func goOn() {
        guard listed, let next = onRestored else { return }
        onRestored = nil
        next()
    }

    /// Each one asks its own person before anything is signed.
    func addPaired(_ ids: [String]) {
        start { [self] in
            guard !ids.isEmpty else { return finish() }
            guard try await unlock(AccountText.reasonAdd) else { return }
            for device in unlisted where ids.contains(device.id) { try invite(device) }
            finish()
        }
    }

    func add(_ device: AccountPaired) {
        start { [self] in
            guard try await unlock(AccountText.reasonAdd) else { return }
            if device.onlyHere, let peer = host?.accountPeer(device.id) {
                // It was approved here with a code, for this Mac only: now for every device.
                let answer = take(core.run("approve", ["device": peer.json, "name": device.name, "platform": device.platform, "scope": "all",
                                                       "vouched": await vouched(peer, platform: device.platform), "restricted": false, "unlocked": true]))
                if answer.ok { return }
                guard answer.error == "unknown_device" else { throw AccountProblem(core: answer.error) }
            }
            try invite(device)
        }
    }

    private func invite(_ device: AccountPaired) throws {
        guard let peer = host?.accountPeer(device.id) else { throw AccountProblem.noAnswer }
        _ = try perform("invite.paired", ["device": peer.json, "name": device.name, "platform": device.platform, "restricted": false, "unlocked": true])
        invitedHere.insert(peer.id)
    }

    // MARK: Joining

    private func joinAccount() async {
        guard let session, let host else { return }
        guard host.accountConnectReady, let url = ConnectAnywhere.controlURL else { return fail(.needsConnect) }
        do {
            _ = try perform("join.start", ["via": "account"])
            // Without a name: the service passes the link on, and could read it.
            guard let invite = MeshInvites.make(controlURL: url, name: ""), let link = invite.link,
                  let offer = try perform("request.make", ["link": link]).json["offer"] as? String else { throw AccountProblem.other }
            let id = try await session.ask(offer)
            beginWaiting(.account)
            requestID = id
            host.accountStart(invite)
            waitForAnswer(until: invite.expiresAt)
        } catch AccountFault.noBox {
            fail(.noBox)
        } catch let fault as AccountFault {
            fail(AccountProblem(fault))
        } catch {
            fail(error as? AccountProblem ?? .other)
        }
    }

    private func joinTailscale() {
        guard (try? perform("join.start", ["via": "tailscale"])) != nil else { return fail(.other) }
        beginWaiting(.tailscale)
        waitForAnswer(until: Date().addingTimeInterval(600))
    }

    private func beginWaiting(_ via: AccountVia) {
        self.via = via
        (requestID, approver, joinSent) = (nil, nil, false)
        step = .waiting(via)
        host?.accountHoldPairing(true)
    }

    private func waitForAnswer(until end: Date) {
        waiting?.cancel()
        waiting = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 3_000_000_000)
                guard let self, !Task.isCancelled, case .waiting = self.step else { return }
                if Date() >= end { return self.stopJoining(self.via == .account ? .expired : .noAnswer) }
                guard let id = self.requestID, let session = self.session else { continue }
                do {
                    if try await session.request(id)?.state == "declined" { return self.stopJoining(.declined) }
                } catch AccountFault.notFound {
                    return self.stopJoining(.expired)
                } catch {}
            }
        }
    }

    /// Takes the request back and forgets the join; `problem` says why, unless the person did it.
    private func stopJoining(_ problem: AccountProblem?) {
        waiting?.cancel()
        if let requestID { Task { [session] in await session?.cancel(requestID) } }
        step = problem.map(AccountStep.failed)
        (requestID, approver, joinSent) = (nil, nil, false)
        later { host in
            host.accountEndPairing()
            host.accountHoldPairing(false)
        }
        if status.state == .joining { take(core.run("join.cancel")) }
    }

    /// Try Again on a failure: the same way as before.
    func retry() {
        problem = nil
        if signedIn, !listed {
            start({ [weak self] in self?.fail($0) }) { [self] in try await signedInNow() }
        } else if mode == .join, session == nil || via == .tailscale {
            tailscale(mode: .join)
        } else {
            step = .signIn(mode)
        }
    }

    func turnOnConnect() {
        host?.accountTurnOnConnect()
        // The core needs a moment to come up.
        start({ [weak self] in self?.fail($0) }) { [self] in
            try await Task.sleep(nanoseconds: 1_500_000_000)
            try await signedInNow()
        }
    }

    /// A pairing this Mac or a request started moved on. `flow` is the coordinator's.
    func pairingChanged(_ flow: PairingState) {
        if joining { return joiningChanged(flow) }
        guard approving else { return }
        switch flow {
        case let .verification(prompt): ask = prompt.localConfirmed ? .finishing(prompt.peerName) : .code(prompt)
        case let .paired(id, name):
            approving = false
            pending?.id = id.lowercased()
            ask = .finishing(name)
            later { $0.accountEndPairing() }
            // Its question comes with its first messages. Without one it stays a paired device like any other.
            DispatchQueue.main.asyncAfter(deadline: .now() + 30) { [weak self] in
                guard let self, self.pending?.id == id.lowercased() else { return }
                self.pending = nil
                self.endAsk()
            }
        case let .failed(reason, name, _):
            approving = false
            pending = nil
            ask = .failed(.pairing(reason.message(peerName: name)))
            later { $0.accountEndPairing() }
        default: break
        }
    }

    private func joiningChanged(_ flow: PairingState) {
        switch flow {
        case let .verification(prompt): step = prompt.localConfirmed ? .finishing(prompt.peerName) : .code(prompt)
        case let .paired(id, name):
            approver = id.lowercased()
            step = .finishing(name)
            waiting?.cancel()
            waiting = Task { [weak self] in
                // Its own person still has to choose, so this is as long as a code lasts.
                try? await Task.sleep(nanoseconds: 120_000_000_000)
                guard let self, !Task.isCancelled, case .finishing = self.step else { return }
                self.stopJoining(self.joinSent ? .noAnswer : .notListed(name))
            }
            later { host in
                host.accountEndPairing()
                host.accountHoldPairing(false)
            }
        case let .failed(reason, name, _): stopJoining(.pairing(reason.message(peerName: name)))
        default: break
        }
    }

    /// After the coordinator's own change is through.
    private func later(_ body: @escaping @MainActor (AccountHost) -> Void) {
        DispatchQueue.main.async { [weak self] in
            if let host = self?.host { body(host) }
        }
    }

    private func joined(onlyOne: Bool, unchecked: Bool) {
        waiting?.cancel()
        let first = approver
        let window = step != nil
        (requestID, approver, joinSent) = (nil, nil, false)
        if case .finishing = ask { endAsk() }
        // The person compared a code with it, or it was paired before: it is no stranger any more.
        if let first { host?.accountWelcome(first) }
        if unchecked {
            if window { step = .unchecked }
            return
        }
        if window { step = .done(onlyOne: onlyOne) }
        guard !onlyOne else { return }
        restored = mode == .join || onRestored != nil
        onJoined()
        syncSoon()
    }

    // MARK: Connections

    /// A device's features arrived on an authenticated session. `greet`: it shows accounts, for the first time on this
    /// session. `first`: nothing had arrived on it before.
    func peerReady(_ peer: AccountPeer, greet: Bool, first: Bool) {
        guard shown else { return }
        if status.state == .joining {
            guard greet, approver == peer.id else { return }
            // Asked once; on a new connection the shared code asks again by itself.
            take(core.run(joinSent ? "connected" : "join.paired", ["device": peer.json]))
            joinSent = true
        } else if listed, trust.waiting.contains(peer) {
            vouch(peer)
        } else if listed, greet || first && invitedHere.contains(peer.id) {
            // One that was invited shows nothing until its person says yes: the shared code sends the question again.
            take(core.run("connected", ["device": peer.json]))
        }
    }

    func receive(_ kind: String, _ plaintext: Data, from peer: AccountPeer) {
        guard available, AccountKinds.all.contains(kind), plaintext.count <= AccountKinds.maximumBytes, let text = String(data: plaintext, encoding: .utf8) else { return }
        let answer = take(core.run("receive", ["device": peer.json, "kind": kind, "plaintext": text]))
        switch (answer.ok ? "" : answer.error) {
        case "conflict": notice(AccountNotice(id: "conflict", kind: .conflict))
        case "newer": notice(AccountNotice(id: "newer", kind: .newer))
        default: break
        }
        if !answer.ok { BridgeyLog.pairing.notice("account message refused error=\(answer.error, privacy: .public)") }
    }

    /// Whether `account.*` from a held-back device is read at all: only from one this Mac is joining, approving or checking.
    func hears(_ id: String) -> Bool {
        let id = id.lowercased()
        return approver == id || pending?.id == id || trust.waiting.contains { $0.id == id } || trust.members.contains { $0.id == id }
            || asks.contains { if case let .join(peer, _, _, _) = $0 { peer.id == id } else { false } }
    }

    /// The person forgot a device here: the list must not bring it back.
    func forgot(_ id: String) {
        guard listed else { return }
        take(core.run("forget", ["deviceId": id]))
    }

    // MARK: Approving

    private func show(_ next: AccountAsk) {
        guard ask != next, !asks.contains(next) else { return }
        if ask == nil { ask = next } else { asks.append(next) }
    }

    private func endAsk() { ask = asks.isEmpty ? nil : asks.removeFirst() }

    private func joinRequest(_ id: String, platform: String, via: AccountVia) {
        guard let host, let peer = host.accountPeer(id) else { return }
        let name = host.accountName(id)
        if let pending, pending.id == id, Date().timeIntervalSince(pending.at) < 120 {
            let scope = pending.scope
            self.pending = nil
            ask = .finishing(name)
            approve(peer, name: name, platform: platform, via: via, scope: scope)
        } else {
            if case .finishing = ask { endAsk() }
            show(.join(peer, name: name, platform: platform, via: via))
        }
    }

    /// Codes Match in the approval window: the password first, then the code, then the signature.
    func approveCode(_ prompt: PairingPrompt, scope: AccountScope) {
        start({ [weak self] in self?.ask = .failed($0) }) { [self] in
            guard try await unlock(AccountText.reasonAdd) else { return }
            guard case let .code(shown) = ask, shown.token == prompt.token else { return }
            pending = (scope, nil, Date())
            host?.accountConfirm(prompt.token)
        }
    }

    /// Add in the window for a device paired a moment ago.
    func approveJoin(scope: AccountScope) {
        guard case let .join(peer, name, platform, via) = ask else { return }
        start({ [weak self] in self?.ask = .failed($0) }) { [self] in
            guard try await unlock(AccountText.reasonAdd) else { return }
            ask = .finishing(name)
            approve(peer, name: name, platform: platform, via: via, scope: scope)
        }
    }

    private func approve(_ peer: AccountPeer, name: String, platform: String, via: AccountVia, scope: AccountScope) {
        Task { [self] in
            var checked = false
            if scope == .all, via == .tailscale, let path = host?.accountPath(peer.id) {
                switch await AccountTailscale.ask(path, platform: platform) {
                case .samePerson: checked = true
                case .elsewhere: break
                case .refused:
                    ask = .failed(.tailscaleRefused(name))
                    return
                }
            }
            let answer = core.run("approve", ["device": peer.json, "name": name, "platform": platform, "scope": scope.rawValue, "vouched": checked,
                                              "restricted": host?.accountPeer(peer.id) != peer, "unlocked": true])
            // Before the answer goes out: what the new device sends back must not meet a closed door.
            if answer.ok { host?.accountWelcome(peer.id) }
            take(answer)
            guard answer.ok else {
                ask = .failed(AccountProblem(core: answer.error))
                return
            }
            store.update {
                $0.onlyHere.removeAll { $0 == peer.id }
                if scope == .device { $0.onlyHere.append(peer.id) }
            }
            record = store.record
            endAsk()
        }
    }

    private func vouched(_ peer: AccountPeer, platform: String) async -> Bool {
        guard status.via == ["tailscale"], let path = host?.accountPath(peer.id) else { return false }
        return await AccountTailscale.ask(path, platform: platform) == .samePerson
    }

    /// This computer asks its own Tailscale about a device that waits for that.
    private func vouch(_ peer: AccountPeer) {
        guard let path = host?.accountPath(peer.id) else { return }
        // Still the same connection afterwards, whose other end proved this very key.
        vouch(peer, path) { [weak self] in self?.host?.accountPeer(peer.id) == peer && self?.host?.accountPath(peer.id) == path }
    }

    /// A connection of `accountProbe` proved the key of a waiting device at the other end of `path`, and is over.
    func probed(_ peer: AccountPeer, _ path: AccountTailscale.Path) { vouch(peer, path) { true } }

    private func vouch(_ peer: AccountPeer, _ path: AccountTailscale.Path, still: @escaping @MainActor () -> Bool) {
        guard trust.waiting.contains(peer), TailnetStatus.isTailnet(path.remote), vouching.insert(peer.id).inserted else { return }
        Task { [self] in
            defer { vouching.remove(peer.id) }
            let platform = trust.waitingKinds[peer.id] ?? systems[path.remote] ?? ""
            guard await AccountTailscale.ask(path, platform: platform) == .samePerson, trust.waiting.contains(peer), still() else { return }
            take(core.run("vouched", ["device": peer.json]))
        }
    }

    /// People compared a code with this device, whatever for, and its pairing is about to be written down: an earlier removal
    /// on the list must not take it away again.
    func paired(_ peer: AccountPeer) {
        guard available, store.record.state != nil else { return }
        take(core.run("paired", ["device": peer.json]))
    }

    /// Not Me: nothing is signed, and the device is not trusted here either.
    func notMe() {
        guard let current = ask else { return }
        switch current {
        case let .request(id, _):
            Task { [session] in try? await session?.decline(id) }
            openRequest = nil
        case let .code(prompt):
            approving = false
            pending = nil
            host?.accountReject(prompt.token)
            later { $0.accountEndPairing() }
        case let .join(peer, _, _, _):
            // It hears the no before its connection closes, or it would go on waiting.
            take(core.run("decline", ["device": peer.json]))
            DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in self?.host?.accountForget(peer.id) }
        case let .invited(peer, _, via): take(core.run("invite.answer", ["device": peer.json, "yes": false, "via": via.rawValue]))
        case .finishing, .failed: break
        }
        endAsk()
    }

    /// Add: this Mac joins the list of a device it is paired with.
    func acceptInvitation() {
        guard case let .invited(peer, name, via) = ask else { return }
        (approver, joinSent) = (peer.id, true)
        let answer = take(core.run("invite.answer", ["device": peer.json, "yes": true, "via": via.rawValue]))
        ask = answer.ok ? .finishing(name) : .failed(AccountProblem(core: answer.error))
        DispatchQueue.main.asyncAfter(deadline: .now() + 60) { [weak self] in
            guard let self, self.approver == peer.id, self.status.state == .joining else { return }
            self.approver = nil
            self.take(self.core.run("join.cancel"))
            self.ask = .failed(.noAnswer)
        }
    }

    /// Continue on a request that came through the service: meet the device, then compare the codes.
    func meetRequest() {
        guard case let .request(id, platform) = ask, let open = openRequest, open.id == id, let session, let host else { return }
        guard host.accountConnectReady, let url = ConnectAnywhere.controlURL else {
            ask = .failed(.needsConnect)
            return
        }
        start({ [weak self] in
            self?.approving = false
            self?.ask = .failed($0)
        }) { [self] in
            guard case let .success(invite) = MeshInvites.read(open.link, controlURL: url), invite.platform == platform else { throw AccountProblem.expired }
            try await session.answer(id)
            openRequest = nil
            approving = true
            ask = .finishing(AccountText.kind(platform))
            host.accountStart(invite)
        }
    }

    /// The request is still at the service: it is asked again once this Mac can be reached.
    func turnOnConnectForRequest() {
        host?.accountTurnOnConnect()
        seenRequest = nil
        endAsk()
        DispatchQueue.main.asyncAfter(deadline: .now() + 2) { [weak self] in Task { await self?.lookForRequest() } }
    }

    func closeAsk() {
        if case .code = ask { return notMe() }
        if approving {
            approving = false
            pending = nil
            later { $0.accountEndPairing() }
        }
        endAsk()
    }

    // MARK: Looking for new devices

    /// The network came back, or (`opened`) the person opened Bridgey here, as a new device asks them to.
    func wake(opened: Bool = false) {
        guard available else { return }
        if opened { openedAt = Date() }
        guard status.state != .off || signedIn, Date().timeIntervalSince(lastLook) > 15 else { return }
        if opened { looks = [:] }
        tick()
        if opened, status.via.contains("tailscale") { Task { _ = await host?.accountRefreshTailscale() } }
    }

    private func startTicking() {
        guard ticker == nil else { return }
        let timer = Timer(timeInterval: 300, repeats: true) { [weak self] _ in MainActor.assumeIsolated { self?.tick() } }
        timer.tolerance = 30
        RunLoop.main.add(timer, forMode: .common)
        ticker = timer
    }

    private func tick() {
        lastLook = Date()
        // Also what lets an older recovery key end after its seven days.
        if status.state != .off { take(core.run("status")) }
        guard signedIn, listed else { return }
        Task {
            await sync()
            await lookForRequest()
        }
    }

    private func lookForRequest() async {
        guard let session, listed, let request = try? await session.waitingRequest(), request.id != seenRequest else { return }
        let answer = core.run("request.read", ["offer": request.offer])
        guard answer.ok, let link = answer.json["link"] as? String, let platform = answer.json["platform"] as? String else { return }
        seenRequest = request.id
        openRequest = (request.id, link)
        show(.request(id: request.id, platform: platform))
    }

    /// What kind of device Tailscale says is at an address, from the last look around.
    private var systems: [String: String] = [:]

    /// The devices on Tailscale that answered on Bridgey's port and are not known here, once a minute.
    func tailnetSeen(_ peers: [TailnetPeerInfo]) {
        guard listed || status.state == .waiting else { return }
        systems = Dictionary(peers.flatMap { peer in peer.ips.map { ($0, AccountTailscale.platform(peer.os)) } }, uniquingKeysWith: { first, _ in first })
        guard let host else { return }
        // Connected, and still not checked: its Tailscale may only have come up now.
        if listed { trust.waiting.filter { host.accountPeer($0.id) == $0 }.forEach(vouch) }
        let absent = (trust.others.map(\.id) + trust.waiting.map(\.id)).filter { host.accountPeer($0) == nil }
        let addresses = peers.compactMap(\.address)
        for id in absent { addresses.forEach { host.accountDial(id, host: $0) } }
        // The local network says nothing about whose device it is, so one that is connected there is met on Tailscale too.
        if listed {
            let local = trust.waiting.filter { peer in
                host.accountPeer(peer.id) == peer && host.accountPath(peer.id).map { TailnetStatus.isTailnet($0.remote) } != true
            }
            for peer in local { addresses.forEach { host.accountProbe(peer.id, host: $0) } }
        }
        // A new device waits to be found, and asks its person to open Bridgey here. One that is not joining would show that
        // this Mac wants to pair, so nothing is dialled at other times, and one that says no is asked less and less.
        guard listed, status.via.contains("tailscale"), Date().timeIntervalSince(openedAt) < 600, ask == nil, !busy else { return }
        for peer in peers {
            guard let address = peer.address, let local = Self.ownAddress(like: address) else { continue }
            let last = looks[address]
            guard Date() >= last?.next ?? .distantPast else { continue }
            let tries = (last?.tries ?? 0) + 1
            looks[address] = (tries, Date().addingTimeInterval(min(3_600, 55 * pow(2, Double(tries - 1)))))
            Task { [self] in
                let path = AccountTailscale.Path(remote: address, port: Int(BonjourDiscovery.defaultPort), local: local)
                guard await AccountTailscale.ask(path, platform: AccountTailscale.platform(peer.os)) == .samePerson, ask == nil else { return }
                host.accountLook(host: address, name: peer.name)
            }
        }
    }

    /// The device this Mac looked for shows a code: the approval window has it now.
    func lookAnswered(_ address: String?) {
        if let address { looks[address] = nil }
        approving = true
    }

    private static func ownAddress(like address: String) -> String? {
        localInterfaceNames().keys.first { TailnetStatus.isTailnet($0) && $0.contains(":") == address.contains(":") }
    }

    // MARK: Removing and leaving

    func remove(_ id: String) {
        start { [self] in
            guard try await unlock(AccountText.reasonRemove) else { return }
            _ = try perform("remove", ["deviceId": id, "unlocked": true])
        }
    }

    /// Off the list: signed for the others when it can be, then forgotten here. Devices paired with a code stay paired.
    func leave() {
        start { [self] in
            if status.state != .off {
                let answer = core.run("leave")
                guard answer.ok else { throw AccountProblem(core: answer.error) }
                answer.send.forEach { host?.accountSend($0) }
                // The goodbye goes out before the connections of devices only the list knew are closed.
                try? await Task.sleep(nanoseconds: 1_000_000_000)
                take(AccountAnswer(json: answer.json.filter { $0.key != "send" }))
            }
            await session?.signOut()
            store.update {
                $0.onlyHere = []
                $0.notices = []
            }
            (boxGone, boxRefused) = (false, false)
        }
    }

    /// Ends the sign-in on this Mac. The list and the pairings stay, and changes come from the other devices.
    func signOut() {
        start { [self] in
            await session?.signOut()
            (boxGone, boxRefused) = (false, false)
            if case .failed = step { step = nil }
        }
    }

    func askDeleteAccount() {
        problem = nil
        if record.google, let session { NSWorkspace.shared.open(session.services.deletePage) } else { step = .deleteAccount }
    }

    func deleteAccount(password: String) {
        guard let session else { return }
        start { [self] in
            try await session.deleteAccount(password: password)
            step = nil
        }
    }

    // MARK: Restoring with the recovery key

    func useRecoveryKey() {
        let wasJoining = status.state == .joining
        if wasJoining { stopJoining(nil) }
        problem = nil
        step = .enterKey
    }

    func submitKey(_ text: String) {
        guard let session else { return }
        start { [self] in
            _ = try perform("recovery.check", ["recoveryKey": text])
            typedKey = text
            found = nil
            if listed {
                // The service takes nothing from this Mac any more: a clean list from what it holds itself.
                let answer = try perform("restore", ["recoveryKey": text, "clean": true])
                step = .review(AccountReview(devices: answer.devices.map(\.name), lastChange: answer.lastChange, clean: true))
                return
            }
            guard let box = try await session.box() else { throw AccountProblem.other }
            let answer = core.run("restore", ["recoveryKey": text, "box": box.box, "revision": box.revision])
            if answer.ok {
                found = box
                step = .review(AccountReview(devices: answer.devices.map(\.name), lastChange: answer.lastChange))
                return
            }
            guard ["wrong_key", "cannot_open"].contains(answer.error) else { throw AccountProblem(core: answer.error) }
            // Somebody may have replaced the box: an older copy that this key opens can still start a clean list.
            for revision in try await session.versions() where revision != box.revision {
                guard let old = try await session.version(revision) else { continue }
                let answer = core.run("restore", ["recoveryKey": text, "box": old.box, "clean": true])
                guard answer.ok else { continue }
                found = old
                step = .review(AccountReview(devices: answer.devices.map(\.name), lastChange: answer.lastChange, clean: true))
                return
            }
            throw AccountProblem.wrongKey
        }
    }

    func acceptReview(_ review: AccountReview) {
        guard let session else { return }
        start { [self] in
            guard try await unlock(AccountText.reasonRestore) else { return }
            if review.clean { try await startClean(session) } else { try await restore(review, session) }
            // Another question about the same key: it is still needed for the answer.
            if case .review = step { return }
            typedKey = ""
            found = nil
        }
    }

    private func restore(_ review: AccountReview, _ session: AccountSession) async throws {
        guard let found else { throw AccountProblem.other }
        let answer = core.draft("restore", ["recoveryKey": typedKey, "box": found.box, "revision": found.revision, "accept": true, "unlocked": true])
        if answer.error == "remove_first", !answer.ok {
            // The list has this Mac with the identity it had before, and only a listed device can take that off.
            var clean = review
            clean.clean = true
            step = .review(clean)
            return
        }
        guard answer.ok else { throw AccountProblem(core: answer.error) }
        do {
            guard let write = answer.write else { throw AccountFault.other }
            let revision = try await session.put(write)
            guard core.finish(answer, keep: true) else { throw AccountProblem.notSaved }
            take(answer)
            wrote(revision)
        } catch {
            // Everything in the answer goes, its state too. The next try reads the box again.
            _ = core.finish(answer, keep: false)
            if error as? AccountFault == .changed {
                self.found = nil
                step = .enterKey
            }
            throw error
        }
        joined(onlyOne: false, unchecked: false)
    }

    private func startClean(_ session: AccountSession) async throws {
        // Closing the window must not stop it half way: once the service has deleted the old box, this Mac holds the list.
        work = nil
        var fields: [String: Any] = ["recoveryKey": typedKey, "clean": true, "accept": true, "unlocked": true]
        if let found { fields["box"] = found.box }
        let answer = core.draft("restore", fields)
        guard answer.ok, let key = answer.recoveryKey else {
            _ = core.finish(answer, keep: false)
            throw AccountProblem(core: answer.error)
        }
        // The service lets only the devices of the old list write, so what it has goes first.
        do { try await session.startFresh() } catch {
            _ = core.finish(answer, keep: false)
            throw error
        }
        // From here on this Mac holds the only copy: it is kept, whether or not the write below gets through.
        guard core.finish(answer, keep: true) else { throw AccountProblem.notSaved }
        store.update { $0.revision = nil }
        (boxGone, boxRefused) = (false, false)
        take(answer)
        step = .key(key)
        if let write = answer.write, let revision = try? await session.put(write) { wrote(revision) }
        restored = true
        onJoined()
    }

    // MARK: The box

    private func keepRevision(_ revision: String) {
        store.update { $0.revision = revision }
        record = store.record
    }

    private func wrote(_ revision: String) {
        take(core.run("box.wrote", ["revision": revision]))
        keepRevision(revision)
    }

    /// Changes close together go out as one write.
    private func syncSoon() {
        guard signedIn, listed else { return }
        syncAgain?.cancel()
        let next = DispatchWorkItem { [weak self] in Task { await self?.sync() } }
        syncAgain = next
        DispatchQueue.main.asyncAfter(deadline: .now() + 4, execute: next)
    }

    /// Reads what others wrote, then writes when this Mac has more.
    private func sync() async {
        guard let session, signedIn, listed, !syncing, !core.held, !boxGone, !boxRefused, Date() >= syncNotBefore else { return }
        // The first box waits until the recovery key that opens it has been saved.
        if store.record.revision == nil, status.recovery == "unsaved" { return }
        syncing = true
        defer { syncing = false }
        do {
            for _ in 0..<4 {
                do {
                    if let box = try await session.box(unless: store.record.revision) {
                        let answer = take(core.run("box.read", ["box": box.box, "revision": box.revision]))
                        guard answer.ok else { return BridgeyLog.pairing.notice("account box refused error=\(answer.error, privacy: .public)") }
                        keepRevision(box.revision)
                        if jsonBool(answer.json["rolledBack"]) == true { wentBack() }
                    }
                } catch AccountFault.noBox {
                    // There was one: somebody deleted it, and only the person says whether to make another.
                    if store.record.revision != nil {
                        boxGone = true
                        return
                    }
                }
                guard status.write, listed, let write = take(core.run("box.write")).write else { return }
                do { return wrote(try await session.put(write)) } catch AccountFault.changed { continue }
            }
        } catch AccountFault.notWriter {
            boxRefused = true
        } catch let AccountFault.slowDown(seconds) {
            syncNotBefore = Date().addingTimeInterval(seconds)
        } catch {}
    }

    private func wentBack() {
        let now = Int64(Date().timeIntervalSince1970 * 1_000)
        let again = store.record.wentBackAt.map { now - $0 < 86_400_000 } ?? false
        store.update { $0.wentBackAt = now }
        if again { notice(AccountNotice(id: "back.\(now)", kind: .wentBack)) }
    }

    /// The person said to make a new box where the service has none.
    func makeNewBox() {
        guard take(core.run("box.gone")).ok else { return }
        store.update { $0.revision = nil }
        boxGone = false
        syncSoon()
    }

    // MARK: Save a Copy

    /// Everything about the person, from this Mac and both services, as one readable file. No keys.
    func copy() async throws -> Data {
        var out: [String: Any] = ["bridgey": try perform("export").json["copy"] ?? NSNull()]
        if signedIn, let session {
            do {
                let copies = try await session.copies()
                out["account"] = copies.account
                out["service"] = copies.box
            } catch let fault as AccountFault { throw AccountProblem(fault) }
        }
        return try JSONSerialization.data(withJSONObject: out, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes])
    }

    func saveCopy() {
        start { [self] in
            let data = try await copy()
            let panel = NSSavePanel()
            panel.nameFieldStringValue = "Bridgey.json"
            guard panel.runModal() == .OK, let url = panel.url else { return }
            do { try data.write(to: url, options: .atomic) } catch { throw AccountProblem.notSaved }
        }
    }

    // MARK: Settings and own data (AccountSettings.swift)

    /// Just joined, and the others' settings are still on their way.
    var settingsPending: Bool { jsonBool(listData?["pending"]) == true }

    /// What the device kept for itself, as the list has it.
    func own(_ id: String) -> [String: Any]? { (listData?["own"] as? [String: Any])?[id] as? [String: Any] }

    func put(settings values: [String: Any]) {
        guard listed, !values.isEmpty else { return }
        take(core.run("settings.put", ["values": values]))
    }

    @discardableResult
    func put(own data: [String: Any]) -> Bool { listed && take(core.run("own.put", ["data": data])).ok }

    // MARK: The window

    /// Done, Cancel or the window's close button.
    func finish() {
        work?.cancel()
        password = ""
        typedKey = ""
        found = nil
        problem = nil
        switch step {
        case .waiting, .code, .finishing: stopJoining(nil)
        default: step = nil
        }
        goOn()
    }

    func confirmCode(_ prompt: PairingPrompt) { host?.accountConfirm(prompt.token) }

    /// Cancel under the code: the other device hears that the codes were not confirmed here.
    func rejectCode(_ prompt: PairingPrompt) {
        host?.accountReject(prompt.token)
        stopJoining(nil)
    }
}
