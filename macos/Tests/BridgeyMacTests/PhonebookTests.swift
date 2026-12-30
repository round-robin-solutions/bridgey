import AppKit
import XCTest
@testable import BridgeyMac

/// Contacts and call history kept on this Mac: protocol/test-vectors/contacts-sync-v1.json as the Mac reads the phone's
/// pages and writes its requests (Android and rust/client read the same file), then the sync against a fake phone.
@MainActor
final class PhonebookTests: XCTestCase {
    private let phone = "11111111-1111-1111-1111-111111111111"
    private var vectors: [String: Any] = [:]
    private var folder: URL!
    private var phonebook: Phonebook!
    private var sent: [(kind: String, payload: [String: Any])] = []
    private var scheduled: [(delay: TimeInterval, work: () -> Void)] = []
    private var on: Set<PhonebookBook> = []

    override func setUp() async throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("../../../protocol/test-vectors/contacts-sync-v1.json")
        vectors = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("phonebook-\(UUID().uuidString)")
        on = [.contacts, .history]
        phonebook = make()
    }

    override func tearDown() async throws { try? FileManager.default.removeItem(at: folder) }

    private func make() -> Phonebook {
        let made = Phonebook(store: PhonebookStore(directory: folder))
        made.isOn = { [unowned self] _, book in self.on.contains(book) }
        made.isAvailable = { [unowned self] _, book in self.on.contains(book) }
        made.send = { [unowned self] _, kind, payload in
            self.sent.append((kind, payload))
            return true
        }
        made.schedule = { [unowned self] delay, work in self.scheduled.append((delay, work)) }
        return made
    }

    private func list(_ group: String) throws -> [[String: Any]] { try XCTUnwrap(vectors[group] as? [[String: Any]]) }

    private func plaintext(_ vector: [String: Any]) -> Data {
        if let raw = vector["plaintextString"] as? String { return Data(raw.utf8) }
        return (try? JSONSerialization.data(withJSONObject: vector["plaintext"] as Any)) ?? Data()
    }

    private func reads(_ group: String, _ decode: (Data) -> [String: Any]?) throws {
        for vector in try list(group) {
            let result: Any = decode(plaintext(vector)) ?? "reject"
            XCTAssertTrue(NSArray(object: result).isEqual(to: [try XCTUnwrap(vector["expect"])]), "\(group): \(vector["name"] ?? "")")
        }
    }

    private func null(_ value: Any?) -> Any { value ?? NSNull() }

    func testWhatThePhoneSendsReadsAsTheVectorsSay() throws {
        try reads("status") { decodePhonebookStatus($0).map { ["access": $0.rawValue] } }
        try reads("contactsPage") {
            decodePhonebookContactsPage($0).map { page in
                let contacts = page.contacts.map { c -> [String: Any] in
                    ["id": c.id, "name": c.name, "starred": c.starred, "photo": null(c.photo), "numbers": c.numbers.map { ["address": $0.address, "label": null($0.label)] }]
                }
                return ["requestId": page.requestID, "contacts": contacts, "removed": page.removed, "cursor": null(page.cursor), "more": page.more, "reset": page.reset, "error": null(page.error)]
            }
        }
        try reads("photos") {
            decodePhonebookPhotosResult($0).map { result in
                let photos = result.photos.sorted { $0.key < $1.key }.map { ["id": $0.key, "photo": $0.value.photo, "bytes": $0.value.data.count] as [String: Any] }
                return ["requestId": result.requestID, "photos": photos, "error": null(result.error)]
            }
        }
        try reads("callsPage") {
            decodePhonebookCallsPage($0).map { page in
                let calls = page.calls.map { c -> [String: Any] in
                    ["id": c.id, "address": c.address, "name": null(c.name), "type": c.type, "date": c.date, "duration": c.duration, "sim": null(c.sim)]
                }
                return ["requestId": page.requestID, "calls": calls, "present": null(page.present?.map { [$0.lowerBound, $0.upperBound] }), "cursor": null(page.cursor),
                        "more": page.more, "reset": page.reset, "error": null(page.error)]
            }
        }
    }

    func testRequestsNumbersAndSearchFollowTheVectors() throws {
        let id = "5b6c7d8e-9f01-4a2b-8c3d-4e5f60718293"
        let requests = try list("request")
        func vector(_ name: String) throws -> [String: Any] { try XCTUnwrap(requests.first { $0["name"] as? String == name }?["plaintext"] as? [String: Any]) }
        XCTAssertTrue(NSDictionary(dictionary: PhonebookRequests.sync(requestID: id, since: nil)).isEqual(to: try vector("contacts.sync, from the start")))
        XCTAssertTrue(NSDictionary(dictionary: PhonebookRequests.photos(requestID: id, ids: [7, 9])).isEqual(to: try vector("photos, two")))
        for vector in try list("numberKey") {
            XCTAssertEqual(phonebookNumberKey(try XCTUnwrap(vector["number"] as? String)), vector["key"] as? String, "\(vector["name"] ?? "")")
        }
        let search = try XCTUnwrap(vectors["search"] as? [String: Any])
        let contacts = try XCTUnwrap(search["contacts"] as? [[String: Any]]).map {
            KeptContact(id: $0["id"] as! Int, name: $0["name"] as! String, starred: $0["starred"] as! Bool, numbers: ($0["numbers"] as! [String]).map { KeptNumber(address: $0) })
        }
        for query in try XCTUnwrap(search["queries"] as? [[String: Any]]) {
            let found = phonebookOrder(contacts).filter { phonebookMatches(query["query"] as! String, name: $0.name, numbers: $0.numbers.map(\.address)) }
            XCTAssertEqual(found.map(\.id), query["ids"] as? [Int], "\(query["name"] ?? "")")
        }
    }

    // MARK: The sync

    private func receive(_ kind: String, _ payload: [String: Any]) {
        var payload = payload
        payload["version"] = 1
        phonebook.receive(kind: kind, data: try! JSONSerialization.data(withJSONObject: payload), from: phone)
    }

    private func answer(_ kind: String, _ payload: [String: Any]) {
        var payload = payload
        payload["requestId"] = sent.last?.payload["requestId"]
        receive(kind, payload)
    }

    private func runScheduled(upTo delay: TimeInterval) {
        let due = scheduled.filter { $0.delay <= delay }
        scheduled.removeAll { $0.delay <= delay }
        due.forEach { $0.work() }
    }

    private func copyContacts() {
        receive("contacts.status", ["access": "on"])
        answer("contacts.page", ["contacts": [["id": 7, "name": "Anna Kapoor", "numbers": [["address": "+44 7700 900123"]]]], "cursor": "a", "more": true])
        answer("contacts.page", ["contacts": [["id": 9, "name": "Rohan", "numbers": [["address": "100200"]]]], "cursor": "b", "more": false])
    }

    /// Pages follow `more` from the phone's own cursor; the copy is there after a restart, in owner-only files.
    func testACopyIsPagedKeptAndReadAgain() throws {
        copyContacts()
        XCTAssertEqual(sent.map { $0.payload["since"] as? String }, [nil, "a"])
        XCTAssertEqual(phonebook.name(for: "07700 900123", phoneID: phone), "Anna Kapoor")
        XCTAssertEqual(phonebook.onlyNumber(of: "Anna Kapoor", phoneID: phone), "+44 7700 900123", "Call back on a call shown by name")
        XCTAssertNil(phonebook.onlyNumber(of: "Anna", phoneID: phone))
        runScheduled(upTo: 1)
        let files = try FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)
        XCTAssertEqual(files.count, 1)
        XCTAssertEqual(try FileManager.default.attributesOfItem(atPath: files[0].path)[.posixPermissions] as? Int, 0o600)
        let again = make()
        XCTAssertEqual(again.search("roh", phoneID: phone, limit: 5).map(\.id), [9])
    }

    /// Off here, off on the phone, the phone's permission gone: each deletes that copy, in memory and on disk.
    func testTheCopyGoesWithItsSwitch() throws {
        let ways: [() -> Void] = [
            { self.on = [.history]; self.phonebook.policyChanged(self.phone, phoneAllows: nil) },
            { self.phonebook.policyChanged(self.phone) { $0 == .history } },
            { self.receive("contacts.status", ["access": "off"]) },
            { self.phonebook.deleteNow(self.phone, .contacts) },
        ]
        for (index, way) in ways.enumerated() {
            on = [.contacts, .history]
            phonebook = make()
            sent = []
            copyContacts()
            receive("calllog.status", ["access": "on"])
            answer("calllog.page", ["calls": [["id": 1, "address": "07700900123", "type": "missed", "date": 5, "duration": 0]], "present": [[1, 1]], "cursor": "c"])
            XCTAssertEqual(phonebook.recents(phone).first?.name, "Anna Kapoor")
            runScheduled(upTo: 1)
            way()
            runScheduled(upTo: 1)
            XCTAssertNil(phonebook.name(for: "07700900123", phoneID: phone), "way \(index)")
            XCTAssertEqual(phonebook.recents(phone).count, 1, "the history has a switch of its own (way \(index))")
            XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: folder.path).filter { $0.contains("contacts") }, [], "way \(index)")
            phonebook.deleteAll()
        }
    }

    func testDeleteNowWaitsForTheNextConnection() {
        copyContacts()
        phonebook.deleteNow(phone, .contacts)
        let before = sent.count
        receive("contacts.changed", [:])
        XCTAssertEqual(sent.count, before)
        phonebook.disconnected(phone)
        receive("contacts.status", ["access": "on"])
        XCTAssertEqual(sent.count, before + 1)
        XCTAssertNil(sent.last?.payload["since"])
    }

    func testCallsDeletedOnThePhoneGoHere() {
        var history = KeptHistory()
        let calls = [1, 2, 3, 7].map { KeptCall(id: $0, address: "", type: "missed", date: $0, duration: 0) }
        history.apply(PhonebookCallsPage(requestID: "r", calls: calls, cursor: "a"))
        history.apply(PhonebookCallsPage(requestID: "r", present: [2...3], cursor: "b"))
        XCTAssertEqual(history.newest.map(\.id), [3, 2])
    }

    /// A name from contacts shows in the conversations, but is never written with them: it goes with the contacts.
    func testNamesOnConversationsAreLent() throws {
        let messages = TextMessages(store: SmsStore(directory: folder.appendingPathComponent("Messages")))
        var names = ["+447700900123": "Anna Kapoor"]
        messages.nameFor = { _, address in names[address] }
        messages.isAvailable = { _ in true }
        var request = ""
        messages.send = { _, kind, payload in
            if kind == SmsKinds.threads { request = payload["requestId"] as? String ?? "" }
            return true
        }
        messages.schedule = { [unowned self] delay, work in self.scheduled.append((delay, work)) }
        func deliver(_ kind: String, _ payload: [String: Any]) { messages.receive(kind: kind, data: try! JSONSerialization.data(withJSONObject: payload), from: phone) }
        deliver(SmsKinds.status, ["version": 1, "read": true, "send": true, "contacts": false, "sims": [], "cursor": ["sms": 1, "mms": 0]])
        deliver(SmsKinds.threadsPage, ["version": 1, "requestId": request, "more": false, "threads": [
            ["threadId": 1, "participants": [["address": "+447700900123"]], "snippet": "Hi", "date": 2, "unread": 0],
            ["threadId": 2, "participants": [["address": "100200", "name": "Bank"]], "snippet": "Hi", "date": 1, "unread": 0],
        ]])
        XCTAssertEqual(messages.data(phone).cache.threads.map(\.title), ["Anna Kapoor", "Bank"])
        messages.flush()
        XCTAssertEqual(SmsStore(directory: folder.appendingPathComponent("Messages")).load(phone)?.threads.map(\.title), ["+447700900123", "Bank"])
        names = [:]
        messages.namesChanged(phone)
        XCTAssertEqual(messages.data(phone).cache.threads.map(\.title), ["+447700900123", "Bank"])
    }
}
