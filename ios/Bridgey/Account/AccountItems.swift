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

    var state = State.off
    /// Which ways the list uses. Both can be on.
    var account = false
    var tailscale = false
    var recovery = Recovery.none
    /// Restored with the key alone and not compared with another device yet.
    var unconfirmed = false
    var keyMissing = false
    /// The box is out of date.
    var write = false
    /// The list is too large for the box, which only a listed device doing harm brings about.
    var full = false
    /// This device started a list of its own, and the account does not have its copy yet.
    var startedAgain = false
    /// The recovery key has been shown and nobody has said yet that they have it. The library keeps it until then.
    var mustSaveKey: Bool { state == .on && recovery == .unsaved }

    init() {}

    /// Nil for a state this build doesn't know: nothing is offered then, least of all a new list.
    init?(_ json: [String: Any]) {
        guard let state = (json["state"] as? String).flatMap(State.init(rawValue:)) else { return nil }
        self.state = state
        let via = json["via"] as? [String] ?? (json["via"] as? String).map { [$0] } ?? []
        account = via.contains("account")
        tailscale = via.contains("tailscale")
        recovery = (json["recovery"] as? String).flatMap(Recovery.init(rawValue:)) ?? Recovery.none
        unconfirmed = json["unconfirmed"] as? Bool ?? false
        keyMissing = json["keyMissing"] as? Bool ?? false
        write = json["write"] as? Bool ?? false
        full = json["full"] as? Bool ?? false
        startedAgain = json["startedAgain"] as? Bool ?? false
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
    /// The device that added it, which may be gone, and what it was called.
    var addedBy: String?
    var addedByName: String?
    /// `start`, `account`, `tailscale` or `recovery`.
    var via: String?
    /// The one that added it took itself off, and this one stayed.
    var adderLeft = false
    /// Another row of the same answer claims the same device ID.
    var same = false
    var isSelf = false

    init?(_ json: [String: Any]) {
        guard let id = json["deviceId"] as? String else { return nil }
        self.id = id
        // One that is off the list, or named in a question, has none.
        entry = json["entry"] as? String ?? ""
        name = json["name"] as? String ?? String(localized: "A device")
        platform = json["platform"] as? String
        addedAt = Date(ms: json["addedAt"])
        addedBy = json["addedBy"] as? String
        addedByName = json["addedByName"] as? String
        via = json["via"] as? String
        adderLeft = json["adderLeft"] as? Bool ?? false
        same = json["same"] as? Bool ?? false
        isSelf = json["self"] as? Bool ?? false
    }

    /// Who added it, and when.
    var origin: String {
        let day = addedAt?.formatted(date: .abbreviated, time: .omitted) ?? ""
        if let addedByName, adderLeft { return String(localized: "Added by \(addedByName), which left by itself") }
        if let addedByName { return String(localized: "Added by \(addedByName), \(day)") }
        return switch via {
        case "start": String(localized: "The first device, \(day)")
        case "recovery": String(localized: "Added with the recovery key, \(day)")
        default: String(localized: "Added \(day)")
        }
    }

    /// For one that claims the ID of another device.
    var claim: String {
        if let addedByName { return String(localized: "A second \(name), added by \(addedByName). Not trusted.") }
        return String(localized: "A second \(name). Not trusted.")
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
        /// A device of this very list left it and started another. A thief can do that too, so it is never put in front of
        /// anybody: the person opens it.
        case again
    }

    var kind: Kind
    /// The request's ID, or the device's.
    var key: String
    var name: String?
    var platform: String?
    var link: String?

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
    /// Nil: from what this device holds itself.
    var box: AccountBox?
    /// The account's present box, which the restored one takes the place of; nil for a first one.
    var revision: String?
    /// When the older copy was made, where the present one doesn't open.
    var savedAt: Date?
    /// Starts the list again, with this device and those chosen in `keep`.
    var clean = false
    var devices: [AccountDevice] = []
    /// Taken off, by whomever.
    var removed: [AccountDevice] = []
    /// Claims to the ID of a device this one knows. They can't come along.
    var doubles: [AccountDevice] = []
    var lastChange: Date?
    /// The `entry` of each: two devices can claim one ID.
    var keep: Set<String> = []
}

/// Removing a device: what it added is asked about, and nothing is removed before the answer.
struct AccountRemoval: Equatable {
    enum Phase: Equatable {
        case also
        /// It is off the list. Its sign-in may go too.
        case signOutOthers
    }

    var id: String
    /// For a second device under an ID: which of them.
    var entry: String?
    var name: String
    var phase = Phase.also
    var brought: [AccountDevice] = []
    /// Those of `brought` that go as well.
    var going: Set<String> = []
}

/// A box somebody deleted, and the signed call that puts it back.
struct AccountDeletedBox: Equatable {
    var revision: String
    var deletedAt: Date
    var devices: [String]
    var call: AccountCall
    /// Found with a recovery key on a device that is not on the list: restoring goes on after it.
    var key: String?
    var clean = false

    init?(_ json: [String: Any]?) {
        guard let json, let revision = json["revision"] as? String, let at = Date(ms: json["deletedAt"]), let call = AccountCall(json["call"]) else { return nil }
        self.revision = revision
        deletedAt = at
        devices = json["devices"] as? [String] ?? []
        self.call = call
    }
}

extension AccountCall {
    /// `call` in the library's answer, or an answer to `box.call` for this method, path and body.
    init?(_ value: Any?, method: String? = nil, path: String? = nil, body: String? = nil) {
        guard let json = value as? [String: Any], let writer = json["writer"] as? String, let signature = json["signature"] as? String,
              let method = method ?? json["method"] as? String, let path = path ?? json["path"] as? String else { return nil }
        self.init(method: method, path: path, body: body ?? json["body"] as? String ?? "", writer: writer, signature: signature)
    }
}

/// Another device added this one's neighbour: shown until the person has seen it.
struct AccountAdded: Codable, Equatable, Identifiable {
    var entry: String
    var deviceID: String
    var name: String
    var by: String?
    var id: String { entry }
}

/// A device that left by itself. What it had added stays, unless the person says otherwise.
struct AccountLeft: Codable, Equatable, Identifiable {
    struct Brought: Codable, Equatable, Identifiable {
        var id: String
        var name: String
    }

    /// Its entry.
    var id: String
    var name: String
    var brought: [Brought]
}

/// What the app itself remembers about the list, beside the sign-in in the app's part of the Keychain.
struct AccountMemory: Codable, Equatable {
    /// Entries the person has been told of; nil until this device is on a list.
    var known: [String]?
    var added: [AccountAdded] = []
    /// Trusted by this device alone, by the person's choice.
    var onlyHere: [String] = []
    /// Who made a new recovery key, until the person has read it. Empty when nobody can tell.
    var restartedBy: String?
    /// The account had a box: when it is gone, the person is asked before a new one is made.
    var hadBox = false
    /// Claims to another device's ID that the person has read about.
    var readClaims: [String] = []
    /// Devices that took themselves off, with those they had added and nobody has decided about yet.
    var left: [AccountLeft] = []
    var wentBackAt: Date?
    /// The daily reminder to save the recovery key is set.
    var reminding = false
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
        case "save_key": return String(localized: "Save your recovery key first.")
        case "length": return String(localized: "The key has 28 characters.")
        case "characters", "check": return String(localized: "There’s a typing mistake in the key.")
        case "wrong_key": return String(localized: "That isn’t this account’s recovery key.")
        case "cannot_open": return String(localized: "The key doesn’t open the copy on your account.")
        case "no_box": return String(localized: "There is no copy on your account.")
        case "no_key": return String(localized: "Open Bridgey on another of your devices to finish.")
        case "other_list": return String(localized: "This account belongs to a different list of devices.")
        case "remove_first": return String(localized: "Remove the old one first.")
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
