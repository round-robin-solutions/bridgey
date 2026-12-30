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
    var addedBy: String?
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
    }
}

/// Whom to trust because of the list: the whole picture each time.
struct AccountTrust: Equatable {
    var members: [AccountMember] = []
    /// Take `account.*` from these and nothing else.
    var waiting: [AccountPeer] = []
    /// What a waiting device signed that it is, when the answer says so.
    var waitingKinds: [String: String] = [:]
    var removed: [AccountPeer] = []
    /// Which removal took each of them off: a later one of the same device is another.
    var removals: [AccountPeer: String] = [:]

    init(members: [AccountMember] = [], waiting: [AccountPeer] = [], removed: [AccountPeer] = []) {
        self.members = members
        self.waiting = waiting
        self.removed = removed
    }

    init?(_ json: Any?) {
        guard let json = json as? [String: Any], let members = json["members"] as? [Any],
              let waiting = json["waiting"] as? [Any], let removed = json["removed"] as? [Any] else { return nil }
        self.init(members: members.compactMap { AccountMember($0) }, waiting: waiting.compactMap { AccountPeer($0) }, removed: removed.compactMap { AccountPeer($0) })
        for case let item as [String: Any] in waiting {
            if let peer = AccountPeer(item), let kind = item["platform"] as? String { waitingKinds[peer.id] = kind }
        }
        for case let item as [String: Any] in removed {
            if let peer = AccountPeer(item), let removal = item["removal"] as? String { removals[peer] = removal }
        }
    }

    var others: [AccountMember] { members.filter { !$0.isSelf } }
}

struct AccountStatus: Equatable {
    enum State: String { case off, joining, waiting, on, device, removed, reset }

    struct RecoveryNotice: Equatable {
        var deviceID: String?
        var name: String?
        var endsAt: Date
    }

    var state: State = .off
    var via: Set<String> = []
    /// `none`, `unsaved` or `set`.
    var recovery = "none"
    var notice: RecoveryNotice?
    /// The box is out of date.
    var write = false

    init(state: State = .off, via: Set<String> = [], recovery: String = "none", notice: RecoveryNotice? = nil, write: Bool = false) {
        self.state = state
        self.via = via
        self.recovery = recovery
        self.notice = notice
        self.write = write
    }

    init?(_ json: Any?) {
        guard let json = json as? [String: Any], let state = (json["state"] as? String).flatMap(State.init(rawValue:)) else { return nil }
        self.init(state: state, via: Set(json["via"] as? [String] ?? []), recovery: json["recovery"] as? String ?? "none", write: jsonBool(json["write"]) == true)
        if let raw = json["recoveryNotice"] as? [String: Any], let end = jsonInteger(raw["endsAt"]) {
            let by = raw["by"] as? [String: Any]
            notice = RecoveryNotice(deviceID: (by?["deviceId"] as? String)?.lowercased(), name: by?["name"] as? String,
                                    endsAt: Date(timeIntervalSince1970: TimeInterval(end) / 1000))
        }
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
    var devices: [AccountMember] { (json["devices"] as? [Any] ?? []).compactMap { AccountMember($0) } }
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
