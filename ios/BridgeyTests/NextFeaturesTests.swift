@testable import Bridgey
import XCTest

/// Clipboard and notification history, files that wait, a computer's player and calls.
@MainActor
final class HistoryTests: XCTestCase {
    private var settings: AppSettings!

    override func setUp() async throws { settings = AppSettings(defaults: UserDefaults(suiteName: "bridgey.tests.\(UUID().uuidString)")!) }

    private func clips() -> ClipboardHistoryModel { ClipboardHistoryModel(settings: settings, file: HistoryFile(url: nil)) }

    func testNothingIsKeptUntilTurnedOn() {
        let history = clips()
        history.record("hello", deviceName: "Mac", received: true)
        XCTAssertTrue(history.clips.isEmpty)
        settings.clipboardHistory = true
        history.record("hello", deviceName: "Mac", received: true)
        history.record("482913", deviceName: "Mac", received: true)
        XCTAssertEqual(history.clips.map(\.text), ["hello"], "a one-time code is never kept")
    }

    func testAWeekPinsAndTheSameTextAgain() {
        settings.clipboardHistory = true
        let history = clips(), old = Date().addingTimeInterval(-HistoryRules.lifetime - 1)
        history.record("old", deviceName: "Mac", received: true, at: old)
        XCTAssertEqual(history.clips.count, 1, "kept at the time")
        history.togglePin(history.clips[0])
        history.record("new", deviceName: "Mac", received: false)
        history.record("newer", deviceName: "Mac", received: false)
        XCTAssertEqual(history.matching("").map(\.text), ["old", "newer", "new"], "pinned first, and it outlives a week")
        history.record("new", deviceName: "Mac", received: true)
        XCTAssertEqual(history.clips.filter { $0.text == "new" }.count, 1)
        history.togglePin(history.matching("")[0])
        history.prune()
        XCTAssertFalse(history.clips.contains { $0.text == "old" })
        XCTAssertEqual(history.matching("NEWER").map(\.text), ["newer"])
    }

    func testAlertsAreKeptWithoutCodesOrCalls() {
        settings.alertHistory = true
        let history = AlertHistoryModel(settings: settings, file: HistoryFile(url: nil))
        var alert = PhoneAlert(deviceID: "p", notificationID: "1", deviceName: "Pixel 9")
        alert.title = "Anna"
        alert.text = "Late"
        history.record(alert)
        alert.text = "Later"
        history.record(alert)
        XCTAssertEqual(history.entries.map(\.text), ["Later"], "the same alert changed")
        var code = PhoneAlert(deviceID: "p", notificationID: "2", deviceName: "Pixel 9")
        code.title = "Bank"
        code.code = FoundCode(code: "482913", service: "Bank")
        history.record(code)
        var call = PhoneAlert(deviceID: "p", notificationID: "3", deviceName: "Pixel 9")
        call.title = "Anna"
        call.callType = "incoming"
        history.record(call)
        XCTAssertEqual(history.entries.count, 1)
        XCTAssertEqual(history.days(matching: "anna").count, 1)
        XCTAssertTrue(history.days(matching: "nobody").isEmpty)
    }
}

@MainActor
final class SendingTests: XCTestCase {
    private static let mac = FoundationI2Tests.mac
    private var client: FakeClient!
    private var model: AppModel!
    private var file: URL!

    override func setUp() async throws {
        let on = ["clipboard": true, "files": true]
        client = FakeClient(devices: [.init(deviceId: Self.mac, name: "MacBook Pro", platform: "macos", connected: true, pairedAtMs: nil, lastConnectedMs: nil, local: on, remote: on)])
        var options = LaunchOptions()
        options.discovery = false
        options.ephemeral = true
        let fake = client!
        model = AppModel(settings: AppSettings(defaults: UserDefaults(suiteName: "bridgey.tests.\(UUID().uuidString)")!), options: options, system: FakeSystem(), activityFile: nil) { _, _ in fake }
        model.start()
        file = FileManager.default.temporaryDirectory.appendingPathComponent("wait-\(UUID().uuidString).txt")
        try Data("hello".utf8).write(to: file)
    }

    override func tearDown() async throws {
        model.waiting.forEach(model.cancelWaiting)
        try? FileManager.default.removeItem(at: file)
    }

    private var mac: DeviceItem { model.devices[0] }

    func testAFileWaitsForADeviceThatIsAwayAndGoesWhenItIsBack() {
        model.handle(CoreEvent(kind: .disconnected, deviceID: Self.mac))
        model.sendFiles([file], to: mac)
        XCTAssertEqual(model.waiting.first?.items.map(\.value), [file.lastPathComponent])
        XCTAssertFalse(client.calls.contains { $0.hasPrefix("file") })
        let map = #"{"clipboard":true,"files":true}"#
        model.handle(CoreEvent(kind: .connected, deviceID: Self.mac, name: "MacBook Pro"))
        model.handle(CoreEvent(kind: .features, deviceID: Self.mac, text: map, extra: map))
        XCTAssertTrue(client.calls.contains("file \(Self.mac) \(file.lastPathComponent)"))
        XCTAssertTrue(model.waiting.isEmpty)
    }

    /// One list only: the client goes on with folders, and this app sends its single files again.
    func testTheClientLeavesFilesToTheAppAndAFolderFromBeforeComesBack() throws {
        XCTAssertTrue(client.calls.contains("resumeFoldersOnly"))
        let paused = #"{"uploadId":"u1","state":"paused","rootName":"Trip","files":3,"filesDone":1,"bytes":5,"total":10,"destination":null}"#
        model.handle(CoreEvent(kind: .phoneFiles, deviceID: Self.mac, name: "upload", text: paused))
        XCTAssertEqual(model.folders.map(\.name), ["Trip"])
        XCTAssertTrue(try XCTUnwrap(model.folders.first).paused)
        model.handle(CoreEvent(kind: .phoneFiles, deviceID: Self.mac, name: "upload", text: paused.replacingOccurrences(of: "paused", with: "sending")))
        XCTAssertFalse(try XCTUnwrap(model.folders.first).paused)
    }

    func testAnInterruptedFileWaitsAndARefusedOneCanBeSentAgain() throws {
        model.sendFiles([file], to: mac)
        var transfer = try XCTUnwrap(model.transfers.first)
        model.handle(CoreEvent(kind: .fileFailed, status: 0, id: transfer.id, deviceID: Self.mac, text: "interrupted"))
        XCTAssertEqual(model.waiting.count, 1)
        XCTAssertTrue(model.activity.isEmpty, "it has not failed")
        model.cancelWaiting(model.waiting[0])
        model.sendFiles([file], to: mac)
        transfer = try XCTUnwrap(model.transfers.first)
        model.handle(CoreEvent(kind: .fileFailed, status: 0, id: transfer.id, deviceID: Self.mac, text: "rejected"))
        XCTAssertTrue(model.waiting.isEmpty)
        let row = try XCTUnwrap(model.activity.first)
        XCTAssertTrue(model.canRetry(row))
        model.retry(row)
        XCTAssertEqual(model.transfers.count, 1)
        XCTAssertEqual(model.activity.map(\.outcome), [.sending])
    }

    /// The bug: Try again as the device went away deleted the only copy, and the row with it.
    func testTryAgainKeepsTheFileWhenNothingWasSent() throws {
        model.sendFiles([file], to: mac)
        let transfer = try XCTUnwrap(model.transfers.first)
        model.handle(CoreEvent(kind: .fileFailed, status: 0, id: transfer.id, deviceID: Self.mac, text: "rejected"))
        let row = try XCTUnwrap(model.activity.first)
        client.failNext = CoreError(code: CoreError.notConnected)
        model.retry(row)
        XCTAssertTrue(model.transfers.isEmpty)
        XCTAssertEqual(model.activity, [row])
        XCTAssertTrue(model.canRetry(row))
        model.retry(row)
        XCTAssertEqual(model.transfers.map(\.name), [file.lastPathComponent])
        XCTAssertEqual(model.activity.map(\.outcome), [.sending])
    }

    func testFilesSentTogetherShareACount() throws {
        let other = file.deletingLastPathComponent().appendingPathComponent("other-\(UUID().uuidString).txt")
        try Data("x".utf8).write(to: other)
        defer { try? FileManager.default.removeItem(at: other) }
        model.sendFiles([file, other], to: mac)
        let batch = try XCTUnwrap(model.transfers.first?.batch)
        XCTAssertEqual(model.batches[batch], SendBatch(deviceName: "MacBook Pro", total: 2))
        for (n, transfer) in model.transfers.enumerated() {
            model.handle(CoreEvent(kind: .fileDone, status: 0, id: transfer.id, deviceID: Self.mac))
            XCTAssertEqual(model.batches[batch]?.finished, n == 0 ? 1 : nil)
        }
    }

    func testDeletingARowCanBeUndone() throws {
        model.handle(CoreEvent(kind: .clipboard, deviceID: Self.mac, text: "keep me"))
        model.remove(try XCTUnwrap(model.activity.first))
        XCTAssertTrue(model.activity.isEmpty)
        try XCTUnwrap(model.undo)()
        XCTAssertEqual(model.activity.map(\.value), ["keep me"])
        model.notice = "Something else"
        XCTAssertNil(model.undo)
    }

    func testAPlayerIsShownAndACommandShowsAtOnce() {
        let state = #"{"player":"Music","title":"Song","artist":"Band","playing":true,"position":10,"duration":200,"volume":40,"detail":"","controls":["toggle","seek"]}"#
        model.handle(CoreEvent(kind: .media, deviceID: Self.mac, name: "state", text: state))
        XCTAssertEqual(model.media.source, Self.mac)
        model.media.send("toggle", to: Self.mac)
        XCTAssertEqual(model.media.players[Self.mac]?.playing, false)
        XCTAssertEqual(client.phoneCommands.last?.command["action"] as? String, "toggle")
        model.handle(CoreEvent(kind: .media, deviceID: Self.mac, name: "state", text: #"{"player":"Off","detail":"","playing":false}"#))
        XCTAssertNil(model.media.source)
    }

    func testCallsAskWhichSimAndReadThePhonesRows() {
        client.phoneAnswers["rows"] = ["rows": [["rowId": "r:1", "kind": "recent", "address": "", "type": "missed", "date": 1_793_091_000_000]]]
        client.phoneAnswers["call"] = ["ok": false, "error": "choose_sim", "sims": [["subId": 2, "label": "Work"]]]
        model.calls.show(Self.mac)
        XCTAssertEqual(model.calls.rows.first?.name, "Private number")
        XCTAssertTrue(model.calls.rows.first?.numbers.isEmpty == true, "nothing to call back")
        model.calls.call("+44 7700 900123")
        XCTAssertEqual(model.calls.choosingSim?.sims, [.init(id: 2, label: "Work")])
        model.calls.call("+44 7700 900123", sim: 2)
        XCTAssertEqual(client.phoneCommands.last?.command["subId"] as? Int64, 2)
    }
}
