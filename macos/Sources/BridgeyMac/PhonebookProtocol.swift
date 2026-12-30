import Foundation

/*
 * Contacts and call history kept on this Mac (drafts contacts_sync_draft1 and call_history_sync_draft1, docs/protocol.md
 * "Draft: contacts and call history on a computer"): the wire. What the phone sends, decoded as strictly as
 * protocol/test-vectors/contacts-sync-v1.json pins it, the requests this Mac writes, and the pure parts: when two written
 * numbers are one, and which contacts a search finds. rust/client does the same for Windows and Linux (phonebook.rs).
 * One way, from the phone. Names and numbers are never logged, whatever Logging says.
 */

/// The two copies, each with its own switch, key and permission on the phone.
enum PhonebookBook: String, CaseIterable, Hashable {
    case contacts, history

    var feature: BridgeyFeature { self == .contacts ? .contactsSync : .callHistorySync }
    var syncKind: String { self == .contacts ? PhonebookKinds.contactsSync : PhonebookKinds.callsSync }

    static func of(kind: String) -> PhonebookBook { kind.hasPrefix("calllog") ? .history : .contacts }
}

enum PhonebookKinds {
    static let contactsStatus = "contacts.status"
    static let contactsChanged = "contacts.changed"
    static let contactsSync = "contacts.sync"
    static let contactsPage = "contacts.page"
    static let contactsPhotos = "contacts.photos"
    static let contactsPhotosResult = "contacts.photos_result"
    static let callsStatus = "calllog.status"
    static let callsChanged = "calllog.changed"
    static let callsSync = "calllog.sync"
    static let callsPage = "calllog.page"

    static let fromPhone: Set<String> = [contactsStatus, contactsChanged, contactsPage, contactsPhotosResult, callsStatus, callsChanged, callsPage]
}

enum PhonebookLimits {
    static let small = 256
    static let page = 40_960
    static let perPage = 200
    static let removed = 2_000
    static let ranges = 1_000
    static let cursor = 128
    static let numbers = 8
    static let name = 128
    static let address = 64
    static let label = 32
    static let photoValue = 32
    static let photoBytes = 3_072
    static let photosPerRequest = 8
    /// What this Mac keeps per phone.
    static let contacts = 10_000
    static let photos = 1_000
    static let calls = 1_000

    /// The largest plaintext a phone may send for `kind`; nil for kinds the phone never sends.
    static func incoming(_ kind: String) -> Int? {
        switch kind {
        case PhonebookKinds.contactsPage, PhonebookKinds.contactsPhotosResult, PhonebookKinds.callsPage: page
        case let kind where PhonebookKinds.fromPhone.contains(kind): small
        default: nil
        }
    }
}

// MARK: - Model

struct KeptNumber: Codable, Equatable, Hashable {
    let address: String
    var label: String?
}

struct KeptContact: Codable, Equatable {
    let id: Int
    let name: String
    var starred = false
    var numbers: [KeptNumber]
    /// Changes when the photo does; nil without one.
    var photo: String?

    /// As the Calls window lists it. WhatsApp's rows are only on the phone.
    var dialer: DialerContact {
        DialerContact(id: id, name: name, starred: starred, numbers: numbers.map { DialerNumber(address: $0.address, label: $0.label) })
    }
}

struct KeptCall: Codable, Equatable {
    let id: Int
    /// Empty for a private or unknown number.
    let address: String
    var name: String?
    let type: String
    let date: Int
    let duration: Int
    /// The SIM's label, on a phone with two.
    var sim: String?

    var recent: RecentCall {
        RecentCall(id: id, address: address, name: name, type: RecentCallType(rawValue: type) ?? .incoming, date: date, duration: duration, sim: sim)
    }
}

struct KeptPhoto: Codable, Equatable {
    /// The contact's `photo` value these bytes belong to.
    let photo: String
    let data: Data
}

struct PhonebookContactsPage: Equatable {
    let requestID: String
    var contacts: [KeptContact] = []
    var removed: [Int] = []
    var cursor: String?
    var more = false
    var reset = false
    var error: String?
}

struct PhonebookCallsPage: Equatable {
    let requestID: String
    var calls: [KeptCall] = []
    /// The call IDs the phone still has; only on the last page.
    var present: [ClosedRange<Int>]?
    var cursor: String?
    var more = false
    var reset = false
    var error: String?
}

struct PhonebookPhotosResult: Equatable {
    let requestID: String
    var photos: [Int: KeptPhoto] = [:]
    var error: String?
}

// MARK: - Decoding (phone to Mac)

private func versioned(_ data: Data, limit: Int) -> [String: Any]? {
    // Refuses a key that comes twice, as the other apps do: which of the two counts would differ between them.
    guard data.count <= limit, let object = presenceJSONObject(data), jsonInteger(object["version"]) == 1 else { return nil }
    return object
}

private func positive(_ value: Any?) -> Int? {
    guard jsonBool(value) == nil, let number = jsonInteger(value), number >= 1 else { return nil }
    return number
}

private func nonNegative(_ value: Any?) -> Int? {
    guard jsonBool(value) == nil, let number = jsonInteger(value), number >= 0 else { return nil }
    return number
}

/// An optional string; `ok` is false when it is there with the wrong type or too long. Empty reads as absent.
private func optionalText(_ value: Any?, max: Int) -> (ok: Bool, text: String?) {
    switch value {
    case nil, is NSNull: return (true, nil)
    case let text as String where text.utf16.count <= max: return (true, text.isEmpty ? nil : text)
    default: return (false, nil)
    }
}

private func pageError(_ value: Any?) -> String? {
    guard let text = value as? String else { return nil }
    return ["disabled", "permission", "unavailable", "rate_limited"].contains(text) ? text : "unavailable"
}

private func pageCursor(_ value: Any?) -> String? {
    guard let text = value as? String, (1...PhonebookLimits.cursor).contains(text.utf8.count),
          text.utf8.allSatisfy({ (0x21...0x7e).contains($0) }) else { return nil }
    return text
}

/// contacts.status and calllog.status: whether the phone may read them; an unknown value reads as off.
func decodePhonebookStatus(_ data: Data) -> DialerAccess? {
    guard let object = versioned(data, limit: PhonebookLimits.small), let text = object["access"] as? String else { return nil }
    return DialerAccess(rawValue: text) ?? .off
}

func decodeKeptContact(_ value: Any?) -> KeptContact? {
    guard let object = value as? [String: Any], let id = positive(object["id"]),
          let name = object["name"] as? String, (1...PhonebookLimits.name).contains(name.utf16.count),
          let list = object["numbers"] as? [Any], (1...PhonebookLimits.numbers).contains(list.count) else { return nil }
    var starred = false
    switch object["starred"] {
    case nil, is NSNull: break
    default:
        guard let flag = jsonBool(object["starred"]) else { return nil }
        starred = flag
    }
    var numbers: [KeptNumber] = []
    for entry in list {
        guard let number = entry as? [String: Any], let address = number["address"] as? String,
              (1...PhonebookLimits.address).contains(address.utf16.count) else { return nil }
        let label = optionalText(number["label"], max: PhonebookLimits.label)
        guard label.ok else { return nil }
        numbers.append(KeptNumber(address: address, label: label.text))
    }
    let photo = optionalText(object["photo"], max: PhonebookLimits.photoValue)
    guard photo.ok else { return nil }
    return KeptContact(id: id, name: name, starred: starred, numbers: numbers, photo: photo.text)
}

/// contacts.page: too many entries or no cursor is malformed; an invalid entry is dropped; an error empties the page.
func decodePhonebookContactsPage(_ data: Data) -> PhonebookContactsPage? {
    guard let object = versioned(data, limit: PhonebookLimits.page), let requestID = smsRequestID(object["requestId"]),
          let list = object["contacts"] as? [Any], list.count <= PhonebookLimits.perPage else { return nil }
    if let error = pageError(object["error"]) { return PhonebookContactsPage(requestID: requestID, error: error) }
    var removed: [Int] = []
    switch object["removed"] {
    case nil, is NSNull: break
    case let ids as [Any]:
        guard ids.count <= PhonebookLimits.removed else { return nil }
        removed = ids.compactMap(positive)
    default: return nil
    }
    guard let cursor = pageCursor(object["cursor"]) else { return nil }
    return PhonebookContactsPage(requestID: requestID, contacts: list.compactMap(decodeKeptContact), removed: removed, cursor: cursor,
                                 more: jsonBool(object["more"]) == true, reset: jsonBool(object["reset"]) == true)
}

/// contacts.photos_result: more than eight is malformed; an invalid photo is dropped.
func decodePhonebookPhotosResult(_ data: Data) -> PhonebookPhotosResult? {
    guard let object = versioned(data, limit: PhonebookLimits.page), let requestID = smsRequestID(object["requestId"]),
          let list = object["photos"] as? [Any], list.count <= PhonebookLimits.photosPerRequest else { return nil }
    if let error = pageError(object["error"]) { return PhonebookPhotosResult(requestID: requestID, error: error) }
    var photos: [Int: KeptPhoto] = [:]
    for entry in list {
        guard let photo = entry as? [String: Any], let id = positive(photo["id"]),
              let value = optionalText(photo["photo"], max: PhonebookLimits.photoValue).text,
              let text = photo["data"] as? String, let bytes = Data(base64Encoded: text),
              (1...PhonebookLimits.photoBytes).contains(bytes.count) else { continue }
        photos[id] = KeptPhoto(photo: value, data: bytes)
    }
    return PhonebookPhotosResult(requestID: requestID, photos: photos)
}

func decodeKeptCall(_ value: Any?) -> KeptCall? {
    guard let object = value as? [String: Any], let id = positive(object["id"]),
          let address = object["address"] as? String, address.utf16.count <= PhonebookLimits.address,
          let raw = object["type"] as? String,
          let date = nonNegative(object["date"]), let duration = nonNegative(object["duration"]) else { return nil }
    let name = optionalText(object["name"], max: PhonebookLimits.name)
    let sim = optionalText(object["sim"], max: 64)
    guard name.ok, sim.ok else { return nil }
    return KeptCall(id: id, address: address, name: name.text, type: (RecentCallType(rawValue: raw) ?? .incoming).rawValue,
                    date: date, duration: duration, sim: sim.text)
}

/// Ascending ranges that do not touch each other's ends; nil when the list is malformed.
private func ranges(_ value: Any?) -> [ClosedRange<Int>]? {
    guard let list = value as? [Any], list.count <= PhonebookLimits.ranges else { return nil }
    var out: [ClosedRange<Int>] = []
    for entry in list {
        guard let pair = entry as? [Any], pair.count == 2, let first = positive(pair[0]), let last = positive(pair[1]), first <= last,
              out.last.map({ first > $0.upperBound }) ?? true else { return nil }
        out.append(first...last)
    }
    return out
}

/// calllog.page, as contacts.page; a malformed `present` makes the page malformed, so nothing goes by mistake.
func decodePhonebookCallsPage(_ data: Data) -> PhonebookCallsPage? {
    guard let object = versioned(data, limit: PhonebookLimits.page), let requestID = smsRequestID(object["requestId"]),
          let list = object["calls"] as? [Any], list.count <= PhonebookLimits.perPage else { return nil }
    if let error = pageError(object["error"]) { return PhonebookCallsPage(requestID: requestID, error: error) }
    let more = jsonBool(object["more"]) == true
    var present: [ClosedRange<Int>]?
    switch object["present"] {
    case nil, is NSNull: break
    default:
        guard let list = ranges(object["present"]) else { return nil }
        present = more ? nil : list
    }
    guard let cursor = pageCursor(object["cursor"]) else { return nil }
    return PhonebookCallsPage(requestID: requestID, calls: list.compactMap(decodeKeptCall), present: present, cursor: cursor,
                              more: more, reset: jsonBool(object["reset"]) == true)
}

// MARK: - Requests (Mac to phone)

enum PhonebookRequests {
    static func sync(requestID: String, since: String?) -> [String: Any] {
        var payload: [String: Any] = ["version": 1, "requestId": requestID, "limit": PhonebookLimits.perPage]
        if let since { payload["since"] = since }
        return payload
    }

    static func photos(requestID: String, ids: [Int]) -> [String: Any] {
        ["version": 1, "requestId": requestID, "ids": ids]
    }
}

// MARK: - Numbers and search (shared vectors: numberKey, search)

private func isDigit(_ character: Character) -> Bool { character.isASCII && character.isNumber }

/// What two ways of writing one number share: the last 10 digits, or all of them when there are fewer. nil for text that
/// is not a phone number (a sender name, a short word), so a name is never looked up as a number.
func phonebookNumberKey(_ text: String) -> String? {
    let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
    guard trimmed.allSatisfy({ isDigit($0) || $0.isWhitespace || "+-()./".contains($0) }),
          !trimmed.dropFirst().contains("+") else { return nil }
    let digits = trimmed.filter { isDigit($0) }
    return (3...20).contains(digits.count) ? String(digits.suffix(10)) : nil
}

/// Every word of the query starts a word of the name, or the query is at least two digits that are in a number.
func phonebookMatches(_ query: String, name: String, numbers: [String]) -> Bool {
    let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
    if trimmed.isEmpty { return true }
    let digits = trimmed.filter { isDigit($0) }
    if digits.count >= 2, trimmed.allSatisfy({ isDigit($0) || $0.isWhitespace || "+-().".contains($0) }),
       numbers.contains(where: { $0.filter { isDigit($0) }.contains(digits) }) { return true }
    func words(_ text: String) -> [Substring] { text.lowercased().split { $0.isWhitespace || $0 == "-" } }
    let asked = words(trimmed), own = words(name)
    return !asked.isEmpty && asked.allSatisfy { word in own.contains { $0.hasPrefix(word) } }
}

/// Starred first, then by name.
func phonebookOrder(_ contacts: some Sequence<KeptContact>) -> [KeptContact] {
    contacts.map { (key: $0.name.lowercased(), contact: $0) }.sorted { a, b in
        if a.contact.starred != b.contact.starred { return a.contact.starred }
        // By code point, as rust/client sorts, so both list one phone's contacts alike.
        if a.key != b.key { return a.key.unicodeScalars.lexicographicallyPrecedes(b.key.unicodeScalars) }
        return a.contact.id < b.contact.id
    }.map(\.contact)
}
