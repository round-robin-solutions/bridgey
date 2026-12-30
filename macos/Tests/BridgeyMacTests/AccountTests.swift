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
        /// Connected, with their keys.
        var peers: [String: AccountPeer] = [:]
        var waiting: [AccountPeer] = []
        var accountMe: [String: Any]? { ["deviceId": "me", "key": "", "platform": "macos", "name": "Mac"] }
        var accountControlled = false
        var accountConnectReady = false
        func accountSign(_ data: Data) -> String? { "signed" }
        func accountTurnOnConnect() {}
        func accountPeer(_ id: String) -> AccountPeer? { peers[id] }
        func accountPath(_ id: String) -> AccountTailscale.Path? { nil }
        func accountName(_ id: String) -> String { id }
        func accountSend(_ message: AccountMessage) { log.append("send \(message.kind) \(message.to.prefix(1))") }
        func accountPart(_ id: String) { log.append("part \(id.prefix(1))") }
        func accountPaired() -> [AccountPaired] { [] }
        func accountTrustRecords() -> [MacTrustedDevice] { records }
        func accountNeedsSecret(_ id: String) -> Bool { false }
        func accountSetSecret(_ secret: Data, for id: String) {}
        func accountApply(_ plan: AccountTrustPlan, waiting: [AccountPeer]) -> Bool {
            log.append("forget \(plan.forget.count)")
            self.waiting = waiting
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
        func accountPair(host: String, name: String) { log.append("pair") }
        func accountShowList() { log.append("list") }
        func accountDial(_ id: String, host: String) { log.append("dial \(id.prefix(1))") }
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
        AccountSession.afterDeletion = 6_000_000_000
        Service.world = nil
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
        host.records = [MacTrustedDevice(id: one, name: "Phone", identityKey: keyA), MacTrustedDevice(id: two, name: "PC", identityKey: keyB)]
        let account = AccountController(store: store, services: nil)
        account.attach(host)
        XCTAssertEqual(host.log, ["forget 1", "send account.list 2"])
        XCTAssertEqual(host.records.map(\.id), [two])
        XCTAssertEqual(store.record.removals.count, 1)
    }

    // MARK: The fourth version's rules

    /// The shared code and the service, made up: what each is asked, in order, and what it answers.
    private final class World {
        var log: [String] = []
        /// The core's answer to an op, without `ok`, `status` and `trust`.
        var core: [String: [String: Any]] = [:]
        var asked: [String: [String: Any]] = [:]
        var status: [String: Any] = ["state": "on", "via": ["account"], "recovery": "set", "write": false]
        var trust: [String: Any] = ["members": [Any](), "waiting": [Any](), "removed": [Any]()]
        /// The service's answers by method and path. The last one of several stays.
        var service: [String: [(Int, [String: Any])]] = [:]
        var requests: [URLRequest] = []

        func command(_ call: [String: Any]) -> [String: Any] {
            guard let cmd = call["cmd"] as? [String: Any], let op = cmd["op"] as? String else { return [:] }
            if !["status", "data"].contains(op) { log.append(op) }
            asked[op] = cmd
            return ["ok": true, "state": "s", "status": status, "trust": trust].merging(core[op] ?? [:]) { $1 }
        }

        func answer(_ request: URLRequest) -> (Int, [String: Any]) {
            let name = "\(request.httpMethod ?? "") \(request.url?.path ?? "")"
            log.append(name)
            requests.append(request)
            guard var answers = service[name], let next = answers.first else { return (404, ["error": "not_found"]) }
            if answers.count > 1 {
                answers.removeFirst()
                service[name] = answers
            }
            return next
        }
    }

    private final class Service: URLProtocol {
        nonisolated(unsafe) static var world: World?
        override class func canInit(with request: URLRequest) -> Bool { true }
        override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
        override func stopLoading() {}
        override func startLoading() {
            let (request, to) = (self.request, self.client)
            nonisolated(unsafe) let this = self
            DispatchQueue.main.async {
                let (status, json) = Self.world?.answer(request) ?? (500, [:])
                guard let url = request.url, let response = HTTPURLResponse(url: url, statusCode: status, httpVersion: nil, headerFields: nil) else { return }
                to?.urlProtocol(this, didReceive: response, cacheStoragePolicy: .notAllowed)
                to?.urlProtocol(this, didLoad: (try? JSONSerialization.data(withJSONObject: json)) ?? Data())
                to?.urlProtocolDidFinishLoading(this)
            }
        }
    }

    private let third = "33333333-3333-4333-8333-333333333333"
    private var told: [String] = []

    /// A Mac on a list, signed in `minutes` ago.
    private func listed(_ world: World, _ host: Host, signedIn minutes: Double = 1) throws -> AccountController {
        AccountCore.available = { true }
        AccountCore.command = { world.command($0) }
        AccountSession.afterDeletion = 0
        Service.world = world
        let token: (Int, [String: Any]) = (200, ["access_token": "a", "refresh_token": "r2", "expires_in": 300])
        if world.service["POST /api/auth/oauth2/token"] == nil { world.service["POST /api/auth/oauth2/token"] = [token] }
        let store = AccountStore(directory: directory, keys: software)
        store.setTokens(AccountTokens(refresh: "r1", id: nil))
        store.update {
            $0.state = "s"
            $0.email = "sam@example.com"
            $0.signedInAt = Int64((Date().timeIntervalSince1970 - minutes * 60) * 1_000)
        }
        let services = try XCTUnwrap(AccountServices(auth: "https://auth.example.com", box: "https://box.example.com"))
        let account = AccountController(store: store, services: services, http: AccountHTTP(protocols: [Service.self]))
        account.askLock = { _ in
            world.log.append("lock")
            return true
        }
        account.post = { [weak self] id, _, _ in self?.told.append(id) }
        account.attach(host)
        world.log = []
        return account
    }

    private func until(_ what: String, _ done: () -> Bool) async throws {
        for _ in 0..<300 where !done() { try await Task.sleep(nanoseconds: 10_000_000) }
        XCTAssertTrue(done(), what)
    }

    private func signature(_ writer: String = "w") -> [String: Any] { ["writer": writer, "signature": "sig"] }

    func testADeviceThatIsOffMayConnectToHearItAndIsNeverCalled() throws {
        let world = World(), host = Host()
        world.trust = ["members": [Any](), "removed": [["deviceId": one, "key": keyA, "removal": "r"]],
                       "waiting": [["deviceId": one, "key": keyA, "why": "removed"], ["deviceId": two, "key": keyB, "why": "again"], ["deviceId": third, "key": keyB, "why": "later"]]]
        host.records = [MacTrustedDevice(id: one, name: "Phone", identityKey: keyA)]
        host.peers = [one: AccountPeer(id: one, key: keyA)]
        let account = try listed(world, host)
        XCTAssertTrue(host.records.isEmpty, "its pairing goes")
        XCTAssertEqual(host.waiting.map(\.id), [one, two, third], "and it may still connect, although it is in `removed` too")
        XCTAssertTrue(account.hears(one))
        XCTAssertEqual(AccountDisplay(account).unchecked, 0, "shown nowhere")

        host.log = []
        host.peers = [:]
        account.tailnetSeen([TailnetPeerInfo(name: "phone", dns: "", ips: ["100.64.0.9"], os: "android", online: true)])
        XCTAssertEqual(host.log, ["dial 2"], "a reason this version does not know gets the least too")

        // Its first features: it is told, and the connection closes behind that.
        host.log = []
        world.trust["waiting"] = [Any]()
        world.core["connected"] = ["send": [["to": one, "kind": AccountKinds.list, "plaintext": "{}"]]]
        account.peerReady(AccountPeer(id: one, key: keyA), greet: false, first: true)
        XCTAssertEqual(host.log, ["send account.list 1", "part 1", "forget 0"])
        XCTAssertFalse(account.hears(one))
    }

    func testRemoveAsksAboutWhatTheDeviceAddedThenWritesTheBoxAtOnce() async throws {
        let world = World(), host = Host()
        world.trust["members"] = [["deviceId": one, "key": keyA, "name": "Phone", "platform": "android"]]
        world.core["remove"] = ["ok": false, "error": "brought", "devices": [["deviceId": two, "name": "PC", "platform": "windows"],
                                                                              ["deviceId": third, "name": "Tablet", "platform": "android", "needed": true]]]
        let account = try listed(world, host)
        account.remove(one)
        try await until("asks") { account.step != nil && !account.busy }
        guard case let .brought(device, others) = account.step else { return XCTFail("no question") }
        XCTAssertEqual(others.map(\.deviceID), [two], "one that stays anyway is no choice")
        XCTAssertEqual(world.log, ["lock", "remove"], "nothing else has happened")
        XCTAssertNil(world.asked["remove"]?["keep"])

        world.log = []
        world.core["remove"] = [:]
        world.status["write"] = true
        world.core["box.write"] = ["write": ["body": "{}", "writer": "w", "signature": "sig"]]
        world.service["GET /v1/box"] = [(200, ["revision": "1", "box": "b", "writers": ["w"], "recoveryWriter": "k"])]
        world.service["PUT /v1/box"] = [(200, ["revision": "2"])]
        world.service["POST /native/v1/sign-out"] = [(403, ["error": "forbidden", "code": "SIGN_IN_AGAIN"]), (200, ["signed_out": true])]
        account.remove(device, keep: others.map(\.deviceID))
        try await until("offers to sign the others out") { account.step == .signOutOthers && !account.busy }
        XCTAssertEqual(world.asked["remove"]?["keep"] as? [String], [two])
        XCTAssertEqual(world.log.first, "remove", "one Remove, one lock")
        let put = try XCTUnwrap(world.log.firstIndex(of: "PUT /v1/box"))
        XCTAssertFalse(world.log.contains("POST /native/v1/sign-out"), "only on a yes")
        XCTAssertGreaterThan(put, 0)
        // The service's whole answer goes to the shared code.
        XCTAssertEqual(world.asked["box.read"]?["recoveryWriter"] as? String, "k")
        XCTAssertEqual(world.asked["box.read"]?["writers"] as? [String], ["w"])

        // It wants the password again first.
        world.status["write"] = false
        account.signOutOthers()
        try await until("asks for the password") { account.step == .signInAgain && !account.busy }
    }

    func testNothingLeadsPastTheRecoveryKey() async throws {
        let world = World(), host = Host()
        world.status["recovery"] = "unsaved"
        world.core["recovery.show"] = ["recoveryKey": "ABCD-EFGH-JKMN-PQRS-TVWX-YZ01-2345"]
        host.peers = [one: AccountPeer(id: one, key: keyA)]
        let account = try listed(world, host)
        account.add(AccountPaired(id: one, name: "Phone", platform: "android", connected: true))
        try await until("shows the key first") { account.step != nil && !account.busy }
        XCTAssertEqual(world.log, ["lock", "recovery.show"], "no device before it is saved")
        account.finish()
        XCTAssertEqual(account.step, .key("ABCD-EFGH-JKMN-PQRS-TVWX-YZ01-2345"), "closing the window does not close it")
        XCTAssertFalse(account.keySaved(lastFour: "1111"))
        XCTAssertFalse(world.log.contains("recovery.saved"))
        world.status["recovery"] = "set"
        XCTAssertTrue(account.keySaved(lastFour: "23 45"))
        try await until("then the device") { world.log.contains("invite.paired") }
    }

    func testAnUnsavedKeyIsRemindedOfOnceADay() throws {
        let world = World(), host = Host()
        world.status["recovery"] = "unsaved"
        let account = try listed(world, host)
        account.wake()
        XCTAssertEqual(told, ["bridgey.account.key"])
        account.store.update { $0.remindedAt = Int64((Date().timeIntervalSince1970 - 3_600) * 1_000) }
        let again = AccountController(store: account.store, services: nil)
        again.post = { [weak self] id, _, _ in self?.told.append(id) }
        again.attach(host)
        again.wake()
        XCTAssertEqual(told.count, 1)
    }

    private func startAgain(_ world: World) {
        let call = signature("old").merging(["method": "DELETE", "path": "/v1/account", "body": #"{"revision":"old"}"#]) { $1 }
        world.service["GET /v1/box"] = [(200, ["revision": "old", "box": "b"]), (404, ["error": "no_box"])]
        world.service["DELETE /v1/account"] = [(204, [:])]
        world.service["PUT /v1/box"] = [(200, ["revision": "new"])]
        world.core["box.read"] = ["earlier": true, "call": call]
        world.core["box.write"] = ["write": ["body": "{}", "writer": "w", "signature": "sig"]]
        world.status = ["state": "on", "via": ["account"], "recovery": "set", "write": true, "startedAgain": true]
    }

    private func toService(_ world: World) -> [String] { world.log.filter { $0.contains("/v1/") } }

    /// Without the present key: the earlier list's box goes only once the new key is saved, and then without another question.
    func testANewListKeepsTheOldBoxUntilTheKeyIsSaved() async throws {
        let world = World(), host = Host()
        world.core["recovery.new"] = ["recoveryKey": "ABCD-EFGH-JKMN-PQRS-TVWX-YZ01-2345",
                                      "status": ["state": "on", "via": ["account"], "recovery": "unsaved", "write": true, "startedAgain": true]]
        let account = try listed(world, host)
        account.askNewList()
        account.startNewList()
        try await until("shows the key") { if case .key = account.step { !account.busy } else { false } }
        XCTAssertEqual(toService(world), [], "stopping here loses nothing")

        startAgain(world)
        XCTAssertTrue(account.keySaved(lastFour: "2345"))
        try await until("writes the first box") { account.store.record.revision == "new" }
        XCTAssertEqual(toService(world), ["GET /v1/box", "DELETE /v1/account", "GET /v1/box", "PUT /v1/box"])
        let delete = try XCTUnwrap(world.requests.first { $0.httpMethod == "DELETE" })
        XCTAssertEqual(delete.value(forHTTPHeaderField: "Bridgey-Writer"), "old")
        XCTAssertNil(account.earlier)
    }

    /// Closed in between: the core still knows whose box it is, so the person is asked, and nothing goes by itself.
    func testAfterARestartTheEarlierListIsReplacedOnlyOnAYes() async throws {
        let world = World(), host = Host()
        startAgain(world)
        let account = try listed(world, host)
        account.wake(opened: true)
        try await until("offers it") { AccountDisplay(account).earlier }
        XCTAssertEqual(toService(world).filter { !$0.contains("approvals") }, ["GET /v1/box"])
        XCTAssertNil(account.store.record.revision, "it is not this list's")
        XCTAssertNil(account.step)

        account.replaceEarlier()
        try await until("writes the first box") { account.store.record.revision == "new" && !account.busy }
        XCTAssertEqual(world.requests.filter { $0.httpMethod == "DELETE" }.map { $0.value(forHTTPHeaderField: "Bridgey-Writer") }, ["old"])
        XCTAssertFalse(AccountDisplay(account).earlier)
        XCTAssertNil(account.step, "no fresh sign-in")
    }

    /// Somebody wrote it meanwhile: nothing unseen is deleted, and it is asked about again.
    func testAnEarlierListThatChangedIsAskedAboutAgain() async throws {
        let world = World(), host = Host()
        startAgain(world)
        world.service["GET /v1/box"] = [(200, ["revision": "old", "box": "b"])]
        world.service["DELETE /v1/account"] = [(412, ["error": "changed"])]
        let account = try listed(world, host)
        account.wake(opened: true)
        try await until("offers it") { account.earlier != nil }
        account.replaceEarlier()
        try await until("reads it again") { !account.busy }
        XCTAssertNotNil(account.earlier)
        XCTAssertEqual(world.log.filter { $0 == "DELETE /v1/account" }.count, 1, "never without its signature")
        XCTAssertFalse(world.log.contains("PUT /v1/box"))
    }

    /// A thief can send it too, so it waits in Settings and nothing is answered by itself.
    func testAListStartedAgainIsAnsweredOnlyOnPurpose() throws {
        let world = World(), host = Host()
        host.peers = [one: AccountPeer(id: one, key: keyA)]
        let account = try listed(world, host)
        world.core["receive"] = ["news": [["what": "invited", "deviceId": one, "via": "account", "again": true]]]
        account.receive(AccountKinds.invite, Data("{}".utf8), from: AccountPeer(id: one, key: keyA))
        XCTAssertNil(account.ask)
        XCTAssertEqual(AccountDisplay(account).invitedBy, one)
        account.openInvitation()
        account.closeAsk()
        XCTAssertFalse(world.log.contains("invite.answer"), "closing the window is no answer")
        XCTAssertNotNil(account.invitation)
        account.openInvitation()
        account.acceptInvitation()
        XCTAssertEqual(world.asked["invite.answer"]?["yes"] as? Bool, true)
        XCTAssertNil(account.invitation)
    }

    func testANewKeyMadeElsewhereShowsUntilItIsClosed() throws {
        let world = World(), host = Host()
        let account = try listed(world, host)
        world.core["receive"] = ["news": [["what": "restarted", "by": one]]]
        account.receive(AccountKinds.list, Data("{}".utf8), from: AccountPeer(id: one, key: keyA))
        let notice = try XCTUnwrap(account.record.notices.first)
        XCTAssertEqual([account.record.notices.count, told.count], [1, 1])
        XCTAssertEqual(notice.kind, .restarted)
        account.dismissNotice(notice.id)
        XCTAssertTrue(account.record.notices.isEmpty)
    }

    /// Beside a Join question too: neither hides the other.
    func testADeletedBoxIsAskedAboutAndGoesBackOnlyOnAYes() async throws {
        let world = World(), host = Host()
        host.peers = [one: AccountPeer(id: one, key: keyA)]
        world.service["GET /v1/box"] = [(404, ["error": "no_box"])]
        world.service["GET /v1/box/deleted"] = [(200, ["boxes": [["revision": "old"]]])]
        world.core["box.none"] = ["lost": true]
        let call = signature().merging(["method": "POST", "path": "/v1/box/deleted/old/restore", "body": ""]) { $1 }
        world.core["box.deleted"] = ["found": ["revision": "old", "deletedAt": 1_767_400_000_000, "devices": ["Phone", "Mac"], "call": call]]
        let account = try listed(world, host)
        world.core["receive"] = ["news": [["what": "invited", "deviceId": one, "via": "account", "again": true]]]
        account.receive(AccountKinds.invite, Data("{}".utf8), from: AccountPeer(id: one, key: keyA))
        account.wake(opened: true)
        try await until("finds it") { account.deleted != nil }
        XCTAssertNil(account.ask, "it waits in Settings")
        XCTAssertEqual(AccountDisplay(account).deleted?.devices, ["Phone", "Mac"])
        XCTAssertNotNil(AccountDisplay(account).invitedBy)
        XCTAssertFalse(account.boxGone, "a new one is not offered instead")
        XCTAssertFalse(world.log.contains("box.write"))
        XCTAssertFalse(world.log.contains("POST /v1/box/deleted/old/restore"))

        world.service["POST /v1/box/deleted/old/restore"] = [(200, ["revision": "old"])]
        world.service["GET /v1/box"] = [(200, ["revision": "old", "box": "b"])]
        account.openDeleted()
        account.putBack()
        try await until("shows the list") { host.log.contains("list") }
        let sent = try XCTUnwrap(world.requests.first { $0.url?.path == "/v1/box/deleted/old/restore" })
        XCTAssertEqual(sent.value(forHTTPHeaderField: "Bridgey-Signature"), "sig")
        XCTAssertNil(account.deleted)
        XCTAssertTrue(world.log.contains("box.read"))
    }

    func testNoToADeletedBoxIsRemembered() async throws {
        let world = World(), host = Host()
        world.service["GET /v1/box"] = [(404, ["error": "no_box"])]
        world.service["GET /v1/box/deleted"] = [(200, ["boxes": [Any]()])]
        world.core["box.none"] = ["lost": true]
        world.core["box.deleted"] = ["found": ["revision": "old", "deletedAt": 1, "devices": ["Phone"],
                                               "call": signature().merging(["method": "POST", "path": "/v1/x"]) { $1 }] as [String: Any]]
        let account = try listed(world, host)
        account.wake(opened: true)
        try await until("finds it") { account.deleted != nil }
        world.core["box.deleted"] = ["found": NSNull()]
        account.openDeleted()
        account.leaveDeleted()
        try await until("offers a new one") { account.boxGone }
        XCTAssertFalse(world.log.contains("box.gone"), "and makes none by itself")
    }

    /// `sign_in_again`: new tokens first, then the old sign-in ends, then the call goes on.
    func testSigningInAgainEndsTheOldSignInAndGoesOn() async throws {
        let world = World(), host = Host()
        let account = try listed(world, host, signedIn: 90)
        account.signOutOthers()
        try await until("asks") { account.step == .signInAgain && !account.busy }
        XCTAssertFalse(world.log.contains("POST /native/v1/sign-out"), "known to be too old, so it is not even tried")

        world.service["POST /native/v1/authorize"] = [(401, ["error": "invalid_grant"])]
        account.signInAgain(password: "wrong password")
        try await until("says so") { account.problem == .wrongPassword && !account.busy }
        XCTAssertEqual(account.store.tokens?.refresh, "r1", "still signed in as before")
        XCTAssertEqual(account.step, .signInAgain)
    }

    func testOneRefreshAtATimeAndARefusedTokenIsReplacedOnce() async throws {
        let world = World(), host = Host()
        let account = try listed(world, host)
        let http = AccountHTTP(protocols: [Service.self])
        let services = try XCTUnwrap(AccountServices(auth: "https://auth.example.com", box: "https://box.example.com"))
        let session = AccountSession(services: services, store: account.store, http: http)
        world.service["GET /v1/box/deleted"] = [(200, ["boxes": [Any]()])]
        world.log = []
        async let a = session.deletedBoxes()
        async let b = session.deletedBoxes()
        async let c = session.deletedBoxes()
        _ = try await (a, b, c)
        XCTAssertEqual(world.log.filter { $0 == "POST /api/auth/oauth2/token" }.count, 1)
    }

    /// Every row is one membership: a second one with the same device ID is seen as another device.
    func testACleanStartTicksNothingAndShowsEveryMembership() async throws {
        let world = World(), host = Host()
        let devices: [[String: Any]] = [["deviceId": one, "entry": "e1", "name": "Phone", "addedAt": 1_000], ["deviceId": one, "entry": "e2", "name": "Phone", "addedAt": 2_000],
                                        ["deviceId": "me", "entry": "e0", "name": "Mac"]]
        world.core["restore"] = ["devices": devices, "removed": [["deviceId": two, "entry": "off", "name": "PC", "platform": "windows"]], "recoveryKey": "NEWK-EY00"]
        let account = try listed(world, host)
        account.submitKey("ABCD")
        try await until("shows them") { account.step != nil && !account.busy }
        guard case let .review(review) = account.step else { return XCTFail("no review") }
        XCTAssertTrue(review.clean)
        XCTAssertEqual(review.devices.map(\.id), ["e1", "e2"], "this Mac is no choice")
        XCTAssertEqual(review.removed.map(\.deviceID), [two], "a thief may have taken it off")

        world.service["GET /v1/box"] = [(404, ["error": "no_box"])]
        world.service["PUT /v1/box"] = [(200, ["revision": "n"])]
        world.core["restore"]?["write"] = ["body": "{}", "writer": "w", "signature": "sig"]
        account.acceptReview(review, keep: ["e2", "off"])
        try await until("shows the new key") { if case .key = account.step { !account.busy } else { false } }
        XCTAssertEqual(world.asked["restore"]?["keep"] as? [String], ["e2", "off"], "memberships, never device IDs")
        XCTAssertEqual(world.asked["restore"]?["accept"] as? Bool, true)
        XCTAssertEqual(account.store.record.revision, "n")
    }

    /// A stolen device can add its own key under another one's ID, and can leave by itself with what it added still there.
    func testASecondDeviceWithOneIDIsShownAndRemovedByItsMembership() async throws {
        let world = World(), host = Host()
        world.trust["members"] = [["deviceId": one, "key": keyA, "name": "Study Mac"], ["deviceId": two, "key": keyB, "name": "Phone"]]
        world.trust["doubles"] = [["entry": "e9", "deviceId": one, "name": "Study Mac", "platform": "macos", "addedBy": two, "addedByName": "Phone", "addedAt": 1_000]]
        host.records = [MacTrustedDevice(id: one, name: "Study Mac", identityKey: keyA, account: true), MacTrustedDevice(id: two, name: "Phone", identityKey: keyB, account: true)]
        let account = try listed(world, host)
        XCTAssertEqual(host.records.map(\.identityKey), [keyA, keyB], "nothing changes because of it")
        let double = try XCTUnwrap(AccountDisplay(account).doubles.first)
        XCTAssertEqual(double.addedBy, two)
        XCTAssertEqual(double.addedByName, "Phone")
        account.removeDouble(double)
        try await until("asks the core") { world.asked["remove"] != nil && !account.busy }
        XCTAssertEqual(world.asked["remove"]?["entry"] as? String, "e9")
        XCTAssertNil(world.asked["remove"]?["deviceId"], "or the real one would go")

        world.core["receive"] = ["news": [["what": "same_id", "deviceId": one, "name": "Study Mac", "entry": "e9", "by": two, "byName": "Phone"],
                                          ["what": "removed", "deviceId": two, "name": "Phone", "entry": "e2", "left": true, "brought": [["deviceId": one, "name": "Study Mac"]]]]]
        account.receive(AccountKinds.list, Data("{}".utf8), from: AccountPeer(id: one, key: keyA))
        XCTAssertEqual(told, ["bridgey.account.same.e9", "bridgey.account.left.e2.\(one)"])
        XCTAssertEqual(account.record.notices.map(\.kind), [.left])
        XCTAssertEqual(account.record.notices.first?.deviceID, one)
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
