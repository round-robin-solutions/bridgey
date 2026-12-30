import CryptoKit
import XCTest
@testable import BridgeyMac

/// Optional accounts on the Mac: what the list may change in the pairing records, what is on disk, and what is stored before
/// anything is acted on. The list itself has its own tests and vectors (rust/proto/src/account). Everything is made up.
@MainActor
final class AccountTests: XCTestCase {
    private struct SoftwareKey: MailSealingKey {
        var key = P256.KeyAgreement.PrivateKey()
        var publicKey: P256.KeyAgreement.PublicKey { key.publicKey }
        var stored: Data { key.rawRepresentation }
        func sharedSecret(with other: P256.KeyAgreement.PublicKey) throws -> SharedSecret { try key.sharedSecretFromKeyAgreement(with: other) }
    }

    private final class Host: AccountHost {
        var log: [String] = []
        var records: [MacTrustedDevice] = []
        var accountMe: [String: Any]? { ["deviceId": "me", "key": "", "platform": "macos", "name": "Mac"] }
        var accountControlled = false
        var accountConnectReady = false
        func accountSign(_ data: Data) -> String? { "signed" }
        func accountTurnOnConnect() {}
        func accountPeer(_ id: String) -> AccountPeer? { nil }
        func accountPath(_ id: String) -> AccountTailscale.Path? { nil }
        func accountName(_ id: String) -> String { id }
        func accountSend(_ message: AccountMessage) { log.append("send") }
        func accountPaired() -> [AccountPaired] { [] }
        func accountTrustRecords() -> [MacTrustedDevice] { records }
        func accountNeedsSecret(_ id: String) -> Bool { false }
        func accountSetSecret(_ secret: Data, for id: String) {}
        func accountApply(_ plan: AccountTrustPlan, waiting: [AccountPeer]) -> Bool {
            log.append("forget \(plan.forget.count)")
            records.removeAll { plan.forget.contains($0.id) }
            return true
        }
        func accountWelcome(_ id: String) {}
        func accountShownChanged() {}
        func accountRefreshTailscale() async -> TailscaleSetupDisplay { TailscaleSetupDisplay() }
        func accountOpenTailscale() {}
        func accountStart(_ invite: MeshInvite) {}
        func accountConfirm(_ token: String) {}
        func accountReject(_ token: String) {}
        func accountEndPairing() {}
        func accountHoldPairing(_ on: Bool) {}
        func accountForget(_ id: String) {}
        func accountLook(host: String, name: String) {}
        func accountDial(_ id: String, host: String) {}
        func accountProbe(_ id: String, host: String) {}
    }

    private var root: URL!
    private var directory: URL { root.appendingPathComponent("in.roundrobin.bridgey", isDirectory: true) }
    private let software = MailAccountStore.Keys(create: { SoftwareKey() }, restore: { (try? P256.KeyAgreement.PrivateKey(rawRepresentation: $0)).map { SoftwareKey(key: $0) } })
    private let one = "11111111-1111-4111-8111-111111111111"
    private let two = "22222222-2222-4222-8222-222222222222"
    private let keyA = Data("key a".utf8).base64EncodedString()
    private let keyB = Data("key b".utf8).base64EncodedString()
    private var realCommand: (([String: Any]) -> [String: Any])!
    private var realAvailable: (() -> Bool)!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("bridgey-account-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        realCommand = AccountCore.command
        realAvailable = AccountCore.available
    }

    override func tearDownWithError() throws {
        AccountCore.command = realCommand
        AccountCore.available = realAvailable
        try? FileManager.default.removeItem(at: root)
    }

    private func member(_ id: String, _ key: String) -> AccountMember { AccountMember(peer: AccountPeer(id: id, key: key), name: "Phone") }

    // MARK: Trust

    func testARemovedDeviceIsForgottenOnceAndOnlyWithItsOwnKey() {
        let record = MacTrustedDevice(id: one, name: "Phone", identityKey: keyA)
        let trust = AccountTrust(removed: [AccountPeer(id: one, key: keyA)])
        let plan = AccountTrustPlan.make(trust, records: [record], done: [])
        XCTAssertEqual(plan.forget, [one], "whatever made the record")
        XCTAssertEqual(AccountTrustPlan.make(trust, records: [record], done: plan.removals).forget, [],
                       "the list names it for good: paired again with a code, it stays")
        XCTAssertEqual(AccountTrustPlan.make(AccountTrust(removed: [AccountPeer(id: one, key: keyB)]), records: [record], done: []).forget, [])
        // Added again on the list, then removed again: that counts afresh.
        let back = AccountTrustPlan.make(AccountTrust(members: [member(one, keyA)], removed: [AccountPeer(id: one, key: keyA)]), records: [record], done: plan.removals)
        XCTAssertEqual(back.forget, [])
        XCTAssertEqual(AccountTrustPlan.make(trust, records: [record], done: back.removals).forget, [one])
        // Both of that happened while this Mac was off: the second removal has an ID of its own.
        func named(_ removal: String) -> AccountTrust? {
            AccountTrust(["members": [Any](), "waiting": [Any](), "removed": [["deviceId": one, "key": keyA, "removal": removal]]])
        }
        let first = AccountTrustPlan.make(named("r1")!, records: [record], done: [])
        XCTAssertEqual(first.removals, ["r1"])
        XCTAssertEqual(AccountTrustPlan.make(named("r1")!, records: [record], done: first.removals).forget, [])
        XCTAssertEqual(AccountTrustPlan.make(named("r2")!, records: [record], done: first.removals).forget, [one])
    }

    func testTheListNeverReplacesAKeyAndTakesBackOnlyWhatItMade() {
        let confirmed = MacTrustedDevice(id: one, name: "Phone", identityKey: keyA)
        let other = AccountTrustPlan.make(AccountTrust(members: [member(one, keyB)]), records: [confirmed], done: [])
        XCTAssertEqual(other.differs.map(\.id), [one])
        XCTAssertTrue(other.add.isEmpty && other.mark.isEmpty && other.forget.isEmpty)

        let byCode = MacTrustedDevice(id: one, name: "Phone", identityKey: keyA, account: true)
        let byList = MacTrustedDevice(id: two, name: "PC", identityKey: keyB, account: true, listed: true)
        let left = AccountTrustPlan.make(AccountTrust(), records: [byCode, byList], done: [])
        XCTAssertEqual([left.forget, left.unmark], [[two], [one]])

        let guest = MacTrustedDevice(id: one, name: "Phone", identityKey: keyA, guest: true)
        XCTAssertTrue(AccountTrustPlan.make(AccountTrust(members: [member(one, keyA)]), records: [guest], done: []).mark.isEmpty, "a guest here stays one")
    }

    func testAListedRecordIsApartInTheFileAndAWaitingDeviceIsNeverInIt() throws {
        let store = MacPairingStore(directory: directory, keychain: FakeKeychain())
        let registry = MacTrustRegistry(store: store, migrating: [])
        XCTAssertTrue(registry.remember(deviceID: one, name: "Phone", identityKey: keyA))
        XCTAssertFalse(registry.rememberListed(AccountPeer(id: one, key: keyB), name: "Phone"))
        XCTAssertEqual(registry.identityKey(for: one), keyA)
        XCTAssertTrue(registry.rememberListed(AccountPeer(id: two, key: keyB), name: "PC"))

        let file = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: store.fileURL)) as? [String: Any])
        XCTAssertEqual((file["devices"] as? [[String: Any]])?.map { $0["id"] as? String }, [one], "an older build reads only these, and could not hear of a removal")
        XCTAssertEqual(MacPairingStore(directory: directory, keychain: FakeKeychain()).contents?.devices.count, 2)
        // A reconnect keeps what the list said; a code compared here makes the record the person's own.
        registry.remember(deviceID: two, name: "PC", identityKey: keyB)
        XCTAssertEqual(registry.devices.first { $0.id == two }?.listed, true)
        registry.remember(deviceID: two, name: "PC", identityKey: keyB, keepsGuest: false)
        XCTAssertNil(registry.devices.first { $0.id == two }?.listed)

        let third = "33333333-3333-4333-8333-333333333333"
        registry.setAccountOnly([AccountPeer(id: third, key: keyA)])
        XCTAssertEqual(registry.identityKey(for: third), keyA)
        XCTAssertTrue(registry.isAccountOnly(third))
        XCTAssertFalse(registry.deviceIDs.contains(third))
        XCTAssertFalse(String(decoding: try Data(contentsOf: store.fileURL), as: UTF8.self).contains(third))
        registry.setAccountOnly([])
        XCTAssertNil(registry.identityKey(for: third))
    }

    func testReadsAFileWithListedDevices() throws {
        let vectors = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let contents = try PairingFileFormat.decode(Data(contentsOf: vectors.appendingPathComponent("protocol/test-vectors/migrations/macos/trust/trust-v3.listed.json")))
        XCTAssertEqual(contents.devices.values.filter { $0.listed == true }.map(\.name), ["Listed laptop"])
        XCTAssertEqual(contents.devices.values.filter { $0.account == true }.count, 2)
        XCTAssertEqual(try PairingFileFormat.decode(PairingFileFormat.encode(contents)), contents)
    }

    // MARK: On disk

    func testTokensAreSealedToThisMacAndAFileItCannotReadIsKept() throws {
        let store = AccountStore(directory: directory, keys: software)
        XCTAssertTrue(store.setTokens(AccountTokens(refresh: "refresh-secret", id: nil)))
        XCTAssertTrue(store.update { $0.state = "the list" })
        XCTAssertFalse(String(decoding: try Data(contentsOf: store.fileURL), as: UTF8.self).contains("refresh-secret"))
        let mode = try FileManager.default.attributesOfItem(atPath: store.fileURL.path)[.posixPermissions] as? Int
        XCTAssertEqual(mode, 0o600)
        XCTAssertEqual(AccountStore(directory: directory, keys: software).tokens?.refresh, "refresh-secret")
        // Copied to another Mac: its Enclave cannot open them. The list is still there.
        let copied = AccountStore(directory: directory, keys: .none)
        XCTAssertNil(copied.tokens)
        XCTAssertEqual(copied.record.state, "the list")
        // An Enclave that makes no key: the sign-in is not kept unsealed.
        let broken = AccountStore(directory: directory, keys: .init(create: { nil }, restore: { _ in nil }))
        XCTAssertFalse(broken.setTokens(AccountTokens(refresh: "refresh-secret", id: nil)))

        let later = Data(#"{"version": 2}"#.utf8)
        try later.write(to: store.fileURL)
        let newer = AccountStore(directory: directory, keys: software)
        XCTAssertTrue(newer.unreadable)
        XCTAssertFalse(newer.update { $0.state = "a new list" })
        XCTAssertEqual(try Data(contentsOf: store.fileURL), later, "never started again in its place")
    }

    // MARK: Answers

    func testTheStateIsStoredBeforeTheAnswerIsUsed() throws {
        let store = AccountStore(directory: directory, keys: software)
        let core = AccountCore(store: store)
        core.me = { ["deviceId": "me"] }
        core.sign = { _ in "sig" }
        var signed: [String: Any] = [:]
        AccountCore.command = { call in
            if call["c"] as? String == "account" { return ["ok": true, "sign": [Data("bytes".utf8).base64EncodedString()], "resume": "r"] }
            signed = call
            return ["ok": true, "state": "next"]
        }
        XCTAssertTrue(core.run("start").ok)
        XCTAssertEqual(signed["signatures"] as? [String], ["sig"])
        XCTAssertEqual(store.record.state, "next")

        // A restore: nothing is stored until the service has the box, and nothing else runs meanwhile.
        AccountCore.command = { _ in ["ok": true, "state": "restored"] }
        let draft = core.draft("restore", [:])
        XCTAssertEqual(store.record.state, "next")
        XCTAssertEqual(core.run("status").error, "busy")
        XCTAssertFalse(core.finish(draft, keep: false))
        XCTAssertEqual(store.record.state, "next", "thrown away whole")

        // A state that cannot be stored: the answer is not used at all.
        try FileManager.default.removeItem(at: directory)
        try Data().write(to: directory)
        XCTAssertEqual(core.run("status").error, "not_saved")
    }

    /// `ACCOUNTS_ENABLED=0`: the shared code is never asked, nothing is stored or sent, and the features leave the key out. A test
    /// bundle has no Info.plist of the app, so the switch reads as off here.
    func testWithoutTheSwitchNothingRunsAndNothingIsAdvertised() {
        XCTAssertFalse(Edition.accountsEnabled)
        XCTAssertFalse(AccountCore.available())
        var asked = 0
        AccountCore.command = { _ in
            asked += 1
            return ["ok": true, "state": "s"]
        }
        let store = AccountStore(directory: directory, keys: software)
        let host = Host()
        let account = AccountController(store: store, services: nil)
        account.attach(host)
        account.wake(opened: true)
        account.becameActive()
        account.paired(AccountPeer(id: one, key: keyA))
        account.receive(AccountKinds.invite, Data(#"{"version":1,"via":"account"}"#.utf8), from: AccountPeer(id: one, key: keyA))
        XCTAssertNil(account.advertised, "not even as off")
        XCTAssertEqual(asked, 0)
        XCTAssertTrue(host.log.isEmpty)
        XCTAssertFalse(FileManager.default.fileExists(atPath: store.fileURL.path))
        XCTAssertFalse(AccountDisplay(account).available)
    }

    func testARemovalIsCarriedOutBeforeAnythingIsSent() {
        AccountCore.available = { true }
        let answer: [String: Any] = [
            "ok": true, "state": "s", "status": ["state": "on", "via": ["tailscale"]],
            "trust": ["members": [Any](), "waiting": [Any](), "removed": [["deviceId": one, "key": keyA]]],
            "send": [["to": two, "kind": AccountKinds.list, "plaintext": "{}"]],
        ]
        AccountCore.command = { _ in answer }
        let store = AccountStore(directory: directory, keys: software)
        store.update { $0.state = "s" }
        let host = Host()
        host.records = [MacTrustedDevice(id: one, name: "Phone", identityKey: keyA)]
        let account = AccountController(store: store, services: nil)
        account.attach(host)
        XCTAssertEqual(host.log, ["forget 1", "send"])
        XCTAssertTrue(host.records.isEmpty)
        XCTAssertEqual(store.record.removals.count, 1)
    }

    // MARK: Signing in

    func testTheBrowsersAnswerCountsOnlyForThisSignIn() throws {
        func outcome(_ line: String) -> Result<String, Error>? { AccountLoopback.outcome(line, state: "S", issuer: "https://auth.example.com/api/auth") }
        let iss = "iss=https%3A%2F%2Fauth.example.com%2Fapi%2Fauth"
        XCTAssertEqual(try outcome("GET /oauth/callback?code=C&state=S&\(iss) HTTP/1.1")?.get(), "C")
        XCTAssertNil(outcome("GET /favicon.ico HTTP/1.1"), "not the answer: keep listening")
        for bad in ["code=C&state=other&\(iss)", "code=C&state=S&iss=https%3A%2F%2Fevil.example.com", "code=C&state=S", "code=C&state=S&state=S&\(iss)"] {
            XCTAssertThrowsError(try XCTUnwrap(outcome("GET /oauth/callback?\(bad) HTTP/1.1")).get(), bad)
        }
        XCTAssertNil(AccountServices(auth: "", box: "https://box.example.com"), "one address missing hides Google and email")
        XCTAssertNil(AccountServices(auth: "http://auth.example.com", box: "https://box.example.com"), "never without TLS")
    }

    // MARK: What travels

    func testOwnDataHoldsNoGrantAndFits() throws {
        let features: [String: [BridgeyFeature: Bool]] = [one: [.clipboard: false, .remoteInput: true, .macActions: true], two: [.files: true]]
        let own = AccountSettings.own(name: "Mac", features: features, muted: ["com.example.app"], listed: [one])
        XCTAssertEqual(own["switches"] as? [String: [String: Bool]], [one: ["clipboard": false]], "nothing that controls this Mac, and no device off the list")
        let many = (0..<200).map { "com.example.application.number\($0)" }
        let small = AccountSettings.own(name: "Mac", features: features, muted: many, listed: [one])
        XCTAssertLessThanOrEqual(try JSONSerialization.data(withJSONObject: small).count, AccountSettings.ownBytes)
        let kept = AccountSettings.own(name: "Mac", features: features, muted: many, listed: [one], keeps: ["files.folder_conflict": "ask"])
        XCTAssertEqual(kept["keeps"] as? [String: String], ["files.folder_conflict": "ask"], "the app choices make room")
    }

    func testTheRecoveryKeyReadsInFours() {
        XCTAssertEqual(RecoveryKeyText.groups("ABCD-EFGH-JKMN-PQRS-TVWX-YZ01-2345"), ["ABCD", "EFGH", "JKMN", "PQRS", "TVWX", "YZ01", "2345"])
        XCTAssertEqual(RecoveryKeyText.formatted("ABCDEFGH"), "ABCD-EFGH")
    }

    func testARestoredMacGoesStraightToPermissions() {
        var flow = SetupFlow()
        flow.send(.restored)
        XCTAssertTrue([SetupScreen.permissions, .summary].contains(flow.screen))
        flow.send(.restored)
        XCTAssertNotEqual(flow.screen, .welcome)
    }
}
