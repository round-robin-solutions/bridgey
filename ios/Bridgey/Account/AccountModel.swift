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
        case newKey
        case recoveryKey
        case join
        /// `clean`: to start a clean list, not to join the one there is.
        case enterKey(clean: Bool)
        case restore(AccountRestore)
    }

    private static let memoryKey = "memory"
    /// A yes from the screen lock counts this long, while the other device answers.
    static let unlockLasts: TimeInterval = 120

    /// This build has accounts. Without them the library is not asked, nothing is kept and nothing shows.
    let enabled: Bool
    let service: AccountServing?
    private let vault: SecretStore
    private let lock: DeviceLock
    private let tailscale: () -> Bool
    private weak var app: AppModel?
    private var client: CoreClient?

    @Published private(set) var status = AccountStatus()
    @Published private(set) var members: [AccountDevice] = []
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
    /// Shown once, in memory only.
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
    @Published private(set) var otherList = false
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
    private var lastRevision: String?
    private var syncing = false
    private var pushSoon: Task<Void, Never>?
    private var addingTimeout: Task<Void, Never>?

    init(enabled: Bool = Edition.accountsEnabled, service: AccountServing?, vault: SecretStore, lock: DeviceLock? = nil,
         tailscale: @escaping () -> Bool = TailscaleLink.connected) {
        self.enabled = enabled
        let service = enabled ? service : nil
        self.service = service
        self.vault = vault
        self.lock = lock ?? SystemDeviceLock()
        self.tailscale = tailscale
        session = service?.session
        memory = (try? vault.load(Self.memoryKey)).flatMap { try? JSONDecoder().decode(AccountMemory.self, from: $0) } ?? AccountMemory()
    }

    /// The real services and the app's part of the Keychain; without the services only Continue with Tailscale is offered.
    static func live(keeps: Bool) -> AccountModel {
        let vault: SecretStore = keeps ? KeychainStore(service: "in.roundrobin.bridgey.signin", accessGroup: Edition.privateKeychainGroup) : MemorySecretStore()
        return AccountModel(service: keeps ? Edition.accountServices.map { AccountService(services: $0, store: vault) } : nil, vault: vault)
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
            // Comes after every op while it lasts, so it must not ask for another one.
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
            guard let id, status.state != .on, !declined.contains(id) else { break }
            ask(AccountAsk(kind: .invited, key: id, name: json["name"] as? String ?? app?.device(id)?.name, platform: json["platform"] as? String ?? app?.device(id)?.platform,
                           via: json["via"] as? String))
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
        reviewMembers()
        settle()
    }

    /// An entry this device neither made nor has told the person about is worth a card: it may be somebody else's doing.
    private func reviewMembers() {
        var new = memory
        if status.state == .on {
            let mine = members.first(where: \.isSelf)?.id
            if let known = new.known {
                for m in members where !m.isSelf && !known.contains(m.entry) && !madeHere.contains(m.entry) && (m.addedBy == nil || m.addedBy != mine) {
                    new.added.append(AccountAdded(entry: m.entry, deviceID: m.id, name: m.name, by: name(m.addedBy)))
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

    /// Moves on from a screen whose wait is over.
    private func settle() {
        if step == .join, status.state == .on || status.state == .device {
            joinPeer = nil
            step = .overview
            failure = nil
            app?.clearPairingResult()
        }
        guard approval.phase == .adding, let shown else { return }
        let done: Bool = switch shown.kind {
        case .invited: status.state == .on || status.state == .device || status.state == .waiting
        default: members.contains { $0.id == approval.deviceID }
        }
        if done { finishAdding(waiting: shown.kind == .invited && status.state == .waiting) }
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
    private func unlock(_ reason: String) async throws {
        switch await lock.unlock(reason) {
        case .unlocked: break
        case .cancelled: throw AccountFault.cancelled
        case .noPasscode: throw AccountOpFault(code: "no_passcode")
        }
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
        otherList = false
        let box = try await service.box()
        if box != nil { remember { $0.hadBox = true } }
        if status.state == .on {
            step = .overview
            if let box {
                do { try take(box) } catch let fault as AccountOpFault where fault.code == "other_list" {
                    // Another list's account: this device stays on its own.
                    await service.signOut()
                    throw fault
                }
                try await push()
            } else if status.recovery == .none {
                // The list was Tailscale's alone until now, so there was never a box to miss.
                remember { $0.hadBox = false }
                try await addRecoveryKey()
            } else {
                boxMissing = true
            }
        } else if box != nil {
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
            $0.mustStartFresh = false
            $0.restoredWithKey = false
        }
        boxMissing = false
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
        canTryOlder = false
        step = .join
    }

    /// Off the list, waiting or trusted by one device: back to where nothing was asked.
    func stopJoining() {
        app?.cancelPairing()
        if status.state == .joining || status.state == .waiting { _ = try? perform("join.cancel") }
        joinPeer = nil
        failure = nil
        step = .overview
    }

    // MARK: The recovery key

    private func show(_ key: Any?) throws {
        guard let key = key as? String, !key.isEmpty else { throw AccountOpFault(code: "") }
        recoveryKey = key
        step = .recoveryKey
    }

    static func lastFour(of key: String) -> String { String(plain(key).suffix(4)) }

    /// A key as typed: letters and digits only, with the letters people mistake put right (O is 0, I and L are 1).
    static func plain(_ key: String) -> String {
        String(key.uppercased().filter { $0.isASCII && ($0.isLetter || $0.isNumber) }.map { ["O": "0", "I": "1", "L": "1"][$0] ?? $0 })
    }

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
        }
        await sync()
    }

    /// Left without saving it: the key is gone from memory, and the overview offers a new one.
    func forgetKey() {
        guard recoveryKey != nil else { return }
        recoveryKey = nil
        failure = nil
        if step == .recoveryKey { step = .overview }
        pushLater()
    }

    /// `oldKey`: somebody else may have it, so it ends at once.
    func newRecoveryKey(oldKey: String?) async { await attempt { try await addRecoveryKey(oldKey: oldKey) } }

    private func addRecoveryKey(oldKey: String? = nil) async throws {
        if let oldKey { try perform("recovery.check", ["recoveryKey": oldKey]) }
        try await unlock(String(localized: "Make a new recovery key"))
        var fields: [String: Any] = ["unlocked": true]
        if let oldKey { fields["oldKey"] = oldKey }
        try show(perform("recovery.new", fields)["recoveryKey"])
    }

    // MARK: Restoring with the key

    func openWithKey(_ key: String, clean: Bool) async {
        canTryOlder = false
        await attempt {
            try perform("recovery.check", ["recoveryKey": key])
            guard let box = try await service?.box() else { throw AccountOpFault(code: "no_box") }
            remember { $0.hadBox = true }
            do {
                step = .restore(try look(into: box, key: key, clean: clean))
            } catch let fault as AccountOpFault where ["wrong_key", "cannot_open"].contains(fault.code) {
                canTryOlder = true
                throw fault
            }
        }
    }

    /// The copies the account still holds, newest first, until one opens. It can only start a clean list.
    func openOlder(_ key: String) async {
        await attempt {
            guard let service else { return }
            for version in try await service.versions() {
                guard let box = try await service.version(version.revision) else { continue }
                guard var found = try? look(into: box, key: key, clean: true) else { continue }
                found.savedAt = version.writtenAt
                canTryOlder = false
                step = .restore(found)
                return
            }
            throw AccountOpFault(code: "cannot_open")
        }
    }

    private func look(into box: AccountBox, key: String, clean: Bool) throws -> AccountRestore {
        var fields: [String: Any] = ["recoveryKey": key, "box": box.box, "revision": box.revision]
        if clean { fields["clean"] = true }
        let answer = try perform("restore", fields)
        return AccountRestore(key: key, box: box, clean: clean, devices: AccountDevice.list(answer["devices"]), lastChange: Date(ms: answer["lastChange"]))
    }

    /// The library holds what a restore made until `box.wrote`, so nothing here changes before the account has taken the box:
    /// after any failure this device is as it was, and the same screen can be tried again.
    func restore() async {
        guard case let .restore(found) = step else { return }
        await attempt {
            try await unlock(String(localized: "Restore your devices"))
            guard let service else { return }
            // An older copy's keys may not write over the present one, so that one goes first.
            var replace = found.savedAt != nil
            while true {
                var fields: [String: Any] = ["recoveryKey": found.key, "box": found.box.box, "accept": true, "unlocked": true]
                if found.clean { fields["clean"] = true }
                // Without a revision it makes the first box, in place of the one that goes.
                if !replace { fields["revision"] = found.box.revision }
                let answer = try perform("restore", fields)
                let result: BoxWriteResult
                do {
                    guard let write = answer["write"] as? [String: Any] else { throw AccountOpFault(code: "") }
                    result = try await putRestored(write, service, replace: replace)
                } catch {
                    _ = command("restore.cancel")
                    throw error
                }
                switch result {
                case let .written(revision):
                    try restored(found, revision: revision, key: answer["recoveryKey"])
                    return
                case .changed:
                    _ = command("restore.cancel")
                    // Somebody wrote meanwhile: what is there now is shown first.
                    guard let box = try await service.box() else { throw AccountOpFault(code: "no_box") }
                    step = .restore(try look(into: box, key: found.key, clean: found.clean))
                    return
                case .notAWriter:
                    _ = command("restore.cancel")
                    // Only a key that is over now could have written there.
                    guard found.clean, !replace else { throw AccountOpFault(code: "cannot_open") }
                    replace = true
                }
            }
        }
        if recoveryKey == nil, status.state == .on { await sync() }
    }

    /// `replace`: the account's copy goes first. From then on it has none, so a write that got lost is sent again.
    private func putRestored(_ write: [String: Any], _ service: AccountServing, replace: Bool) async throws -> BoxWriteResult {
        guard replace else { return try await send(write, service) }
        try await service.startFresh()
        for _ in 0..<2 {
            do { return try await send(write, service) } catch AccountFault.cancelled { throw AccountFault.cancelled } catch {
                try await Task.sleep(for: .seconds(2))
            }
        }
        return try await send(write, service)
    }

    /// The account has the box: `box.wrote` makes the list this device's, and its status and devices are read after it.
    private func restored(_ found: AccountRestore, revision: String, key: Any?) throws {
        try perform("box.wrote", ["revision": revision])
        app?.cancelPairing()
        remember {
            $0.restoredWithKey = true
            $0.hadBox = true
            $0.mustStartFresh = false
            $0.refusedAt = nil
        }
        lastRevision = revision
        (full, conflict, boxMissing) = (false, false, false)
        if found.clean { try show(key) } else { step = .overview }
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
        guard let service, service.session != nil, status.state == .on, !syncing else { return }
        syncing = true
        defer {
            syncing = false
            session = service.session
        }
        do {
            // While the key is on the screen nothing is written: it has not been saved yet.
            if memory.mustStartFresh, recoveryKey == nil { try await replaceBox(service) }
            try await pull()
            try await push()
            try await lookNow()
        } catch {}
    }

    private func pull() async throws {
        guard let service, !memory.mustStartFresh else { return }
        guard let box = try await service.box() else {
            boxMissing = memory.hadBox
            return
        }
        boxMissing = false
        if box.revision != lastRevision { remember { $0.refusedAt = nil } }
        lastRevision = box.revision
        remember { $0.hadBox = true }
        do {
            try take(box)
        } catch let fault as AccountOpFault {
            otherList = fault.code == "other_list"
        }
    }

    private func take(_ box: AccountBox) throws {
        let answer = try perform("box.read", ["box": box.box, "revision": box.revision])
        lastRevision = box.revision
        otherList = false
        guard answer["rolledBack"] as? Bool == true else { return }
        // Once can be a mishap. Twice within a day is worth saying.
        if let last = memory.wentBackAt, Date().timeIntervalSince(last) < 86_400 { wentBack = true }
        remember { $0.wentBackAt = Date() }
    }

    private func send(_ write: [String: Any], _ service: AccountServing) async throws -> BoxWriteResult {
        guard let body = write["body"] as? String, let writer = write["writer"] as? String, let signature = write["signature"] as? String else { throw AccountFault.unavailable }
        return try await service.write(body: body, writer: writer, signature: signature)
    }

    private func push() async throws {
        guard let service else { return }
        for _ in 0..<4 {
            guard status.state == .on, status.account, status.write, !boxMissing, !otherList, recoveryKey == nil, !memory.mustStartFresh, memory.refusedAt == nil else { return }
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
                // Removed, or not listed there yet. What the account has now tells which; this device doesn't try again until it changes.
                try await pull()
                if status.state == .on { remember { $0.refusedAt = Date() } }
                return
            }
        }
    }

    /// The account takes nothing from this device. After a restore that means another recovery key replaced this one; otherwise
    /// it is worth saying only once it has lasted, since the device that approved this one may not have written yet.
    var refused: Bool {
        guard let at = memory.refusedAt else { return false }
        return memory.restoredWithKey || Date().timeIntervalSince(at) > 86_400
    }

    /// The person said to make the account's copy again.
    func makeNewCopy() async {
        await attempt {
            guard let service else { return }
            if boxMissing {
                try perform("box.gone")
                boxMissing = false
                remember {
                    $0.hadBox = false
                    $0.refusedAt = nil
                }
            } else {
                remember { $0.mustStartFresh = true }
                try await replaceBox(service)
            }
            try await push()
        }
    }

    private func replaceBox(_ service: AccountServing) async throws {
        try await service.startFresh()
        try perform("box.gone")
        lastRevision = nil
        boxMissing = false
        remember {
            $0.mustStartFresh = false
            $0.hadBox = false
            $0.refusedAt = nil
        }
    }

    // MARK: Requests from new devices

    func look() async {
        try? await lookNow()
        session = service?.session
    }

    private func lookNow() async throws {
        guard let service, service.session != nil, status.state == .on else { return }
        let waiting = try await service.requests()
        asks.removeAll { ask in ask.kind == .request && ask.id != shown?.id && !waiting.contains { $0.id == ask.key } }
        for request in waiting where !declined.contains(request.id) {
            let answer = command("request.read", ["offer": request.offer])
            guard answer["ok"] as? Bool == true, let link = answer["link"] as? String else { continue }
            ask(AccountAsk(kind: .request, key: request.id, platform: answer["platform"] as? String, link: link))
        }
    }

    private func ask(_ new: AccountAsk) {
        guard !asks.contains(where: { $0.id == new.id }) else { return }
        asks.append(new)
        if shown == nil { open(new) }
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
            if !answered { Task { try? await service?.decline(ask.key) } }
        case .join:
            // Paired just now for this: the pairing goes too.
            if pairedNow.contains(ask.key), let device = app?.device(ask.key) { app?.forget(device) }
        case .invited:
            _ = command("invite.answer", answer(ask, yes: false))
        }
        asks.removeAll { $0.id == ask.id }
        endAsk()
    }

    private func answer(_ ask: AccountAsk, yes: Bool) -> [String: Any] {
        var fields: [String: Any] = ["deviceId": ask.key, "yes": yes]
        if let via = ask.via { fields["via"] = via }
        return fields
    }

    /// Yes to a request: its invite is taken, and the code comes next.
    func continueRequest() async {
        guard let ask = shown, ask.kind == .request, let link = ask.link, let client else { return }
        let answer = client.invite(["op": "accept", "link": link])
        guard answer["ok"] as? Bool == true, let pairing = (answer["id"] as? NSNumber)?.uint64Value else {
            approval.phase = answer["error"] as? String == "connect_off" ? .needsConnect : .failed(AccountOpFault(code: "invalid_request").text)
            return
        }
        approval.pairing = pairing
        approval.phase = .connecting
        var fault: String?
        do {
            if try await service?.answer(ask.key) != true { fault = AccountOpFault(code: "expired").text }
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

    /// The codes match, or, for a device that has compared one already, yes.
    func approve() async {
        guard let ask = shown, !busy else { return }
        if ask.kind == .invited {
            approval.phase = .adding
            do {
                try perform("invite.answer", answer(ask, yes: true))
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

    func remove(_ id: String) async {
        await attempt {
            try await unlock(String(localized: "Remove a device"))
            try perform("remove", ["deviceId": id, "unlocked": true])
            // Not to be asked about again when it tries to come back.
            declined.insert(id)
        }
        await sync()
    }

    /// Takes this device off the list. Its pairings stay.
    func leave() async {
        await attempt {
            try perform("leave")
            await service?.signOut()
            remember(AccountMemory())
            (boxMissing, otherList, conflict, full, wentBack, lastRevision) = (false, false, false, false, false, nil)
            step = .overview
        }
    }

    func signOut() async {
        await attempt { await service?.signOut() }
        (boxMissing, otherList, wentBack, lastRevision) = (false, false, false, nil)
        step = .overview
    }

    func deleteAccount(password: String) async {
        await attempt {
            try await service?.deleteAccount(password: password)
            remember { $0.hadBox = false }
            (boxMissing, otherList, wentBack, lastRevision) = (false, false, false, nil)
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

    /// The new recovery key another device made, until it is closed.
    var openNotice: AccountStatus.Notice? {
        guard let notice = status.notice, memory.closedNotice != notice.endsAt else { return nil }
        return notice
    }

    func closeNotice() { remember { $0.closedNotice = status.notice?.endsAt } }

    func closeAdded(_ added: AccountAdded) { remember { $0.added.removeAll { $0.entry == added.entry } } }

    func isSelf(_ id: String?) -> Bool { id != nil && members.first(where: \.isSelf)?.id == id }

    #if DEBUG
    /// Screenshots: a screen that needs a service or another device.
    func showDemo(step: Step = .overview, key: String? = nil, session: AccountSession? = nil, ask: AccountAsk? = nil, approval: AccountApproval? = nil) {
        recoveryKey = key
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
