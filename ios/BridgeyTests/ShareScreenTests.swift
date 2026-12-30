@testable import Bridgey
import CoreMedia
import CoreVideo
import ImageIO
import XCTest

/// This device's own screen on another device: the sizes and bytes the encoder makes, what the app and its broadcast
/// extension tell each other, and a whole share through a real session, from pixel buffers as ReplayKit hands them over to
/// a viewer that decodes them. ReplayKit itself runs only on a device.
final class ShareEncodingTests: XCTestCase {
    func testAScreenKeepsItsShapeWithinTheLongSide() {
        XCTAssertEqual(ShareSize.fit(width: 1_290, height: 2_796, longSide: 1_600), .init(width: 738, height: 1_600))
        XCTAssertEqual(ShareSize.fit(width: 2_796, height: 1_290, longSide: 1_600), .init(width: 1_600, height: 738))
        XCTAssertEqual(ShareSize.fit(width: 751, height: 1_334, longSide: 1_600), .init(width: 750, height: 1_334), "never enlarged, always even")
        XCTAssertEqual(ShareSize.fit(width: 10, height: 4_000, longSide: 1_600).width, 16)
    }

    /// The bug: pictures iOS dropped with the old encoder as the screen turned counted for ever, and the picture stood still.
    func testANewEncoderStartsWithNoPicturesInFlight() throws {
        var pictures = PicturesInFlight(limit: 2)
        let old = try XCTUnwrap(pictures.add())
        XCTAssertNotNil(pictures.add())
        XCTAssertNil(pictures.add())
        pictures.startOver()
        let new = try XCTUnwrap(pictures.add())
        XCTAssertFalse(pictures.done(old), "one of the old encoder's comes late")
        XCTAssertEqual(pictures.count, 1)
        XCTAssertTrue(pictures.done(new))
        XCTAssertEqual(pictures.count, 0)
    }

    func testLengthsBecomeStartCodesInPlace() {
        var data = Data([9, 9, 0, 0, 0, 2, 0x65, 1, 0, 0, 0, 3, 0x41, 2, 3])
        XCTAssertTrue(AnnexB.replaceLengths(in: &data, from: 2))
        XCTAssertEqual(data, Data([9, 9, 0, 0, 0, 1, 0x65, 1, 0, 0, 0, 1, 0x41, 2, 3]))
        var short = Data([0, 0, 0, 9, 0x65])
        XCTAssertFalse(AnnexB.replaceLengths(in: &short, from: 0))
    }
}

final class BroadcastLinkTests: XCTestCase {
    private let folder = FileManager.default.temporaryDirectory.appendingPathComponent("link-\(UUID().uuidString)", isDirectory: true)

    override func tearDown() { try? FileManager.default.removeItem(at: folder) }

    func testAChoiceIsForOneBroadcastAndGoesStale() throws {
        let link = BroadcastLink(folder: folder)
        XCTAssertNil(link.ticket)
        let ticket = ShareTicket(deviceID: "d", deviceName: "Mac", lane: .phone, ownName: "Test iPhone")
        try link.setTicket(ticket)
        XCTAssertEqual(link.ticket?.deviceID, "d")
        XCTAssertTrue(ticket.fresh())
        XCTAssertFalse(ticket.fresh(at: Date().addingTimeInterval(ShareTicket.lifetime + 1)))
        link.removeTicket()
        XCTAssertNil(link.ticket)
    }

    func testAnExtensionThatGoesQuietIsNotSharing() {
        let status = ShareStatus(phase: .sharing, deviceID: "d", deviceName: "Mac", lane: .phone)
        XCTAssertTrue(status.active())
        XCTAssertFalse(status.active(at: Date().addingTimeInterval(ShareStatus.silence + 1)))
        XCTAssertFalse(ShareStatus(phase: .ended, deviceID: "d", deviceName: "Mac", lane: .phone, reason: .lost).active())
    }
}

@MainActor
final class ShareScreenModelTests: XCTestCase {
    private let folder = FileManager.default.temporaryDirectory.appendingPathComponent("share-\(UUID().uuidString)", isDirectory: true)
    private var client: FakeClient!
    private var model: AppModel!
    private var link: BroadcastLink!

    override func setUp() async throws {
        let suite = "bridgey.tests.\(UUID().uuidString)"
        let settings = AppSettings(defaults: UserDefaults(suiteName: suite)!)
        settings.shareScreen = true
        client = FakeClient(devices: [
            .init(deviceId: FoundationI2Tests.mac, name: "MacBook Pro", platform: "macos", connected: true, pairedAtMs: nil, lastConnectedMs: nil, local: [:], remote: ["screen_draft1": true]),
        ])
        var options = LaunchOptions()
        options.discovery = false
        options.ephemeral = true
        link = BroadcastLink(folder: folder)
        let fake = client!
        model = AppModel(settings: settings, options: options, system: FakeSystem(), activityFile: nil, broadcast: link) { _, _ in fake }
        model.start()
    }

    override func tearDown() async throws {
        model.stop()
        try? FileManager.default.removeItem(at: folder)
    }

    private var mac: DeviceItem { model.devices[0] }

    private func ask(_ id: String) {
        model.handle(CoreEvent(kind: .share, deviceID: FoundationI2Tests.mac, name: "request", text: #"{"requestId":"\#(id)","lane":"phone"}"#))
    }

    func testARequestIsAskedAndRefused() {
        XCTAssertTrue(mac.shareReady)
        ask("r1")
        XCTAssertEqual(model.share.asks.map(\.requestID), ["r1"])
        model.share.decline(model.share.asks[0])
        XCTAssertTrue(model.share.asks.isEmpty)
        let answer = client.phoneCommands.last
        XCTAssertEqual(answer?.command["op"] as? String, "answer")
        XCTAssertEqual(answer?.command["status"] as? String, "declined")
    }

    func testTheAppLeavesTheDeviceToTheExtensionWhileItShares() {
        XCTAssertTrue(model.share.prepare(mac))
        XCTAssertEqual(link.ticket?.lane, .phone)
        link.setStatus(ShareStatus(phase: .sharing, deviceID: mac.id, deviceName: mac.name, lane: .phone))
        model.share.refresh()
        XCTAssertEqual(client.calls.last, "hold \(FoundationI2Tests.mac) true")
        ask("r2")
        XCTAssertEqual(client.phoneCommands.last?.command["status"] as? String, "busy")
        link.setStatus(ShareStatus(phase: .ended, deviceID: mac.id, deviceName: mac.name, lane: .phone, reason: .viewerStopped))
        model.share.refresh()
        XCTAssertEqual(client.calls.last, "hold \(FoundationI2Tests.mac) false")
        XCTAssertEqual(model.share.ending, "MacBook Pro stopped showing your screen.")
    }
}

/// BroadcastSession, as the extension runs it, against a second client that shows the screen.
final class ShareSessionTests: XCTestCase {
    typealias Log = CoreBridgeTests.Log

    private let folder = FileManager.default.temporaryDirectory.appendingPathComponent("session-\(UUID().uuidString)", isDirectory: true)
    private var viewer: BridgeyCore!
    private let log = Log()
    private var port: UInt16 = 0
    private let store = MemorySecretStore()
    private var pump: FramePump?

    /// This device pairs with the viewer as the app would, then goes away, as a suspended app does.
    override func setUpWithError() throws {
        var options = CoreOptions(deviceName: "Test Mac")
        options.port = CoreBridgeTests.freePort()
        port = options.port
        viewer = try BridgeyCore.start(options, store: MemorySecretStore()) { [log] in log.add($0) }
        let appLog = Log()
        options = CoreOptions(deviceName: "Test iPhone")
        options.port = CoreBridgeTests.freePort()
        let app = try BridgeyCore.start(options, store: store) { appLog.add($0) }
        for core in [viewer!, app] {
            try core.setFeature(deviceID: nil, key: "clipboard", on: true)
            try core.setFeature(deviceID: nil, key: "screen_draft1", on: true)
        }
        try viewer.allowPairing(seconds: 120)
        let pairing = try app.pair(deviceID: nil, host: "127.0.0.1", port: port)
        _ = try appLog.wait("code here") { $0.kind == .pairingCode && $0.id == pairing ? true : nil }
        let code = try log.wait("code at the viewer") { $0.kind == .pairingCode ? $0.id : nil }
        try app.confirmPairing(pairing, accept: true)
        try viewer.confirmPairing(code, accept: true)
        _ = try appLog.wait("paired") { $0.kind == .features && $0.extra != nil ? true : nil }
        app.stop()
        _ = try log.wait("the app is gone") { $0.kind == .disconnected ? true : nil }
        log.clear()
    }

    override func tearDown() {
        pump?.stop()
        viewer.stop()
        try? FileManager.default.removeItem(at: folder)
    }

    /// What the feeding thread reads and the test changes.
    private final class Feed: @unchecked Sendable {
        private let lock = NSLock()
        private var on = true, turn = CGImagePropertyOrientation.up
        var running: Bool {
            get { lock.withLock { on } }
            set { lock.withLock { on = newValue } }
        }
        var orientation: CGImagePropertyOrientation {
            get { lock.withLock { turn } }
            set { lock.withLock { turn = newValue } }
        }
    }

    /// A picture as ReplayKit gives it, with a band that moves.
    private static func picture(_ step: Int, width: Int = 590, height: Int = 1_278) throws -> CVPixelBuffer {
        var made: CVPixelBuffer?
        CVPixelBufferCreate(kCFAllocatorDefault, width, height, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
                            [kCVPixelBufferIOSurfacePropertiesKey: [:] as [String: Any]] as CFDictionary, &made)
        let buffer = try XCTUnwrap(made)
        CVPixelBufferLockBaseAddress(buffer, [])
        defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
        for plane in 0..<2 {
            let row = CVPixelBufferGetBytesPerRowOfPlane(buffer, plane), rows = CVPixelBufferGetHeightOfPlane(buffer, plane)
            let base = try XCTUnwrap(CVPixelBufferGetBaseAddressOfPlane(buffer, plane))
            memset(base, plane == 0 ? 60 : 128, row * rows)
            if plane == 0 { memset(base + (step * 20 % (rows - 40)) * row, 220, 40 * row) }
        }
        return buffer
    }

    func testAShareRunsTurnsAndEndsWhenTheViewerStops() throws {
        let link = BroadcastLink(folder: folder)
        try link.setTicket(ShareTicket(deviceID: viewer.deviceID, deviceName: "Test Mac", lane: .phone, ownName: "Test iPhone"))
        let session = BroadcastSession(link: link, store: ReadOnlyStore(store), reach: port)
        let ended = expectation(description: "the person hears why")
        session.onEnd = { text in
            XCTAssertEqual(text, "Test Mac stopped showing your screen.")
            ended.fulfill()
        }
        session.start()

        let feed = Feed()
        let feeder = Thread {
            var step = 0
            while feed.running {
                if let buffer = try? Self.picture(step) {
                    session.video(buffer, orientation: feed.orientation, time: CMClockGetTime(CMClockGetHostTimeClock()))
                }
                step += 1
                Thread.sleep(forTimeInterval: 1 / 30)
            }
        }
        feeder.start()
        defer { feed.running = false }

        let started = try log.wait("the screen opens") { $0.kind == .screen && $0.name == "started" ? $0 : nil }
        XCTAssertEqual(started.json["width"] as? Int, 590)
        XCTAssertEqual(started.json["height"] as? Int, 1_278)
        XCTAssertEqual((started.json["control"] as? [String: Any])?["capable"] as? Bool, false, "view only")
        // The extension's session offers the screen and nothing else.
        _ = try log.wait("only the screen") { $0.kind == .features && ($0.extra ?? "").contains(#""screen_draft1":true"#) && ($0.extra ?? "").contains(#""clipboard":false"#) ? true : nil }

        let sink = CountingSink()
        let pump = FramePump(client: viewer, area: .screen, deviceID: started.deviceID ?? "", stream: started.id, sink: sink)
        self.pump = pump
        pump.start()
        func waitFor(_ count: Int, _ what: String) {
            let deadline = Date().addingTimeInterval(20)
            while sink.count < count && Date() < deadline { Thread.sleep(forTimeInterval: 0.1) }
            XCTAssertGreaterThanOrEqual(sink.count, count, what)
        }
        waitFor(5, "frames are encoded, sent and decoded")
        XCTAssertEqual(link.status?.phase, .sharing)
        // The device turns: a key frame of the new size follows by itself.
        feed.orientation = .right
        waitFor(sink.count + 5, "frames go on after a turn")

        _ = viewer.phone(.screen, deviceID: try XCTUnwrap(started.deviceID), command: ["op": "stop"])
        wait(for: [ended], timeout: 10)
        XCTAssertEqual(link.status?.phase, .ended)
        XCTAssertEqual(link.status?.reason, .viewerStopped)
    }

    func testAShareWithoutAChoiceSaysSo() {
        let session = BroadcastSession(link: BroadcastLink(folder: folder), store: ReadOnlyStore(store), reach: port)
        let ended = expectation(description: "says why")
        session.onEnd = { text in
            XCTAssertEqual(text, "Start sharing from Bridgey.")
            ended.fulfill()
        }
        session.start()
        wait(for: [ended], timeout: 5)
    }
}
