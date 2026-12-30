import XCTest
@testable import BridgeyMac

/// What a phone sent and this Mac deletes again stays out of Time Machine, so no backup keeps it (security review 1.2, D1).
final class BackupExclusionTests: XCTestCase {
    private var root: URL!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("bridgey-backup-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws { try? FileManager.default.removeItem(at: root) }

    /// A new URL each time: a URL remembers the values it has read.
    private func excluded(_ name: String) throws -> Bool? {
        try root.appendingPathComponent(name).resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup
    }

    private func folder(_ name: String) -> URL { root.appendingPathComponent(name, isDirectory: true) }

    func testContactsMessagesAndClipboardHistoryAreNotBackedUp() throws {
        PhonebookStore(directory: folder("Phonebook")).save(KeptContacts(), for: "phone")
        SmsStore(directory: folder("Messages")).save(SmsCache(), for: "phone")
        let disk = ClipboardHistoryDisk(folder: folder("ClipboardHistory"))
        disk.save([])
        disk.flush()
        NotificationHistoryStore(fileURL: root.appendingPathComponent("notification-history.json"))
            .record(NotificationHistoryItem(id: "1", packageName: "p", applicationName: "a", title: "t", text: "x", receivedAt: Date()), in: [])
        for name in ["Phonebook", "Messages", "ClipboardHistory", "notification-history.json"] {
            XCTAssertEqual(try excluded(name), true, name)
        }
    }

    /// Folders an older version made are left out once Bridgey starts, without waiting for the next message.
    func testFoldersFromAnOlderVersionAreLeftOutAtStart() throws {
        for name in ["Messages", "ClipboardHistory"] {
            try FileManager.default.createDirectory(at: folder(name), withIntermediateDirectories: true)
            XCTAssertNotEqual(try excluded(name), true, name)
        }
        _ = SmsStore(directory: folder("Messages"))
        _ = ClipboardHistoryDisk(folder: folder("ClipboardHistory"))
        for name in ["Messages", "ClipboardHistory"] { XCTAssertEqual(try excluded(name), true, name) }
    }
}
