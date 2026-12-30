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
    /// The last word for this device is on its way: the connection closes behind it, and nothing more is read.
    func accountPart(_ id: String)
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
    /// The person picked a device on Tailscale: pairs with it as any other.
    func accountPair(host: String, name: String)
    /// Settings > Devices > Account.
    func accountShowList()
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
    /// The service has no box where there was one, takes none from this Mac, or wants the person to sign in again first.
    @Published private(set) var boxGone = false
    @Published private(set) var boxRefused = false
    @Published private(set) var boxWaits = false
    /// The account still has the box of the list this Mac left by starting again: the call that deletes it, on a yes.
    @Published private(set) var earlier: AccountCall?
    /// A box somebody deleted, until the person has said whether to put it back.
    @Published private(set) var deleted: AccountDeletedBox?
    /// A device of this list started another one and asks. It waits in Settings until the person opens it.
    @Published private(set) var invitation: AccountAsk?
    /// The person's own devices on Tailscale that run Bridgey and are not paired.
    @Published private(set) var near: [AccountNear] = []
    @Published private var invitedHere: Set<String> = []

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
    private var owners: [String: (mine: Bool, at: Date)] = [:]
    private var looking = false
    private var vouching: Set<String> = []
    /// What goes on once the person has signed in again, or has saved the recovery key.
    private var afterSignIn: (@MainActor () async throws -> Void)?
    private var afterKey: (@MainActor () -> Void)?
    /// The person started the list again since Bridgey opened, so the earlier list's box goes without another question.
    private var startedHere = false
    private var toldDeleted: String?

    init(store: AccountStore = AccountStore(), services: AccountServices? = AccountServices.shared, http: AccountHTTP = AccountHTTP()) {
        self.store = store
        core = AccountCore(store: store)
        session = services.map { AccountSession(services: $0, store: store, http: http) }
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
        return ownWait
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

    /// Puts an answer to work: trust first (removals before anything), then what to send, then what to show. Only the last word
    /// for a device whose connection this ends goes out before that. The state is on disk already.
    @discardableResult
    private func take(_ answer: AccountAnswer) -> AccountAnswer {
        guard answer.ok else { return answer }
        let wasShown = shown
        if let next = answer.status { status = next }
        var send = answer.send
        if let next = answer.trust {
            let records = host?.accountTrustRecords() ?? []
            let plan = AccountTrustPlan.make(next, records: records, done: Set(store.record.removals))
            let last = send.filter { plan.ends($0.to, next, records: records) }
            last.forEach { host?.accountSend($0) }
            Set(last.map(\.to)).forEach { host?.accountPart($0) }
            send.removeAll { last.contains($0) }
            apply(next, plan)
        }
        send.forEach { host?.accountSend($0) }
        record = store.record
        if !listed, invitation != nil { invitation = nil }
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

    private func apply(_ next: AccountTrust, _ plan: AccountTrustPlan) {
        trust = next
        guard let host else { return }
        if host.accountApply(plan, waiting: next.waiting.map(\.peer)), Set(store.record.removals) != plan.removals {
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
            let name = host?.accountName(id) ?? ""
            guard jsonBool(item["again"]) == true else { return show(.invited(peer, name: name, via: via)) }
            let question = AccountAsk.again(peer, name: name, via: via)
            guard invitation != question else { return }
            invitation = question
            post("bridgey.account.again", AccountText.again(name), AccountText.onlyYou)
        case "joined": joined(onlyOne: item["scope"] as? String == "device", unchecked: jsonBool(item["waiting"]) == true, back: jsonBool(item["again"]) == true)
        case "declined":
            invitedHere.remove(id)
            if approver == id { gaveUp(.declined) }
        case "expired": gaveUp(.expired)
        case "added" where elsewhere:
            let name = sanitizedPeerName(item["name"] as? String, fallback: "Bridgey device")
            let by = (item["by"] as? String).map { host?.accountName($0.lowercased()) ?? "" }
            notice(AccountNotice(id: item["entry"] as? String ?? UUID().uuidString, kind: .added, deviceID: id, name: name, by: by))
        case "same_id":
            post("bridgey.account.same.\(item["entry"] as? String ?? id)", AccountText.double(sanitizedPeerName(item["name"] as? String, fallback: "Bridgey device"), by: item["byName"] as? String), "")
        case "removed" where jsonBool(item["left"]) == true:
            // What it had added stays, because the first phone usually added everything. The person says whether that is right.
            let name = sanitizedPeerName(item["name"] as? String, fallback: "Bridgey device")
            for other in (item["brought"] as? [Any] ?? []).compactMap({ AccountNamed($0) }) {
                notice(AccountNotice(id: "left.\(item["entry"] as? String ?? id).\(other.deviceID)", kind: .left, deviceID: other.deviceID, name: other.name, by: name))
            }
        case "restarted":
            let by = (item["by"] as? String).map { host?.accountName($0.lowercased()) ?? "" }
            notice(AccountNotice(id: "restarted.\(UUID().uuidString)", kind: .restarted, by: by))
        default: break
        }
    }

    /// The other side said no, or ten minutes went by.
    private func gaveUp(_ problem: AccountProblem) {
        if ownWait { return stopJoining(problem) }
        guard approver != nil else { return }
        (approver, joinSent) = (nil, false)
        ask = .failed(problem)
    }

    /// This Mac's own window waits for another device.
    private var ownWait: Bool {
        switch step {
        case .waiting, .code, .finishing: true
        default: false
        }
    }

    /// What a device is called here, also one that is off the list and still paired.
    func name(of id: String) -> String? {
        trust.members.first { $0.id == id }?.name ?? host?.accountTrustRecords().first { $0.id.lowercased() == id }?.name
    }

    private func notice(_ notice: AccountNotice) {
        guard !store.record.notices.contains(where: { $0.id == notice.id }) else { return }
        store.update { $0.notices = Array(($0.notices + [notice]).suffix(20)) }
        record = store.record
        post("bridgey.account.\(notice.id)", AccountText.notice(notice), "")
    }

    func dismissNotice(_ id: String) {
        store.update { $0.notices.removeAll { $0.id == id } }
        record = store.record
    }

    // MARK: Asking for Touch ID or the password

    /// Right before each thing that changes who is trusted. False when the person said no.
    private func unlock(_ reason: String) async throws -> Bool {
        guard host?.accountControlled != true else { throw AccountProblem.controlled }
        return try await askLock(reason)
    }

    /// A notification that opens Settings > Devices > Account.
    var post: (_ id: String, _ title: String, _ body: String) -> Void = { BridgeyNotice.post(id: $0, kind: BridgeyNotice.account, title: $1, body: $2) }

    /// Tests answer for the person.
    var askLock: @MainActor (String) async throws -> Bool = { reason in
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

    // MARK: Signing in again

    /// Runs `body`, after the password or Google once more where the service wants that. `within`: known to be needed then, so
    /// it is asked before anything is changed.
    private func confirmed(within seconds: TimeInterval? = nil, _ body: @escaping @MainActor () async throws -> Void) async throws {
        do {
            if let seconds, session?.signedIn(within: seconds) != true { throw AccountFault.signInAgain }
            try await body()
        } catch AccountFault.signInAgain {
            guard signedIn else { throw AccountFault.signedOut }
            afterSignIn = body
            step = .signInAgain
        }
    }

    /// A little under what the service allows, so that the call still arrives in time.
    private static let tenMinutes: TimeInterval = 480, hour: TimeInterval = 3_300

    /// Without a password: with Google, in the browser.
    func signInAgain(password: String?) {
        guard let session else { return }
        start { [self] in
            try await session.signInAgain(password: password)
            try await afterSignIn?()
            afterSignIn = nil
            if step == .signInAgain { step = nil }
        }
    }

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
        (boxGone, boxRefused, boxWaits, earlier) = (false, false, false, nil)
        let box: AccountBox?
        do { box = try await session.box() } catch AccountFault.noBox { box = nil }
        if listed, status.startedAgain && status.recovery == "unsaved" || box == nil && status.recovery != "none" {
            // The new key comes first, or the first box was never made, or somebody deleted it.
            step = nil
            await sync()
        } else if listed {
            if let box {
                let answer = take(core.run("box.read", box.fields))
                if answer.ok, jsonBool(answer.json["earlier"]) == true {
                    step = nil
                    return await syncNow()
                }
                if Self.lost(answer), try await lookForDeleted() {
                    step = nil
                    return
                }
                guard answer.ok else { return fail(AccountProblem(core: answer.error)) }
                keepRevision(box.revision)
                step = nil
            } else if trust.others.isEmpty, !trust.waiting.contains(where: { $0.why == .check }) {
                try await newList()
            } else {
                // A list made with Tailscale gets an account, and with it a recovery key: every other device is asked.
                step = .newList(first: true)
            }
        } else if box == nil {
            // Setup restores, and never makes an account or a list for anyone.
            guard onRestored == nil else { return fail(.noBox) }
            store.update { $0.revision = nil }
            show(key: try perform("start", ["via": "account"]).recoveryKey)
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

    private func show(key: String?) {
        guard let key else { return }
        // It is on screen now. The reminder starts a day later, if nobody saved it.
        store.update { $0.remindedAt = Self.now }
        step = .key(key)
    }

    private static var now: Int64 { Int64(Date().timeIntervalSince1970 * 1_000) }

    /// The key again, until it was saved: the shared code keeps it for that long.
    func showKey() { showKey(then: nil) }

    private func showKey(then next: (@MainActor () -> Void)?) {
        start { [self] in
            guard try await unlock(AccountText.reasonShowKey) else { return }
            show(key: try perform("recovery.show", ["unlocked": true]).recoveryKey)
            afterKey = next
        }
    }

    /// No other device comes before the recovery key is saved. True: the key is shown first, and `next` goes on after it.
    private func keyFirst(_ next: @escaping @MainActor () -> Void) -> Bool {
        guard status.recovery == "unsaved" else { return false }
        showKey(then: next)
        return true
    }

    /// Once a day while the key has not been saved.
    private func remind() {
        guard status.recovery == "unsaved" else { return }
        if case .key = step { return }
        guard Self.now - (store.record.remindedAt ?? 0) >= 86_400_000 else { return }
        store.update { $0.remindedAt = Self.now }
        post("bridgey.account.key", AccountText.saveKey, "")
    }

    /// The last four characters show that it was written down.
    func keySaved(lastFour: String) -> Bool {
        guard case let .key(key) = step else { return false }
        let typed = lastFour.filter { !$0.isWhitespace && $0 != "-" }.uppercased()
        guard typed.count == 4, key.filter({ $0 != "-" }).uppercased().hasSuffix(typed) else { return false }
        let answer = take(core.run("recovery.saved"))
        guard answer.ok else {
            problem = AccountProblem(core: answer.error)
            return true
        }
        Task { await syncNow() }
        if let next = afterKey {
            afterKey = nil
            step = nil
            next()
        } else {
            offerPaired()
        }
        return true
    }

    func askNewKey() {
        problem = nil
        step = .replaceKey
    }

    /// With the present key nobody is asked anything.
    func newKey(old: String) {
        let old = old.trimmingCharacters(in: .whitespacesAndNewlines)
        start { [self] in
            _ = try perform("recovery.check", ["recoveryKey": old])
            guard try await unlock(AccountText.reasonKey) else { return }
            show(key: try perform("recovery.new", ["unlocked": true, "oldKey": old]).recoveryKey)
        }
    }

    /// Without the present key, or without one so far, the list starts again.
    func askNewList() {
        problem = nil
        step = .newList(first: false)
    }

    func startNewList() { start { [self] in try await newList() } }

    /// Nobody can tell this Mac from a stolen one without the key, so it starts a list of its own and the other devices ask
    /// their person. The box in the account stays until the new key is saved: until then nothing is lost.
    private func newList() async throws {
        guard signedIn else { throw AccountProblem.signInFirst }
        // The new list's first box needs it, so it is asked before anything changes.
        try await confirmed(within: Self.hour) { [self] in
            guard try await unlock(AccountText.reasonKey) else { return }
            // Without it nothing goes to the account before the key is saved.
            let before = store.record.revision
            store.update { $0.revision = nil }
            do { show(key: try perform("recovery.new", ["unlocked": true]).recoveryKey) } catch {
                store.update { $0.revision = before }
                throw error
            }
            forgetBox()
            startedHere = true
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
        if !ids.isEmpty, keyFirst({ [weak self] in self?.addPaired(ids) }) { return }
        start { [self] in
            guard !ids.isEmpty else { return finish() }
            guard try await unlock(AccountText.reasonAdd) else { return }
            for device in unlisted where ids.contains(device.id) { try invite(device) }
            finish()
        }
    }

    func add(_ device: AccountPaired) {
        if keyFirst({ [weak self] in self?.add(device) }) { return }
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
        // The service takes a request only from somebody who signed in within the hour.
        func again() {
            afterSignIn = { [weak self] in await self?.joinAccount() }
            step = .signInAgain
        }
        guard session.signedIn(within: Self.hour) else { return again() }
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
        } catch AccountFault.signInAgain {
            take(core.run("join.cancel"))
            again()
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

    /// `back`: it had come off, and a list started again names it.
    private func joined(onlyOne: Bool, unchecked: Bool, back: Bool = false) {
        waiting?.cancel()
        let first = approver
        let window = step != nil
        (requestID, approver, joinSent) = (nil, nil, false)
        if case .finishing = ask { endAsk() }
        // Whatever this Mac knew of a box was another list's.
        store.update {
            $0.revision = nil
        }
        forgetBox()
        invitation = nil
        // The person compared a code with it, or it was paired before: it is no stranger any more.
        if let first { host?.accountWelcome(first) }
        if unchecked {
            if window { step = .unchecked }
            return
        }
        if window { step = .done(onlyOne: onlyOne) }
        guard !onlyOne else { return }
        restored = back || mode == .join || onRestored != nil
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
        } else if listed, trust.waits(peer, .check) {
            vouch(peer)
        } else if greet || first {
            // Also for one that shows nothing: it was invited, it came off the list and has to hear that, or it may come back to
            // one started again. The shared code knows which, and says nothing to any other.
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
        return approver == id || pending?.id == id || trust.knows(id)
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
        if scope == .all, keyFirst({ [weak self] in self?.approveCode(prompt, scope: scope) }) { return }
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
        if scope == .all, keyFirst({ [weak self] in self?.approveJoin(scope: scope) }) { return }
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
        guard trust.waits(peer, .check), TailnetStatus.isTailnet(path.remote), vouching.insert(peer.id).inserted else { return }
        Task { [self] in
            defer { vouching.remove(peer.id) }
            let platform = trust.waiting.first { $0.peer == peer }?.platform ?? ""
            guard await AccountTailscale.ask(path, platform: platform) == .samePerson, trust.waits(peer, .check), still() else { return }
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
            if let call = signedCall("POST", "/v1/approvals/\(id)/decline") { Task { [session] in try? await session?.settle(call) } }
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
        case let .invited(peer, _, _), let .again(peer, _, _):
            if case .again = current { invitation = nil }
            take(core.run("invite.answer", ["device": peer.json, "yes": false]))
            Task { await syncNow() }
        case .deleted, .finishing, .failed: break
        }
        endAsk()
    }

    /// The person opens the question of a device that started again.
    func openInvitation() { if let invitation { show(invitation) } }

    /// Add or Join: this Mac joins the list of a device it is paired with, and leaves the one it is on.
    func acceptInvitation() {
        let peer: AccountPeer, name: String, again: Bool
        switch ask {
        case let .invited(from, called, _): (peer, name, again) = (from, called, false)
        case let .again(from, called, _): (peer, name, again) = (from, called, true)
        default: return
        }
        (approver, joinSent) = (peer.id, true)
        if again { invitation = nil }
        let answer = take(core.run("invite.answer", ["device": peer.json, "yes": true]))
        guard answer.ok else {
            (approver, joinSent) = (nil, false)
            ask = .failed(AccountProblem(core: answer.error))
            return
        }
        ask = .finishing(name)
        // It has left its list already, so it goes on asking until the shared code gives up after ten minutes.
        guard !again else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 60) { [weak self] in
            guard let self, self.approver == peer.id, self.status.state == .joining else { return }
            self.approver = nil
            self.take(self.core.run("join.cancel"))
            self.ask = .failed(.noAnswer)
        }
    }

    /// The person picked their device on Tailscale: the two pair with a code, and the approval window shows it.
    func meet(_ device: AccountNear) {
        guard ask == nil, !busy else { return }
        if keyFirst({ [weak self] in self?.meet(device) }) { return }
        approving = true
        ask = .finishing(device.name)
        host?.accountPair(host: device.address, name: device.name)
    }

    /// Continue on a request that came through the service: meet the device, then compare the codes.
    func meetRequest() {
        guard case let .request(id, platform) = ask, let open = openRequest, open.id == id, let session, let host else { return }
        guard host.accountConnectReady, let url = ConnectAnywhere.controlURL else {
            ask = .failed(.needsConnect)
            return
        }
        if keyFirst({ [weak self] in self?.meetRequest() }) { return }
        start({ [weak self] in
            self?.approving = false
            self?.ask = .failed($0)
        }) { [self] in
            guard case let .success(invite) = MeshInvites.read(open.link, controlURL: url), invite.platform == platform else { throw AccountProblem.expired }
            guard let call = signedCall("POST", "/v1/approvals/\(id)/answer", body: AccountSession.reply) else { throw AccountProblem.other }
            try await session.settle(call)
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
        guard status.state != .off || signedIn, Date().timeIntervalSince(lastLook) > 15 else { return }
        if opened { owners = [:] }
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
        // Also what ends a join after ten minutes.
        if status.state != .off { take(core.run("status")) }
        remind()
        guard signedIn else { return }
        if [.removed, .reset].contains(status.state) { Task { await lookForReturn() } }
        guard listed else { return }
        Task {
            await sync()
            await lookForRequest()
        }
    }

    /// Off the list, but a list started again with the recovery key may name this Mac.
    private func lookForReturn() async {
        guard let session, !busy, let box = try? await session.box(unless: store.record.revision), !listed else { return }
        take(core.run("box.read", box.fields))
        keepRevision(box.revision)
    }

    private func lookForRequest() async {
        guard let session, listed, let call = signedCall("GET", "/v1/approvals"), let request = try? await session.waitingRequest(call),
              request.id != seenRequest else { return }
        let answer = core.run("request.read", ["offer": request.offer])
        guard answer.ok, let link = answer.json["link"] as? String, let platform = answer.json["platform"] as? String else { return }
        seenRequest = request.id
        openRequest = (request.id, link)
        show(.request(id: request.id, platform: platform))
    }

    /// The devices on Tailscale that answered on Bridgey's port and are not known here, once a minute.
    func tailnetSeen(_ peers: [TailnetPeerInfo]) {
        guard let host, [.on, .waiting, .joining].contains(status.state) else {
            if !near.isEmpty { near = [] }
            return
        }
        let checks = listed ? trust.waiting.filter { $0.why == .check }.map(\.peer) : []
        // Connected, and still not checked: its Tailscale may only have come up now.
        checks.filter { host.accountPeer($0.id) == $0 }.forEach(vouch)
        // One that is off the list may come and hear that, and is never called.
        let absent = (trust.others.map(\.id) + trust.waiting.filter { $0.why != .removed }.map(\.id)).filter { host.accountPeer($0) == nil }
        let addresses = peers.compactMap(\.address)
        for id in absent { addresses.forEach { host.accountDial(id, host: $0) } }
        // The local network says nothing about whose device it is, so one that is connected there is met on Tailscale too.
        let local = checks.filter { peer in
            host.accountPeer(peer.id) == peer && host.accountPath(peer.id).map { TailnetStatus.isTailnet($0.remote) } != true
        }
        for peer in local { addresses.forEach { host.accountProbe(peer.id, host: $0) } }
        guard listed, status.via.contains("tailscale") else {
            if !near.isEmpty { near = [] }
            return
        }
        Task { await lookAround(peers) }
    }

    /// Lists the person's own devices for them to pick from. Nothing is dialled: that would put a code on the screen of a device
    /// nobody is holding.
    private func lookAround(_ peers: [TailnetPeerInfo]) async {
        guard !looking else { return }
        looking = true
        defer { looking = false }
        let known = Set(((host?.accountTrustRecords() ?? []).flatMap { [$0.name, host?.accountName($0.id) ?? ""] } + trust.members.map(\.name)).map { $0.lowercased() })
        var found: [AccountNear] = []
        for peer in peers where !known.contains(peer.name.lowercased()) {
            guard let address = peer.address, let local = Self.ownAddress(like: address) else { continue }
            if owners[address].map({ $0.mine || Date().timeIntervalSince($0.at) < 600 }) != true {
                let path = AccountTailscale.Path(remote: address, port: Int(BonjourDiscovery.defaultPort), local: local)
                owners[address] = (await AccountTailscale.ask(path, platform: AccountTailscale.platform(peer.os)) == .samePerson, Date())
            }
            if owners[address]?.mine == true { found.append(AccountNear(address: address, name: peer.name)) }
        }
        found.sort { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        if near != found { near = found }
    }

    private static func ownAddress(like address: String) -> String? {
        localInterfaceNames().keys.first { TailnetStatus.isTailnet($0) && $0.contains(":") == address.contains(":") }
    }

    // MARK: Removing and leaving

    /// The Remove whose second question is open, and when the person unlocked for it.
    private var removing: (id: String, at: Date)?

    func remove(_ id: String) {
        guard let member = trust.members.first(where: { $0.id == id }) else { return }
        start { [self] in try await remove(AccountNamed(deviceID: id, name: member.name, platform: member.platform), keep: nil) }
    }

    /// One that claims another device's ID: only its membership tells the two apart.
    func removeDouble(_ device: AccountNamed) { start { [self] in try await remove(device, keep: nil) } }

    /// The answer to which of the devices it added go too.
    func remove(_ device: AccountNamed, keep: [String]) { start { [self] in try await remove(device, keep: keep) } }

    private func remove(_ device: AccountNamed, keep: [String]?) async throws {
        // One Remove, one lock: the answer about what the device brought goes on the same yes, for a minute.
        let goesOn = keep != nil && removing.map { $0.id == device.id && Date().timeIntervalSince($0.at) < 60 } == true
        removing = nil
        if !goesOn { guard try await unlock(AccountText.reasonRemove) else { return } }
        let unlocked = Date()
        var fields: [String: Any] = ["unlocked": true]
        if let entry = device.entry { fields["entry"] = entry } else { fields["deviceId"] = device.deviceID }
        if let keep { fields["keep"] = keep }
        let answer = take(core.run("remove", fields))
        if !answer.ok, answer.error == "brought" {
            // Nothing has happened yet. One that this Mac is on the list through stays in any case.
            if keep == nil { removing = (device.id, unlocked) }
            step = .brought(device, answer.devices.filter { !$0.needed })
            return
        }
        guard answer.ok else { throw AccountProblem(core: answer.error) }
        step = nil
        guard signedIn, status.via.contains("account") else { return }
        // Before anything else: until the box says so, the service still takes the removed device's word.
        await syncNow()
        step = .signOutOthers
    }

    /// The removed device is still signed in. Ending the other sign-ins takes nobody off the list.
    func signOutOthers() {
        guard let session else { return }
        start { [self] in
            try await confirmed(within: Self.tenMinutes) { [self] in
                if status.write { await syncNow() }
                try await session.signOutOthers()
                step = nil
            }
        }
    }

    /// Off the list: signed for the others when it can be, then forgotten here. Devices paired with a code stay paired.
    func leave() {
        start { [self] in
            if status.state != .off {
                let answer = take(core.run("leave"))
                guard answer.ok else { throw AccountProblem(core: answer.error) }
            }
            await session?.signOut()
            store.update {
                $0.onlyHere = []
                $0.notices = []
            }
            forgetBox()
            (invitation, near) = (nil, [])
        }
    }

    private func forgetBox() {
        (boxGone, boxRefused, boxWaits) = (false, false, false)
        (deleted, earlier, startedHere) = (nil, nil, false)
    }

    /// Ends the sign-in on this Mac. The list and the pairings stay, and changes come from the other devices.
    func signOut() {
        start { [self] in
            await session?.signOut()
            forgetBox()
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
            forgetBox()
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
        start { [self] in
            _ = try perform("recovery.check", ["recoveryKey": text])
            guard signedIn else { throw AccountProblem.signInFirst }
            (typedKey, found) = (text, nil)
            try await openWithKey()
        }
    }

    /// Finds what the key opens: the list here, the account's box, one that somebody deleted, or an older copy.
    private func openWithKey() async throws {
        guard let session else { throw AccountProblem.signInFirst }
        if listed {
            // From what this Mac holds itself: the service may take nothing from it any more.
            return review(try perform("restore", ["recoveryKey": typedKey, "clean": true]), clean: true)
        }
        var box: AccountBox?
        do { box = try await session.box() } catch AccountFault.noBox {}
        if let box {
            let answer = core.run("restore", ["recoveryKey": typedKey, "box": box.box, "revision": box.revision])
            if answer.ok {
                found = box
                return review(answer, clean: false)
            }
            guard ["wrong_key", "cannot_open"].contains(answer.error) else { throw AccountProblem(core: answer.error) }
        }
        // Somebody may have deleted the box and made another. It goes back first, on a yes.
        let lost = core.run("box.deleted", ["boxes": try await session.deletedBoxes(), "recoveryKey": typedKey])
        if let deleted = AccountDeletedBox(lost.json["found"]) {
            step = .deleted(deleted)
            return
        }
        if let box {
            for revision in try await session.versions() where revision != box.revision {
                guard let old = try await session.version(revision) else { continue }
                let answer = core.run("restore", ["recoveryKey": typedKey, "box": old.box, "clean": true])
                guard answer.ok else { continue }
                found = old
                return review(answer, clean: true)
            }
        }
        // This Mac came off the list, and still has it for a while.
        let own = core.run("restore", ["recoveryKey": typedKey, "clean": true])
        guard own.ok else { throw box == nil ? AccountProblem.noBox : .wrongKey }
        review(own, clean: true)
    }

    private func review(_ answer: AccountAnswer, clean: Bool) {
        let me = (host?.accountMe?["deviceId"] as? String)?.lowercased()
        // This Mac is on its own list in any case, so it is no choice.
        step = .review(AccountReview(devices: answer.devices.filter { !clean || $0.deviceID != me }, removed: answer.removed.filter { $0.deviceID != me },
                                     doubles: answer.doubles, lastChange: answer.lastChange, clean: clean))
    }

    /// A clean list instead of joining the one the key opened.
    func startCleanInstead(_ review: AccountReview) {
        let me = (host?.accountMe?["deviceId"] as? String)?.lowercased()
        var clean = review
        clean.clean = true
        clean.devices.removeAll { $0.deviceID == me }
        problem = nil
        step = .review(clean)
    }

    /// `keep`: the memberships that come along to a clean list. They are trusted without another yes, so only those the person ticked.
    func acceptReview(_ review: AccountReview, keep: [String]) {
        guard let session else { return }
        start { [self] in
            try await confirmed { [self] in
                if review.clean { try await startClean(keep, session) } else { try await restore(review, session) }
                // Another question about the same key: it is still needed for the answer.
                if case .review = step { return }
                typedKey = ""
                found = nil
            }
        }
    }

    private func restore(_ review: AccountReview, _ session: AccountSession) async throws {
        guard let found else { throw AccountProblem.other }
        guard try await unlock(AccountText.reasonRestore) else { return }
        let answer = core.draft("restore", ["recoveryKey": typedKey, "box": found.box, "revision": found.revision, "accept": true, "unlocked": true])
        if answer.error == "remove_first", !answer.ok {
            // The list has this Mac with the identity it had before, and only a listed device can take that off.
            return startCleanInstead(review)
        }
        guard answer.ok else { throw AccountProblem(core: answer.error) }
        let revision: String
        do { revision = try await put(answer, session) } catch {
            // The next try reads the box again.
            if error as? AccountFault == .changed {
                self.found = nil
                step = .enterKey
            }
            throw error
        }
        joined(onlyOne: false, unchecked: false)
        wrote(revision)
    }

    /// Writes the box of a restore, and only then keeps its state. On anything else the whole answer goes, its state too.
    private func put(_ answer: AccountAnswer, _ session: AccountSession) async throws -> String {
        do {
            guard let write = answer.write else { throw AccountFault.other }
            let revision = try await session.put(write)
            guard core.finish(answer, keep: true) else { throw AccountProblem.notSaved }
            take(answer)
            return revision
        } catch {
            if core.held { _ = core.finish(answer, keep: false) }
            throw error
        }
    }

    private func startClean(_ keep: [String], _ session: AccountSession) async throws {
        var fields: [String: Any] = ["recoveryKey": typedKey, "keep": keep, "accept": true, "unlocked": true]
        var box: AccountBox?
        do { box = try await session.box() } catch AccountFault.noBox {}
        // The present key may write over a box that names it. Any other box is somebody else's, and has to go first.
        let writer = core.run("box.call", ["method": "GET", "path": "/v1/box", "recoveryKey": typedKey]).json["writer"] as? String
        var over = false
        if let box, let writer, box.recoveryWriter == writer, core.run("restore", ["recoveryKey": typedKey, "box": box.box, "clean": true]).ok {
            over = true
            (fields["box"], fields["revision"]) = (box.box, box.revision)
        } else if let found {
            fields["box"] = found.box
        }
        let away = box != nil && !over
        if away, !session.signedIn(within: Self.tenMinutes) { throw AccountFault.signInAgain }
        guard try await unlock(AccountText.reasonRestore) else { return }
        // Closing the window must not stop it half way.
        work = nil
        let answer = core.draft("restore", fields)
        guard answer.ok, let key = answer.recoveryKey else {
            _ = core.finish(answer, keep: false)
            throw AccountProblem(core: answer.error)
        }
        var revision: String?
        if away {
            do { try await session.startFresh(nil) } catch {
                _ = core.finish(answer, keep: false)
                throw error
            }
            // From here on this Mac holds the only copy: it is kept, whether or not the write below gets through.
            guard core.finish(answer, keep: true) else { throw AccountProblem.notSaved }
            take(answer)
            if let write = answer.write { revision = try? await session.put(write) }
        } else {
            revision = try await put(answer, session)
        }
        forgetBox()
        store.update {
            $0.revision = nil
        }
        if let revision { wrote(revision) }
        show(key: key)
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

    /// Signs a call that only a listed device may make.
    private func signedCall(_ method: String, _ path: String, body: String? = nil) -> AccountCall? {
        var fields: [String: Any] = ["method": method, "path": path]
        if let body { fields["body"] = body }
        let answer = core.run("box.call", fields)
        return answer.ok ? AccountCall(answer.json, method: method, path: path, body: body) : nil
    }

    /// Changes close together go out as one write.
    private func syncSoon() {
        guard signedIn, listed else { return }
        syncAgain?.cancel()
        let next = DispatchWorkItem { [weak self] in Task { await self?.sync() } }
        syncAgain = next
        DispatchQueue.main.asyncAfter(deadline: .now() + 4, execute: next)
    }

    /// Now, after what is under way.
    private func syncNow() async {
        syncAgain?.cancel()
        while syncing { try? await Task.sleep(nanoseconds: 100_000_000) }
        await sync()
    }

    /// Reads what others wrote, then writes when this Mac has more. It waits while something about the box is the person's to say.
    private func sync() async {
        guard signedIn, listed, !syncing, !core.held, !boxGone, !boxRefused, !boxWaits, earlier == nil, deleted == nil, Date() >= syncNotBefore else { return }
        do { try await exchange() } catch AccountFault.signInAgain {
            boxWaits = true
        } catch AccountFault.notWriter {
            boxRefused = true
        } catch let AccountFault.slowDown(seconds) {
            syncNotBefore = Date().addingTimeInterval(seconds)
        } catch {}
    }

    private func exchange() async throws {
        guard let session else { return }
        syncing = true
        defer { syncing = false }
        // The first box waits until the recovery key that opens it has been saved.
        if store.record.revision == nil, status.recovery == "unsaved" { return }
        for _ in 0..<4 {
            do {
                if let box = try await session.box(unless: store.record.revision) {
                    let answer = take(core.run("box.read", box.fields))
                    if answer.ok, jsonBool(answer.json["earlier"]) == true {
                        guard let call = AccountCall(answer.json["call"]) else { return }
                        // Bridgey was closed since the list was started again: the person says whether the earlier one goes.
                        guard startedHere else {
                            earlier = call
                            return
                        }
                        do { try await session.startFresh(call) } catch AccountFault.changed {}
                        continue
                    }
                    // Not this list's box, or not only: until the person has answered, it is read again each time.
                    if Self.lost(answer), try await lookForDeleted() { return }
                    // A device that started again asks this Mac along: that may be why the box is another one. It is answered first.
                    if Self.lost(answer), invitation != nil { return }
                    guard answer.ok else { return BridgeyLog.pairing.notice("account box refused error=\(answer.error, privacy: .public)") }
                    keepRevision(box.revision)
                    if jsonBool(answer.json["rolledBack"]) == true { wentBack() }
                }
            } catch AccountFault.noBox {
                let none = take(core.run("box.none"))
                guard none.ok else { return }
                if jsonBool(none.json["lost"]) == true {
                    // There was one: only the person says whether it comes back, or another is made.
                    if try await !lookForDeleted(), invitation == nil { boxGone = true }
                    return
                }
            }
            guard status.write, listed, let write = take(core.run("box.write")).write else { return }
            do { return wrote(try await session.put(write)) } catch AccountFault.changed { store.update { $0.revision = nil } }
        }
    }

    /// Replace It: the earlier list's box goes, and this list's takes its place.
    func replaceEarlier() {
        start { [self] in try await confirmed { [self] in try await putList() } }
    }

    /// The list is not in the account until the person has signed in again.
    func finishBox() {
        start { [self] in try await confirmed(within: Self.tenMinutes) { [self] in try await putList() } }
    }

    private func putList() async throws {
        guard let session else { return }
        if let earlier {
            // Changed since it was read: it is read again below, and asked about again.
            do { try await session.startFresh(earlier) } catch AccountFault.changed {}
            self.earlier = nil
        }
        boxWaits = false
        await syncNow()
        // A first box needs a sign-in from within the hour.
        if boxWaits { throw AccountFault.signInAgain }
    }

    // MARK: A deleted box

    /// The box is not this list's: another one, or the same with somebody else to write it.
    private static func lost(_ answer: AccountAnswer) -> Bool {
        answer.ok ? answer.news.contains { $0["what"] as? String == "box_lost" } : ["not_listed", "other_list", "cannot_open"].contains(answer.error)
    }

    /// Asks the service for deleted boxes, and the shared code which was this list's. True when there is one to ask about.
    private func lookForDeleted() async throws -> Bool {
        guard let session else { return false }
        let answer = core.run("box.deleted", ["boxes": try await session.deletedBoxes()])
        deleted = AccountDeletedBox(answer.json["found"])
        // Bridgey was closed since the question came. It is shown first, and this under it.
        if invitation == nil, let asked = answer.json["asked"] as? [String: Any], let id = (asked["deviceId"] as? String)?.lowercased(),
           let member = trust.members.first(where: { $0.id == id }) {
            invitation = .again(member.peer, name: member.name, via: .account)
        }
        guard let deleted else { return false }
        // It waits in Settings and never opens by itself.
        if toldDeleted != deleted.revision {
            toldDeleted = deleted.revision
            post("bridgey.account.deleted", AccountText.deleted(deleted), "")
        }
        return true
    }

    func openDeleted() { if let deleted { show(.deleted(deleted)) } }

    /// Put It Back. Afterwards the list shows, so that the person can remove whatever deleted it.
    func putBack() {
        guard let session else { return }
        if case let .deleted(box) = step {
            // Restoring with the recovery key: it goes on with the box that is back.
            return start { [self] in
                try await confirmed { [self] in
                    try await session.putBack(box.call)
                    try await openWithKey()
                }
            }
        }
        guard case let .deleted(box) = ask else { return }
        endAsk()
        start({ [weak self] in self?.show(.failed($0)) }) { [self] in
            try await confirmed { [self] in
                do { try await session.putBack(box.call) } catch AccountFault.notFound {
                    // Its seven days are over.
                    deleted = nil
                    await syncNow()
                    throw AccountProblem.expired
                }
                forgetBox()
                store.update { $0.revision = nil }
                await syncNow()
                host?.accountShowList()
            }
        }
    }

    /// No: it is not asked about again. Where the account has no box now, making a new one is offered next.
    func leaveDeleted() {
        guard case let .deleted(box) = ask else { return finish() }
        endAsk()
        guard take(core.run("box.deleted", ["no": box.revision])).ok else { return }
        deleted = nil
        Task { await syncNow() }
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
        // Nothing leads past the recovery key but its last four characters.
        if case .key = step { return }
        work?.cancel()
        (afterSignIn, afterKey) = (nil, nil)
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
