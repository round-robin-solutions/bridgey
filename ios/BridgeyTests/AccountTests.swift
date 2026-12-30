@testable import Bridgey
import XCTest

/// The account service as the model sees it: a script in memory.
@MainActor
final class FakeAccountService: AccountServing {
    var session: AccountSession?
    var stored: AccountBox?
    var writes: [String] = []
    var writeResults: [BoxWriteResult] = []
    var waiting: [AccountRequest] = []
    var calls: [String] = []
    let deletePage: URL? = nil

    private func sign() { session = AccountSession(refreshToken: "r", idToken: nil, email: "me@example.com", method: .password) }
    func options() async throws -> AccountOptions { AccountOptions() }
    func requestCode(email: String) async throws { calls.append("code") }
    func resetPassword(email: String) async throws {}
    func signIn(_ credential: AccountCredential) async throws { sign() }
    func signInWithGoogle() async throws { sign() }
    func signOut() async { session = nil }
    func deleteAccount(password: String) async throws { session = nil }
    func box() async throws -> AccountBox? { stored }
    func write(body: String, writer: String, signature: String) async throws -> BoxWriteResult {
        writes.append(body)
        return writeResults.isEmpty ? .written(revision: "new") : writeResults.removeFirst()
    }
    func versions() async throws -> [AccountBoxVersion] { [] }
    func version(_ revision: String) async throws -> AccountBox? { nil }
    func startFresh() async throws { calls.append("fresh") }
    func requests() async throws -> [AccountRequest] { waiting }
    func answer(_ id: String) async throws -> Bool { calls.append("answer \(id)"); return true }
    func decline(_ id: String) async throws { calls.append("decline \(id)") }
    func export() async throws -> [String: Any] { [:] }
}

@MainActor
final class FakeLock: DeviceLock {
    var result = UnlockResult.unlocked
    var asked = 0
    func unlock(_ reason: String) async -> UnlockResult {
        asked += 1
        return result
    }
}

@MainActor
final class AccountModelTests: XCTestCase {
    private static let mac = FoundationI2Tests.mac
    private static let phone = FoundationI2Tests.phone
    private var client: FakeClient!
    private var service: FakeAccountService!
    private var lock: FakeLock!
    private var vault: MemorySecretStore!
    private var account: AccountModel!
    private var model: AppModel!

    private func answer(_ state: String, via: [String] = ["account"], members: [[String: Any]] = [], write: Bool = false, recovery: String = "set") -> [String: Any] {
        ["ok": true, "status": ["state": state, "via": via, "devices": members.count, "recovery": recovery, "unconfirmed": false, "keyMissing": false, "write": write],
         "trust": ["members": members, "waiting": [], "removed": []]]
    }

    private func member(_ id: String, _ entry: String, by: String? = nil, me: Bool = false) -> [String: Any] {
        var m: [String: Any] = ["deviceId": id, "entry": entry, "name": "Device \(entry)", "platform": "macos", "addedAt": 1_800_000_000_000, "self": me]
        if let by { m["addedBy"] = by }
        return m
    }

    private func begin(_ status: [String: Any], enabled: Bool = true) {
        client = FakeClient(devices: [.init(deviceId: Self.mac, name: "MacBook Pro", platform: "macos", connected: true, pairedAtMs: nil, lastConnectedMs: nil, local: [:], remote: [:])])
        client.phoneAnswers["status"] = status
        service = FakeAccountService()
        lock = FakeLock()
        vault = MemorySecretStore()
        account = AccountModel(enabled: enabled, service: service, vault: vault, lock: lock, tailscale: { true })
        var options = LaunchOptions()
        options.discovery = false
        options.ephemeral = true
        let fake = client!
        model = AppModel(settings: AppSettings(defaults: UserDefaults(suiteName: "bridgey.tests.\(UUID().uuidString)")!), options: options, system: FakeSystem(), activityFile: nil, account: account) { _, _ in fake }
        model.start()
    }

    private func commands(_ op: String) -> [[String: Any]] {
        client.phoneCommands.filter { $0.area == .account && $0.command["op"] as? String == op }.map(\.command)
    }

    private func event(_ name: String, _ json: String = "{}", device: String? = nil) {
        model.handle(CoreEvent(kind: .account, deviceID: device, name: name, text: json))
    }

    /// `ACCOUNTS_ENABLED=0`: the library is not asked and nothing shows, whatever it would answer.
    func testWithoutTheSwitchNothingShowsOrRuns() async {
        begin(answer("on", members: [member("a", "a", me: true)], write: true), enabled: false)
        event("invited", device: Self.mac)
        event("write")
        await account.sync()
        await account.start(.tailscale)
        XCTAssertTrue(client.phoneCommands.allSatisfy { $0.area != .account })
        XCTAssertFalse(account.available)
        XCTAssertNil(account.service)
        XCTAssertNil(account.shown)
        XCTAssertTrue(service.writes.isEmpty && service.calls.isEmpty)
        XCTAssertEqual(account.status.state, .off)
    }

    /// Only one's own permanent devices are offered the list.
    func testServersGuestsAndLinkOnlyDevicesAreNotOfferedTheList() {
        begin(answer("on"))
        func device(_ id: String, _ platform: String, by: String? = nil, usual: Bool? = nil, guest: Bool = false) -> CoreSnapshot.Device {
            .init(deviceId: id, name: id, platform: platform, connected: true, pairedAtMs: nil, lastConnectedMs: nil, local: [:], remote: [:],
                  pairedBy: by, usualFeatures: usual, guest: guest ? .init(secondsLeft: 60) : nil)
        }
        client.snapshotValue.devices = [device("mine", "macos"), device("server", "cli"), device("link", "windows", by: "invite", usual: false), device("guest", "android", guest: true)]
        model.refresh()
        XCTAssertEqual(account.others.map(\.id), ["mine"])
    }

    /// The library keeps a restore aside until the account has its box. A write that fails leaves this device as it was.
    func testARestoreCountsOnlyOnceTheAccountHasItsBox() async {
        begin(answer("off", via: []))
        service.session = AccountSession(refreshToken: "r", idToken: nil, email: "me@example.com", method: .password)
        service.stored = AccountBox(revision: "1", box: "B")
        client.phoneAnswers["recovery.check"] = ["ok": true]
        client.phoneAnswers["restore"] = ["ok": true, "devices": [], "write": ["body": "{}", "writer": "w", "signature": "s"]]
        client.phoneAnswers["box.wrote"] = ["ok": true]
        await account.openWithKey("KEY", clean: false)
        guard case .restore = account.step else { return XCTFail("nothing to restore") }
        service.writeResults = [.notAWriter]
        await account.restore()
        XCTAssertEqual(commands("restore.cancel").count, 1)
        XCTAssertTrue(commands("box.wrote").isEmpty)
        XCTAssertNotNil(account.failure)
        guard case .restore = account.step else { return XCTFail("the same screen can be tried again") }
        client.phoneAnswers["status"] = answer("on", members: [member(client.deviceID, "a", me: true)])
        await account.restore()
        XCTAssertEqual(commands("box.wrote").first?["revision"] as? String, "new")
        XCTAssertEqual(account.status.state, .on, "read after box.wrote")
        XCTAssertEqual(account.step, .overview)
    }

    /// The box is written only after the key has been saved, and never while it is on the screen.
    func testANewAccountShowsTheKeyBeforeAnythingIsWritten() async {
        begin(answer("off", via: []))
        client.phoneAnswers["start"] = ["ok": true, "recoveryKey": "7K2M-Q9XR-4TBV-H3WN-8PDC-J5FY-6Z0A"]
        client.phoneAnswers["box.write"] = ["ok": true, "write": ["body": "{}", "writer": "w", "signature": "s"]]
        await account.createAccount(email: "me@example.com", password: "long enough")
        XCTAssertEqual(account.step, .code(email: "me@example.com"))
        client.phoneAnswers["status"] = answer("on", members: [member(client.deviceID, "a", me: true)], write: true, recovery: "unsaved")
        await account.enterCode("123456")
        XCTAssertEqual(account.step, .recoveryKey)
        await account.sync()
        XCTAssertTrue(service.writes.isEmpty)
        await account.saved(lastFour: "0000")
        XCTAssertNotNil(account.recoveryKey, "a wrong answer keeps the key on the screen")
        await account.saved(lastFour: "6zoa")
        XCTAssertNil(account.recoveryKey)
        XCTAssertEqual(commands("recovery.saved").count, 1)
        XCTAssertFalse(service.writes.isEmpty)
    }

    /// Ops that change who is trusted are never sent without the lock, and never when it was cancelled.
    func testNothingIsRemovedOrAddedWithoutTheLock() async {
        begin(answer("on", via: ["tailscale"], members: [member(FakeClient().deviceID, "a", me: true), member(Self.phone, "b")]))
        lock.result = .cancelled
        await account.remove(Self.phone)
        await account.add(model.devices[0])
        await account.newRecoveryKey(oldKey: nil)
        lock.result = .noPasscode
        await account.remove(Self.phone)
        XCTAssertNotNil(account.failure)
        XCTAssertEqual(lock.asked, 4)
        XCTAssertTrue(commands("remove").isEmpty && commands("invite.paired").isEmpty && commands("recovery.new").isEmpty)
        lock.result = .unlocked
        await account.remove(Self.phone)
        XCTAssertEqual(commands("remove").first?["unlocked"] as? Bool, true)
    }

    /// A request is approved with the scope chosen beside the code, once the new device has asked to join.
    func testARequestIsApprovedAfterTheCode() async {
        begin(answer("on", members: [member(FakeClient().deviceID, "a", me: true)]))
        service.session = AccountSession(refreshToken: "r", idToken: nil, email: "me@example.com", method: .password)
        service.stored = AccountBox(revision: "1", box: "b")
        service.waiting = [AccountRequest(id: "req", offer: "o")]
        client.phoneAnswers["request.read"] = ["ok": true, "link": "link", "platform": "macos"]
        client.inviteAnswers["accept"] = ["ok": true, "id": 77]
        await account.look()
        XCTAssertEqual(account.shown?.kind, .request)
        XCTAssertTrue(client.inviteCommands.isEmpty, "nothing connects before the yes")
        await account.continueRequest()
        XCTAssertEqual(service.calls, ["answer req"])
        model.handle(CoreEvent(kind: .pairingCode, id: 77, deviceID: Self.phone, name: "MacBook Air", text: "605271"))
        XCTAssertEqual(account.approval.phase, .code("605271"))
        account.approval.scope = .device
        await account.approve()
        XCTAssertTrue(client.calls.contains("confirm 77 true"))
        model.handle(CoreEvent(kind: .pairingFinished, status: 0, id: 77, deviceID: Self.phone, name: "MacBook Air", text: "paired"))
        XCTAssertTrue(commands("approve").isEmpty)
        event("join_request", device: Self.phone)
        await waitUntil { self.account.approval.phase == .done(waiting: false) }
        XCTAssertEqual(commands("approve").first?["scope"] as? String, "device")
        XCTAssertEqual(commands("approve").first?["deviceId"] as? String, Self.phone)
    }

    /// Not me on a request blocks new ones at the service; on a device paired a moment ago it takes the pairing back.
    func testNotMe() async {
        begin(answer("on", members: [member(FakeClient().deviceID, "a", me: true)]))
        model.handle(CoreEvent(kind: .pairingFinished, status: 0, id: 5, deviceID: Self.mac, name: "MacBook Pro", text: "paired"))
        event("join_request", device: Self.mac)
        XCTAssertEqual(account.shown?.kind, .join)
        account.notMe()
        XCTAssertTrue(client.calls.contains("forget \(Self.mac)"))
        XCTAssertNil(account.shown)
        event("join_request", device: Self.mac)
        XCTAssertNil(account.shown, "not asked again")
    }

    /// A device another one added is shown until the person has seen it, also after Bridgey was closed.
    func testAnUnexpectedDeviceIsShown() {
        let me = FakeClient().deviceID
        begin(answer("on", members: [member(me, "a", me: true), member(Self.mac, "b")]))
        XCTAssertTrue(account.memory.added.isEmpty, "what was there at first is no news")
        client.phoneAnswers["status"] = answer("on", members: [member(me, "a", me: true), member(Self.mac, "b"), member(Self.phone, "c", by: Self.mac)])
        event("added", #"{"entry":"c","here":false}"#, device: Self.phone)
        XCTAssertEqual(account.memory.added.map(\.entry), ["c"])
        XCTAssertEqual(account.memory.added.first?.by, "Device b")
        let again = AccountModel(enabled: true, service: nil, vault: vault, lock: lock)
        XCTAssertEqual(again.memory.added.map(\.entry), ["c"])
        account.closeAdded(account.memory.added[0])
        event("status")
        XCTAssertTrue(account.memory.added.isEmpty)
    }

    /// A box that is gone is never made again without asking.
    func testAMissingBoxIsNotRemade() async {
        begin(answer("on", members: [member(FakeClient().deviceID, "a", me: true)], write: true))
        client.phoneAnswers["box.write"] = ["ok": true, "write": ["body": "{}", "writer": "w", "signature": "s"]]
        service.session = AccountSession(refreshToken: "r", idToken: nil, email: "me@example.com", method: .password)
        service.stored = AccountBox(revision: "1", box: "b")
        service.writeResults = [.notAWriter]
        await account.sync()
        XCTAssertEqual(service.writes.count, 1, "refused once, not tried again")
        await account.sync()
        XCTAssertEqual(service.writes.count, 1)
        service.stored = nil
        await account.sync()
        XCTAssertTrue(account.boxMissing)
        XCTAssertTrue(commands("box.gone").isEmpty)
        await account.makeNewCopy()
        XCTAssertEqual(commands("box.gone").count, 1)
        XCTAssertGreaterThan(service.writes.count, 1)
    }

    /// The library tells of a differing key after every op, so answering it with one would never end.
    func testADifferingKeyAsksForNothing() {
        begin(answer("on", members: [member(FakeClient().deviceID, "a", me: true), member(Self.mac, "b")]))
        let before = commands("status").count
        event("key_differs", #"{"name":"MacBook Pro"}"#, device: Self.mac)
        XCTAssertEqual(commands("status").count, before)
        XCTAssertEqual(account.needsPairing, [Self.mac])
    }

    /// An unreadable list, or a state from a newer version, offers nothing that would replace it.
    func testAnUnreadableListIsLeftAlone() {
        begin(["ok": false, "error": "state"])
        XCTAssertNotNil(account.unreadable)
        client.phoneAnswers["status"] = answer("something new")
        event("status")
        XCTAssertNotNil(account.unreadable)
    }

    /// A9: a device that came through the list starts with the screens off; one whose code was compared here follows Settings.
    func testScreensStartOffForADeviceFromTheList() {
        begin(answer("on", members: [member(FakeClient().deviceID, "a", me: true)]))
        XCTAssertFalse(model.settings.screensOff.contains(Self.mac))
        client.snapshotValue.devices.append(.init(deviceId: Self.phone, name: "Pixel 9", platform: "android", connected: true, pairedAtMs: nil, lastConnectedMs: nil, local: [:], remote: [:]))
        model.handle(CoreEvent(kind: .trustChanged, status: 1, deviceID: Self.phone, name: "Pixel 9"))
        XCTAssertTrue(model.settings.screensOff.contains(Self.phone))
        XCTAssertFalse(client.calls.contains("feature \(Self.phone) screen_draft1 true"))
    }

    private func waitUntil(_ done: () -> Bool) async {
        for _ in 0..<200 where !done() { try? await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(done())
    }
}

/// Answers requests from a script and keeps them.
final class FakeTransport: AccountTransport, @unchecked Sendable {
    private let lock = NSLock()
    private var answers: [(Int, String)]
    private var seen: [URLRequest] = []

    init(_ answers: [(Int, String)]) { self.answers = answers }

    var requests: [URLRequest] { lock.withLock { seen } }

    func send(_ request: URLRequest) async throws -> (Data, HTTPURLResponse) {
        let (status, body) = lock.withLock {
            seen.append(request)
            return answers.isEmpty ? (500, "{}") : answers.removeFirst()
        }
        return (Data(body.utf8), HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: nil, headerFields: nil)!)
    }
}

@MainActor
final class AccountServiceTests: XCTestCase {
    private let services = AccountServices(signIn: "https://sign-in.example/", box: "https://box.example")!

    private func store(_ token: String) throws -> MemorySecretStore {
        let store = MemorySecretStore()
        try store.store(AccountService.sessionKey, JSONEncoder().encode(AccountSession(refreshToken: token, idToken: nil, email: "me@example.com", method: .password)))
        return store
    }

    private func kept(_ store: MemorySecretStore) -> AccountSession? {
        (try? store.load(AccountService.sessionKey)).flatMap { try? JSONDecoder().decode(AccountSession.self, from: $0) }
    }

    /// RFC 7636, appendix B.
    func testChallenge() {
        XCTAssertEqual(SignInAttempt(verifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk", state: "s").challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM")
    }

    /// A refresh token works once: the new one is stored, and two calls at once refresh once.
    func testTheRefreshTokenIsReplacedOnce() async throws {
        let store = try store("old")
        let transport = FakeTransport([(200, #"{"access_token":"a","refresh_token":"new","expires_in":300}"#), (404, #"{"error":"no_box"}"#), (404, #"{"error":"no_box"}"#)])
        let service = AccountService(services: services, store: store, transport: transport, settle: .zero)
        async let one = service.box()
        async let two = service.box()
        let boxes = try await [one, two]
        XCTAssertEqual(boxes, [nil, nil])
        XCTAssertEqual(kept(store)?.refreshToken, "new")
        XCTAssertEqual(transport.requests.filter { $0.url?.path.hasSuffix("/token") == true }.count, 1)
        XCTAssertEqual(transport.requests.last?.value(forHTTPHeaderField: "Authorization"), "Bearer a")
    }

    func testAnEndedSignInIsForgottenAndOtherTroubleIsNot() async throws {
        var store = try store("old")
        var service = AccountService(services: services, store: store, transport: FakeTransport([(503, "{}")]), settle: .zero)
        do { _ = try await service.box(); XCTFail("no box without a token") } catch { XCTAssertEqual(error as? AccountFault, .unavailable) }
        XCTAssertNotNil(kept(store))
        store = try self.store("old")
        service = AccountService(services: services, store: store, transport: FakeTransport([(400, #"{"error":"invalid_grant"}"#)]), settle: .zero)
        do { _ = try await service.box(); XCTFail("no box without a token") } catch { XCTAssertEqual(error as? AccountFault, .signedOut) }
        XCTAssertNil(kept(store))
        XCTAssertNil(service.session)
    }

    /// The browser's answer counts only with this attempt's state, this service's name and one code.
    func testTheAnswerFromTheBrowserIsChecked() throws {
        let issuer = "https://sign-in.example/api/auth", iss = "https%3A%2F%2Fsign-in.example%2Fapi%2Fauth"
        func code(_ text: String) throws -> String { try AccountService.code(in: URL(string: text)!, state: "s", issuer: issuer) }
        XCTAssertEqual(try code("in.roundrobin.bridgey:/oauth/callback?code=c&state=s&iss=\(iss)"), "c")
        for bad in ["code=c&state=x&iss=\(iss)", "code=c&state=s&iss=https%3A%2F%2Fother.example", "code=c&state=s", "code=c&code=d&state=s&iss=\(iss)", "error=access_denied&state=s&iss=\(iss)"] {
            XCTAssertThrowsError(try code("in.roundrobin.bridgey:/oauth/callback?" + bad), bad)
        }
        XCTAssertThrowsError(try code("in.roundrobin.bridgey:/other?code=c&state=s&iss=\(iss)"))
    }

    /// The signature covers the exact bytes, so the body goes untouched.
    func testTheBoxGoesAsTheCoreSignedIt() async throws {
        let transport = FakeTransport([(200, #"{"access_token":"a","refresh_token":"b"}"#), (412, #"{"error":"changed"}"#)])
        let service = AccountService(services: services, store: try store("old"), transport: transport, settle: .zero)
        let body = #"{"previous": null,"box":"x"}"#
        let result = try await service.write(body: body, writer: "w", signature: "s")
        XCTAssertEqual(result, .changed)
        let sent = try XCTUnwrap(transport.requests.last)
        XCTAssertEqual(sent.httpBody, Data(body.utf8))
        XCTAssertEqual(sent.value(forHTTPHeaderField: "Bridgey-Writer"), "w")
        XCTAssertEqual(sent.value(forHTTPHeaderField: "Bridgey-Signature"), "s")
    }

    func testWithoutBothServicesThereIsNoAccount() {
        XCTAssertNil(AccountServices(signIn: nil, box: "https://box.example"))
        XCTAssertNil(AccountServices(signIn: "http://sign-in.example", box: "https://box.example"))
        XCTAssertEqual(services.signIn, "https://sign-in.example")
    }
}

final class AccountStorageTests: XCTestCase {
    /// The list and its box key never reach the Keychain group the extensions read, nor a file.
    func testTheListStaysOutOfTheSharedKeychain() throws {
        let shared = MemorySecretStore(), own = MemorySecretStore()
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("core-\(UUID().uuidString)", isDirectory: true)
        let store = HybridStore(keychain: shared, account: own, folder: folder)
        try store.store("account", Data("list".utf8))
        XCTAssertEqual(try store.load("account"), Data("list".utf8))
        XCTAssertEqual(try own.load("account"), Data("list".utf8))
        XCTAssertNil(try shared.load("account"))
        XCTAssertFalse(FileManager.default.fileExists(atPath: folder.path))
    }

    /// Only Tailscale's own IPv6 range on a tunnel counts: carriers and other VPNs use its IPv4 range too.
    func testTailscaleIsKnownByItsAddress() {
        let own: [UInt8] = [0xFD, 0x7A, 0x11, 0x5C, 0xA1, 0xE0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]
        XCTAssertTrue(TailscaleLink.isTailscale(interface: "utun3", address: own))
        XCTAssertFalse(TailscaleLink.isTailscale(interface: "en0", address: own))
        XCTAssertFalse(TailscaleLink.isTailscale(interface: "utun3", address: [0xFD, 0x7A, 0x11, 0x5C, 0xA1, 0xE1] + own.dropFirst(6)))
        XCTAssertFalse(TailscaleLink.isTailscale(interface: "utun3", address: [100, 64, 0, 1]))
    }
}
