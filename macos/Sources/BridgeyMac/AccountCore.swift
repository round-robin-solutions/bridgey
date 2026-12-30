import Foundation

/*
 * The shared account code (rust/proto/src/account, through the connect library), called as docs/protocol.md "Accounts" says:
 * one command on the stored state; this Mac signs what the answer asks for; the new state is stored before anything in the
 * answer is acted on. Every check of a signature, a list, a key or a Tailscale answer is made there, never here.
 */

let accountFeatureKey = "account_draft1"

enum AccountKinds {
    static let invite = "account.invite"
    static let join = "account.join"
    static let joined = "account.joined"
    static let list = "account.list"
    static let key = "account.key"

    static let all: Set<String> = [invite, join, joined, list, key]
    /// The largest plaintext of any of them.
    static let maximumBytes = 45_056
}

/// A device as an authenticated session has it: its ID and pinned key (standard base64).
struct AccountPeer: Equatable, Hashable {
    let id: String
    let key: String

    var json: [String: Any] { ["deviceId": id, "key": key] }

    init(id: String, key: String) {
        self.id = id.lowercased()
        self.key = key
    }

    init?(_ json: Any?) {
        guard let json = json as? [String: Any], let id = json["deviceId"] as? String, let key = json["key"] as? String else { return nil }
        self.init(id: id, key: key)
    }
}

struct AccountMember: Equatable, Identifiable {
    let peer: AccountPeer
    var platform = ""
    var name = ""
    var addedAt: Date?
    /// Always a device ID, maybe of one that has gone. `addedByName` is what to show.
    var addedBy: String?
    var addedByName: String?
    /// The device that added it took itself off.
    var adderLeft = false
    var isSelf = false

    var id: String { peer.id }

    init(peer: AccountPeer, platform: String = "", name: String = "", addedAt: Date? = nil, addedBy: String? = nil, isSelf: Bool = false) {
        self.peer = peer
        self.platform = platform
        self.name = name
        self.addedAt = addedAt
        self.addedBy = addedBy
        self.isSelf = isSelf
    }

    init?(_ json: Any?) {
        guard let peer = AccountPeer(json), let json = json as? [String: Any] else { return nil }
        self.init(peer: peer, platform: json["platform"] as? String ?? "",
                  name: sanitizedPeerName(json["name"] as? String, fallback: "Bridgey device"),
                  addedAt: jsonInteger(json["addedAt"]).map { Date(timeIntervalSince1970: TimeInterval($0) / 1000) },
                  addedBy: (json["addedBy"] as? String)?.lowercased(), isSelf: jsonBool(json["self"]) == true)
        addedByName = (json["addedByName"] as? String).map { sanitizedPeerName($0, fallback: "Bridgey device") }
        adderLeft = jsonBool(json["adderLeft"]) == true
    }
}

/// A device to take `account.*` from and nothing else, and why.
struct AccountWaiting: Equatable {
    enum Why: String {
        /// This Mac can check it on Tailscale, or it can check this Mac.
        case check, helper
        /// One of the two started its list again and asks the other along.
        case again
        /// It is off the list and may connect to hear that. Never dialled, and shown nowhere.
        case removed
    }

    let peer: AccountPeer
    let why: Why
    /// What it signed that it is, for the check.
    var platform = ""

    var id: String { peer.id }

    init(peer: AccountPeer, why: Why, platform: String = "") {
        self.peer = peer
        self.why = why
        self.platform = platform
    }

    init?(_ json: Any?) {
        guard let peer = AccountPeer(json), let json = json as? [String: Any] else { return nil }
        // A reason a later version added gets the least: it may connect, and that is all.
        self.init(peer: peer, why: (json["why"] as? String).flatMap(Why.init(rawValue:)) ?? .removed, platform: json["platform"] as? String ?? "")
    }
}

/// Whom to trust because of the list: the whole picture each time.
struct AccountTrust: Equatable {
    var members: [AccountMember] = []
    /// One of these can be in `removed` too: its pairing goes, and it may still connect to hear that.
    var waiting: [AccountWaiting] = []
    var removed: [AccountPeer] = []
    /// Which removal took each of them off: a later one of the same device is another.
    var removals: [AccountPeer: String] = [:]
    /// They claim the ID of another device. Shown, so that the person takes them off, and never trusted or connected.
    var doubles: [AccountNamed] = []

    init(members: [AccountMember] = [], waiting: [AccountWaiting] = [], removed: [AccountPeer] = []) {
        self.members = members
        self.waiting = waiting
        self.removed = removed
    }

    init?(_ json: Any?) {
        guard let json = json as? [String: Any], let members = json["members"] as? [Any],
              let waiting = json["waiting"] as? [Any], let removed = json["removed"] as? [Any] else { return nil }
        self.init(members: members.compactMap { AccountMember($0) }, waiting: waiting.compactMap { AccountWaiting($0) }, removed: removed.compactMap { AccountPeer($0) })
        for case let item as [String: Any] in removed {
            if let peer = AccountPeer(item), let removal = item["removal"] as? String { removals[peer] = removal }
        }
        doubles = (json["doubles"] as? [Any] ?? []).compactMap { AccountNamed($0) }.filter { $0.entry != nil }
    }

    var others: [AccountMember] { members.filter { !$0.isSelf } }
    func waits(_ peer: AccountPeer, _ why: AccountWaiting.Why...) -> Bool { waiting.contains { $0.peer == peer && (why.isEmpty || why.contains($0.why)) } }
    /// Listed or waiting, so a connection with it may stay.
    func knows(_ id: String) -> Bool { members.contains { $0.id == id } || waiting.contains { $0.id == id } }
}

struct AccountStatus: Equatable {
    enum State: String { case off, joining, waiting, on, device, removed, reset }

    var state: State = .off
    var via: Set<String> = []
    /// `none`, `unsaved` or `set`.
    var recovery = "none"
    /// The box is out of date.
    var write = false
    /// The list is too large for the box, which only a listed device doing harm brings about.
    var full = false
    /// This Mac started its list again without the recovery key, and the new one is not in the account yet.
    var startedAgain = false

    init(state: State = .off, via: Set<String> = [], recovery: String = "none", write: Bool = false, full: Bool = false) {
        self.state = state
        self.via = via
        self.recovery = recovery
        self.write = write
        self.full = full
    }

    init?(_ json: Any?) {
        guard let json = json as? [String: Any], let state = (json["state"] as? String).flatMap(State.init(rawValue:)) else { return nil }
        self.init(state: state, via: Set(json["via"] as? [String] ?? []), recovery: json["recovery"] as? String ?? "none", write: jsonBool(json["write"]) == true, full: jsonBool(json["full"]) == true)
        startedAgain = jsonBool(json["startedAgain"]) == true
    }
}

struct AccountMessage: Equatable {
    let to: String
    let kind: String
    let plaintext: String
}

struct AccountAnswer {
    let json: [String: Any]

    var ok: Bool { jsonBool(json["ok"]) == true }
    var error: String { json["error"] as? String ?? "invalid" }
    var status: AccountStatus? { AccountStatus(json["status"]) }
    var trust: AccountTrust? { AccountTrust(json["trust"]) }
    var recoveryKey: String? { json["recoveryKey"] as? String }
    var write: AccountBoxWrite? { AccountBoxWrite(json["write"]) }
    var news: [[String: Any]] { json["news"] as? [[String: Any]] ?? [] }
    /// Named in a question only, so without a key where the answer has none.
    var devices: [AccountNamed] { (json["devices"] as? [Any] ?? []).compactMap { AccountNamed($0) } }
    var removed: [AccountNamed] { (json["removed"] as? [Any] ?? []).compactMap { AccountNamed($0) } }
    /// In the answer of `restore`: they claim the ID of a device this Mac knows with another key. Shown, never ticked.
    var doubles: [AccountNamed] { (json["doubles"] as? [Any] ?? []).compactMap { AccountNamed($0) } }
    var lastChange: Date? { jsonInteger(json["lastChange"]).map { Date(timeIntervalSince1970: TimeInterval($0) / 1000) } }

    var send: [AccountMessage] {
        (json["send"] as? [[String: Any]] ?? []).compactMap { item in
            guard let to = item["to"] as? String, let kind = item["kind"] as? String, AccountKinds.all.contains(kind),
                  let plaintext = item["plaintext"] as? String else { return nil }
            return AccountMessage(to: to.lowercased(), kind: kind, plaintext: plaintext)
        }
    }

    static func failed(_ error: String) -> AccountAnswer { AccountAnswer(json: ["ok": false, "error": error]) }
}

/// A device in a question: only what the person needs to know which one it is. One membership each: a second one with the same
/// device ID is another device until the person says otherwise.
struct AccountNamed: Equatable, Identifiable {
    let deviceID: String
    /// The membership, where the answer names it.
    var entry: String?
    let name: String
    var platform = ""
    var addedAt: Date?
    /// Always a device ID, maybe of one that has gone. `addedByName` is what to show.
    var addedBy: String?
    var addedByName: String?
    /// Another one here has the same device ID, and only one of them can be real.
    var same = false
    /// It stays whatever the person says, because this Mac is on the list through it.
    var needed = false

    var id: String { entry ?? deviceID }

    init(deviceID: String, entry: String? = nil, name: String, platform: String = "") {
        self.deviceID = deviceID
        self.entry = entry
        self.name = name
        self.platform = platform
    }

    init?(_ json: Any?) {
        guard let json = json as? [String: Any], let id = json["deviceId"] as? String else { return nil }
        self.init(deviceID: id.lowercased(), entry: json["entry"] as? String, name: sanitizedPeerName(json["name"] as? String, fallback: "Bridgey device"),
                  platform: json["platform"] as? String ?? "")
        addedAt = jsonInteger(json["addedAt"]).map { Date(timeIntervalSince1970: TimeInterval($0) / 1000) }
        addedBy = (json["addedBy"] as? String)?.lowercased()
        addedByName = (json["addedByName"] as? String).map { sanitizedPeerName($0, fallback: "Bridgey device") }
        same = jsonBool(json["same"]) == true
        needed = jsonBool(json["needed"]) == true
    }
}

/// A call to the service that only a listed device or the recovery key may make, with its signature. Sent exactly as signed.
struct AccountCall: Equatable {
    let method: String
    let path: String
    var body = ""
    let writer: String
    let signature: String

    init?(_ json: Any?, method: String? = nil, path: String? = nil, body: String? = nil) {
        guard let json = json as? [String: Any], let writer = json["writer"] as? String, let signature = json["signature"] as? String,
              let method = method ?? json["method"] as? String, let path = path ?? json["path"] as? String, path.hasPrefix("/v1/") else { return nil }
        (self.method, self.path, self.writer, self.signature) = (method, path, writer, signature)
        self.body = body ?? json["body"] as? String ?? ""
    }
}

/// A box somebody deleted that was this list's, and the call that puts it back.
struct AccountDeletedBox: Equatable {
    let revision: String
    let deletedAt: Date
    let devices: [String]
    let call: AccountCall

    init?(_ json: Any?) {
        guard let json = json as? [String: Any], let revision = json["revision"] as? String, let at = jsonInteger(json["deletedAt"]),
              let call = AccountCall(json["call"]) else { return nil }
        self.revision = revision
        deletedAt = Date(timeIntervalSince1970: TimeInterval(at) / 1000)
        devices = (json["devices"] as? [String] ?? []).map { sanitizedPeerName($0, fallback: "Bridgey device") }
        self.call = call
    }
}

/// The box and its signature, for the service, exactly as the shared code made them.
struct AccountBoxWrite: Equatable {
    let body: String
    let writer: String
    let signature: String

    init?(_ json: Any?) {
        guard let json = json as? [String: Any], let body = json["body"] as? String, let writer = json["writer"] as? String,
              let signature = json["signature"] as? String else { return nil }
        (self.body, self.writer, self.signature) = (body, writer, signature)
    }
}

@MainActor
final class AccountCore {
    /// One call to the shared code. Tests put a recorded one here.
    nonisolated(unsafe) static var command: ([String: Any]) -> [String: Any] = { ConnectLibrary.shared()?.command(0, $0) ?? [:] }

    /// This build has accounts, and the shared code. Tests say so themselves.
    nonisolated(unsafe) static var available: () -> Bool = { Edition.accountsEnabled && ConnectLibrary.shared() != nil }

    private let store: AccountStore
    /// This device as it pairs, and its identity key's signature (DER, base64). Nil while the pairing file cannot be read.
    var me: () -> [String: Any]? = { nil }
    var sign: (Data) -> String? = { _ in nil }
    /// A restore is being written to the service: its state is not stored yet, so nothing else may change the stored one.
    private(set) var held = false

    init(store: AccountStore) { self.store = store }

    /// Runs one op and stores the new state. The answer is there only once that is on disk.
    func run(_ op: String, _ fields: [String: Any] = [:]) -> AccountAnswer {
        guard !held else { return .failed("busy") }
        let answer = call(op, fields)
        return !answer.ok || keep(answer) ? answer : .failed("not_saved")
    }

    /// An op whose state is stored later with `finish`, or never: nothing else runs in between.
    func draft(_ op: String, _ fields: [String: Any]) -> AccountAnswer {
        guard !held else { return .failed("busy") }
        let answer = call(op, fields)
        held = answer.ok
        return answer
    }

    /// Ends a draft: `keep` stores its state, otherwise the answer is thrown away with everything in it.
    func finish(_ answer: AccountAnswer, keep: Bool) -> Bool {
        held = false
        return keep && self.keep(answer)
    }

    private func keep(_ answer: AccountAnswer) -> Bool {
        guard let state = answer.json["state"] as? String else { return true }
        return store.update { $0.state = state }
    }

    private func call(_ op: String, _ fields: [String: Any]) -> AccountAnswer {
        // Kept, never replaced: a new state in its place would lose the list.
        guard !store.unreadable else { return .failed("state") }
        guard let me = me() else { return .failed("unavailable") }
        var cmd = fields
        cmd["op"] = op
        let reply = Self.command(["c": "account", "state": store.record.state ?? NSNull(), "me": me,
                                  "now": Int64(Date().timeIntervalSince1970 * 1_000), "cmd": cmd])
        guard let wanted = reply["sign"] as? [String], let resume = reply["resume"] as? String else { return AccountAnswer(json: reply) }
        let signatures = wanted.compactMap { Data(base64Encoded: $0).flatMap(sign) }
        guard signatures.count == wanted.count else { return .failed("unavailable") }
        return AccountAnswer(json: Self.command(["c": "account.signed", "resume": resume, "signatures": signatures]))
    }
}

/// Is the other end of a connection the same person on Tailscale? The shared code decides from what this Mac's own
/// Tailscale says; nothing here reads the answers.
enum AccountTailscale {
    struct Path: Equatable, Sendable {
        let remote: String
        let port: Int
        let local: String
    }

    enum Verdict: Equatable {
        case samePerson
        /// The connection does not run over Tailscale, so it says nothing about who is there.
        case elsewhere
        case refused
    }

    static func ask(_ path: Path, platform: String) async -> Verdict {
        guard TailnetStatus.isTailnet(path.remote) else { return .elsewhere }
        let installation = await TailscaleInstallation.detect()
        guard let executable = installation.executable else { return .refused }
        return await Task.detached(priority: .userInitiated) {
            let target = path.remote.contains(":") ? "[\(path.remote)]:\(path.port)" : "\(path.remote):\(path.port)"
            let status = answer(executable, ["status", "--json", "--peers=false"])
            let whois = answer(executable, ["whois", "--json", target])
            let reply = AccountCore.command(["c": "tailscale.check", "status": status, "whois": whois, "remote": path.remote,
                                             "local": path.local, "platform": platform])
            return jsonBool(reply["ok"]) == true ? .samePerson : .refused
        }.value
    }

    private static func answer(_ executable: URL, _ arguments: [String]) -> Any {
        guard case let .output(data) = TailscaleStatusCommand.run(executable: executable, arguments: arguments),
              let object = try? JSONSerialization.jsonObject(with: data) else { return NSNull() }
        return object
    }

    /// The kind of device Tailscale's own word for a system means.
    static func platform(_ os: String) -> String {
        let name = os.lowercased()
        return name == "macos" || name == "darwin" ? "macos" : name
    }
}
