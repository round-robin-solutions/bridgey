import XCTest
@testable import BridgeyMac

/// Sends to a device that is away: kept across restarts, taken once, cancelled, and ended after 24 hours.
@MainActor
final class WaitingSendsTests: XCTestCase {
    private var root: URL!
    private var now = Date(timeIntervalSince1970: 1_800_000_000)

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("waiting-tests-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: root)
    }

    private var stored: URL { root.appendingPathComponent("Support/waiting-sends.json") }

    private func store() -> WaitingSends { WaitingSends(fileURL: stored) { [unowned self] in self.now } }

    private func file(_ name: String) throws -> URL {
        let url = root.appendingPathComponent(name)
        try Data("x".utf8).write(to: url)
        return url
    }

    func testWaitsAcrossARestartAndGoesOnce() throws {
        let photo = try file("photo.jpg")
        let first = store()
        XCTAssertEqual(first.add(files: [photo, root.appendingPathComponent("gone.jpg")], texts: ["Gate 14"], deviceID: "phone", deviceName: "OnePlus 11",
                                 optimization: .recommended).count, 2, "what cannot be read is left out")
        first.add(files: [photo], deviceID: "mac", deviceName: "Mac", optimization: .original)
        let mode = try FileManager.default.attributesOfItem(atPath: stored.path)[.posixPermissions] as? NSNumber
        XCTAssertEqual(mode?.intValue, 0o600)

        let reopened = store()
        XCTAssertEqual(reopened.items, first.items)
        // Clipboard is off on the device: its text waits on.
        let taken = reopened.take(for: "phone") { $0.kind != .text }.items
        XCTAssertEqual(taken.map(\.name), ["photo.jpg"])
        XCTAssertEqual(taken.first?.optimization, .recommended)
        XCTAssertEqual(WaitingSends.url(of: try XCTUnwrap(taken.first))?.standardizedFileURL.path, photo.standardizedFileURL.path)
        XCTAssertTrue(reopened.take(for: "phone") { $0.kind != .text }.items.isEmpty, "sent once")
        XCTAssertEqual(store().items.map(\.deviceID), ["phone", "mac"], "and off the disk before it is sent")
    }

    func testCancelAndForgetTakeItOff() throws {
        let waiting = store()
        let ids = waiting.add(files: [try file("a.txt"), try file("b.txt")], deviceID: "phone", deviceName: "OnePlus 11", optimization: .original)
        XCTAssertTrue(waiting.remove([ids[0]]))
        XCTAssertFalse(waiting.remove([ids[0]]))
        XCTAssertEqual(waiting.items.map(\.id), [ids[1]])
        waiting.forget(deviceID: "phone")
        XCTAssertTrue(waiting.items.isEmpty)
        XCTAssertFalse(FileManager.default.fileExists(atPath: stored.path), "no names stay behind")
    }

    func testEndsAfter24Hours() throws {
        let waiting = store()
        var ended: [String] = []
        waiting.onExpired = { ended += $0.map(\.name) }
        waiting.add(files: [try file("old.txt")], deviceID: "phone", deviceName: "OnePlus 11", optimization: .original)
        now += 60 * 60
        waiting.add(files: [try file("new.txt")], deviceID: "phone", deviceName: "OnePlus 11", optimization: .original)
        now += WaitingSends.lifetime - 60 * 60 - 1
        waiting.expire()
        XCTAssertEqual(ended, [])
        now += 1
        waiting.expire()
        XCTAssertEqual(ended, ["old.txt"])
        XCTAssertEqual(waiting.items.map(\.name), ["new.txt"])
    }

    func testAChosenDeviceStaysThroughABriefDrop() {
        let phone = SendTarget(id: "phone", name: "OnePlus 11"), mac = SendTarget(id: "mac", name: "Mac")
        let phoneAway = SendTarget(id: "phone", name: "OnePlus 11", away: true)
        let first: ([String]) -> String? = { $0.first }
        XCTAssertEqual(SendTargetChoice.pick([phone, mac], current: nil, preferred: first), "phone")
        XCTAssertEqual(SendTargetChoice.pick([mac, phoneAway], current: "phone", preferred: first), "phone", "a drop never moves a send to another device")
        XCTAssertEqual(SendTargetChoice.pick([mac, phoneAway], current: "phone", opening: true, preferred: first), "mac")
        XCTAssertEqual(SendTargetChoice.pick([phoneAway], current: nil, preferred: first), "phone", "with nothing connected, a device that is away")
    }

    func testTheTrayOffersUndoOnlyWhileItCanStopTheSend() {
        XCTAssertEqual(TrayBanner.of(.sending, count: 4, device: "OnePlus 11").text, "Sending 4 items to OnePlus 11")
        XCTAssertEqual(TrayBanner.of(.sent, count: 4, device: "OnePlus 11").text, "Sent 4 items to OnePlus 11")
        XCTAssertTrue(TrayBanner.of(.sending, count: 1, device: "").canUndo)
        XCTAssertTrue(TrayBanner.of(.waiting, count: 1, device: "").canUndo)
        XCTAssertFalse(TrayBanner.of(.sent, count: 1, device: "").canUndo)
    }

    func testAnAwayComputerKeepsItsPicture() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "bridgey.tests.platforms.\(UUID().uuidString)"))
        XCTAssertEqual(DevicePlatforms(defaults: defaults).resolve([("mac", "macos"), ("phone", "android")])["mac"], "macos")
        XCTAssertEqual(DevicePlatforms(defaults: defaults).resolve([("mac", ""), ("new", "")]), ["mac": "macos"], "remembered; a device no longer paired is dropped")
    }
}
