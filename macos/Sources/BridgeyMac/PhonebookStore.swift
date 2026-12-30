import Foundation

/*
 * What this Mac keeps of one phone's contacts and call history (docs/protocol.md): at most 10,000 contacts, 1,000 photos
 * and the newest 1,000 calls, in files per phone under Application Support/<edition>/Phonebook, each 0600 and the folder
 * 0700 and out of Time Machine, as text messages are kept (SmsStore). Contacts and history have files of their own, so
 * turning one switch off deletes only its copy.
 */

struct KeptContacts: Codable, Equatable {
    var version = 1
    /// Where the next contacts.sync starts; nil without a copy.
    var cursor: String?
    var contacts: [Int: KeptContact] = [:]

    /// A page: what is gone, then what is new or changed. Beyond 10,000 only contacts already here change.
    mutating func apply(_ page: PhonebookContactsPage) {
        for id in page.removed { contacts.removeValue(forKey: id) }
        for contact in page.contacts where contacts.count < PhonebookLimits.contacts || contacts[contact.id] != nil {
            contacts[contact.id] = contact
        }
        cursor = page.cursor
    }
}

struct KeptHistory: Codable, Equatable {
    var version = 1
    var cursor: String?
    var calls: [Int: KeptCall] = [:]

    mutating func apply(_ page: PhonebookCallsPage) {
        for call in page.calls { calls[call.id] = call }
        if let present = page.present { calls = calls.filter { id, _ in present.contains { $0.contains(id) } } }
        if calls.count > PhonebookLimits.calls {
            calls = Dictionary(uniqueKeysWithValues: newest.prefix(PhonebookLimits.calls).map { ($0.id, $0) })
        }
        cursor = page.cursor
    }

    var newest: [KeptCall] { calls.values.sorted { $0.date != $1.date ? $0.date > $1.date : $0.id > $1.id } }
}

struct PhonebookStore {
    static let folderName = "Phonebook"

    private enum File: String { case contacts, photos, history }

    let directory: URL

    init(directory: URL = LocalDataLocations.standard.support.appendingPathComponent(PhonebookStore.folderName, isDirectory: true)) {
        self.directory = directory
    }

    private func url(_ phoneID: String, _ file: File) -> URL {
        let safe = String(phoneID.filter { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") }.prefix(64))
        return directory.appendingPathComponent("\(safe.isEmpty ? "phone" : safe).\(file.rawValue).json")
    }

    private func load<T: Decodable>(_ type: T.Type, _ phoneID: String, _ file: File) -> T? {
        (try? Data(contentsOf: url(phoneID, file))).flatMap { try? JSONDecoder().decode(type, from: $0) }
    }

    private func save(_ value: some Encodable, _ phoneID: String, _ file: File) {
        guard let data = try? JSONEncoder().encode(value) else { return }
        if !TrayStore.writeOwnerOnly(data, to: url(phoneID, file), backedUp: false) { BridgeyLog.notifications.error("phonebook write failed") }
    }

    func contacts(_ phoneID: String) -> KeptContacts? { load(KeptContacts.self, phoneID, .contacts).flatMap { $0.version == 1 ? $0 : nil } }
    func history(_ phoneID: String) -> KeptHistory? { load(KeptHistory.self, phoneID, .history).flatMap { $0.version == 1 ? $0 : nil } }
    func photos(_ phoneID: String) -> [Int: KeptPhoto] { load([Int: KeptPhoto].self, phoneID, .photos) ?? [:] }

    func save(_ contacts: KeptContacts, for phoneID: String) { save(contacts, phoneID, .contacts) }
    func save(_ history: KeptHistory, for phoneID: String) { save(history, phoneID, .history) }
    func save(photos: [Int: KeptPhoto], for phoneID: String) { save(photos, phoneID, .photos) }

    func delete(_ phoneID: String, _ book: PhonebookBook) {
        let files: [File] = book == .contacts ? [.contacts, .photos] : [.history]
        for file in files { try? FileManager.default.removeItem(at: url(phoneID, file)) }
    }

    func deleteAll() { try? FileManager.default.removeItem(at: directory) }
}
