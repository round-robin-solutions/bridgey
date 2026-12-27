import AppKit
import XCTest
@testable import BridgeyMac

/// Find my Mac: heard whatever the volume was, over in a minute, and the volume put back, also after a crash.
@MainActor
final class FindMacAlarmTests: XCTestCase {
    private let quiet = FindMacVolume(level: 0.25, muted: true)
    private var volume = FindMacVolume(level: 0.25, muted: true)
    private var hasSpeakers = true
    private var playsOn: [String?] = []
    private var playing = false
    private var scheduled: [(delay: TimeInterval, work: () -> Void)] = []
    private var defaults: UserDefaults!

    override func setUp() {
        super.setUp()
        defaults = UserDefaults(suiteName: UUID().uuidString)
    }

    private func make() -> FindMacAlarm {
        FindMacAlarm(output: FindMacOutput(
            speakers: { [unowned self] in hasSpeakers ? "speakers" : nil },
            volume: { [unowned self] _ in volume },
            setVolume: { [unowned self] _, next in volume = next },
            play: { [unowned self] speakers in
                playsOn.append(speakers)
                playing = true
                return { self.playing = false }
            },
            schedule: { [unowned self] delay, work in
                scheduled.append((delay, work))
                return {}
            }
        ), defaults: defaults)
    }

    func testAMutedMacRingsAloudOnItsSpeakersAndGetsItsVolumeBack() {
        let alarm = make()
        XCTAssertTrue(alarm.start(onTimeout: {}))
        XCTAssertEqual(playsOn, ["speakers"])
        XCTAssertEqual(volume, .ringing)
        alarm.stop()
        XCTAssertFalse(playing)
        XCTAssertEqual(volume, quiet)
        XCTAssertNil(defaults.data(forKey: FindMacAlarm.savedKey))
    }

    func testItEndsAfterAMinute() {
        let alarm = make()
        var ended = 0
        XCTAssertTrue(alarm.start(onTimeout: { ended += 1; alarm.stop() }))
        XCTAssertEqual(scheduled.map(\.delay), [60])
        scheduled[0].work()
        XCTAssertEqual(ended, 1)
        XCTAssertFalse(playing)
        XCTAssertEqual(volume, quiet)
    }

    func testTheNextLaunchPutsTheVolumeBackUnlessSomeoneChangedIt() {
        XCTAssertTrue(make().start(onTimeout: {}))
        XCTAssertEqual(volume, .ringing)
        _ = make()
        XCTAssertEqual(volume, quiet)
        XCTAssertTrue(make().start(onTimeout: {}))
        let chosen = FindMacVolume(level: 0.5, muted: false)
        volume = chosen
        _ = make()
        XCTAssertEqual(volume, chosen)
        XCTAssertNil(defaults.data(forKey: FindMacAlarm.savedKey), "asked once")
    }

    func testWithoutSpeakersOfItsOwnTheVolumeIsLeftAlone() {
        hasSpeakers = false
        XCTAssertTrue(make().start(onTimeout: {}))
        XCTAssertEqual(playsOn, [nil])
        XCTAssertEqual(volume, quiet)
    }

    /// macOS takes the shortcut from an app once, so with two pills up only the first one used to stop.
    func testOnePressStopsEverythingWithAPill() {
        final class Pill {}
        final class Registration {}
        var press: (() -> Void)?
        var registered = 0
        let shortcut = StopShortcut { action in
            press = action
            registered += 1
            return Registration()
        }
        let remote = Pill(), find = Pill()
        var stopped: Set<String> = []
        shortcut.add(remote) { stopped.insert("remote"); shortcut.remove(remote) }
        shortcut.add(find) { stopped.insert("find"); shortcut.remove(find) }
        XCTAssertEqual(registered, 1)
        press?()
        XCTAssertEqual(stopped, ["remote", "find"])
        shortcut.add(find) { stopped = ["again"] }
        XCTAssertEqual(registered, 2, "let go with the last pill, taken again with the next")
        press?()
        XCTAssertEqual(stopped, ["again"])
    }

    /// The pill that carries Stop, here and while a screen is shared, can be dragged but never off the screen.
    func testTheStopPillStaysOnTheScreen() {
        let visible = NSRect(x: 0, y: 80, width: 1440, height: 795)
        let size = CGSize(width: 400, height: 60)
        XCTAssertEqual(RemoteControlIndicator.origin(NSPoint(x: 1300, y: 900), size: size, inside: visible), NSPoint(x: 1040, y: 815))
        XCTAssertEqual(RemoteControlIndicator.origin(NSPoint(x: -200, y: 0), size: size, inside: visible), NSPoint(x: 0, y: 80))
        XCTAssertEqual(RemoteControlIndicator.origin(NSPoint(x: 100, y: 200), size: size, inside: visible), NSPoint(x: 100, y: 200))
    }
}
