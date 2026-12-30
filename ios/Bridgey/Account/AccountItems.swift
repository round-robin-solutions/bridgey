import UIKit

/// `status` of the signed list (rust/client, docs/session-client.md "Accounts"), as far as the screens need it. The list and
/// its state stay in the library, which makes every check.
struct AccountStatus: Equatable {
    enum State: String {
        case off, joining
        /// Approved, and one of the person's computers still has to check it over Tailscale.
        case waiting
        case on
        /// One device trusts this one, and only that device.
        case device
        case removed, reset
    }

    enum Recovery: String { case none, unsaved, set }

    /// Another device made a new recovery key. The older one ends then.
    struct Notice: Equatable {
        var deviceID: String?
        var name: String?
        var endsAt: Date
    }

    var state = State.off
    /// Which ways the list uses. Both can be on.
    var account = false
    var tailscale = false
    var recovery = Recovery.none
    var notice: Notice?
    /// Restored with the key alone and not compared with another device yet.
    var unconfirmed = false
    var keyMissing = false
    /// The box is out of date.
    var write = false

    init() {}

    /// Nil for a state this build doesn't know: nothing is offered then, least of all a new list.
    init?(_ json: [String: Any]) {
        guard let state = (json["state"] as? String).flatMap(State.init(rawValue:)) else { return nil }
        self.state = state
        let via = json["via"] as? [String] ?? (json["via"] as? String).map { [$0] } ?? []
        account = via.contains("account")
        tailscale = via.contains("tailscale")
        recovery = (json["recovery"] as? String).flatMap(Recovery.init(rawValue:)) ?? Recovery.none
        if let n = json["recoveryNotice"] as? [String: Any], let ends = Date(ms: n["endsAt"]) {
            let by = n["by"] as? [String: Any]
            notice = Notice(deviceID: by?["deviceId"] as? String, name: by?["name"] as? String, endsAt: ends)
        }
        unconfirmed = json["unconfirmed"] as? Bool ?? false
        keyMissing = json["keyMissing"] as? Bool ?? false
        write = json["write"] as? Bool ?? false
    }
}

extension Date {
    /// A time as the library gives it: Unix milliseconds.
    init?(ms value: Any?) {
        guard let ms = (value as? NSNumber)?.doubleValue, ms > 0 else { return nil }
        self.init(timeIntervalSince1970: ms / 1_000)
    }
}

/// A device on the list.
struct AccountDevice: Identifiable, Equatable {
    var id: String
    /// The signed entry that put it there. Adding it again makes a new one.
    var entry: String
    var name: String
    var platform: String?
    var addedAt: Date?
    var addedBy: String?
    var isSelf = false

    init?(_ json: [String: Any]) {
        guard let id = json["deviceId"] as? String, let entry = json["entry"] as? String else { return nil }
        self.id = id
        self.entry = entry
        name = json["name"] as? String ?? String(localized: "A device")
        platform = json["platform"] as? String
        addedAt = Date(ms: json["addedAt"])
        addedBy = json["addedBy"] as? String
        isSelf = json["self"] as? Bool ?? false
    }

    static func list(_ json: Any?) -> [AccountDevice] { (json as? [[String: Any]] ?? []).compactMap(AccountDevice.init) }
}

/// A question about a device that waits for the person.
struct AccountAsk: Identifiable, Equatable {
    enum Kind: String {
        /// A new device asks through the account; nothing is paired yet.
        case request
        /// A device that has just paired asks to join the list.
        case join
        /// A paired device offers this one its list.
        case invited
    }

    var kind: Kind
    /// The request's ID, or the device's.
    var key: String
    var name: String?
    var platform: String?
    var link: String?
    var via: String?

    var id: String { "\(kind.rawValue)-\(key)" }
}

/// Whom an approved device is trusted by.
enum AccountScope: String, CaseIterable, Identifiable {
    case all, device
    var id: String { rawValue }
}

/// How far the answer to a question has got.
struct AccountApproval: Equatable {
    enum Phase: Equatable {
        case asking
        case connecting
        /// Connect away from home is off, and the new device is somewhere else.
        case needsConnect
        case code(String)
        case adding
        case done(waiting: Bool)
        case failed(String)
    }

    var phase = Phase.asking
    var scope = AccountScope.all
    var pairing: UInt64?
    var deviceID: String?
    var name: String?
    var unlockedAt: Date?
}

/// What the recovery key opened, shown before anything is taken from it.
struct AccountRestore: Equatable {
    var key: String
    var box: AccountBox
    /// A clean list with this device alone. Every other device has to join again.
    var clean = false
    /// The older copy it comes from; nil for the account's present one.
    var savedAt: Date?
    var devices: [AccountDevice] = []
    var lastChange: Date?
}

/// Another device added this one's neighbour: shown until the person has seen it.
struct AccountAdded: Codable, Equatable, Identifiable {
    var entry: String
    var deviceID: String
    var name: String
    var by: String?
    var id: String { entry }
}

/// What the app itself remembers about the list, beside the sign-in in the app's part of the Keychain.
struct AccountMemory: Codable, Equatable {
    /// Entries the person has been told of; nil until this device is on a list.
    var known: [String]?
    var added: [AccountAdded] = []
    /// Trusted by this device alone, by the person's choice.
    var onlyHere: [String] = []
    /// The recovery key notice that was closed, by when it ends.
    var closedNotice: Date?
    /// The account had a box: when it is gone, the person is asked before a new one is made.
    var hadBox = false
    /// A clean list was started from an older copy, and the account still holds the old box.
    var mustStartFresh = false
    var restoredWithKey = false
    var refusedAt: Date?
    var wentBackAt: Date?
}

/// "iPhone" or "iPad".
@MainActor
enum ThisDevice {
    static var model: String { UIDevice.current.localizedModel }
}

/// An op the library refused.
struct AccountOpFault: Error, Equatable {
    let code: String

    @MainActor var text: String {
        let model = ThisDevice.model
        switch code {
        case "not_connected": return String(localized: "That device isn’t connected.")
        case "length": return String(localized: "The key has 28 characters.")
        case "characters", "check": return String(localized: "There’s a typing mistake in the key.")
        case "wrong_key": return String(localized: "That isn’t this account’s recovery key.")
        case "cannot_open": return String(localized: "The key doesn’t open the saved copy.")
        case "no_box": return String(localized: "This account has no saved copy.")
        case "no_key": return String(localized: "Open Bridgey on another of your devices to finish.")
        case "other_list": return String(localized: "This account belongs to a different list of devices.")
        case "remove_first": return String(localized: "The list has this device with an older key. Remove it on another device, then try again.")
        case "too_many": return String(localized: "The list holds 20 devices. Remove one first.")
        case "full": return String(localized: "The list has no room left.")
        case "restricted": return String(localized: "Servers, guests and limited devices can’t join.")
        case "newer": return String(localized: "Update Bridgey on this \(model).")
        case "state": return String(localized: "Bridgey can’t read its list of devices.")
        case "expired", "invalid_request": return String(localized: "The request has ended. Ask again on the new device.")
        case "no_passcode": return String(localized: "Set a passcode on this \(model) first.")
        default: return String(localized: "That didn’t work. Try again.")
        }
    }
}
