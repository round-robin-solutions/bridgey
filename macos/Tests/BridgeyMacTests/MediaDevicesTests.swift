import XCTest
@testable import BridgeyMac

/// What plays on every device: the shared payload cases, which device shows, commands that are taken back, and who takes part.
@MainActor
final class MediaDevicesTests: XCTestCase {
    private var defaults: UserDefaults!
    private var domain: String!
    private var now = Date(timeIntervalSince1970: 1_800_000_000)
    private var timers: [(at: Date, work: @MainActor () -> Void)] = []
    private var sent: [(device: String, request: String, action: MediaAction, sequence: Int)] = []
    private var connected = true
    private var refreshes = 0
    private var media: MediaDevices!

    override func setUp() async throws {
        domain = "MediaDevicesTests.\(UUID().uuidString)"
        defaults = try XCTUnwrap(UserDefaults(suiteName: domain))
        media = MediaDevices(defaults: defaults, clock: { [unowned self] in now },
                             after: { [unowned self] delay, work in timers.append((now.addingTimeInterval(delay), work)) })
        media.transmit = { [unowned self] device, request, action, sequence in
            guard connected else { return false }
            sent.append((device, request, action, sequence))
            return true
        }
        media.refreshThisMac = { [unowned self] in refreshes += 1 }
    }

    override func tearDown() async throws {
        media = nil
        timers = []
        defaults.removePersistentDomain(forName: domain)
        defaults = nil
    }

    private func pass(_ seconds: TimeInterval) {
        now += seconds
        let due = timers.filter { $0.at <= now }
        timers.removeAll { $0.at <= now }
        due.forEach { $0.work() }
    }

    private func payload(_ title: String, playing: Bool = true, position: Int = 10, duration: Int = 200, volume: Int = 40,
                         player: String = "Player", detail: String = "", controls: [String] = MediaSnapshot.allControls) -> [String: Any] {
        ["version": 1, "player": player, "title": title, "artist": "Band", "playing": playing, "position": position,
         "duration": duration, "volume": volume, "detail": detail, "controls": controls]
    }

    private var card: MediaCardState? {
        media.card(devices: [("phone", "Pixel", "android"), ("studio", "Studio", "macos"), ("pc", "Desk", "windows")],
                   player: .automatic, choices: MediaPlayer.fixed, live: true)
    }
    private var shown: MediaCardSource? { card?.shown }

    // MARK: Payloads

    private func vectors(_ group: String) throws -> [[String: Any]] {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let data = try Data(contentsOf: root.appendingPathComponent("protocol/test-vectors/media-peers-v1.json"))
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        return try XCTUnwrap(object[group] as? [[String: Any]])
    }

    func testStatesReadAsTheSharedVectorsSay() throws {
        for item in try vectors("state") {
            let name = try XCTUnwrap(item["name"] as? String)
            let state = MediaDeviceState.parse(try XCTUnwrap(item["plaintext"] as? [String: Any]), at: now)
            guard let expect = item["expect"] as? [String: Any] else { XCTAssertNil(state, name); continue }
            let read = try XCTUnwrap(state, name)
            XCTAssertEqual(read.player, expect["player"] as? String, name)
            XCTAssertEqual(read.title, expect["title"] as? String, name)
            XCTAssertEqual(read.artist, expect["artist"] as? String, name)
            XCTAssertEqual(read.playing, expect["playing"] as? Bool, name)
            XCTAssertEqual(Int(read.position), expect["position"] as? Int, name)
            XCTAssertEqual(read.duration, expect["duration"] as? Int, name)
            XCTAssertEqual(read.volume, expect["volume"] as? Int, name)
            XCTAssertEqual(read.detail, expect["detail"] as? String, name)
            XCTAssertEqual(read.controls.sorted(), expect["controls"] as? [String], name)
            XCTAssertEqual(read.artwork != nil, expect["artwork"] as? Bool, name)
        }
    }

    func testCommandsReadAsTheSharedVectorsSay() throws {
        for item in try vectors("command") {
            let action = item["action"] as? String ?? "", value = item["value"] as? String ?? ""
            XCTAssertEqual(mediaCommand(action, value: value) != nil, item["expect"] is [String: Any], item["name"] as? String ?? "")
        }
        // What the card sends always passes.
        for action in [MediaAction.toggle, .next, .previous, .seek(-5), .seek(.max), .volume(130)] {
            XCTAssertNotNil(mediaCommand(action.name, value: action.value), action.name)
        }
    }

    func testThisMacsOwnStateReadsLikeAnyOther() {
        let snapshot = MediaSnapshot(title: "Song", artist: "Band", playing: true, position: 5, duration: 90, volume: 30, controls: ["toggle"])
        media.receive(snapshot.payload(player: "Music"), from: MediaDevices.thisMac)
        XCTAssertEqual(shown?.id, MediaDevices.thisMac)
        XCTAssertEqual(shown?.state.controls, ["toggle"])
        media.receive(MediaSnapshot(detail: "Open Music on your Mac").payload(player: "Music"), from: MediaDevices.thisMac)
        XCTAssertNil(card, "a player with nothing to show has no place on the card")
    }

    // MARK: Who takes part

    func testOlderPeersServersAndRestrictedDevicesTakeNoPart() {
        XCTAssertTrue(mediaPeersAllowed(mediaBoth: true, peersThere: true, protocol2: true, restricted: false))
        XCTAssertFalse(mediaPeersAllowed(mediaBoth: false, peersThere: true, protocol2: true, restricted: false), "Media off at one end")
        XCTAssertFalse(mediaPeersAllowed(mediaBoth: true, peersThere: false, protocol2: true, restricted: false), "an older peer")
        XCTAssertFalse(mediaPeersAllowed(mediaBoth: true, peersThere: true, protocol2: false, restricted: false), "a protocol 1 session")
        XCTAssertFalse(mediaPeersAllowed(mediaBoth: true, peersThere: true, protocol2: true, restricted: true), "a server, or not trusted yet")
    }

    func testADeviceThatMayNotTakePartLeavesTheCard() {
        media.receive(payload("Phone song"), from: "phone")
        media.receive(payload("Mac song", playing: false), from: MediaDevices.thisMac)
        media.keep({ _ in false }, thisMacOn: true)
        XCTAssertEqual(card?.sources.map(\.id), [MediaDevices.thisMac])
        media.keep({ _ in true }, thisMacOn: false)
        XCTAssertNil(card)
    }

    func testADeviceThatNeverReportedGetsNoCommand() {
        media.send(.toggle, to: "phone")
        media.receive(payload("Stream", duration: 0, controls: ["toggle"]), from: "phone")
        media.send(.next, to: "phone")
        XCTAssertTrue(sent.isEmpty, "nothing without a report, and nothing the player does not offer")
    }

    // MARK: Which one shows

    func testTheOneThatPlaysShowsAndAPickHoldsUntilItStops() {
        media.receive(payload("Mac song", playing: false), from: MediaDevices.thisMac)
        media.receive(payload("Phone song"), from: "phone")
        XCTAssertEqual(shown?.id, "phone")
        media.receive(payload("Studio song"), from: "studio")
        XCTAssertEqual(shown?.id, "phone", "it stays while it plays")
        media.select("studio")
        XCTAssertEqual(shown?.id, "studio")
        media.receive(payload("Studio song", playing: false), from: "studio")
        XCTAssertEqual(shown?.id, "phone", "the pick stopped: back to what plays")
        XCTAssertEqual(card?.sources.map(\.id), ["phone", "studio", MediaDevices.thisMac])
        media.remove("phone")
        XCTAssertNotEqual(shown?.id, "phone")
    }

    func testPausingOnTheCardKeepsThatDeviceUntilAnotherStarts() {
        media.receive(payload("Studio song"), from: "studio")
        media.receive(payload("Phone song"), from: "phone")
        media.send(.toggle, to: "studio")
        media.result(sent[0].request, accepted: true, from: "studio")
        media.receive(payload("Studio song", playing: false), from: "studio")
        XCTAssertEqual(shown?.id, "studio", "Play is where Pause was")
        media.receive(payload("Mac song"), from: MediaDevices.thisMac)
        XCTAssertNotEqual(shown?.id, "studio")
    }

    // MARK: Commands

    func testACommandShowsAtOnceAndIsTakenBackWhenRefused() {
        media.receive(payload("Song", position: 10), from: "phone")
        pass(5)
        media.send(.seek(120), to: "phone")
        XCTAssertEqual(shown?.state.position(at: now), 120)
        XCTAssertEqual(sent.map(\.action), [.seek(120)])
        media.receive(payload("Song", position: 15), from: "phone")
        XCTAssertEqual(shown?.state.position(at: now), 120, "a report from before the command does not undo it")
        media.result(sent[0].request, accepted: false, from: "studio")
        XCTAssertEqual(shown?.state.position(at: now), 120, "another device's answer is not this one's")
        media.result(sent[0].request, accepted: false, from: "phone")
        XCTAssertEqual(shown?.state.position(at: now), 15)
        XCTAssertEqual(shown?.failed, true)
        pass(4)
        XCTAssertEqual(shown?.failed, false)
    }

    func testNoAnswerAndNoConnectionTakeItBackToo() {
        media.receive(payload("Song"), from: "phone")
        media.send(.volume(80), to: "phone")
        XCTAssertEqual(shown?.state.volume, 80)
        pass(8)
        XCTAssertEqual(shown?.state.volume, 40)
        connected = false
        media.send(.toggle, to: "phone")
        XCTAssertEqual(shown?.state.playing, true)
        XCTAssertEqual(shown?.failed, true)
    }

    func testAcceptedCommandsFollowTheDevicesOwnReport() {
        media.receive(payload("Song"), from: "phone")
        media.send(.toggle, to: "phone")
        XCTAssertEqual(shown?.state.playing, false)
        media.result(sent[0].request, accepted: true, from: "phone")
        XCTAssertEqual(shown?.state.playing, false)
        pass(4)
        XCTAssertEqual(shown?.state.playing, true, "accepted, but the player did nothing")
        media.send(.next, to: "phone")
        media.receive(payload("Next song", position: 0), from: "phone")
        XCTAssertEqual(shown?.state.title, "Next song", "a new track shows even before the answer")
    }

    func testOneCommandAtATimeAndANewerVolumeReplacesAnOlderOne() {
        media.receive(payload("Song"), from: "phone")
        media.send(.next, to: "phone")
        media.send(.volume(50), to: "phone")
        media.send(.volume(70), to: "phone")
        media.send(.next, to: "phone")
        XCTAssertEqual(sent.map(\.action), [.next])
        media.result(sent[0].request, accepted: true, from: "phone")
        media.result(sent[1].request, accepted: true, from: "phone")
        XCTAssertEqual(sent.map(\.action), [.next, .volume(70), .next])
        XCTAssertEqual(sent.map(\.sequence), [1, 2, 3])
    }

    // MARK: Position and explanations

    func testThePositionMovesEvenlyBetweenReports() {
        media.receive(payload("Song", position: 10), from: "phone")
        pass(10.4)
        media.receive(payload("Song", position: 19), from: "phone")
        XCTAssertEqual(shown?.state.position(at: now) ?? 0, 20.4, accuracy: 0.01, "a second early or late is not a jump")
        media.receive(payload("Song", position: 90), from: "phone")
        XCTAssertEqual(shown?.state.position(at: now), 90)
        now += 500
        XCTAssertEqual(shown?.state.position(at: now), 200, "never past the end")
    }

    func testThisMacIsReadWhenThePanelOpensAndWhenItsTrackEnds() {
        media.panelOpen = true
        XCTAssertEqual(refreshes, 1)
        media.receive(payload("Song", position: 190, duration: 200), from: MediaDevices.thisMac)
        pass(11)
        XCTAssertEqual(refreshes, 2)
        media.receive(payload("Song", position: 200, duration: 200), from: MediaDevices.thisMac)
        pass(5)
        XCTAssertEqual(refreshes, 2, "a player stuck at the end is not read again and again")
        media.receive(payload("Song 2", position: 190, duration: 200), from: MediaDevices.thisMac)
        media.panelOpen = false
        pass(11)
        XCTAssertEqual(refreshes, 2, "a closed panel reads nothing")
    }

    /// The bug: with no device connected, the panel opened on the song this Mac had played long before.
    func testAnOldSongWaitsForTheReadThatOpeningStarts() {
        media.receive(payload("Song"), from: MediaDevices.thisMac)
        media.panelOpen = true
        XCTAssertEqual(shown?.id, MediaDevices.thisMac, "read a moment ago")
        media.panelOpen = false
        now += 3_600
        media.panelOpen = true
        XCTAssertNil(card)
        media.receive(payload("Song 2"), from: MediaDevices.thisMac)
        XCTAssertEqual(shown?.state.title, "Song 2")
    }

    func testAPhoneExplainsItselfUntilDismissedAndAComputerDoesNot() {
        media.receive(payload("", playing: false, player: "Off", detail: "Allow notification access"), from: "phone")
        media.receive(payload("", playing: false, player: "Off", detail: "Nothing is playing on this computer"), from: "pc")
        XCTAssertEqual(card?.notes, [MediaCardNote(id: "phone", name: "Pixel", text: "Allow notification access")])
        media.dismissNote("phone")
        XCTAssertNil(card)
        media.receive(payload("Song"), from: "phone")
        media.receive(payload("", playing: false, player: "Off", detail: "Allow notification access"), from: "phone")
        XCTAssertEqual(card?.notes.count, 1, "it worked since, so it is news again")
    }

    func testTimesAreWrittenAsPlayersDo() {
        XCTAssertEqual(MediaTime.text(134), "2:14")
        XCTAssertEqual(MediaTime.text(3_725), "1:02:05")
        XCTAssertEqual(MediaTime.text(0), "0:00")
    }
}
