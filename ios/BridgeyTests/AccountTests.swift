@testable import Bridgey
import XCTest

/// The account service as the model sees it: a script in memory.
@MainActor
final class FakeAccountService: AccountServing {
    var session: AccountSession?
    var stored: AccountBox?
    var writes: [String] = []
    var writeResults: [BoxWriteResult] = []
    var waiting: [[String: Any]] = []
    var kept: [[String: Any]] = []
    /// Everything that reached a service, in order.
    var calls: [String] = []
    var sent: [AccountCall] = []
    /// Refuses the next ones with this, by the call's name.
    var refuses: [String: AccountFault] = [:]
    let deletePage: URL? = nil

    private func sign() { session = AccountSession(refreshToken: "r", idToken: nil, email: "me@example.com", method: .password) }
    func options() async throws -> AccountOptions { AccountOptions() }
    func requestCode(email: String) async throws { calls.append("code") }
    func resetPassword(email: String) async throws {}
    func signIn(_ credential: AccountCredential) async throws { sign() }
    func signInWithGoogle() async throws { sign() }
    func signInAgain(password: String?) async throws {
        calls.append("again")
        refuses = [:]
        sign()
    }
    func signOut() async { session = nil }
    func signOutOthers() async throws {
        if let fault = refuses["others"] { throw fault }
        calls.append("others")
    }
    func deleteAccount(password: String) async throws { session = nil }
    func box() async throws -> AccountBox? { stored }
    func write(body: String, writer: String, signature: String) async throws -> BoxWriteResult {
        if let fault = refuses["write"] { throw fault }
        writes.append(body)
        calls.append("write")
        return writeResults.isEmpty ? .written(revision: "new") : writeResults.removeFirst()
    }
    func versions() async throws -> [AccountBoxVersion] { [] }
    func version(_ revision: String) async throws -> AccountBox? { nil }
    func deletedBoxes() async throws -> [[String: Any]] { kept }
    func deleteBox(_ signed: AccountCall?) async throws {
        if signed != nil, let fault = refuses["signed delete"] { throw fault }
        if signed == nil, let fault = refuses["delete"] { throw fault }
        calls.append(signed == nil ? "delete" : "signed delete")
        stored = nil
    }
    func send(_ call: AccountCall) async throws -> [String: Any] {
        if let fault = refuses[call.path] { throw fault }
        sent.append(call)
        calls.append("\(call.method) \(call.path)")
        return call.path == "/v1/approvals" ? ["approvals": waiting] : [:]
    }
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
final class FakeReminder: RecoveryReminding {
    var on = false
    func set(_ on: Bool) { self.on = on }
}

@MainActor
final class AccountModelTests: XCTestCase {
    private static let mac = FoundationI2Tests.mac
    private static let phone = FoundationI2Tests.phone
    private var client: FakeClient!
    private var service: FakeAccountService!
    private var lock: FakeLock!
    private var vault: MemorySecretStore!
    private var reminder: FakeReminder!
    private var account: AccountModel!
    private var model: AppModel!

    private func answer(_ state: String, via: [String] = ["account"], members: [[String: Any]] = [], write: Bool = false, recovery: String = "set", again: Bool = false, doubles: [[String: Any]] = []) -> [String: Any] {
        ["ok": true, "status": ["state": state, "via": via, "devices": members.count, "recovery": recovery, "unconfirmed": false, "keyMissing": false, "write": write, "startedAgain": again],
         "trust": ["members": members, "doubles": doubles, "waiting": [], "removed": []]]
    }

    private func member(_ id: String, _ entry: String, by: String? = nil, me: Bool = false) -> [String: Any] {
        var m: [String: Any] = ["deviceId": id, "entry": entry, "name": "Device \(entry)", "platform": "macos", "addedAt": 1_800_000_000_000, "self": me]
        if let by { m["addedBy"] = by }
        return m
    }

    /// `signedIn`: from the start, with a box in the account.
    private func begin(_ status: [String: Any], enabled: Bool = true, signedIn: Bool = false) {
        client = FakeClient(devices: [.init(deviceId: Self.mac, name: "MacBook Pro", platform: "macos", connected: true, pairedAtMs: nil, lastConnectedMs: nil, local: [:], remote: [:])])
        client.phoneAnswers["status"] = status
        service = FakeAccountService()
        if signedIn { self.signedIn() }
        lock = FakeLock()
        vault = MemorySecretStore()
        reminder = FakeReminder()
        client.phoneAnswers["box.call"] = ["ok": true, "writer": "w", "signature": "s"]
        client.phoneAnswers["box.write"] = ["ok": true, "write": ["body": "{}", "writer": "w", "signature": "s"]]
        account = AccountModel(enabled: enabled, service: service, vault: vault, lock: lock, reminder: reminder, tailscale: { true })
        var options = LaunchOptions()
        options.discovery = false
        options.ephemeral = true
        let fake = client!
        model = AppModel(settings: AppSettings(defaults: UserDefaults(suiteName: "bridgey.tests.\(UUID().uuidString)")!), options: options, system: FakeSystem(), activityFile: nil, account: account) { _, _ in fake }
        model.start()
    }

    /// Signed in, with a box in the account.
    private func signedIn() {
        service.session = AccountSession(refreshToken: "r", idToken: nil, email: "me@example.com", method: .password)
        service.stored = AccountBox(revision: "1", box: "B", writers: ["w"], recoveryWriter: "k")
    }

    /// What was done with the account, in order, without what it was only asked in the background.
    private var changes: [String] { service.calls.filter { !$0.hasPrefix("GET ") } }

    private func ops() -> [String] { client.phoneCommands.filter { $0.area == .account }.compactMap { $0.command["op"] as? String } }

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
        XCTAssertNotNil(account.recoveryKey)
        XCTAssertTrue(reminder.on)
        await account.sync()
        XCTAssertTrue(service.writes.isEmpty)
        await account.saved(lastFour: "0000")
        XCTAssertNotNil(account.recoveryKey, "a wrong answer keeps the key on the screen")
        client.phoneAnswers["status"] = answer("on", members: [member(client.deviceID, "a", me: true)], write: true)
        await account.saved(lastFour: "6zoa")
        XCTAssertNil(account.recoveryKey)
        XCTAssertEqual(commands("recovery.saved").count, 1)
        XCTAssertFalse(service.writes.isEmpty)
    }

    /// Ops that change who is trusted are never sent without the lock, and never when it was cancelled.
    func testNothingIsRemovedOrAddedWithoutTheLock() async {
        begin(answer("on", via: ["tailscale"], members: [member(FakeClient().deviceID, "a", me: true), member(Self.phone, "b")]))
        lock.result = .cancelled
        await account.remove(Self.phone, name: "Pixel 9")
        await account.add(model.devices[0])
        await account.newRecoveryKey(oldKey: "KEY")
        lock.result = .noPasscode
        await account.remove(Self.phone, name: "Pixel 9")
        XCTAssertNotNil(account.failure)
        XCTAssertEqual(lock.asked, 4)
        XCTAssertTrue(commands("remove").isEmpty && commands("invite.paired").isEmpty && commands("recovery.new").isEmpty)
        lock.result = .unlocked
        await account.remove(Self.phone, name: "Pixel 9")
        XCTAssertEqual(commands("remove").first?["unlocked"] as? Bool, true)
    }

    /// A request is approved with the scope chosen beside the code, once the new device has asked to join.
    func testARequestIsApprovedAfterTheCode() async {
        begin(answer("on", members: [member(FakeClient().deviceID, "a", me: true)]))
        service.session = AccountSession(refreshToken: "r", idToken: nil, email: "me@example.com", method: .password)
        service.stored = AccountBox(revision: "1", box: "b")
        service.waiting = [["id": "req", "state": "waiting", "offer": "o"]]
        client.phoneAnswers["request.read"] = ["ok": true, "link": "link", "platform": "macos"]
        client.inviteAnswers["accept"] = ["ok": true, "id": 77]
        await account.look()
        XCTAssertEqual(account.shown?.kind, .request)
        XCTAssertTrue(client.inviteCommands.isEmpty, "nothing connects before the yes")
        await account.continueRequest()
        XCTAssertTrue(service.calls.contains("POST /v1/approvals/req/answer"))
        let signed = commands("box.call").last
        XCTAssertEqual(signed?["path"] as? String, "/v1/approvals/req/answer")
        XCTAssertEqual(signed?["body"] as? String, service.sent.last?.body, "sent as it was signed")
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
        let again = AccountModel(enabled: true, service: nil, vault: vault, lock: lock, reminder: reminder)
        XCTAssertEqual(again.memory.added.map(\.entry), ["c"])
        account.closeAdded(account.memory.added[0])
        event("status")
        XCTAssertTrue(account.memory.added.isEmpty)
    }

    /// A box that is gone is never made again without asking, and a refused write is not tried again.
    func testAMissingBoxIsNotRemade() async {
        begin(answer("on", members: [member(FakeClient().deviceID, "a", me: true)], write: true))
        signedIn()
        service.writeResults = [.notAWriter]
        await account.sync()
        XCTAssertEqual(service.writes.count, 1)
        XCTAssertEqual(commands("box.read").first?["writers"] as? [String], ["w"], "the library sees who may write")
        XCTAssertEqual(commands("box.read").first?["recoveryWriter"] as? String, "k")
        service.stored = nil
        await account.sync()
        XCTAssertEqual(commands("box.none").count, 1)
        XCTAssertTrue(account.boxMissing)
        XCTAssertEqual(service.writes.count, 1)
        XCTAssertTrue(commands("box.gone").isEmpty)
        await account.makeNewCopy()
        XCTAssertEqual(commands("box.gone").count, 1)
        XCTAssertGreaterThan(service.writes.count, 1)
    }

    // MARK: The fourth version of the rules (contract A15, A16)

    private var both: [[String: Any]] { [member(FakeClient().deviceID, "a", me: true), member(Self.phone, "b"), member(Self.pc, "c", by: Self.phone)] }
    private static let pc = FoundationI2Tests.pc

    /// What a device brought is asked about, and nothing is removed before the answer. Then the box is written at once.
    func testRemoveAsksAboutTheDevicesItBrought() async {
        begin(answer("on", members: both, write: true))
        signedIn()
        client.phoneAnswers["remove"] = ["ok": false, "error": "brought", "devices": [
            ["deviceId": Self.pc, "name": "Studio PC", "platform": "windows"], ["deviceId": Self.mac, "name": "MacBook Pro", "platform": "macos", "needed": true],
        ]]
        await account.remove(Self.phone, name: "Pixel 9")
        XCTAssertNil(commands("remove").first?["keep"], "the library is asked first")
        XCTAssertEqual(account.removal?.brought.map(\.id), [Self.pc], "one this device stands on is no question")
        XCTAssertEqual(account.removal?.going, [Self.pc], "all ticked")
        XCTAssertEqual(account.sheet, .removal)
        XCTAssertNil(account.failure)
        account.removeAlso(Self.pc, false)
        client.phoneAnswers["remove"] = ["ok": true]
        let before = service.writes.count
        await account.removeWithThose()
        XCTAssertEqual(commands("remove").last?["keep"] as? [String], [Self.pc])
        XCTAssertGreaterThan(service.writes.count, before, "written at once")
        XCTAssertEqual(account.removal?.phase, .signOutOthers)
        XCTAssertEqual(lock.asked, 1, "one yes for one removal")
    }

    /// Closed, the question about what it brought is no yes.
    func testClosingTheQuestionRemovesNothing() async {
        begin(answer("on", members: both))
        client.phoneAnswers["remove"] = ["ok": false, "error": "brought", "devices": [["deviceId": Self.pc, "name": "Studio PC", "platform": "windows"]]]
        await account.remove(Self.phone, name: "Pixel 9")
        account.closeSheet()
        XCTAssertNil(account.removal)
        XCTAssertEqual(commands("remove").count, 1)
        XCTAssertTrue(commands("remove").allSatisfy { $0["keep"] == nil })
    }

    /// Signing out the others needs a fresh sign-in, and goes on by itself after it.
    func testSigningOutTheOthersAsksForTheSignInAgain() async {
        begin(answer("on", members: both))
        signedIn()
        await account.remove(Self.phone, name: "Pixel 9")
        service.refuses["others"] = .signInAgain
        await account.signOutOthers()
        XCTAssertEqual(account.sheet, .signInAgain)
        XCTAssertFalse(service.calls.contains("others"))
        await account.signInAgain(password: "secret")
        XCTAssertEqual(changes.suffix(2), ["again", "others"])
        XCTAssertNil(account.sheet)
    }

    /// Bridgey was closed on the key: it comes first, behind the lock, and no device is added before it is saved.
    func testAnUnsavedKeyComesFirstAndHoldsUpEveryNewDevice() async {
        begin(answer("on", members: [member(FakeClient().deviceID, "a", me: true)], recovery: "unsaved"))
        XCTAssertTrue(account.status.mustSaveKey)
        XCTAssertTrue(reminder.on)
        await account.add(model.devices[0])
        XCTAssertTrue(commands("invite.paired").isEmpty)
        event("join_request", device: Self.mac)
        await account.approve()
        XCTAssertTrue(commands("approve").isEmpty)
        client.phoneAnswers["recovery.show"] = ["ok": true, "recoveryKey": "7K2M-Q9XR-4TBV-H3WN-8PDC-J5FY-6Z0A"]
        lock.result = .cancelled
        await account.showKey()
        XCTAssertNil(account.recoveryKey)
        lock.result = .unlocked
        await account.showKey()
        XCTAssertNotNil(account.recoveryKey)
        client.phoneAnswers["status"] = answer("on", members: [member(client.deviceID, "a", me: true)])
        await account.saved(lastFour: "6Z0A")
        XCTAssertFalse(reminder.on)
        await account.approve()
        XCTAssertEqual(commands("approve").count, 1)
    }

    /// With the present key the list goes on; the library alone decides whether it is the right one.
    func testANewKeyWithThePresentOne() async {
        begin(answer("on", members: both))
        client.phoneAnswers["recovery.new"] = ["ok": false, "error": "wrong_key"]
        await account.newRecoveryKey(oldKey: "KEY")
        XCTAssertNotNil(account.failure)
        XCTAssertNil(account.recoveryKey)
        XCTAssertEqual(commands("recovery.new").first?["oldKey"] as? String, "KEY")
        XCTAssertTrue(commands("box.call").isEmpty, "the box stays")
    }

    /// Without it: the old list signs its box away first, and that is sent only once the new key is saved.
    func testALostKeyStartsTheListAgainInTheRightOrder() async {
        begin(answer("on", members: both), signedIn: true)
        client.phoneAnswers["recovery.new"] = ["ok": true, "recoveryKey": "7K2M-Q9XR-4TBV-H3WN-8PDC-J5FY-6Z0A", "asked": [Self.phone]]
        client.phoneAnswers["status"] = answer("on", members: [member(client.deviceID, "z", me: true)], write: true, recovery: "unsaved", again: true)
        await account.newRecoveryKey(oldKey: nil)
        XCTAssertEqual(ops().filter { ["box.call", "recovery.new"].contains($0) }, ["box.call", "recovery.new"])
        XCTAssertEqual(commands("box.call").first?["body"] as? String, #"{"revision":"1"}"#)
        await account.sync()
        XCTAssertFalse(service.calls.contains("signed delete"), "nothing is lost by stopping here")
        XCTAssertTrue(service.writes.isEmpty)
        client.phoneAnswers["status"] = answer("on", members: [member(client.deviceID, "z", me: true)], write: true, again: true)
        await account.saved(lastFour: "6Z0A")
        XCTAssertEqual(changes.prefix(2), ["signed delete", "write"])
    }

    /// Left before the new copy was written: the library knows the one of the list before, and it goes only on a yes.
    func testTheEarlierCopyIsReplacedOnlyOnAYes() async {
        begin(answer("on", members: [member(FakeClient().deviceID, "a", me: true)], write: true, again: true))
        signedIn()
        client.phoneAnswers["box.read"] = ["ok": true, "earlier": true, "call": ["method": "DELETE", "path": "/v1/account", "body": #"{"revision":"1"}"#, "writer": "w", "signature": "s"]]
        await account.sync()
        XCTAssertNotNil(account.earlier)
        XCTAssertNil(account.deleted)
        XCTAssertTrue(service.writes.isEmpty && !service.calls.contains("signed delete"))
        // The service no longer takes that signature: a fresh sign-in does the same.
        service.refuses = ["signed delete": .notListed, "delete": .signInAgain]
        await account.replaceEarlier()
        XCTAssertEqual(account.sheet, .signInAgain)
        XCTAssertTrue(service.writes.isEmpty)
        await account.signInAgain(password: "secret")
        XCTAssertEqual(Array(service.calls.filter { ["again", "delete", "signed delete", "write"].contains($0) }.prefix(3)), ["again", "delete", "write"])
        XCTAssertNil(account.earlier)
    }

    // MARK: After the second look (contract A17)

    /// A second device under one ID is shown, never listed, and Remove names it by its entry. The real one is not touched.
    func testASecondDeviceUnderOneIDIsNotTrusted() async {
        var claim = member(Self.phone, "x", by: Self.mac)
        (claim["name"], claim["addedByName"]) = ("Study Mac", "Phone")
        begin(answer("on", via: ["tailscale"], members: both, doubles: [claim]))
        XCTAssertEqual(account.members.map(\.entry), ["a", "b", "c"])
        XCTAssertEqual(account.openClaims.map(\.claim), ["A second Study Mac, added by Phone. Not trusted."])
        account.closeClaim(account.doubles[0])
        event("same_id", #"{"entry":"x"}"#, device: Self.phone)
        XCTAssertTrue(account.openClaims.isEmpty, "said once")
        XCTAssertEqual(account.doubles.count, 1, "and it stays in the list")
        await account.remove(Self.phone, entry: "x", name: "Study Mac")
        XCTAssertEqual(commands("remove").first?["entry"] as? String, "x")
        XCTAssertNil(commands("remove").first?["deviceId"])
        event("join_request", device: Self.phone)
        XCTAssertEqual(account.shown?.kind, .join, "the real one may still ask")
    }

    /// Two that claim one ID: at most one comes along to a list started again.
    func testOnlyOneOfTwoThatClaimAnIDComesAlong() async {
        begin(answer("on", members: both))
        signedIn()
        let twins: [[String: Any]] = ["m1", "m2"].map { ["deviceId": Self.phone, "entry": $0, "name": "Study Mac", "same": true] }
        client.phoneAnswers["restore"] = ["ok": true, "devices": [twins[0]], "removed": [twins[1]], "doubles": [["deviceId": Self.pc, "entry": "d", "name": "Studio PC"]]]
        await account.openWithKey("KEY", clean: true)
        guard case let .restore(found) = account.step else { return XCTFail("nothing to start from") }
        XCTAssertEqual(found.doubles.map(\.entry), ["d"])
        account.keep(found.devices[0], true)
        account.keep(found.removed[0], true)
        guard case let .restore(chosen) = account.step else { return XCTFail("still choosing") }
        XCTAssertEqual(chosen.keep, ["m2"])
    }

    /// What a device that left had added stays until the person says otherwise, also after Bridgey was closed.
    func testADeviceThatLeftIsAskedAbout() {
        begin(answer("on", members: both))
        event("removed", "{\"name\":\"Phone\",\"entry\":\"p\",\"left\":true,\"brought\":[{\"deviceId\":\"\(Self.pc)\",\"name\":\"Tablet\"},{\"deviceId\":\"gone\",\"name\":\"Old\"}]}", device: Self.mac)
        XCTAssertEqual(account.memory.left.first?.brought.map(\.name), ["Tablet"], "only those still there")
        let again = AccountModel(enabled: true, service: nil, vault: vault, lock: lock, reminder: reminder)
        XCTAssertEqual(again.memory.left.count, 1)
        account.keepBrought(Self.pc)
        XCTAssertTrue(account.memory.left.isEmpty)
        XCTAssertTrue(commands("remove").isEmpty)
    }

    /// A stolen device can ask "Join?" so that the deleted copy is not noticed. Both are shown.
    func testAJoinQuestionDoesNotHideTheDeletedCopy() async {
        begin(answer("on", members: both))
        signedIn()
        client.phoneAnswers["box.read"] = ["ok": false, "error": "other_list"]
        client.phoneAnswers["box.deleted"] = ["ok": true, "found": deletedBox, "asked": ["deviceId": Self.mac, "name": "Study Mac"]]
        await account.sync()
        XCTAssertEqual(account.asks.map(\.kind), [.again])
        XCTAssertNotNil(account.deleted)
        account.open(account.asks[0])
        account.openDeleted()
        XCTAssertEqual(account.sheet, .deleted)
        account.closeSheet()
        XCTAssertEqual(account.sheet, .ask(account.asks[0]), "back to the question")
    }

    /// One yes from the lock is for one Remove, not for the next device.
    func testTheLockIsAskedForEachRemove() async {
        begin(answer("on", via: ["tailscale"], members: both))
        client.phoneAnswers["remove"] = ["ok": false, "error": "brought", "devices": [["deviceId": Self.pc, "name": "Studio PC"]]]
        await account.remove(Self.phone, name: "Pixel 9")
        client.phoneAnswers["remove"] = ["ok": true]
        await account.removeWithThose()
        XCTAssertEqual(lock.asked, 1)
        await account.remove(Self.pc, name: "Studio PC")
        XCTAssertEqual(lock.asked, 2)
    }

    /// Another device started the list again: never put in front of anybody, and closing it is no answer.
    func testAListStartedAgainIsAnsweredOnPurpose() async {
        begin(answer("on", members: both))
        event("invited", #"{"name":"Study Mac","again":true}"#, device: Self.mac)
        XCTAssertNil(account.shown)
        XCTAssertEqual(account.asks.map(\.kind), [.again])
        account.open(account.asks[0])
        account.closeSheet()
        XCTAssertTrue(commands("invite.answer").isEmpty)
        XCTAssertEqual(account.asks.count, 1, "it can still be answered")
        account.open(account.asks[0])
        client.phoneAnswers["status"] = answer("joining")
        await account.approve()
        XCTAssertEqual(commands("invite.answer").first?["yes"] as? Bool, true)
        XCTAssertEqual(account.approval.phase, .adding)
    }

    /// Not me on the other device, or nobody at all: this one stops waiting and says so.
    func testARefusedOrForgottenJoinIsSaid() async {
        for (what, said) in [("declined", "didn’t add this"), ("expired", "No device answered")] {
            begin(answer("off", via: []))
            client.phoneAnswers["status"] = answer("joining", via: ["tailscale"])
            await account.startJoining(.tailscale)
            XCTAssertEqual(account.step, .join)
            client.phoneAnswers["status"] = answer("off", via: [])
            event("status")
            event(what)
            XCTAssertEqual(account.step, .overview)
            XCTAssertTrue(account.failure?.contains(said) == true)
        }
    }

    /// Shown until it is read, also after Bridgey was closed.
    func testANewRecoveryKeyElsewhereIsShownOnce() {
        begin(answer("on", members: both))
        event("restarted", "{\"by\":\"\(Self.phone)\"}")
        XCTAssertEqual(account.memory.restartedBy, "Device b")
        account.closeRestarted()
        event("status")
        XCTAssertNil(account.memory.restartedBy)
    }

    /// Who comes along to a clean list is chosen: nobody by default, also not one that was taken off.
    func testStartingAgainTakesOnlyTheChosenDevices() async {
        begin(answer("on", members: both))
        signedIn()
        client.phoneAnswers["restore"] = ["ok": true, "devices": [["deviceId": Self.phone, "entry": "p1", "name": "Pixel 9"]],
                                          "removed": [["deviceId": Self.pc, "entry": "s1", "name": "Studio PC"]], "recoveryKey": "NEW", "write": ["body": "{}", "writer": "w", "signature": "s"]]
        await account.openWithKey("KEY", clean: true)
        guard case let .restore(found) = account.step else { return XCTFail("nothing to start from") }
        XCTAssertEqual(found.devices.map(\.id), [Self.phone])
        XCTAssertEqual(found.removed.map(\.id), [Self.pc])
        XCTAssertTrue(found.keep.isEmpty)
        account.keep(found.removed[0], true)
        client.phoneAnswers["status"] = answer("on", members: both, recovery: "unsaved")
        await account.restore()
        XCTAssertEqual(commands("restore").last?["keep"] as? [String], ["s1"], "by membership, not by device")
        XCTAssertEqual(commands("restore").last?["revision"] as? String, "1")
        XCTAssertEqual(account.recoveryKey, "NEW")
    }

    private var deletedBox: [String: Any] {
        ["revision": "old", "deletedAt": 1_798_934_400_000, "devices": ["Study Mac"],
         "call": ["method": "POST", "path": "/v1/box/deleted/old/restore", "body": "", "writer": "w", "signature": "s"]]
    }

    /// Somebody deleted the box and made their own: ours is looked for, asked about, and put back only on a yes.
    func testADeletedBoxIsPutBackOnlyOnAYes() async {
        begin(answer("on", members: both, write: true))
        signedIn()
        client.phoneAnswers["box.read"] = ["ok": false, "error": "other_list"]
        client.phoneAnswers["box.deleted"] = ["ok": true, "found": deletedBox]
        await account.sync()
        XCTAssertEqual(account.deleted?.devices, ["Study Mac"])
        XCTAssertNil(account.sheet, "the person opens it")
        XCTAssertTrue(service.writes.isEmpty, "nothing goes into somebody else's box")
        account.openDeleted()
        account.closeSheet()
        XCTAssertFalse(service.calls.contains { $0.contains("restore") })
        account.openDeleted()
        client.phoneAnswers["box.read"] = ["ok": true]
        service.refuses["/v1/box/deleted/old/restore"] = .signInAgain
        await account.putBack()
        XCTAssertEqual(account.sheet, .signInAgain)
        await account.signInAgain(password: "secret")
        XCTAssertEqual(service.sent.last(where: { $0.method == "POST" })?.path, "/v1/box/deleted/old/restore")
        XCTAssertNil(account.deleted)
    }

    func testNoToADeletedBoxIsRemembered() async {
        begin(answer("on", members: both))
        signedIn()
        service.stored = nil
        client.phoneAnswers["box.none"] = ["ok": true, "lost": true]
        client.phoneAnswers["box.deleted"] = ["ok": true, "found": deletedBox]
        await account.sync()
        account.openDeleted()
        await account.leaveDeleted()
        XCTAssertEqual(commands("box.deleted").last?["no"] as? String, "old")
        XCTAssertTrue(account.boxMissing, "a new one is offered, not made")
        XCTAssertTrue(service.writes.isEmpty)
    }

    /// Signing out ends the sign-in alone: the list is not touched.
    func testSigningOutKeepsTheList() async {
        begin(answer("on", members: both))
        signedIn()
        await account.sync()
        await account.signOut()
        XCTAssertNil(account.session)
        XCTAssertEqual(account.members.count, 3)
        XCTAssertTrue(commands("leave").isEmpty && commands("remove").isEmpty)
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

/// A browser that signs in at once.
@MainActor
final class FakeWeb: WebSignIn {
    func open(_ url: URL, scheme: String) async throws -> URL {
        let state = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems?.first { $0.name == "state" }?.value ?? ""
        return URL(string: "\(AccountService.redirect)?code=c&state=\(state)&iss=https%3A%2F%2Fsign-in.example%2Fapi%2Fauth")!
    }
}

/// Holds the answer to a refresh back until it is told to let go.
final class SlowRefresh: AccountTransport, @unchecked Sendable {
    private let lock = NSLock()
    private let idToken: String
    private var held: CheckedContinuation<Void, Never>?
    private var last: String?

    init(idToken: String) { self.idToken = idToken }

    var refreshing: Bool { lock.withLock { held != nil } }
    var token: String? { lock.withLock { last } }

    func finish() { lock.withLock { held }?.resume() }

    func send(_ request: URLRequest) async throws -> (Data, HTTPURLResponse) {
        let body = String(decoding: request.httpBody ?? Data(), as: UTF8.self)
        var (status, answer) = (200, "{}")
        if body.contains("grant_type=refresh_token") {
            await withCheckedContinuation { c in lock.withLock { held = c } }
            answer = #"{"access_token":"late-access","refresh_token":"late"}"#
        } else if body.contains("grant_type=authorization_code") {
            answer = "{\"access_token\":\"fresh-access\",\"refresh_token\":\"fresh\",\"id_token\":\"\(idToken)\"}"
        } else if request.url?.path == "/v1/box" {
            lock.withLock { last = request.value(forHTTPHeaderField: "Authorization") }
            (status, answer) = (404, #"{"error":"no_box"}"#)
        }
        return (Data(answer.utf8), HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: nil, headerFields: nil)!)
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

    private func idToken(_ subject: String) -> String { "h." + Data("{\"sub\":\"\(subject)\",\"email\":\"me@example.com\"}".utf8).base64URL + ".s" }

    /// Once more for the same account only: the new tokens are saved, then the older sign-in ends.
    func testSigningInAgainEndsTheOlderSignIn() async throws {
        let store = MemorySecretStore()
        try store.store(AccountService.sessionKey, JSONEncoder().encode(AccountSession(refreshToken: "old", idToken: idToken("me"), email: "me@example.com", method: .google)))
        let web = FakeWeb()
        for (subject, ends, stays) in [("you", "new", "old"), ("me", "old", "new")] {
            let transport = FakeTransport([(200, "{\"access_token\":\"a\",\"refresh_token\":\"new\",\"id_token\":\"\(idToken(subject))\"}"), (200, "{}")])
            let service = AccountService(services: services, store: store, transport: transport, web: web, settle: .zero)
            do { try await service.signInAgain(password: nil) } catch { XCTAssertEqual(error as? AccountFault, .otherAccount) }
            XCTAssertEqual(kept(store)?.refreshToken, stays)
            let last = try XCTUnwrap(transport.requests.last)
            XCTAssertEqual(last.url?.path, "/api/auth/oauth2/revoke")
            XCTAssertTrue(String(decoding: last.httpBody ?? Data(), as: UTF8.self).contains("token=\(ends)"))
        }
    }

    /// An answer that comes after the person signed in again belongs to a sign-in that is over, and is not saved.
    func testALateRefreshIsDropped() async throws {
        let store = MemorySecretStore()
        try store.store(AccountService.sessionKey, JSONEncoder().encode(AccountSession(refreshToken: "old", idToken: idToken("me"), email: "me@example.com", method: .google)))
        let transport = SlowRefresh(idToken: idToken("me"))
        let service = AccountService(services: services, store: store, transport: transport, web: FakeWeb(), settle: .zero)
        async let box = service.box()
        while !transport.refreshing { await Task.yield() }
        try await service.signInAgain(password: nil)
        transport.finish()
        _ = try await box
        XCTAssertEqual(kept(store)?.refreshToken, "fresh")
        XCTAssertEqual(transport.token, "Bearer fresh-access")
    }

    /// A call for listed devices goes as it was signed; what the services ask for has its own faults.
    func testSignedCallsAndTheirRefusals() async throws {
        let transport = FakeTransport([(200, #"{"access_token":"a","refresh_token":"b"}"#), (403, #"{"error":"sign_in_again"}"#), (403, #"{"error":"not_a_writer"}"#),
                                       (412, #"{"error":"changed"}"#), (403, #"{"error":"access_denied","code":"SIGN_IN_AGAIN"}"#)])
        let service = AccountService(services: services, store: try store("old"), transport: transport, settle: .zero)
        let call = AccountCall(method: "DELETE", path: "/v1/account", body: #"{"revision":"1"}"#, writer: "w", signature: "s")
        for expected in [AccountFault.signInAgain, .notListed, .changed] {
            do { try await service.send(call); XCTFail("refused") } catch { XCTAssertEqual(error as? AccountFault, expected) }
        }
        let sent = try XCTUnwrap(transport.requests.last)
        XCTAssertEqual(sent.url?.absoluteString, "https://box.example/v1/account")
        XCTAssertEqual(sent.httpBody, Data(call.body.utf8))
        XCTAssertEqual(sent.value(forHTTPHeaderField: "Bridgey-Signature"), "s")
        do { try await service.signOutOthers(); XCTFail("refused") } catch { XCTAssertEqual(error as? AccountFault, .signInAgain) }
        let body = try XCTUnwrap(JSONSerialization.jsonObject(with: transport.requests.last?.httpBody ?? Data()) as? [String: Any])
        XCTAssertEqual(body["keep_this"] as? Bool, true)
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
