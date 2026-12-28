import AppKit
import UserNotifications
import XCTest
@testable import BridgeyMac

/// Replies that did not go, Bridgey's own notices, failed sends and the alerts window's list.
final class NoticesAndAlertsTests: XCTestCase {
    private func alert(_ id: String, app: String = "WhatsApp", title: String = "Asha", text: String = "Hello", at seconds: TimeInterval) -> NotificationHistoryItem {
        NotificationHistoryItem(id: id, packageName: "app.\(app.lowercased())", applicationName: app, title: title, text: text,
                                receivedAt: Date(timeIntervalSince1970: seconds), deviceID: "phone")
    }

    private func reply(_ text: String, device: String = "phone", reason: UnsentReply.Reason = .away) -> UnsentReply {
        UnsentReply(text: text, appName: "WhatsApp", packageName: "com.whatsapp", deviceID: device, deviceName: "OnePlus 11", reason: reason)
    }

    // MARK: Unsent replies

    /// The bug: a reply typed while the phone was away vanished. Its notice carries the whole text, for the click and Copy.
    func testAnUnsentReplyKeepsItsTextThroughTheNotification() {
        var unsent = reply("On my way, 10 minutes")
        unsent.sms = true
        unsent.threadID = 7
        unsent.detail = "The phone has no mobile signal."
        var info: [AnyHashable: Any] = unsent.userInfo
        info[BridgeyNotice.userInfoKey] = BridgeyNotice.reply
        XCTAssertEqual(BridgeyNotice.route(actionIdentifier: UNNotificationDefaultActionIdentifier, userInfo: info), .openReply(unsent))
        XCTAssertEqual(BridgeyNotice.route(actionIdentifier: BridgeyNotice.copyActionIdentifier, userInfo: info), .copyReply(unsent))
        XCTAssertEqual(BridgeyNotice.route(actionIdentifier: UNNotificationDismissActionIdentifier, userInfo: info), .dismissed)
        XCTAssertNil(BridgeyNotice.route(actionIdentifier: UNNotificationDefaultActionIdentifier, userInfo: ["androidPackage": "com.whatsapp"]))
    }

    func testWhyAReplyDidNotGo() {
        XCTAssertEqual(UnsentReply.reason(connected: false, length: 5_000), .away)
        XCTAssertEqual(UnsentReply.reason(connected: true, length: 4_097), .tooLong)
        XCTAssertEqual(UnsentReply.reason(connected: true, length: 10), .failed)
    }

    /// The answer to the ping sent behind a reply proves the reply arrived; a session that ends first does not.
    func testOnlyRepliesThePhoneDidNotAnswerAfterAreLost() {
        var receipts = ReplyReceipts()
        receipts.sent(reply("one"), ping: "p1")
        receipts.sent(reply("two"), ping: "p2")
        receipts.sent(reply("other phone", device: "tablet"), ping: "p3")
        receipts.answered(ping: "p1")
        receipts.answered(ping: nil)
        XCTAssertEqual(receipts.lost(deviceID: "phone").map(\.text), ["two"])
        XCTAssertEqual(receipts.lost(deviceID: "phone"), [])
        XCTAssertEqual(receipts.lost(deviceID: "tablet").map(\.text), ["other phone"])
    }

    // MARK: Pairing

    func testPairingAsksForAttentionUntilItIsAnsweredHere() {
        let request = PairingRequest(deviceID: "a", peerName: "OnePlus 11", oldVersion: false)
        var prompt = PairingPrompt(peerName: "OnePlus 11", code: "482913", token: "t")
        XCTAssertNil(PairingAttention.ask(request: nil, flow: .connecting("OnePlus 11")))
        XCTAssertEqual(PairingAttention.ask(request: request, flow: .idle), .request(deviceID: "a", name: "OnePlus 11", oldVersion: false))
        XCTAssertEqual(PairingAttention.ask(request: request, flow: .verification(prompt)), .code(token: "t", name: "OnePlus 11"))
        prompt.localConfirmed = true
        XCTAssertNil(PairingAttention.ask(request: nil, flow: .verification(prompt)))
    }

    // MARK: Failed sends

    func testOnlyASendThatFailedIsReported() {
        func row(_ status: String, active: Bool = false, retryable: Bool = true, incoming: Bool = false, folder: FolderRowSummary? = nil) -> FileTransferRow {
            FileTransferRow(id: "1", name: "a.pdf", status: status, active: active, retryable: retryable, folder: folder, incoming: incoming)
        }
        XCTAssertTrue(SendFailures.isFailedSend(row("File transfer failed")))
        XCTAssertFalse(SendFailures.isFailedSend(row("Transfer cancelled")), "cancelled here")
        XCTAssertFalse(SendFailures.isFailedSend(row("a.pdf saved on Work Mac", retryable: false)))
        XCTAssertFalse(SendFailures.isFailedSend(row("Sending a.pdf", active: true)))
        XCTAssertFalse(SendFailures.isFailedSend(row("File transfer failed", incoming: true)))
        XCTAssertTrue(SendFailures.isFailedSend(row("", folder: FolderRowSummary(phoneName: "P", displayName: "Trip", state: .incomplete))))
        XCTAssertFalse(SendFailures.isFailedSend(row("", folder: FolderRowSummary(phoneName: "P", displayName: "Trip", state: .interrupted))))
        XCTAssertEqual(SendFailures.body(["a", "b", "c", "d"]), "a, b, c and 1 more")
    }

    // MARK: The alerts window

    func testABannerIsReadBackWhole() throws {
        let content = UNMutableNotificationContent()
        content.title = "WhatsApp"
        content.subtitle = "Asha"
        content.body = String(repeating: "long ", count: 400)
        content.userInfo = ["androidPackage": "com.whatsapp", "androidApplication": "WhatsApp", "androidNotificationId": "n", "androidDeviceId": "phone"]
        let item = try XCTUnwrap(openedAlert(identifier: "id", content: content, date: Date(timeIntervalSince1970: 5)))
        XCTAssertEqual(item.text, content.body)
        XCTAssertEqual(item.applicationName, "WhatsApp")
        XCTAssertFalse(item.opensConversation)
        content.userInfo = [:]
        XCTAssertNil(openedAlert(identifier: "id", content: content, date: Date()))
    }

    func testTheWindowListsEveryKeptAlertAndTheOneClicked() {
        let kept = (0..<200).map { alert("k\($0)", at: TimeInterval(1_000 - $0)) }
        XCTAssertEqual(AppAlertsList.items(kept, opened: nil, filter: .all, query: "").count, 200)
        // Not kept (history is off): the clicked alert still shows.
        let clicked = alert("c", at: 995.5)
        XCTAssertEqual(AppAlertsList.items([], opened: clicked, filter: AppAlertsFilter(packageName: "app.whatsapp", appName: "WhatsApp", deviceID: "phone"), query: ""), [clicked])
        XCTAssertEqual(AppAlertsList.items(kept, opened: clicked, filter: .all, query: "")[5], clicked)
        XCTAssertEqual(AppAlertsList.items(kept, opened: kept[3], filter: .all, query: "").count, 200)
    }

    func testSearchNeedsEveryWordAnywhereInTheAlert() {
        let kept = [alert("1", title: "Asha", text: "Lunch tomorrow?", at: 2), alert("2", app: "Gmail", title: "Invoice", text: "Due tomorrow", at: 1)]
        func found(_ query: String) -> [String] { AppAlertsList.items(kept, opened: nil, filter: .all, query: query).map(\.id) }
        XCTAssertEqual(found("TOMORROW"), ["1", "2"])
        XCTAssertEqual(found("tomorrow gmail"), ["2"])
        XCTAssertEqual(found("dinner"), [])
        XCTAssertEqual(AppAlertsList.apps(kept).map(\.title), ["Gmail", "WhatsApp"])
    }
}

/// Recorded shortcuts, and the letters chosen from the list before them.
@MainActor
final class ShortcutSettingsTests: XCTestCase {
    private var suite = ""
    private var defaults: UserDefaults!

    override func setUp() {
        super.setUp()
        suite = "bridgey-shortcut-tests-\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suite)
    }

    override func tearDown() {
        defaults.removePersistentDomain(forName: suite)
        super.tearDown()
    }

    func testShortcutsChosenBeforeTheUpdateStay() {
        XCTAssertEqual(ShortcutSettings.stored(.clipboard, in: defaults)?.label, "\u{2303}\u{2325}C")
        XCTAssertNil(ShortcutSettings.stored(.ping, in: defaults))
        defaults.set("K", forKey: "shortcuts.ping")
        defaults.set("Off", forKey: "shortcuts.call")
        defaults.set(true, forKey: "shortcuts.shift")
        XCTAssertEqual(ShortcutSettings.stored(.ping, in: defaults)?.label, "\u{2303}\u{2325}\u{21E7}K")
        XCTAssertNil(ShortcutSettings.stored(.call, in: defaults))
        defaults.set("off", forKey: "shortcuts.ping.combo")
        XCTAssertNil(ShortcutSettings.stored(.ping, in: defaults))
    }

    func testWhatAPressMeansWhileRecording() throws {
        guard case let .combo(combo) = ShortcutCombo.press(keyCode: 96, flags: [.command, .shift]) else { return XCTFail("F5") }
        XCTAssertEqual(combo.label, "\u{21E7}\u{2318}F5")
        XCTAssertEqual(ShortcutCombo(stored: combo.stored), combo)
        XCTAssertEqual(ShortcutCombo.press(keyCode: 8, flags: .command), .needsModifiers, "Command-C belongs to every app")
        XCTAssertEqual(ShortcutCombo.press(keyCode: 49, flags: [.control, .option]), .unsupportedKey)
        XCTAssertEqual(ShortcutCombo.press(keyCode: 53, flags: []), .cancel)
        XCTAssertEqual(ShortcutCombo.press(keyCode: 51, flags: []), .clear)
    }
}

/// Rename in Settings > Devices: this Mac's own name, kept beside the device's.
@MainActor
final class LocalDeviceNameTests: XCTestCase {
    func testARenameStaysUntilItIsClearedOrTheDeviceIsForgotten() throws {
        let suite = "bridgey-device-name-tests-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let settings = BridgeySettings(defaults: defaults)
        settings.setLocalDeviceName("  Work phone ", for: "a")
        settings.setLocalDeviceName("Old phone", for: "b")
        XCTAssertEqual(BridgeySettings(defaults: defaults).localDeviceNames, ["a": "Work phone", "b": "Old phone"])
        settings.setLocalDeviceName(" ", for: "a")
        settings.removeDevice("b")
        XCTAssertEqual(BridgeySettings(defaults: defaults).localDeviceNames, [:])
    }
}
