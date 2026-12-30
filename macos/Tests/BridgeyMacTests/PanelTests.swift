import AppKit
import SwiftUI
import XCTest
@testable import BridgeyMac

/// The menu bar panel: which device it talks to, what its rows and cards do, and that it always fits the screen.
@MainActor
final class PanelTests: XCTestCase {
    private let phone = "11111111-1111-4111-8111-111111111111"
    private let mac = "22222222-2222-4222-8222-222222222222"
    private let t0 = Date(timeIntervalSince1970: 1_800_000_000)

    // MARK: Status line

    func testTheNewestStatusWinsAndOnlyItsOwnTimerClearsIt() throws {
        var feed = PanelStatusFeed()
        feed.receive("Delivered", from: .clipboard)
        let first = try XCTUnwrap(feed.line?.id)
        feed.receive("Ping delivered", from: .ping)
        XCTAssertEqual(feed.line?.text, "Ping delivered", "an older result no longer hides a newer one")
        feed.expire(first)
        feed.receive(nil, from: .clipboard)
        XCTAssertEqual(feed.line?.text, "Ping delivered")
        feed.expire(try XCTUnwrap(feed.line?.id))
        XCTAssertNil(feed.line)
    }

    func testUndoBelongsToItsLine() {
        let live = PanelLiveState()
        var undone = 0
        live.show("WhatsApp muted") { undone += 1 }
        live.performUndo()
        live.performUndo()
        XCTAssertEqual(undone, 1)
        XCTAssertNil(live.status)
        live.show("Dismissed") { undone += 1 }
        live.receive("Ping delivered", from: .ping)
        XCTAssertNil(live.undo)
    }

    func testADismissedTransferShowsAgainOnceItRuns() {
        let live = PanelLiveState()
        live.dismissTransfers(["a", "b", "gone"])
        live.keepDismissals(in: ["a": row("a", active: false), "b": row("b", active: true)])
        XCTAssertEqual(live.dismissedTransfers, ["a"])
    }

    // MARK: Transfer cards

    private func row(_ id: String, active: Bool, queued: Bool = false, incoming: Bool = false, device: String? = nil,
                     offset: TimeInterval = 0) -> FileTransferRow {
        FileTransferRow(id: id, name: "\(id).jpg", status: "Sending", active: active, startedAt: t0.addingTimeInterval(offset), retryable: !active,
                        queued: queued, deviceID: device ?? phone, incoming: incoming)
    }

    private func entry(_ id: String, name: String? = nil, _ direction: TransferHistoryEntry.Direction = .sent, at offset: TimeInterval,
                       outcome: TransferHistoryEntry.Outcome = .completed, path: String? = nil) -> TransferHistoryEntry {
        TransferHistoryEntry(id: id, date: t0.addingTimeInterval(offset), direction: direction, deviceID: phone, deviceName: "OnePlus 11",
                             name: name ?? "\(id).jpg", bytes: 1, outcome: outcome, localPath: path ?? "/tmp/\(id).jpg")
    }

    func testABatchIsOneCardAndSoAreItsFailures() throws {
        let queued = (1...9).map { row("q\($0)", active: true, queued: true, offset: Double($0) / 1_000) }
        let rows = [row("now", active: true)] + queued + [row("f1", active: false), row("f2", active: false)]
        let history = [entry("d3", at: 9), entry("d2", at: 6), entry("bad", at: 5, outcome: .failed), entry("d1", at: 3), entry("before", at: -60)]
        let cards = panelTransferCards(rows, history: history)
        XCTAssertEqual(cards.count, 2)
        guard case let .moving(batch) = cards[0], case let .failed(failed) = cards[1] else { return XCTFail("one moving card, one failed card") }
        XCTAssertEqual(batch.done, 3)
        XCTAssertEqual(batch.current?.id, "now")
        XCTAssertEqual(PanelTransferText.title(batch, device: "OnePlus 11"), "13 files to OnePlus 11")
        XCTAssertTrue(PanelTransferText.detail(batch, now: t0).hasPrefix("3 done"))
        XCTAssertEqual(failed.map(\.id), ["f1", "f2"])
        // Another device or direction is its own card; one transfer keeps the full card.
        let apart = panelTransferCards([row("a", active: true), row("b", active: true, incoming: true), row("c", active: true, device: mac)], history: [])
        XCTAssertEqual(apart.map(\.id), ["a", "b", "c"])
    }

    /// Cards used to push the send bar off a laptop's screen.
    func testThePanelNeverGrowsPastTheScreen() {
        var model = DesignScreenshots().connectedModel
        model.codes = (1...5).map { LiveCodeCard(id: "\($0)", code: "48291\($0)", sender: "Bank", deviceName: "OnePlus 11", receivedAt: t0) }
        func height(_ limit: CGFloat?) -> CGFloat {
            NSHostingController(rootView: MenuBarPanelSurface {
                BrandRoot(reduceMotion: true) { StreamPanelView(model: model, actions: PanelActions(), maximumHeight: limit) }
            }).sizeThatFits(in: NSSize(width: StreamPanelView.width, height: 3_000)).height
        }
        let natural = height(nil)
        XCTAssertGreaterThan(natural, 700)
        XCTAssertLessThanOrEqual(height(600), 600.5)
        XCTAssertEqual(height(3_000), natural, accuracy: 1, "with room for everything it is as tall as before")
    }

    /// The bug: a guest's file or text on its own opened no cards, so nobody could accept it.
    func testAGuestsFileOrTextShowsWithNothingElseGoingOn() {
        var model = PanelModel()
        XCTAssertFalse(model.hasLiveCards)
        model.guestAsks = [GuestAsk(id: "1", deviceID: "g", deviceName: "Guest", name: "a.txt", size: 1)]
        XCTAssertTrue(model.hasLiveCards)
        model.guestAsks = []
        model.guestText = GuestText(id: "2", deviceID: "g", deviceName: "Guest", text: "Hello")
        XCTAssertTrue(model.hasLiveCards)
    }

    // MARK: Layout

    func testTheDockHasOnlyWhatCanBeUsed() {
        var model = PanelModel()
        XCTAssertEqual(model.dockItems, [.clipboard, .transfers, .tray])
        model.messagesUnread = 0
        model.callsAvailable = true
        XCTAssertEqual(model.dockItems, [.messages, .calls, .clipboard, .transfers, .tray])
        model.clipboardInDock = false
        model.trayInDock = false
        XCTAssertEqual(model.dockItems, [.messages, .calls, .transfers])
    }

    /// The mark is in the menus while Quiet media during calls is on, and the panel shows it only while a call is marked.
    func testACallIsMarkedInAMenuAndEndedInThePanel() throws {
        XCTAssertTrue(CallMark.menu(enabled: false, active: false, set: { _ in }).isEmpty)
        var marks: [Bool] = []
        for active in [false, true] {
            let items = CallMark.menu(enabled: true, active: active) { marks.append($0) }
            XCTAssertEqual(items.map(\.checked), [active])
            try XCTUnwrap(items.first).action()
        }
        XCTAssertEqual(marks, [true, false])
        var model = PanelModel()
        model.callMediaEnabled = true
        XCTAssertFalse(model.hasMedia)
        model.callMediaManual = true
        XCTAssertTrue(model.hasMedia)
    }

    /// The bug: a click on a Mac's chip took Messages and Calls off the panel until the phone was clicked again.
    func testMessagesAndCallsStayWhileAnyPhoneHasThem() {
        XCTAssertEqual(PanelModel.phone(among: ["oneplus", "pixel"], picked: "pixel"), "pixel")
        XCTAssertEqual(PanelModel.phone(among: ["oneplus", "pixel"], picked: "work-mac"), "oneplus")
        XCTAssertNil(PanelModel.phone(among: [], picked: "work-mac"))
    }

    /// The bug: a click on the device sends already went to held nothing, so the next one to connect took its place.
    func testAClickOnAnyConnectedDeviceHoldsIt() {
        func ring(_ state: RingState) -> DeviceRing {
            DeviceRing(id: "d1", deviceID: "d1", name: "OnePlus 11", state: state, trusted: true, platform: "android", peer: nil, route: nil, held: false)
        }
        XCTAssertEqual(PanelDevices.picked(ring(.connected)), "d1")
        XCTAssertNil(PanelDevices.picked(ring(.offline)))
    }

    func testTheTimelineIsAsTallAsTheRowsItShows() {
        func rows(_ hoursAgo: [Double]) -> [StreamRow] {
            streamRows(hoursAgo.enumerated().map { index, hours in
                ActivityItem(id: Int64(index + 1), kind: .pingSent, deviceID: phone, deviceName: "OnePlus 11", fileName: nil, preview: nil, appName: nil,
                             sensitive: false, automatic: false, count: 1, at: t0.addingTimeInterval(-hours * 3_600))
            }, now: t0, calendar: utc)
        }
        // t0 is 08:00 UTC: three rows today, the rest yesterday.
        let list = rows([1, 2, 3, 20, 21, 22])
        let row = PanelActivity.rowHeight
        XCTAssertEqual(PanelActivity.height(of: list, showing: 3), PanelActivity.firstHeaderHeight + 3 * row)
        XCTAssertEqual(PanelActivity.height(of: list, showing: 4), PanelActivity.firstHeaderHeight + PanelActivity.headerHeight + 4 * row)
        XCTAssertEqual(PanelActivity.height(of: rows([1]), showing: 4), PanelActivity.firstHeaderHeight + row)
    }

    private var utc: Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        return calendar
    }

    // MARK: Rows

    private func item(_ kind: ActivityKind, file: String? = nil, caller: String? = nil, transfer: String? = nil) -> ActivityItem {
        ActivityItem(id: 1, kind: kind, deviceID: phone, deviceName: "OnePlus 11", fileName: file, preview: caller, appName: nil,
                     sensitive: false, automatic: false, count: 1, at: t0, transferID: transfer)
    }

    func testAFileRowFindsItsFileInTheHistory() {
        // Saved under another name because photo.jpg was there already: the ID finds it, the name would not.
        let history = [entry("t2", name: "photo (1).jpg", .received, at: 1), entry("t1", name: "photo.jpg", .received, at: 0)]
        XCTAssertEqual(item(.fileReceived, file: "photo.jpg", transfer: "t2").transfer(in: history)?.id, "t2")
        XCTAssertNil(item(.fileReceived, file: "photo.jpg", transfer: "cleared").transfer(in: history))
        // Rows without an ID go by name, time, device and direction.
        XCTAssertEqual(item(.fileReceived, file: "photo.jpg").transfer(in: history)?.id, "t1")
        XCTAssertNil(item(.fileSent, file: "photo.jpg").transfer(in: history))
        let twice = [entry("a", name: "photo.jpg", .received, at: 1), entry("b", name: "photo.jpg", .received, at: 2)]
        XCTAssertNil(item(.fileReceived, file: "photo.jpg").transfer(in: twice), "never a guess between two files")
    }

    func testCallBackOnlyUsesANumberThatIsCertain() {
        func call(_ id: Int, _ name: String?, _ number: String, _ offset: TimeInterval) -> RecentCall {
            RecentCall(id: id, address: number, name: name, type: .missed, date: Int((t0.timeIntervalSince1970 + offset) * 1_000), duration: 0)
        }
        XCTAssertEqual(item(.callShown, caller: "+91 98765 43210").callBackNumber(recents: []), "+919876543210")
        let mum = [call(1, "Mum", "111", -90_000), call(2, "Mum", "222", 4), call(3, "Dad", "333", 1)]
        XCTAssertEqual(item(.callShown, caller: "Mum").callBackNumber(recents: mum), "222")
        XCTAssertNil(item(.callShown, caller: "Mum").callBackNumber(recents: [mum[0], call(4, "Mum", "444", -80_000)]))
        XCTAssertNil(item(.callShown).callBackNumber(recents: mum), "no caller kept, no guess")
    }

    func testUndoPutsRowsBackAndTheTransferIDIsStored() throws {
        let log = ActivityLog(store: nil) { self.t0 }
        log.record(.fileReceived, deviceID: phone, deviceName: "OnePlus 11", fileName: "a.pdf", transferID: "t1", previews: true)
        log.record(.pingSent, deviceID: phone, deviceName: "OnePlus 11", transferID: "t1", previews: true)
        XCTAssertNil(log.items.first { $0.kind == .pingSent }?.transferID)
        let before = log.items
        log.remove(ids: Set(before.map(\.id)))
        XCTAssertTrue(log.items.isEmpty)
        log.restore(before)
        log.restore(before)
        XCTAssertEqual(Set(log.items.map(\.id)), Set(before.map(\.id)))
        XCTAssertEqual(log.items.count, 2)
        let stored = ActivityHistory.decode(try ActivityHistory.encode(log.items), now: t0)
        XCTAssertEqual(stored.first { $0.kind == .fileReceived }?.transferID, "t1")
    }

    // MARK: Devices

    func testAChipsSpokenStatusHasTheRouteItReallyHas() {
        let trusted = [TrustedDeviceInfo(id: phone, name: "OnePlus 11")]
        let connected = [PhoneConnection(id: phone, name: "OnePlus 11", state: PhoneLinkState())]
        func ring(_ route: TransferRouteChip?) -> DeviceRing {
            deviceRings(trusted: trusted, peers: [], connected: connected, pairing: .idle, routes: route.map { [phone: $0] } ?? [:])[0]
        }
        let relay = ring(TransferRouteChip(text: "Relay (Mumbai)", style: .relay))
        XCTAssertEqual(ringStatusText(relay), "Relay (Mumbai)")
        XCTAssertEqual(relay.state, .connected)
        XCTAssertEqual(ringSpokenStatus(relay, battery: RemoteBatteryStatus(level: 76, isCharging: false), now: t0), "Connected, Relay (Mumbai), Battery 76%")
        XCTAssertEqual(ringSpokenStatus(ring(nil), battery: nil, now: t0), "Connected")
        XCTAssertEqual(ringStatusText(ring(nil)), "Connected", "never Same Wi-Fi without knowing it")
    }

    func testDisconnectHoldsUntilConnect() throws {
        let suite = "PanelTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        var hold = DisconnectHold()
        XCTAssertTrue(hold.hold(phone.uppercased()))
        hold.save(to: defaults)
        XCTAssertTrue(DisconnectHold.load(from: defaults).holds(phone), "a restart does not connect it")
        XCTAssertTrue(hold.refusesOffer(from: phone, committed: false))
        XCTAssertFalse(hold.refusesOffer(from: phone, committed: true), "pairing with a code still works")

        let clock = ManualClock(now: t0)
        let engine = ReconnectEngine(addressBook: KnownAddressBook(store: MemoryAddressBookStore()), clock: clock)
        var dials = 0
        engine.networks = { [LocalIPv4Network(address: 0xC0A8_1D01, netmask: 0xFFFF_FF00)] }
        engine.isTrusted = { !hold.holds($0) }
        engine.dial = { _, _ in dials += 1 }
        engine.addressBook.learn(phone, host: "192.168.29.40", port: 42_458, source: .outbound, at: t0)
        engine.disconnected(phone)
        engine.resetAll([phone])
        engine.dialEverywhere(phone, reason: "manual")
        clock.advance(by: 3_600)
        XCTAssertEqual(dials, 0)
        XCTAssertNil(engine.display(for: phone))
        XCTAssertTrue(hold.release(phone))
        engine.dialEverywhere(phone, reason: "retry_now")
        XCTAssertEqual(dials, 1)

        let rings = deviceRings(trusted: [TrustedDeviceInfo(id: phone, name: "OnePlus 11")], peers: [], connected: [], pairing: .idle,
                                held: DisconnectHold([phone]))
        XCTAssertEqual(ringStatusText(rings[0]), "Disconnected")
        XCTAssertTrue(rings[0].canRetry)
    }

    func testAReceivedLinkKeepsItsSenderWhenAnotherDeviceIsSelected() {
        let actions = QuickActions()
        actions.send = { _, _ in true }
        actions.availableFor = { _, _ in true }
        actions.openRightAway = { false }
        actions.receive("quick.request", payload: ["version": 1, "requestId": UUID().uuidString, "feature": "links", "action": "offer",
                                                   "value": "https://example.com"], from: phone)
        actions.targetChanged(connected: [mac])
        XCTAssertEqual(actions.receivedLink, "https://example.com")
        XCTAssertEqual(actions.receivedLinkDeviceID, phone)
    }

    // MARK: Icon, quitting, Update all

    func testARightClickOnTheIconOpensItsMenu() throws {
        let controller = MenuBarStatusController(content: NSHostingController(rootView: AnyView(Text("Bridgey").frame(width: 200, height: 120))))
        defer {
            controller.close(animated: false)
            NSStatusBar.system.removeStatusItem(controller.statusItem)
        }
        func press(_ type: NSEvent.EventType, _ flags: NSEvent.ModifierFlags = []) throws -> NSEvent {
            try XCTUnwrap(NSEvent.mouseEvent(with: type, location: .zero, modifierFlags: flags, timestamp: 1, windowNumber: 0, context: nil,
                                             eventNumber: 1, clickCount: 1, pressure: 1))
        }
        var event = try press(.rightMouseDown)
        var shown: [[String]] = []
        controller.reduceMotion = { true }
        controller.currentEvent = { event }
        controller.iconMenu = { [PopUpMenuItem(title: "Quit") {}] }
        controller.presentIconMenu = { menu, _ in shown.append(menu.items.map(\.title)) }
        controller.togglePanel()
        event = try press(.leftMouseDown, .control)
        controller.togglePanel()
        XCTAssertEqual(shown, [["Quit"], ["Quit"]])
        XCTAssertFalse(controller.isOpen)
        event = try press(.leftMouseDown)
        controller.togglePanel()
        XCTAssertTrue(controller.isOpen)
        XCTAssertEqual(shown.count, 2)
    }

    func testQuitAsksOnlyWhileFilesMove() {
        XCTAssertTrue(QuitConfirmation.asks(moving: true, restarting: false, systemQuit: false))
        XCTAssertFalse(QuitConfirmation.asks(moving: false, restarting: false, systemQuit: false))
        XCTAssertFalse(QuitConfirmation.asks(moving: true, restarting: true, systemQuit: false))
        XCTAssertFalse(QuitConfirmation.asks(moving: true, restarting: false, systemQuit: true))
    }

    func testLaterPutsOffTheseUpdatesOnly() {
        func plan(_ versions: [String: String]) -> UpdatePlan {
            UpdatePlan(entries: versions.sorted { $0.key < $1.key }.map { id, version in
                UpdatePlanEntry(id: id, name: id, isLocal: false, app: "1.0", build: 1, channel: .stable, kind: .update(to: version, toBuild: nil))
            })
        }
        let later = UpdateAllPostponement(plan(["a": "1.1", "b": "1.1"]), now: t0)
        XCTAssertTrue(later.covers(plan(["a": "1.1"]), now: t0.addingTimeInterval(60)), "a device that left changes nothing")
        XCTAssertFalse(later.covers(plan(["a": "1.2"]), now: t0.addingTimeInterval(60)))
        XCTAssertFalse(later.covers(plan(["a": "1.1", "c": "1.1"]), now: t0.addingTimeInterval(60)))
        XCTAssertFalse(later.covers(plan(["a": "1.1"]), now: t0.addingTimeInterval(UpdateAllPostponement.length)))
        XCTAssertFalse(UpdateAllDisplay(plan: plan(["a": "1.1"]), postponed: true).showsPanelCard)
        XCTAssertTrue(UpdateAllDisplay(plan: plan(["a": "1.1"])).showsPanelCard)
    }
}
