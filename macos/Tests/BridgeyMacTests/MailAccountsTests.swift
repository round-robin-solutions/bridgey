import CryptoKit
import Foundation
import XCTest
@testable import BridgeyMac

/// Codes from email accounts: how the passwords are kept, and what the mailbox part is told. The mailbox part itself
/// has its own tests (rust/mail). Every address and password is made up; nothing connects.
@MainActor
final class MailAccountsTests: XCTestCase {
    private struct SoftwareKey: MailSealingKey {
        var key = P256.KeyAgreement.PrivateKey()
        var publicKey: P256.KeyAgreement.PublicKey { key.publicKey }
        var stored: Data { key.rawRepresentation }
        func sharedSecret(with other: P256.KeyAgreement.PublicKey) throws -> SharedSecret { try key.sharedSecretFromKeyAgreement(with: other) }
    }

    private final class FakeCore: MailCore, @unchecked Sendable {
        var commands: [[String: Any]] = []
        var stopped = 0
        func providers() -> [MailProvider] {
            [MailProvider(id: "gmail", name: "Gmail", host: "imap.gmail.com", port: 993, auth: .password, helpUrl: "https://example.com", stripSpaces: true),
             MailProvider(id: "microsoft", name: "Outlook.com", host: "graph.microsoft.com", port: 443, auth: .microsoft, helpUrl: "", stripSpaces: false),
             MailProvider(id: "other", name: "", host: "", port: 993, auth: .password, helpUrl: "", stripSpaces: false)]
        }
        func start(microsoftClientID: String) -> UInt64? { 1 }
        func command(_ handle: UInt64, _ command: [String: Any]) -> Bool {
            commands.append(command)
            return true
        }
        func nextEvent(_ handle: UInt64, timeoutMs: UInt32) -> [String: Any]? {
            Thread.sleep(forTimeInterval: 0.05)
            return nil
        }
        func stop(_ handle: UInt64) { stopped += 1 }

        var watched: [String]? { (commands.last { $0["c"] as? String == "accounts" }?["accounts"] as? [[String: Any]])?.compactMap { $0["user"] as? String } }
    }

    private var root: URL!
    private var directory: URL { root.appendingPathComponent("in.roundrobin.bridgey", isDirectory: true) }
    private let software = MailAccountStore.Keys(create: { SoftwareKey() }, restore: { (try? P256.KeyAgreement.PrivateKey(rawRepresentation: $0)).map { SoftwareKey(key: $0) } })
    private let account = MailAccount(id: "a", provider: "gmail", user: "sam@example.com", host: "imap.gmail.com", port: 993)

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("bridgey-mail-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws { try? FileManager.default.removeItem(at: root) }

    // MARK: Storage

    func testThePasswordIsSealedInAPrivateFile() throws {
        let store = MailAccountStore(directory: directory, keys: software)
        XCTAssertTrue(store.save(account, secret: "abcdefghijklmnop"))
        let text = try String(contentsOf: store.fileURL, encoding: .utf8)
        XCTAssertFalse(text.contains("abcdefghijklmnop"))
        let mode = try FileManager.default.attributesOfItem(atPath: store.fileURL.path)[.posixPermissions] as? NSNumber
        XCTAssertEqual(mode?.intValue, 0o600)

        let reopened = MailAccountStore(directory: directory, keys: software)
        XCTAssertEqual(reopened.accounts, [account])
        XCTAssertEqual(reopened.secret("a"), "abcdefghijklmnop")
        reopened.remove("a")
        XCTAssertFalse(FileManager.default.fileExists(atPath: store.fileURL.path), "the last account takes the file with it")
    }

    /// A copy of the file on another Mac: the accounts show, their passwords do not open, and the key is not lost.
    func testAKeyThatCannotBeUsedOpensNothingAndIsKept() {
        MailAccountStore(directory: directory, keys: software).save(account, secret: "abcdefghijklmnop")
        let elsewhere = MailAccountStore(directory: directory, keys: .none)
        XCTAssertEqual(elsewhere.accounts, [account])
        XCTAssertNil(elsewhere.secret("a"))
        elsewhere.setPaused(true, id: "a")
        XCTAssertEqual(MailAccountStore(directory: directory, keys: software).secret("a"), "abcdefghijklmnop")
    }

    /// A key that cannot be made on a Mac with a Secure Enclave: nothing is saved. Only a Mac without one keeps the
    /// password as it is, and says so.
    func testAPasswordIsNeverSavedUnencryptedInSilence() throws {
        let broken = MailAccountStore(directory: directory, keys: .init(create: { nil }, restore: { _ in nil }))
        XCTAssertFalse(broken.savesPlainText)
        XCTAssertFalse(broken.save(account, secret: "abcdefghijklmnop"))
        XCTAssertTrue(broken.accounts.isEmpty)
        XCTAssertFalse(FileManager.default.fileExists(atPath: broken.fileURL.path))

        let without = MailAccountStore(directory: directory, keys: .none)
        XCTAssertTrue(without.savesPlainText)
        XCTAssertTrue(without.save(account, secret: "abcdefghijklmnop"))
    }

    /// The first format (docs/upgrade-policy.md): a bad entry is dropped on its own.
    func testReadsTheFirstFormat() throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try MigrationFixtures.data("mail-accounts/mail-accounts-v1.json").write(to: directory.appendingPathComponent(MailAccountStore.fileName))
        let store = MailAccountStore(directory: directory, keys: .none)
        XCTAssertEqual(store.accounts.map(\.user), ["sam@example.com", "sam.example@gmail.com"])
        XCTAssertEqual(store.accounts.map(\.paused), [false, true])
        XCTAssertEqual(store.secret(store.accounts[0].id), "made-up-app-password")
        XCTAssertNil(store.secret(store.accounts[1].id))
    }

    // MARK: Watching

    private func watcher(_ core: FakeCore, clientID: String = "") -> MailWatcher {
        MailWatcher(core: core, store: MailAccountStore(directory: directory, keys: software), microsoftClientID: clientID)
    }

    func testAnAccountIsSavedOnlyAfterItWorked() throws {
        let core = FakeCore()
        let mail = watcher(core)
        mail.apply(enabled: true)
        XCTAssertTrue(core.commands.isEmpty, "nothing runs without an account")

        var draft = MailDraft(provider: mail.providers[0], user: " sam@example.com ", password: "abcd efgh ijkl mnop")
        mail.check(draft)
        let test = try XCTUnwrap(core.commands.last)
        XCTAssertEqual((test["account"] as? [String: Any])?["secret"] as? String, "abcdefghijklmnop", "Google shows the password with spaces")
        mail.receive(["e": "test", "test": test["test"]!, "result": "app_password_needed"])
        XCTAssertEqual(mail.setup, .failed(.appPasswordNeeded))
        XCTAssertTrue(mail.accounts.isEmpty)

        draft.password = "bcdefghijklmnopq"
        mail.check(draft)
        mail.receive(["e": "test", "test": "an older check", "result": "ok"])
        XCTAssertEqual(mail.setup, .checking)
        mail.receive(["e": "test", "test": core.commands.last!["test"]!, "result": "ok"])
        XCTAssertEqual(mail.setup, .done)
        XCTAssertEqual(mail.accounts.map(\.user), ["sam@example.com"])
        XCTAssertEqual(core.watched, ["sam@example.com"])
        mail.endSetup()
    }

    func testPausedAndOffAccountsAreNotWatchedAndTheirMailIsDropped() {
        MailAccountStore(directory: directory, keys: software).save(account, secret: "abcdefghijklmnop")
        let core = FakeCore()
        let mail = watcher(core)
        var found: [FoundMail] = []
        mail.onMail = { found.append($0) }
        let event: [String: Any] = ["e": "mail", "id": "a", "sender": "GitHub", "address": "a@example.com", "text": "Your code is 482913", "at": 1]
        XCTAssertEqual(mail.state(account), .off)
        mail.receive(event)
        XCTAssertTrue(found.isEmpty)

        mail.apply(enabled: true)
        XCTAssertEqual(core.watched, ["sam@example.com"])
        mail.receive(["e": "status", "id": "a", "state": "connected"])
        XCTAssertEqual(mail.state(account), .connected)
        mail.receive(event)
        XCTAssertEqual(found.map(\.source), ["Gmail"])

        mail.setPaused(true, id: "a")
        mail.receive(event)
        XCTAssertEqual(found.count, 1)
        XCTAssertEqual(core.stopped, 1, "nothing left to watch")
    }

    func testMicrosoftIsOfferedOnlyWithAClientID() {
        XCTAssertFalse(watcher(FakeCore()).providers.contains { $0.auth == .microsoft })
        XCTAssertTrue(watcher(FakeCore(), clientID: "id").providers.contains { $0.auth == .microsoft })
    }

    /// Every word the mailbox part can say has a state (rust/mail/src/lib.rs, Failure::word).
    func testEveryFailureWordIsKnown() {
        for word in ["connecting", "connected", "offline", "busy", "wrong_password", "app_password_needed", "blocked", "certificate", "not_a_mail_server", "sign_in_again"] {
            XCTAssertNotNil(MailAccountState(rawValue: word), word)
        }
    }

    // MARK: The card

    func testAMailboxCodeFoldsWithThePhonesAndSaysWhereItWent() {
        XCTAssertEqual(mailCodeCandidate("Sign in\nYour verification code is 482913."), .email("Sign in\nYour verification code is 482913."))
        XCTAssertNil(mailCodeCandidate("Order 482913 has shipped."))
        let now = Date()
        var card = LiveCodeCard(id: "1", code: "482913", sender: "GitHub", deviceName: "sam@example.com", receivedAt: now, sources: [CodeSource(channel: .email, app: "Gmail")])
        card.fromMailbox = true
        XCTAssertTrue(CodeCards.detail(card, mark: nil, now: now).hasPrefix("From GitHub to sam@example.com"))
        XCTAssertEqual(CodeCards.arrival(code: "482 913", serviceKey: codeServiceKey("GitHub"), posted: now, arrival: 2, live: [card], now: now), .duplicate(cardID: "1"))
        var options = LocalAgentCodeOptions()
        options.enabled = true
        XCTAssertTrue(options.blocks(["Alerts", "alerts@hdfcbank.example"]), "a bank is known by its address too")
    }
}
