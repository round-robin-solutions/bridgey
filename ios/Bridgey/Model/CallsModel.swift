import Foundation

/// Calls through the phone (`dialer_draft1`, area 2): its contacts and recent calls, and placing a call. The phone does the
/// calling and its sound stays there. bridgey_core asks the phone and keeps the rules (rust/client/src/calls.rs); nothing is
/// kept on this device.
@MainActor
final class CallsModel: ObservableObject, SessionFeature {
    struct Number: Identifiable, Equatable {
        var address: String
        var label: String?
        var id: String { address }
    }

    struct WhatsApp: Identifiable, Equatable {
        var address: String
        var voice: Int64?
        var video: Int64?
        var id: String { address }
    }

    struct Row: Identifiable, Equatable {
        enum Kind: Equatable {
            /// The number as typed.
            case number
            case contact
            /// incoming, outgoing, missed, rejected and so on, as the phone says.
            case recent(type: String, date: Date)
        }

        let id: String
        var kind: Kind
        var name: String
        var numbers: [Number]
        var whatsapp: [WhatsApp] = []
    }

    struct Sim: Identifiable, Equatable {
        var id: Int64
        var label: String
    }

    /// The phone has two SIMs and no choice made.
    struct SimChoice: Equatable {
        var address: String
        var sims: [Sim]
    }

    private(set) weak var app: AppModel?
    private var client: CoreClient?
    @Published private(set) var phoneID: String?
    @Published private(set) var ready = false
    @Published private(set) var rows: [Row] = []
    @Published private(set) var loading = false
    @Published private(set) var calling = false
    @Published var query = "" { didSet { if query != oldValue { search() } } }
    @Published var choosingSim: SimChoice?
    @Published var notice: String?

    func attach(_ app: AppModel) { self.app = app }

    func clientChanged(_ client: CoreClient?) {
        self.client = client
        if client == nil { clear() }
    }

    private func clear() {
        ready = false
        rows = []
        loading = false
        calling = false
        choosingSim = nil
    }

    func handle(_ e: CoreEvent) {
        guard let id = phoneID, e.deviceID == id else { return }
        switch e.kind {
        case .features, .connected, .disconnected: reload()
        case .calls where e.name == "changed": reload()
        case .calls where e.name == "call": called(e.json)
        default: break
        }
    }

    var phoneName: String { phoneID.flatMap { app?.deviceName($0) } ?? "" }

    func show(_ deviceID: String) {
        if phoneID != deviceID {
            clear()
            phoneID = deviceID
            query = ""
        }
        _ = command(["op": "recents", "limit": 50])
        reload()
    }

    private func search() {
        _ = command(["op": "search", "query": query])
        reload()
    }

    private func reload() {
        let state = command(["op": "state"])
        ready = state["available"] as? Bool == true && !(state["phone"] is NSNull) && state["phone"] != nil
        calling = state["calling"] as? Bool ?? false
        loading = state["searching"] as? Bool == true || state["loadingRecents"] as? Bool == true
        rows = (command(["op": "rows", "query": query, "limit": 50])["rows"] as? [[String: Any]] ?? []).compactMap(Self.row)
    }

    static func row(_ json: [String: Any]) -> Row? {
        guard let id = json["rowId"] as? String ?? (json["rowId"] as? NSNumber)?.stringValue else { return nil }
        func int(_ value: Any?) -> Int64? { (value as? NSNumber)?.int64Value }
        let address = json["address"] as? String ?? ""
        switch json["kind"] as? String {
        case "number":
            return Row(id: id, kind: .number, name: address, numbers: [Number(address: address)])
        case "contact":
            let numbers = (json["numbers"] as? [[String: Any]] ?? []).compactMap { n in
                (n["address"] as? String).map { Number(address: $0, label: (n["label"] as? String).flatMap { $0.isEmpty ? nil : $0 }) }
            }
            let whatsapp = (json["whatsapp"] as? [[String: Any]] ?? []).compactMap { w in
                (w["address"] as? String).map { WhatsApp(address: $0, voice: int(w["voice"]), video: int(w["video"])) }
            }
            return Row(id: id, kind: .contact, name: json["name"] as? String ?? "", numbers: numbers, whatsapp: whatsapp)
        case "recent":
            let date = Date(timeIntervalSince1970: Double(int(json["date"]) ?? 0) / 1_000)
            let name = (json["name"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            return Row(id: id, kind: .recent(type: json["type"] as? String ?? "", date: date),
                       name: name ?? (address.isEmpty ? String(localized: "Private number") : address),
                       numbers: address.isEmpty ? [] : [Number(address: address)])
        default:
            return nil
        }
    }

    // MARK: Calling

    func call(_ address: String, sim: Int64? = nil) {
        choosingSim = nil
        var request: [String: Any] = ["op": "call", "address": address]
        if let sim { request["subId"] = sim }
        let answer = command(request)
        if answer["error"] as? String == "choose_sim" {
            let sims = (answer["sims"] as? [[String: Any]] ?? []).compactMap { s in
                (s["subId"] as? NSNumber).map { Sim(id: $0.int64Value, label: s["label"] as? String ?? "") }
            }
            choosingSim = SimChoice(address: address, sims: sims)
            return
        }
        failed(answer)
    }

    func whatsapp(_ dataID: Int64, video: Bool) {
        failed(command(["op": "whatsapp", "dataId": dataID, "video": video]))
    }

    private func failed(_ answer: [String: Any]) {
        guard answer["ok"] as? Bool != true else { return reload() }
        notice = switch answer["error"] as? String {
        case "busy", "too_soon": String(localized: "Wait for the call that is starting.")
        case "invalid": String(localized: "That number can’t be called.")
        case "not_connected": String(localized: "\(phoneName) isn’t connected.")
        default: String(localized: "\(phoneName) couldn’t place the call.")
        }
    }

    private func called(_ json: [String: Any]) {
        switch json["result"] as? String {
        case "sent": break
        case "started": notice = String(localized: "Calling from \(phoneName)")
        case "confirm": notice = String(localized: "Confirm the call on \(phoneName)")
        case "no_answer": notice = String(localized: "\(phoneName) didn’t answer.")
        default:
            notice = switch json["reason"] as? String {
            case "emergency": String(localized: "Call emergency numbers from your phone.")
            case "invalid", "not_found": String(localized: "That number can’t be called.")
            case "no_sim": String(localized: "\(phoneName) has no SIM to call with.")
            case "permission", "disabled": String(localized: "Turn on Calls in Bridgey on \(phoneName).")
            default: String(localized: "\(phoneName) couldn’t place the call.")
            }
        }
        reload()
    }

    private func command(_ command: [String: Any]) -> [String: Any] {
        guard let client, let phoneID else { return ["ok": false, "error": "not_connected"] }
        return client.phone(.calls, deviceID: phoneID, command: command)
    }
}
