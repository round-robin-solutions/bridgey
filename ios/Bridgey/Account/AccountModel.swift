import Foundation
import UIKit

/// Optional accounts and Continue with Tailscale: this device's place on the person's signed list of devices.
///
/// The library keeps the list, checks and signs everything, changes who is trusted and talks to the other devices. This model
/// asks for the screen lock, carries the locked box and requests to and from the account service, and drives the screens. iOS
/// suspends the app when it leaves the screen, so all of it happens only while Bridgey is open.
@MainActor
final class AccountModel: ObservableObject, SessionFeature {
    enum Way: String { case account, tailscale }

    /// What Settings > Account shows instead of the overview.
    enum Step: Equatable {
        case overview
        /// The code from the sign-up email.
        case code(email: String)
        /// Signed in, and nothing is saved in the account.
        case emptyAccount
        case tailscaleOff
        case tailscaleStart
        /// A new recovery key, with the present one typed in.
        case newKey
        /// Without the present one, or the first one of a list that Tailscale began: the list starts again.
        case newList
        case join
        /// `clean`: to start a clean list, not to join the one there is.
        case enterKey(clean: Bool)
        case restore(AccountRestore)
    }

    private static let memoryKey = "memory"
    /// A yes from the screen lock counts this long, while the other device answers.
    static let unlockLasts: TimeInterval = 120
    /// The same between the steps of one thing, such as the two calls of one Remove.
    static let sameThing: TimeInterval = 60

    /// This build has accounts. Without them the library is not asked, nothing is kept and nothing shows.
    let enabled: Bool
    let service: AccountServing?
    private let vault: SecretStore
    private let lock: DeviceLock
    private let reminder: RecoveryReminding
    private let tailscale: () -> Bool
    private weak var app: AppModel?
    private var client: CoreClient?

    @Published private(set) var status = AccountStatus()
    @Published private(set) var members: [AccountDevice] = []
    /// Claims to the ID of another device. Never trusted, only shown.
    @Published private(set) var doubles: [AccountDevice] = []
    /// The session library has accounts.
    @Published private(set) var available = false
    /// The stored list can't be read, or a newer Bridgey wrote it. Nothing is offered that would replace it.
    @Published private(set) var unreadable: String?
    @Published private(set) var session: AccountSession?
    @Published private(set) var options = AccountOptions()
    @Published private(set) var memory: AccountMemory
    @Published var step = Step.overview
    @Published private(set) var busy = false
    @Published var failure: String?
    /// Something that went well and is worth a line.
    @Published var note: String?
    /// The recovery key while it is on the screen. The library keeps it until the person has shown that they have it.
    @Published private(set) var recoveryKey: String?
    /// The current copy did not open with the key: an older one may.
    @Published private(set) var canTryOlder = false
    @Published private(set) var asks: [AccountAsk] = []
    @Published private(set) var shown: AccountAsk?
    @Published var approval = AccountApproval()
    /// Paired devices asked to join and not heard from yet.
    @Published private(set) var asked: Set<String> = []
    /// The list has another key for these than the one compared here. They need pairing again; the list replaces no key.
    @Published private(set) var needsPairing: Set<String> = []
    @Published private(set) var boxMissing = false
    /// A box of this list that somebody deleted, and whether its question is open.
    @Published private(set) var deleted: AccountDeletedBox?
    @Published private(set) var deletedOpen = false
    @Published private(set) var removal: AccountRemoval?
    /// The question for the password or Google is open.
    @Published private(set) var signingInAgain = false
    /// Something for the account waits for a fresh sign-in.
    @Published private(set) var needsSignIn = false
    /// The account still has the copy of the list this device left by starting again, and the call that deletes it.
    @Published private(set) var earlier: AccountCall?
    @Published private(set) var conflict = false
    /// Every change stays on the list, and it has no room for more.
    @Published private(set) var full = false
    @Published private(set) var wentBack = false

    /// The password chosen at sign-up, until its code has been entered.
    private var newPassword: String?
    private var madeHere: Set<String> = []
    private var pairedNow: Set<String> = []
    private var declined: Set<String> = []
    private var laidAside: Set<String> = []
    private var joinPeer: String?
    /// Asked to join and not told yet how it ended.
    private var joining = false
    private var lastRevision: String?
    /// The box in the account is another list's. Nothing is written until one of ours is back.
    private var otherBox = false
    /// Why a deleted box was looked for last.
    private var lostWhy: String?
    /// What a fresh sign-in was asked for.
    private var afterSignInAgain: (@MainActor () async throws -> Void)?
    /// Signed by the list this device has left, to delete its box once the new recovery key is saved. In memory only.
    private var deletion: AccountCall?
    /// What the lock was opened for last, and when.
    private var lastUnlock: (what: String, at: Date)?
    /// That call was refused: only a fresh sign-in deletes the copy.
    private var earlierUnsigned = false
    /// Work with the account goes one after the other.
    private var line: Task<Void, Never>?
    private var syncWaits = false
    private var pushSoon: Task<Void, Never>?
    private var addingTimeout: Task<Void, Never>?

    init(enabled: Bool = Edition.accountsEnabled, service: AccountServing?, vault: SecretStore, lock: DeviceLock? = nil, reminder: RecoveryReminding? = nil,
         tailscale: @escaping () -> Bool = TailscaleLink.connected) {
        self.enabled = enabled
        let service = enabled ? service : nil
        self.service = service
        self.vault = vault
        self.lock = lock ?? SystemDeviceLock()
        self.reminder = reminder ?? RecoveryReminder()
        self.tailscale = tailscale
        session = service?.session
        memory = (try? vault.load(Self.memoryKey)).flatMap { try? JSONDecoder().decode(AccountMemory.self, from: $0) } ?? AccountMemory()
    }

    /// The real services and the app's part of the Keychain; without the services only Continue with Tailscale is offered.
    static func live(keeps: Bool) -> AccountModel {
        let vault: SecretStore = keeps ? KeychainStore(service: "in.roundrobin.bridgey.signin", accessGroup: Edition.privateKeychainGroup) : MemorySecretStore()
        return AccountModel(service: keeps ? Edition.accountServices.map { AccountService(services: $0, store: vault) } : nil, vault: vault,
                            reminder: keeps ? RecoveryReminder() : NoReminder())
    }

    // MARK: SessionFeature

    func attach(_ app: AppModel) { self.app = app }

    func clientChanged(_ client: CoreClient?) {
        self.client = client
        guard client != nil else {
            // What was being approved ended with the session. Its request can be answered again when Bridgey is back.
            if shown?.kind == .request || approval.phase != .asking {
                shown = nil
                approval = AccountApproval()
            }
            asks.removeAll { $0.kind == .request }
            addingTimeout?.cancel()
            pushSoon?.cancel()
            asked = []
            joinPeer = nil
            lastUnlock = nil
            return
        }
        refresh()
        Task { await sync() }
    }

    func handle(_ e: CoreEvent) {
        guard enabled else { return }
        switch e.kind {
        case .account: accountEvent(e)
        case .pairingCode:
            if let pairing = approval.pairing, pairing == e.id {
                approval.deviceID = e.deviceID
                approval.name = e.name
                approval.phase = .code(e.text ?? "")
            }
        case .pairingFinished: pairingFinished(e)
        case .trustChanged:
            if let id = e.deviceID { needsPairing.remove(id) }
            guard available, status.state != .off else { break }
            if e.status == 0, let id = e.deviceID, id == joinPeer, status.state == .joining {
                joinPeer = nil
                let who = e.name ?? String(localized: "The other device")
                failure = String(localized: "\(who) didn’t add this \(ThisDevice.model).")
            }
            refresh()
        default: break
        }
    }

    private func accountEvent(_ e: CoreEvent) {
        let json = e.json
        let id = [e.deviceID, json["deviceId"] as? String].compactMap { $0 }.first { !$0.isEmpty }
        if e.name == "key_differs" {
            // Said about the list as it is: nothing new to read.
            if let id, !needsPairing.contains(id) { needsPairing.insert(id) }
            return
        }
        if e.name == "added", json["here"] as? Bool == true, let entry = json["entry"] as? String { madeHere.insert(entry) }
        refresh()
        switch e.name {
        case "join_request":
            guard let id, status.state == .on, !declined.contains(id) else { break }
            if shown?.kind == .request, approval.deviceID == id {
                // Its code was compared a moment ago, and the yes given with it.
                if approval.phase == .adding { Task { await sendApproval() } }
                break
            }
            ask(AccountAsk(kind: .join, key: id, name: json["name"] as? String ?? app?.device(id)?.name, platform: json["platform"] as? String ?? app?.device(id)?.platform))
        case "invited":
            let again = json["again"] as? Bool == true
            guard let id, again || status.state != .on, again || !declined.contains(id) else { break }
            ask(AccountAsk(kind: again ? .again : .invited, key: id, name: json["name"] as? String ?? app?.device(id)?.name, platform: json["platform"] as? String ?? app?.device(id)?.platform))
        case "removed":
            // It went by itself and said that what it had added stays. The person may see that otherwise.
            let brought = (json["brought"] as? [[String: Any]] ?? []).compactMap { b in
                (b["deviceId"] as? String).map { AccountLeft.Brought(id: $0, name: b["name"] as? String ?? String(localized: "A device")) }
            }
            guard json["left"] as? Bool == true, !brought.isEmpty, let entry = json["entry"] as? String else { break }
            remember { m in
                if !m.left.contains(where: { $0.id == entry }) { m.left.append(AccountLeft(id: entry, name: json["name"] as? String ?? String(localized: "A device"), brought: brought)) }
            }
            prune()
        case "declined":
            // On the device that asked to join its state is off again; on the other, one it had asked said no.
            if let id, asked.remove(id) != nil {
                note = String(localized: "\(name(id) ?? String(localized: "The other device")) said no.")
            } else if joining {
                joining = false
                failure = String(localized: "\(name(id) ?? String(localized: "The other device")) didn’t add this \(ThisDevice.model).")
            }
        case "expired":
            if joining {
                joining = false
                failure = String(localized: "No device answered. Try again.")
            }
        case "restarted":
            remember { $0.restartedBy = name(json["by"] as? String) ?? "" }
        case "box_lost": Task { await lookForDeletedBox(why: json["why"] as? String ?? "") }
        case "write": pushLater()
        case "look": Task { await look() }
        case "conflict": conflict = true
        default: break
        }
    }

    // MARK: The library

    private func command(_ op: String, _ fields: [String: Any] = [:]) -> [String: Any] {
        guard enabled, let client else { return ["ok": false, "error": "stopped"] }
        return client.phone(.account, deviceID: "", command: fields.merging(["op": op]) { $1 })
    }

    @discardableResult
    private func perform(_ op: String, _ fields: [String: Any] = [:]) throws -> [String: Any] {
        let answer = command(op, fields)
        refresh()
        guard answer["ok"] as? Bool == true else {
            let code = answer["error"] as? String ?? ""
            if code == "full" { full = true }
            throw AccountOpFault(code: code)
        }
        return answer
    }

    /// Reads the list again. The library also uses this moment for what is due by the clock, so it runs whenever Bridgey opens.
    func refresh() {
        guard enabled, client != nil else { return }
        let answer = command("status")
        guard answer["ok"] as? Bool == true else {
            let code = answer["error"] as? String ?? ""
            unreadable = ["state", "newer"].contains(code) ? AccountOpFault(code: code).text : nil
            available = unreadable != nil
            return
        }
        guard let json = answer["status"] as? [String: Any] else {
            available = false
            return
        }
        available = true
        guard let status = AccountStatus(json) else {
            unreadable = AccountOpFault(code: "newer").text
            return
        }
        unreadable = nil
        if self.status != status { self.status = status }
        let members = status.state == .on ? AccountDevice.list((answer["trust"] as? [String: Any])?["members"]) : []
        if self.members != members { self.members = members }
        let doubles = status.state == .on ? AccountDevice.list((answer["trust"] as? [String: Any])?["doubles"]) : []
        if self.doubles != doubles { self.doubles = doubles }
        reviewMembers()
        prune()
        settle()
    }

    /// An entry this device neither made nor has told the person about is worth a card: it may be somebody else's doing.
    private func reviewMembers() {
        var new = memory
        if status.state == .on {
            let mine = members.first(where: \.isSelf)?.id
            if let known = new.known {
                for m in members where !m.isSelf && !known.contains(m.entry) && !madeHere.contains(m.entry) && (m.addedBy == nil || m.addedBy != mine) {
                    new.added.append(AccountAdded(entry: m.entry, deviceID: m.id, name: m.name, by: m.addedByName ?? name(m.addedBy)))
                }
            }
            new.known = members.map(\.entry)
            new.added.removeAll { a in !members.contains { $0.entry == a.entry } }
        } else {
            new.known = nil
            new.added = []
        }
        let paired = Set((app?.devices ?? []).map(\.id))
        // Before the devices have been read there is nothing to compare with.
        new.onlyHere.removeAll { id in members.contains { $0.id == id } || (!paired.isEmpty && !paired.contains(id)) }
        asked.subtract(members.map(\.id))
        remember(new)
    }

    /// Questions about devices that are gone answer themselves.
    private func prune() {
        remember { m in
            for i in m.left.indices { m.left[i].brought.removeAll { b in !members.contains { $0.id == b.id } } }
            m.left.removeAll(where: \.brought.isEmpty)
            m.readClaims.removeAll { entry in !doubles.contains { $0.entry == entry } }
        }
    }

    /// Moves on from a screen whose wait is over.
    private func settle() {
        if step == .join, status.state != .joining, status.state != .waiting {
            // On the list, trusted by one device, or refused.
            joinPeer = nil
            step = .overview
            failure = nil
            app?.clearPairingResult()
        }
        if status.state == .on || status.state == .device { joining = false }
        if status.mustSaveKey != memory.reminding {
            remember { $0.reminding = status.mustSaveKey }
            reminder.set(status.mustSaveKey)
        }
        if !status.mustSaveKey { recoveryKey = nil }
        guard approval.phase == .adding, let shown else { return }
        let done: Bool = switch shown.kind {
        case .invited, .again: status.state == .on || status.state == .device || status.state == .waiting
        default: members.contains { $0.id == approval.deviceID }
        }
        if done { finishAdding(waiting: status.state == .waiting) }
    }

    private func remember(_ new: AccountMemory) {
        guard new != memory else { return }
        memory = new
        if let data = try? JSONEncoder().encode(new) { try? vault.store(Self.memoryKey, data) }
    }

    private func remember(_ change: (inout AccountMemory) -> Void) {
        var new = memory
        change(&new)
        remember(new)
    }

    func name(_ id: String?) -> String? {
        guard let id else { return nil }
        return members.first { $0.id == id }?.name ?? app?.device(id)?.name
    }

    // MARK: Doing one thing

    /// What a person asked for, one thing at a time, with the reason on the screen when it doesn't work.
    private func attempt(_ work: @MainActor () async throws -> Void) async {
        guard !busy else { return }
        busy = true
        failure = nil
        note = nil
        do {
            try await work()
        } catch let fault as AccountFault {
            if fault != .cancelled { failure = fault.text }
        } catch let fault as AccountOpFault {
            failure = fault.text
        } catch {
            failure = AccountOpFault(code: "").text
        }
        busy = false
        session = service?.session
    }

    /// Asks for Face ID or the passcode, right before an op that needs it.
    /// `what`: the one thing it is for, whose next step it still counts for.
    private func unlock(_ reason: String, for what: String = "") async throws {
        lastUnlock = nil
        switch await lock.unlock(reason) {
        case .unlocked: lastUnlock = (what, Date())
        case .cancelled: throw AccountFault.cancelled
        case .noPasscode: throw AccountOpFault(code: "no_passcode")
        }
    }

    /// The same, for the next step of one thing: the yes given a moment ago counts.
    private func stillUnlocked(_ reason: String, for what: String) async throws {
        if let lastUnlock, lastUnlock.what == what, Date().timeIntervalSince(lastUnlock.at) < Self.sameThing { return }
        try await unlock(reason, for: what)
    }

    /// Work with the account, after whatever is under way with it.
    private func inLine(_ work: @escaping @MainActor () async throws -> Void) async throws {
        let before = line
        let task = Task { @MainActor in
            await before?.value
            try await work()
        }
        line = Task { _ = await task.result }
        try await task.value
    }

    // MARK: Signing in once more

    /// The service wants to know who is asking before some things. Then the question opens, and this goes on after it.
    private func signedInFreshly(_ work: @escaping @MainActor () async throws -> Void) async throws {
        do {
            try await work()
            needsSignIn = false
        } catch AccountFault.signInAgain {
            afterSignInAgain = work
            signingInAgain = true
            throw AccountFault.cancelled
        }
    }

    /// `password`: nil for an account that uses Google.
    func signInAgain(password: String?) async {
        var done = false
        await attempt {
            try await service?.signInAgain(password: password)
            done = true
        }
        // Google was closed, or the password is wrong: the question stays.
        guard done else { return }
        let next = afterSignInAgain
        afterSignInAgain = nil
        signingInAgain = false
        await attempt { if let next { try await signedInFreshly(next) } }
    }

    func cancelSignInAgain() {
        afterSignInAgain = nil
        signingInAgain = false
        failure = nil
    }

    /// From the list, when something waits for it.
    func saveNow() async {
        await attempt { try await signedInFreshly { try await self.inLine { try await self.push() } } }
    }

    // MARK: Signing in

    var signedIn: Bool { session != nil }

    func loadOptions() async {
        guard let service, !signedIn, let options = try? await service.options() else { return }
        self.options = options
    }

    static func isEmail(_ text: String) -> Bool {
        let parts = text.split(separator: "@", omittingEmptySubsequences: false)
        return parts.count == 2 && !parts[0].isEmpty && parts[1].contains(".") && !parts[1].hasPrefix(".") && !parts[1].hasSuffix(".") && !text.contains(where: \.isWhitespace)
    }

    func createAccount(email: String, password: String) async {
        await attempt {
            guard let service else { return }
            if let least = options.shortestPassword, password.count < least {
                failure = String(localized: "Use at least \(least) characters for the password.")
                return
            }
            try await service.requestCode(email: email)
            newPassword = password
            step = .code(email: email)
        }
    }

    func sendCodeAgain() async {
        guard case let .code(email) = step else { return }
        await attempt {
            try await service?.requestCode(email: email)
            note = String(localized: "Sent again.")
        }
    }

    func enterCode(_ code: String) async {
        guard case let .code(email) = step, let password = newPassword else { return }
        await attempt {
            guard let service else { return }
            try await service.signIn(.emailCode(email: email, code: code, password: password))
            newPassword = nil
            session = service.session
            try await afterSignIn(new: true)
        }
    }

    func signIn(email: String, password: String) async {
        await attempt {
            guard let service else { return }
            try await service.signIn(.password(email: email, password: password))
            session = service.session
            try await afterSignIn(new: false)
        }
    }

    func signInWithGoogle() async {
        await attempt {
            guard let service else { return }
            try await service.signInWithGoogle()
            session = service.session
            try await afterSignIn(new: false)
        }
    }

    func resetPassword(email: String) async {
        await attempt {
            try await service?.resetPassword(email: email)
            note = String(localized: "If \(email) has an account, a link to choose a new password is on its way.")
        }
    }

    /// Signed in already, and not on the list: goes on from there.
    func goOn() async { await attempt { try await afterSignIn(new: false) } }

    private func afterSignIn(new: Bool) async throws {
        guard let service else { return }
        otherBox = false
        let box = try await service.box()
        if status.state == .on {
            step = .overview
            if let box {
                do { try take(box) } catch is AccountOpFault {
                    // Another list's account: this device stays on its own.
                    otherBox = true
                    await service.signOut()
                    throw AccountOpFault(code: "other_list")
                }
                remember { $0.hadBox = true }
                try await inLine { try await self.push() }
            } else if status.recovery == .none {
                // Tailscale began the list. A recovery key makes it another one, and the others are asked.
                step = .newList
            } else if status.startedAgain {
                try await inLine { try await self.push() }
            } else if status.recovery == .set {
                await lost("no_box")
            }
        } else if box != nil {
            remember { $0.hadBox = true }
            try join(.account)
        } else if new {
            try begin(.account)
        } else {
            step = .emptyAccount
        }
    }

    /// Starts the list with this device alone.
    func start(_ way: Way) async {
        await attempt { try begin(way) }
    }

    private func begin(_ way: Way) throws {
        let answer = try perform("start", ["via": way.rawValue])
        remember {
            $0.hadBox = false
        }
        (boxMissing, deleted, otherBox, earlier) = (false, nil, false, nil)
        if way == .account { try show(answer["recoveryKey"]) } else { step = .overview }
    }

    // MARK: Continue with Tailscale

    /// `joining`: setting up a new device, whose list is on another one.
    func continueWithTailscale(joining: Bool) async {
        await attempt {
            guard tailscale() else {
                step = .tailscaleOff
                return
            }
            if joining { try join(.tailscale) } else { step = .tailscaleStart }
        }
    }

    /// Back from the Tailscale app.
    func lookAtTailscale(joining: Bool) async {
        if step == .tailscaleOff, tailscale() { await continueWithTailscale(joining: joining) }
    }

    // MARK: Joining

    func startJoining(_ way: Way) async { await attempt { try join(way) } }

    private func join(_ way: Way) throws {
        if status.state != .waiting { try perform("join.start", ["via": way.rawValue]) }
        joinPeer = nil
        joining = true
        canTryOlder = false
        step = .join
    }

    /// Off the list, waiting or trusted by one device: back to where nothing was asked.
    func stopJoining() {
        app?.cancelPairing()
        if status.state == .joining || status.state == .waiting { _ = try? perform("join.cancel") }
        joinPeer = nil
        joining = false
        failure = nil
        step = .overview
    }

    // MARK: The recovery key

    private func show(_ key: Any?) throws {
        guard let key = key as? String, !key.isEmpty else { throw AccountOpFault(code: "") }
        recoveryKey = key
        step = .overview
    }

    static func lastFour(of key: String) -> String { String(plain(key).suffix(4)) }

    /// A key as typed: letters and digits only, with the letters people mistake put right (O is 0, I and L are 1).
    static func plain(_ key: String) -> String {
        String(key.uppercased().filter { $0.isASCII && ($0.isLetter || $0.isNumber) }.map { ["O": "0", "I": "1", "L": "1"][$0] ?? $0 })
    }

    /// Once more, until it is saved: Bridgey was closed while it was on the screen.
    func showKey() async {
        guard status.mustSaveKey, recoveryKey == nil else { return }
        await attempt {
            try await unlock(String(localized: "Show your recovery key"))
            try show(perform("recovery.show", ["unlocked": true])["recoveryKey"])
        }
    }

    /// The only way on from the key's screen.
    func saved(lastFour: String) async {
        guard let key = recoveryKey else { return }
        guard Self.plain(lastFour) == Self.lastFour(of: key) else {
            failure = String(localized: "Those aren’t the last four characters.")
            return
        }
        await attempt {
            try perform("recovery.saved")
            recoveryKey = nil
            step = .overview
            guard signedIn else { return }
            // Now, and not before, the account gets its first box, or the new list's in place of the old one's.
            try await signedInFreshly { try await self.inLine { try await self.push() } }
        }
    }

    /// With the present key the list goes on and nobody is asked. Without it nobody could tell this device from a stolen one, so it
    /// starts a list of its own, and each other device asks before it follows.
    func newRecoveryKey(oldKey: String?) async {
        await attempt {
            if let oldKey {
                try perform("recovery.check", ["recoveryKey": oldKey])
                try await unlock(String(localized: "Make a new recovery key"))
                try show(perform("recovery.new", ["unlocked": true, "oldKey": oldKey])["recoveryKey"])
                return
            }
            guard let service else { return }
            guard signedIn else { throw AccountFault.signedOut }
            try await unlock(String(localized: "Make a new recovery key"), for: "key")
            try await inLine {
                // Only the list that is there now can sign its box away, so that comes first. It is sent once the new key is
                // saved: whoever stops before that has lost nothing.
                let old = try await service.box()
                try await self.stillUnlocked(String(localized: "Make a new recovery key"), for: "key")
                let call = try old.map { try self.sign("DELETE", "/v1/account", body: Self.text(["revision": $0.revision])) }
                let key = try self.perform("recovery.new", ["unlocked": true])["recoveryKey"]
                self.deletion = call
                self.remember { $0.hadBox = false }
                (self.deleted, self.boxMissing, self.otherBox, self.earlier, self.lastRevision) = (nil, false, false, nil, nil)
                try self.show(key)
            }
        }
    }

    // MARK: Restoring with the key

    func openWithKey(_ key: String, clean: Bool) async { await attempt { try await openBox(key, clean: clean) } }

    private func openBox(_ key: String, clean: Bool) async throws {
        canTryOlder = false
        try perform("recovery.check", ["recoveryKey": key])
        guard let service else { return }
        guard let box = try await service.box() else {
            if try await findDeleted(key, clean: clean) { return }
            // This device may hold enough itself.
            guard let found = try? look(key: key, clean: true) else { throw AccountOpFault(code: "no_box") }
            step = .restore(found)
            return
        }
        do {
            step = .restore(try look(key: key, box: box, revision: box.revision, clean: clean))
        } catch let fault as AccountOpFault where ["wrong_key", "cannot_open"].contains(fault.code) {
            // Somebody may have put their own box in the place of this key's, or spoilt it.
            if try await findDeleted(key, clean: clean) { return }
            canTryOlder = true
            throw fault
        }
    }

    /// The copies the account still holds, newest first, until one opens. The list starts again from it.
    func openOlder(_ key: String) async {
        await attempt {
            guard let service else { return }
            let revision = try await service.box()?.revision
            for version in try await service.versions() where version.revision != revision {
                guard let box = try await service.version(version.revision), var found = try? look(key: key, box: box, revision: revision, clean: true) else { continue }
                found.savedAt = version.writtenAt
                canTryOlder = false
                step = .restore(found)
                return
            }
            throw AccountOpFault(code: "cannot_open")
        }
    }

    private func look(key: String, box: AccountBox? = nil, revision: String? = nil, clean: Bool) throws -> AccountRestore {
        var fields: [String: Any] = ["recoveryKey": key]
        if let box { fields["box"] = box.box } else { fields["keep"] = [String]() }
        if let revision { fields["revision"] = revision }
        let answer = try perform("restore", fields)
        return AccountRestore(key: key, box: box, revision: revision, clean: clean, devices: AccountDevice.list(answer["devices"]),
                              removed: AccountDevice.list(answer["removed"]), doubles: AccountDevice.list(answer["doubles"]), lastChange: Date(ms: answer["lastChange"]))
    }

    /// From the devices that were found to a list started again with those that are chosen.
    func startCleanInstead() {
        guard case var .restore(found) = step else { return }
        found.clean = true
        failure = nil
        step = .restore(found)
    }

    /// Of two that claim one ID at most one comes along.
    func keep(_ device: AccountDevice, _ on: Bool) {
        guard case var .restore(found) = step else { return }
        for other in found.devices + found.removed where other.id == device.id { found.keep.remove(other.entry) }
        if on { found.keep.insert(device.entry) }
        step = .restore(found)
    }

    /// The library holds what a restore made until `box.wrote`, so nothing here changes before the account has taken the box:
    /// after any failure this device is as it was, and the same screen can be tried again.
    func restore() async {
        guard case .restore = step else { return }
        await attempt {
            try await unlock(String(localized: "Restore your devices"), for: "restore")
            try await signedInFreshly { try await self.inLine { try await self.bringBack() } }
        }
        if !status.mustSaveKey, status.state == .on { await sync() }
    }

    private func bringBack() async throws {
        guard case let .restore(found) = step, let service else { return }
        try await stillUnlocked(String(localized: "Restore your devices"), for: "restore")
        var fields: [String: Any] = ["recoveryKey": found.key, "accept": true, "unlocked": true]
        if let box = found.box { fields["box"] = box.box }
        if let revision = found.revision { fields["revision"] = revision }
        if found.clean { fields["keep"] = found.keep.sorted() }
        let answer = try perform("restore", fields)
        let result: BoxWriteResult
        do {
            guard let write = answer["write"] as? [String: Any] else { throw AccountOpFault(code: "") }
            result = try await send(write, service)
        } catch {
            _ = command("restore.cancel")
            throw error
        }
        switch result {
        case let .written(revision):
            // Now it is this device's, and its status and devices are read after it.
            try perform("box.wrote", ["revision": revision])
            app?.cancelPairing()
            remember { $0.hadBox = true }
            lastRevision = revision
            (full, conflict, boxMissing, otherBox, deleted, earlier) = (false, false, false, false, nil, nil)
            if found.clean { try show(answer["recoveryKey"]) } else { step = .overview }
        case .changed:
            _ = command("restore.cancel")
            // Somebody wrote meanwhile: what is there now is shown first.
            try await openBox(found.key, clean: found.clean)
        case .notAWriter:
            _ = command("restore.cancel")
            // The account goes by another recovery key.
            throw AccountOpFault(code: "wrong_key")
        }
    }

    // MARK: The box

    private func pushLater() {
        pushSoon?.cancel()
        // Changes come in groups, and the service takes 60 writes an hour.
        pushSoon = Task { [weak self] in
            try? await Task.sleep(for: .seconds(2))
            if !Task.isCancelled { await self?.sync() }
        }
    }

    /// Takes what the account has, gives it what it lacks and looks for a new device. Trouble with the network stays quiet:
    /// the next time Bridgey opens does the same.
    func sync() async {
        guard let service, service.session != nil, status.state == .on, !syncWaits else { return }
        syncWaits = true
        try? await inLine {
            self.syncWaits = false
            do {
                try await self.pull()
                try await self.push()
                self.needsSignIn = false
            } catch AccountFault.signInAgain { self.needsSignIn = true } catch {}
            try? await self.lookNow()
        }
        session = service.session
    }

    private func pull() async throws {
        // Before the key is saved nothing is said about the copy of a list that was left.
        guard let service, service.session != nil, status.state == .on, deletion == nil, !status.mustSaveKey || memory.hadBox else { return }
        guard let box = try await service.box() else {
            earlier = nil
            let answer = command("box.none")
            if answer["lost"] as? Bool == true || memory.hadBox { await lost("no_box") }
            return
        }
        do {
            try take(box)
        } catch let fault as AccountOpFault where ["other_list", "not_listed", "cannot_open"].contains(fault.code) {
            otherBox = true
            await lost(fault.code)
        }
    }

    private func take(_ box: AccountBox) throws {
        let answer = try perform("box.read", ["box": box.box, "revision": box.revision, "writers": box.writers, "recoveryWriter": box.recoveryWriter ?? NSNull()])
        lastRevision = box.revision
        if answer["earlier"] as? Bool == true {
            // Nothing was taken from it. It goes when the person says so.
            (earlier, earlierUnsigned) = (AccountCall(answer["call"]), false)
            return
        }
        earlier = nil
        // Ours is there again, if it was gone. Where only its writers were changed, the library says so again.
        if ["no_box", "other_list", "not_listed", "cannot_open"].contains(lostWhy) { (deleted, lostWhy) = (nil, nil) }
        (otherBox, boxMissing) = (false, false)
        remember { $0.hadBox = true }
        guard answer["rolledBack"] as? Bool == true else { return }
        // Once can be a mishap. Twice within a day is worth saying.
        if let last = memory.wentBackAt, Date().timeIntervalSince(last) < 86_400 { wentBack = true }
        remember { $0.wentBackAt = Date() }
    }

    private func send(_ write: [String: Any], _ service: AccountServing) async throws -> BoxWriteResult {
        guard let body = write["body"] as? String, let writer = write["writer"] as? String, let signature = write["signature"] as? String else { throw AccountFault.unavailable }
        return try await service.write(body: body, writer: writer, signature: signature)
    }

    /// Writes the box while it is out of date. A first one waits until the recovery key is saved.
    private func push() async throws {
        guard let service, service.session != nil else { return }
        if let signed = deletion, !status.mustSaveKey, status.state == .on {
            // The last step of starting again. Written to since it was signed, or Bridgey closed meanwhile: then it is asked about.
            do { try await service.deleteBox(signed) } catch AccountFault.notListed, AccountFault.changed {}
            deletion = nil
        }
        for _ in 0..<4 {
            guard status.state == .on, status.account, status.write, !boxMissing, !otherBox, deleted == nil, earlier == nil,
                  !status.mustSaveKey || memory.hadBox else { return }
            let answer = command("box.write")
            guard answer["ok"] as? Bool == true, let write = answer["write"] as? [String: Any] else { return }
            switch try await send(write, service) {
            case let .written(revision):
                _ = command("box.wrote", ["revision": revision])
                lastRevision = revision
                remember { $0.hadBox = true }
                refresh()
            case .changed:
                try await pull()
            case .notAWriter:
                // Removed, or not listed there yet. With what the account has now, the library knows not to try again.
                try await pull()
                return
            }
        }
    }

    // MARK: A box that somebody deleted

    /// The box in the account is gone, or not this list's: a stolen device can delete it and make its own. Nothing is put back,
    /// and nothing new made, before the person says so.
    private func lost(_ why: String) async {
        guard let service, service.session != nil else { return }
        guard let boxes = try? await service.deletedBoxes() else { return }
        let answer = command("box.deleted", ["boxes": boxes])
        guard answer["ok"] as? Bool == true else { return }
        lostWhy = why
        // A device that started again may be why. A stolen one can ask as well, so its question comes first and hides nothing.
        if let asked = answer["asked"] as? [String: Any], let id = asked["deviceId"] as? String {
            ask(AccountAsk(kind: .again, key: id, name: asked["name"] as? String, platform: app?.device(id)?.platform))
        }
        deleted = AccountDeletedBox(answer["found"] as? [String: Any])
        if deleted == nil, why == "no_box" { boxMissing = true }
    }

    private func lookForDeletedBox(why: String) async {
        guard deleted == nil, !status.startedAgain else { return }
        try? await inLine { if self.deleted == nil { await self.lost(why) } }
    }

    /// The same with a recovery key, on a device that is not on the list. True: the question is open.
    private func findDeleted(_ key: String, clean: Bool) async throws -> Bool {
        guard let service else { return false }
        let answer = command("box.deleted", ["boxes": try await service.deletedBoxes(), "recoveryKey": key])
        guard var found = AccountDeletedBox(answer["found"] as? [String: Any]) else { return false }
        (found.key, found.clean) = (key, clean)
        deleted = found
        deletedOpen = true
        return true
    }

    func openDeleted() { deletedOpen = deleted != nil }

    func closeDeleted() {
        // With a key it was asked for just now: closed, there is no question left.
        if deleted?.key != nil { deleted = nil }
        deletedOpen = false
        failure = nil
    }

    func putBack() async {
        await attempt {
            try await signedInFreshly {
                guard let found = self.deleted, let service = self.service else { return }
                do { try await service.send(found.call) } catch AccountFault.gone {
                    // Its 7 days are over.
                    (self.deleted, self.deletedOpen) = (nil, false)
                    throw AccountOpFault(code: "no_box")
                }
                (self.deleted, self.deletedOpen, self.boxMissing, self.otherBox) = (nil, false, false, false)
                if let key = found.key {
                    try await self.openBox(key, clean: found.clean)
                } else {
                    // The devices are shown, so that the one that did it can be removed.
                    self.step = .overview
                    try await self.inLine { try await self.pull() }
                }
            }
        }
    }

    func leaveDeleted() async {
        guard let found = deleted else { return }
        (deleted, deletedOpen) = (nil, false)
        guard found.key == nil else { return }
        _ = command("box.deleted", ["no": found.revision])
        // Without it the account has none, unless somebody made another.
        guard let service, signedIn else { return }
        do {
            if let box = try await service.box() { try take(box) } else { boxMissing = true }
        } catch { otherBox = error is AccountOpFault }
    }

    /// The person said that the copy of the list before may go. It can be put back for 7 days.
    func replaceEarlier() async {
        await attempt {
            try await signedInFreshly {
                try await self.inLine {
                    guard let service = self.service, let call = self.earlier else { return }
                    do {
                        try await service.deleteBox(self.earlierUnsigned ? nil : call)
                    } catch AccountFault.changed {
                        // Written to since: read it again, for a call that fits.
                        try await self.pull()
                        throw AccountFault.changed
                    } catch AccountFault.notListed {
                        self.earlierUnsigned = true
                        try await service.deleteBox(nil)
                    } catch AccountFault.signInAgain {
                        self.earlierUnsigned = true
                        throw AccountFault.signInAgain
                    }
                    self.earlier = nil
                    try await self.push()
                }
            }
        }
    }

    /// The person said to make the account's copy again.
    func makeNewCopy() async {
        await attempt {
            try perform("box.gone")
            boxMissing = false
            remember { $0.hadBox = false }
            try await signedInFreshly { try await self.inLine { try await self.push() } }
        }
    }

    // MARK: Requests from new devices

    func look() async {
        try? await lookNow()
        session = service?.session
    }

    private func lookNow() async throws {
        guard let service, service.session != nil, status.state == .on, status.account, !status.startedAgain else { return }
        let answer = try await service.send(sign("GET", "/v1/approvals"))
        let waiting = (answer["approvals"] as? [[String: Any]] ?? []).filter { $0["state"] as? String == "waiting" }
        asks.removeAll { ask in ask.kind == .request && ask.id != shown?.id && !waiting.contains { $0["id"] as? String == ask.key } }
        for request in waiting {
            guard let id = request["id"] as? String, !declined.contains(id), let offer = request["offer"] as? String else { continue }
            let answer = command("request.read", ["offer": offer])
            guard answer["ok"] as? Bool == true, let link = answer["link"] as? String else { continue }
            ask(AccountAsk(kind: .request, key: id, platform: answer["platform"] as? String, link: link))
        }
    }

    /// A call only listed devices may make, signed by the library. The path and body go as they were signed.
    private func sign(_ method: String, _ path: String, body: String = "") throws -> AccountCall {
        var fields: [String: Any] = ["method": method, "path": path]
        if !body.isEmpty { fields["body"] = body }
        let answer = command("box.call", fields)
        guard answer["ok"] as? Bool == true, let call = AccountCall(answer, method: method, path: path, body: body) else {
            throw AccountOpFault(code: answer["error"] as? String ?? "")
        }
        return call
    }

    private static func text(_ json: [String: String]) -> String {
        (try? JSONEncoder().encode(json)).map { String(decoding: $0, as: UTF8.self) } ?? "{}"
    }

    /// Answers or refuses a request at the service. The ID goes into a path that is signed, so only plain ones pass.
    private func reply(_ id: String, _ what: String, body: String = "{}") async throws {
        guard let service, !id.isEmpty, id.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || "-_".contains($0)) }) else { throw AccountFault.gone }
        try await service.send(sign("POST", "/v1/approvals/\(id)/\(what)", body: body))
    }

    private func ask(_ new: AccountAsk) {
        guard !asks.contains(where: { $0.id == new.id }) else { return }
        asks.append(new)
        if new.kind == .again { laidAside.insert(new.id) } else if shown == nil { open(new) }
    }

    func open(_ ask: AccountAsk) {
        laidAside.remove(ask.id)
        approval = AccountApproval(deviceID: ask.kind == .request ? nil : ask.key, name: ask.name)
        shown = ask
    }

    /// Closed without an answer: the question stays in Settings > Account while it can still be answered.
    func closeAsk() {
        guard let shown else { return }
        laidAside.insert(shown.id)
        dropPairing()
        if approval.phase != .asking, approval.phase != .needsConnect { asks.removeAll { $0.id == shown.id } }
        endAsk()
    }

    private func dropPairing() {
        guard let pairing = approval.pairing else { return }
        switch approval.phase {
        case .connecting: _ = client?.invite(["op": "cancel", "id": pairing])
        case .code: app?.confirmCode(false)
        default: break
        }
        app?.clearPairingResult()
    }

    private func endAsk() {
        addingTimeout?.cancel()
        shown = nil
        approval = AccountApproval()
        if let next = asks.first(where: { !laidAside.contains($0.id) }) { open(next) }
    }

    func notMe() {
        guard let ask = shown else { return }
        let answered = approval.phase != .asking && approval.phase != .needsConnect
        declined.insert(ask.key)
        dropPairing()
        switch ask.kind {
        case .request:
            // The service blocks new requests for a day, so a stranger with the password can't go on asking.
            if !answered { Task { try? await reply(ask.key, "decline") } }
        case .join:
            _ = command("decline", ["deviceId": ask.key])
            // Paired just now for this: the pairing goes too.
            if pairedNow.contains(ask.key), let device = app?.device(ask.key) { app?.forget(device) }
        case .invited, .again:
            _ = command("invite.answer", ["deviceId": ask.key, "yes": false])
        }
        asks.removeAll { $0.id == ask.id }
        endAsk()
    }

    /// Yes to a request: its invite is taken, and the code comes next.
    func continueRequest() async {
        guard let ask = shown, ask.kind == .request, !waitsForKey(ask), let link = ask.link, let client else { return }
        let answer = client.invite(["op": "accept", "link": link])
        guard answer["ok"] as? Bool == true, let pairing = (answer["id"] as? NSNumber)?.uint64Value else {
            approval.phase = answer["error"] as? String == "connect_off" ? .needsConnect : .failed(AccountOpFault(code: "invalid_request").text)
            return
        }
        approval.pairing = pairing
        approval.phase = .connecting
        var fault: String?
        do {
            try await reply(ask.key, "answer", body: Self.text(["reply": Data(#"{"v":1}"#.utf8).base64URL]))
        } catch {
            fault = (error as? AccountFault ?? AccountFault.unavailable).text
        }
        guard let fault, shown?.id == ask.id else { return }
        dropPairing()
        approval.phase = .failed(fault)
    }

    /// Connect away from home, which a device somewhere else needs, then on with the request.
    func turnOnConnect() async {
        app?.settings.connectAway = true
        app?.applyDefaults()
        await continueRequest()
    }

    /// No device is added before the recovery key is saved: its screen comes first.
    func waitsForKey(_ ask: AccountAsk) -> Bool { status.mustSaveKey && (ask.kind == .request || ask.kind == .join) }

    /// The codes match, or, for a device that has compared one already, yes.
    func approve() async {
        guard let ask = shown, !busy, !waitsForKey(ask) else { return }
        if ask.kind == .invited || ask.kind == .again {
            approval.phase = .adding
            do {
                try perform("invite.answer", ["deviceId": ask.key, "yes": true])
                // Another list, whose box may be on its way still.
                if ask.kind == .again { remember { $0.hadBox = false } }
                waitForAnswer()
            } catch {
                approval.phase = .failed((error as? AccountOpFault ?? AccountOpFault(code: "")).text)
            }
            return
        }
        let before = approval.phase
        busy = true
        let unlocked = await lock.unlock(String(localized: "Add a device"))
        busy = false
        // The code may have run out while the lock was asked for.
        guard shown?.id == ask.id, approval.phase == before else { return }
        switch unlocked {
        case .cancelled: return
        case .noPasscode:
            dropPairing()
            approval.phase = .failed(AccountOpFault(code: "no_passcode").text)
            return
        case .unlocked: break
        }
        approval.unlockedAt = Date()
        approval.phase = .adding
        if case .code = before {
            app?.confirmCode(true, holdScreens: true)
        } else {
            await sendApproval()
        }
    }

    private func pairingFinished(_ e: CoreEvent) {
        if e.status == 0, let id = e.deviceID {
            pairedNow.insert(id)
            if status.state == .joining { joinPeer = id }
        }
        guard let pairing = approval.pairing, pairing == e.id else { return }
        app?.clearPairingResult()
        if e.status != 0 {
            if case .failed = approval.phase { return }
            let who = approval.name ?? String(localized: "the new device")
            approval.phase = .failed(e.text?.hasPrefix("invite_") == true ? AccountOpFault(code: "expired").text : PairingState.failureText(e.text ?? "", name: who))
        } else {
            // The approval goes when the device asks to join, so that its answer says whether a computer has to check it.
            waitForAnswer()
        }
    }

    private func sendApproval() async {
        guard let ask = shown, let id = approval.deviceID else { return }
        // The other person took their time: ask again rather than count an old yes.
        if approval.unlockedAt.map({ Date().timeIntervalSince($0) > Self.unlockLasts }) ?? true {
            guard await lock.unlock(String(localized: "Add a device")) == .unlocked else {
                approval.phase = .failed(AccountOpFault(code: "").text)
                return
            }
            guard shown?.id == ask.id else { return }
        }
        let scope = approval.scope
        let answer = command("approve", ["deviceId": id, "scope": scope.rawValue, "restricted": false, "unlocked": true])
        guard answer["ok"] as? Bool == true else {
            if answer["error"] as? String == "full" { full = true }
            approval.phase = .failed(AccountOpFault(code: answer["error"] as? String ?? "").text)
            refresh()
            return
        }
        // New here: seeing its screen, and showing it this one, wait until they are turned on for it.
        if pairedNow.contains(id) { app?.holdScreens(id) }
        if scope == .device {
            remember { if !$0.onlyHere.contains(id) { $0.onlyHere.append(id) } }
            finishAdding(waiting: false)
        } else if answer["waiting"] as? Bool == true {
            finishAdding(waiting: true)
        } else {
            waitForAnswer()
        }
        refresh()
    }

    /// The other device has two minutes to answer the library, and a little longer here.
    private func waitForAnswer() {
        addingTimeout?.cancel()
        settle()
        guard approval.phase == .adding else { return }
        addingTimeout = Task { [weak self] in
            try? await Task.sleep(for: .seconds(150))
            guard !Task.isCancelled, let self, self.approval.phase == .adding else { return }
            self.approval.phase = .failed(String(localized: "The other device didn’t answer. Try again."))
        }
    }

    private func finishAdding(waiting: Bool) {
        addingTimeout?.cancel()
        approval.phase = .done(waiting: waiting)
        asks.removeAll { $0.id == shown?.id }
    }

    /// Done, read.
    func finishAsk() { endAsk() }

    // MARK: The list

    /// Paired devices that could be on the list and aren't.
    var others: [DeviceItem] {
        guard status.state == .on, let app else { return [] }
        return app.devices.filter { d in !d.restricted && !members.contains { $0.id == d.id } }
    }

    /// Asks a paired device to join, or lets the rest trust one that only this device trusts. No code: one was compared at pairing.
    func add(_ device: DeviceItem) async {
        await attempt {
            guard !device.restricted else { throw AccountOpFault(code: "restricted") }
            guard !status.mustSaveKey else { throw AccountOpFault(code: "save_key") }
            try await unlock(String(localized: "Add a device"))
            if memory.onlyHere.contains(device.id) {
                let answer = try perform("approve", ["deviceId": device.id, "scope": AccountScope.all.rawValue, "restricted": false, "unlocked": true])
                if answer["waiting"] as? Bool == true { note = String(localized: "One of your computers has to check \(device.name) over Tailscale.") }
            } else {
                try perform("invite.paired", ["deviceId": device.id, "restricted": false, "unlocked": true])
                if !members.contains(where: { $0.id == device.id }) { asked.insert(device.id) }
            }
        }
    }

    /// Takes a device off for all of them. When it brought others, nothing happens until the person has said which go too.
    /// `entry`: of a second device under that ID, which alone goes.
    func remove(_ id: String, entry: String? = nil, name: String) async {
        removal = nil
        await attempt {
            try await unlock(String(localized: "Remove a device"), for: "remove \(entry ?? id)")
            try await takeOff(id, entry: entry, name: name, keep: nil)
        }
    }

    func removeAlso(_ id: String, _ on: Bool) {
        if on { removal?.going.insert(id) } else { removal?.going.remove(id) }
    }

    /// The answer to what it brought.
    func removeWithThose() async {
        guard let asked = removal, asked.phase == .also else { return }
        await attempt {
            try await stillUnlocked(String(localized: "Remove a device"), for: "remove \(asked.entry ?? asked.id)")
            try await takeOff(asked.id, entry: asked.entry, name: asked.name, keep: asked.brought.map(\.id).filter { !asked.going.contains($0) })
        }
    }

    private func takeOff(_ id: String, entry: String?, name: String, keep: [String]?) async throws {
        var fields: [String: Any] = ["unlocked": true]
        if let entry { fields["entry"] = entry } else { fields["deviceId"] = id }
        if let keep { fields["keep"] = keep }
        let answer = command("remove", fields)
        refresh()
        guard answer["ok"] as? Bool == true else {
            let code = answer["error"] as? String ?? ""
            guard code == "brought" else { throw AccountOpFault(code: code) }
            // Those this device itself stands on stay whatever is said, so they are no question.
            let needed = Set((answer["devices"] as? [[String: Any]] ?? []).filter { $0["needed"] as? Bool == true }.compactMap { $0["deviceId"] as? String })
            let brought = AccountDevice.list(answer["devices"]).filter { !needed.contains($0.id) }
            removal = AccountRemoval(id: id, entry: entry, name: name, brought: brought, going: Set(brought.map(\.id)))
            return
        }
        // Not to be asked about again when they try to come back.
        if entry == nil { declined.insert(id) }
        if let going = removal?.going { declined.formUnion(going) }
        guard signedIn, status.account else {
            removal = nil
            return
        }
        // At once: until the box says so, the service still takes the removed device's word.
        try? await inLine { try await self.push() }
        removal = AccountRemoval(id: id, entry: entry, name: name, phase: .signOutOthers)
    }

    /// Ends the sign-in on every other device, the removed one's with them. They stay on the list.
    func signOutOthers() async {
        await attempt {
            try await signedInFreshly {
                try await self.inLine { try await self.push() }
                try await self.service?.signOutOthers()
                self.removal = nil
            }
        }
    }

    /// Nothing more goes. While the question about what it brought is open, nothing has been removed.
    func closeRemoval() {
        removal = nil
        failure = nil
    }

    /// Takes this device off the list. Its pairings stay.
    func leave() async {
        await attempt {
            try perform("leave")
            await service?.signOut()
            remember(AccountMemory())
            clearAccount()
            (conflict, full) = (false, false)
            step = .overview
        }
    }

    /// What was known of the account's box, when this device is no longer signed in to it.
    private func clearAccount() {
        (boxMissing, otherBox, wentBack, needsSignIn, deletedOpen, deleted, lastRevision) = (false, false, false, false, false, nil, nil)
        (earlier, deletion) = (nil, nil)
    }

    /// Only the sign-in ends. The list, the pairings and what the other devices tell this one stay.
    func signOut() async {
        await attempt { await service?.signOut() }
        clearAccount()
        step = .overview
    }

    func deleteAccount(password: String) async {
        await attempt {
            try await service?.deleteAccount(password: password)
            remember { $0.hadBox = false }
            clearAccount()
            note = String(localized: "Account deleted.")
        }
    }

    /// Readable JSON: the list and settings from here, and what both services hold about the person.
    func copy() async -> Data? {
        var data: Data?
        await attempt {
            var copy: [String: Any] = [:]
            if status.state == .on { copy["devices"] = try perform("export")["copy"] }
            if signedIn, let service { copy["account"] = try await service.export() }
            data = try JSONSerialization.data(withJSONObject: copy, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes])
        }
        return data
    }

    // MARK: Notices

    /// Claims nobody has read about yet.
    var openClaims: [AccountDevice] { doubles.filter { !memory.readClaims.contains($0.entry) } }

    func closeClaim(_ claim: AccountDevice) { remember { $0.readClaims.append(claim.entry) } }

    /// What a device that left had added stays: nothing to do but to stop asking.
    func keepBrought(_ id: String) {
        remember { m in
            for i in m.left.indices { m.left[i].brought.removeAll { $0.id == id } }
            m.left.removeAll(where: \.brought.isEmpty)
        }
    }

    func closeRestarted() { remember { $0.restartedBy = nil } }

    func closeAdded(_ added: AccountAdded) { remember { $0.added.removeAll { $0.entry == added.entry } } }

    func isSelf(_ id: String?) -> Bool { id != nil && members.first(where: \.isSelf)?.id == id }

    // MARK: The questions over a screen

    enum Sheet: Equatable {
        case signInAgain, removal, deleted
        case ask(AccountAsk)
    }

    /// One at a time, the one that another waits for first.
    var sheet: Sheet? {
        if signingInAgain { return .signInAgain }
        if removal != nil { return .removal }
        if deletedOpen, deleted != nil { return .deleted }
        return shown.map(Sheet.ask)
    }

    /// Closed without an answer, which is never taken for one.
    func closeSheet() {
        switch sheet {
        case .signInAgain: cancelSignInAgain()
        case .removal: closeRemoval()
        case .deleted: closeDeleted()
        case .ask: closeAsk()
        case nil: break
        }
    }

    #if DEBUG
    /// Screenshots: a screen that needs a service or another device.
    func showDemo(step: Step = .overview, key: String? = nil, session: AccountSession? = nil, ask: AccountAsk? = nil, approval: AccountApproval? = nil,
                  removal: AccountRemoval? = nil) {
        recoveryKey = key
        self.removal = removal
        self.session = session
        self.step = step
        if let ask {
            asks = [ask]
            open(ask)
            if let approval { self.approval = approval }
        }
    }
    #endif
}
