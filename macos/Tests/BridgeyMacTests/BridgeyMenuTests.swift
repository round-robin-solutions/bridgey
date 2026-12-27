import AppKit
import XCTest
@testable import BridgeyMac

@MainActor
final class BridgeyMenuTests: XCTestCase {
    private let screen = NSRect(x: 0, y: 0, width: 1440, height: 900)

    private func item(_ title: String, enabled: Bool = true, submenu: [PopUpMenuItem]? = nil, _ action: @escaping () -> Void = {}) -> PopUpMenuItem {
        PopUpMenuItem(title: title, enabled: enabled, submenu: submenu, action: action)
    }

    // MARK: Placement

    func testAButtonsMenuFlipsAndShiftsToStayOnScreen() {
        let size = NSSize(width: 200, height: 300)
        let below = BridgeyMenuPlacement.under(NSRect(x: 100, y: 500, width: 120, height: 30), size: size, in: screen)
        XCTAssertEqual(below.frame, NSRect(x: 100, y: 194, width: 200, height: 300))
        XCTAssertEqual(below.pivot.y, 1)
        let above = BridgeyMenuPlacement.under(NSRect(x: 1_380, y: 100, width: 40, height: 30), size: size, in: screen)
        XCTAssertEqual(above.frame, NSRect(x: 1_232, y: 136, width: 200, height: 300))
        XCTAssertEqual(above.pivot.y, 0)
        // Room on neither side: over the button, whole. Taller than the screen: cut to it, and it scrolls.
        let middle = NSRect(x: 100, y: 440, width: 120, height: 30)
        XCTAssertEqual(BridgeyMenuPlacement.under(middle, size: NSSize(width: 200, height: 600), in: screen).frame.minY, 8)
        XCTAssertEqual(BridgeyMenuPlacement.under(middle, size: NSSize(width: 200, height: 2_000), in: screen).frame, NSRect(x: 100, y: 8, width: 200, height: 884))
    }

    func testARightClickMenuOpensAwayFromTheEdges() {
        let size = NSSize(width: 200, height: 300)
        XCTAssertEqual(BridgeyMenuPlacement.at(NSPoint(x: 100, y: 500), size: size, in: screen).frame.origin, NSPoint(x: 100, y: 200))
        XCTAssertEqual(BridgeyMenuPlacement.at(NSPoint(x: 1_400, y: 100), size: size, in: screen).frame.origin, NSPoint(x: 1_200, y: 100))
    }

    func testASubmenuOpensOnTheSideWithRoom() {
        let size = NSSize(width: 180, height: 200)
        func beside(_ x: CGFloat) -> NSPoint {
            BridgeyMenuPlacement.beside(NSRect(x: x, y: 200, width: 220, height: 400), row: NSRect(x: x + 6, y: 500, width: 208, height: 28),
                                        padding: 6, size: size, in: screen).frame.origin
        }
        XCTAssertEqual(beside(100), NSPoint(x: 316, y: 334))
        XCTAssertEqual(beside(1_200), NSPoint(x: 1_024, y: 334))
        let submenu = NSRect(x: 316, y: 300, width: 180, height: 200)
        XCTAssertTrue(BridgeyMenuPlacement.aims(from: NSPoint(x: 200, y: 500), to: NSPoint(x: 240, y: 480), at: submenu))
        XCTAssertFalse(BridgeyMenuPlacement.aims(from: NSPoint(x: 200, y: 500), to: NSPoint(x: 205, y: 400), at: submenu))
        XCTAssertFalse(BridgeyMenuPlacement.aims(from: NSPoint(x: 200, y: 500), to: NSPoint(x: 180, y: 500), at: submenu))
    }

    func testTheScreenIsTheOneTheButtonIsOn() {
        let screens = [screen, NSRect(x: -1_920, y: 200, width: 1_920, height: 1_080)]
        XCTAssertEqual(BridgeyMenuPlacement.screen(for: NSRect(x: -100, y: 300, width: 120, height: 20), among: screens), 1)
        XCTAssertEqual(BridgeyMenuPlacement.screen(for: NSRect(x: 700, y: 400, width: 0, height: 0), among: screens), 0)
        XCTAssertEqual(BridgeyMenuPlacement.screen(for: NSRect(x: 1_500, y: 950, width: 0, height: 0), among: screens), 0)
        XCTAssertNil(BridgeyMenuPlacement.screen(for: screen, among: []))
    }

    // MARK: Keyboard

    func testTheArrowsSkipWhatCannotBeChosen() {
        let items: [PopUpMenuItem] = [.header("Same Wi-Fi"), item("Ping"), .separator, item("Find", enabled: false), item("Send to", submenu: []), item("Disconnect")]
        XCTAssertEqual(BridgeyMenuKeyboard.next(after: nil, by: 1, in: items), 1)
        XCTAssertEqual(BridgeyMenuKeyboard.next(after: 1, by: 1, in: items), 5)
        XCTAssertEqual(BridgeyMenuKeyboard.next(after: 5, by: 1, in: items), 5)
        XCTAssertEqual(BridgeyMenuKeyboard.next(after: 5, by: -1, in: items), 1)
        XCTAssertEqual(BridgeyMenuKeyboard.next(after: nil, by: -1, in: items), 5)
        XCTAssertNil(BridgeyMenuKeyboard.next(after: nil, by: 1, in: [.separator, item("Off", enabled: false)]))
    }

    func testTypingFindsATitle() {
        let items = [item("Mute"), item("Message"), item("Mark as read", enabled: false), item("\u{00C9}mile"), item("Ping")]
        XCTAssertEqual(BridgeyMenuKeyboard.match("m", from: nil, in: items), 0)
        XCTAssertEqual(BridgeyMenuKeyboard.match("m", from: 0, in: items), 1)
        XCTAssertEqual(BridgeyMenuKeyboard.match("mm", from: 1, in: items), 0, "the same letter goes round")
        XCTAssertEqual(BridgeyMenuKeyboard.match("me", from: 0, in: items), 1)
        XCTAssertEqual(BridgeyMenuKeyboard.match("e", from: nil, in: items), 3)
        XCTAssertNil(BridgeyMenuKeyboard.match("mark", from: nil, in: items))
    }

    func testShortcutsReadAsInTheMenuBar() {
        XCTAssertEqual(PopUpMenuShortcut(key: "u", modifiers: [.command, .shift]).text, "\u{21E7}\u{2318}U")
        XCTAssertEqual(PopUpMenuShortcut(key: PopUpMenuShortcut.delete).text, "\u{2318}\u{232B}")
    }

    // MARK: The menu itself

    private func makeMenu() -> BridgeyMenu {
        _ = NSApplication.shared
        let menu = BridgeyMenu()
        menu.reduceMotion = { true }
        menu.voiceOver = { false }
        menu.needsKeyboard = { false }
        return menu
    }

    private func press(_ code: UInt16, _ characters: String = "", flags: NSEvent.ModifierFlags = []) throws -> NSEvent {
        try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 1, windowNumber: 0, context: nil,
                                       characters: characters, charactersIgnoringModifiers: characters, isARepeat: false, keyCode: code))
    }

    func testTheKeyboardMovesThroughASubmenuAndChooses() throws {
        let menu = makeMenu()
        defer { menu.close(animated: false) }
        var sent: [String] = []
        menu.open([item("Open"), .separator, item("Send to", submenu: [item("Phone") { sent.append("phone") }, item("Mac") { sent.append("mac") }])],
                  at: .pointer(NSPoint(x: 300, y: 500)), owner: nil)
        for code: UInt16 in [125, 125, 124] { XCTAssertTrue(menu.handle(try press(code))) }
        XCTAssertEqual(menu.levels.map(\.list.highlighted), [2, 0])
        XCTAssertTrue(menu.handle(try press(123)))
        XCTAssertEqual(menu.levels.map(\.list.highlighted), [2])
        for code: UInt16 in [124, 125, 36] { XCTAssertTrue(menu.handle(try press(code))) }
        XCTAssertFalse(menu.isOpen)
        RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        XCTAssertEqual(sent, ["mac"])
    }

    func testAShortcutChoosesAndAClickOutsideOnlyCloses() throws {
        let menu = makeMenu()
        defer { menu.close(animated: false) }
        var chosen = 0
        let items = [PopUpMenuItem(title: "Copy", shortcut: PopUpMenuShortcut(key: "c")) { chosen += 1 }]
        menu.open(items, at: .pointer(NSPoint(x: 300, y: 500)), owner: nil)
        let outside = try XCTUnwrap(NSEvent.mouseEvent(with: .leftMouseDown, location: NSPoint(x: -20_000, y: -20_000), modifierFlags: [], timestamp: 1,
                                                       windowNumber: 0, context: nil, eventNumber: 1, clickCount: 1, pressure: 1))
        XCTAssertTrue(menu.handle(outside), "nothing under it sees the click")
        XCTAssertFalse(menu.isOpen)
        XCTAssertFalse(menu.handle(outside), "a closed menu takes nothing")
        menu.open(items, at: .pointer(NSPoint(x: 300, y: 500)), owner: nil)
        XCTAssertTrue(menu.handle(try press(8, "c", flags: .command)))
        XCTAssertFalse(menu.isOpen)
        RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        XCTAssertEqual(chosen, 1)
    }

    func testTheMenuGoesWithItsWindow() {
        let menu = makeMenu()
        defer { menu.close(animated: false) }
        let window = NSWindow(contentRect: NSRect(x: 200, y: 200, width: 300, height: 200), styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        menu.open([item("Open")], at: .pointer(NSPoint(x: 300, y: 300)), owner: window)
        // Taller at the bottom, as the panel grows: its top left corner stays.
        window.setFrame(NSRect(x: window.frame.minX, y: window.frame.minY - 50, width: 300, height: window.frame.height + 50), display: false)
        XCTAssertTrue(menu.isOpen)
        window.setFrameOrigin(NSPoint(x: window.frame.minX + 40, y: window.frame.minY))
        XCTAssertFalse(menu.isOpen)
    }

    // MARK: The device chip

    private func ring(_ state: RingState, route: TransferRouteChip? = nil, held: Bool = false) -> DeviceRing {
        DeviceRing(id: "d1", deviceID: "d1", name: "OnePlus 11", state: state, trusted: true, platform: "android", peer: nil, route: route, held: held)
    }

    private func titles(_ ring: DeviceRing, _ offers: DeviceChipOffers = DeviceChipOffers(), battery: RemoteBatteryStatus? = nil, chosen: Bool? = nil,
                        actions: PanelActions = PanelActions()) -> [String] {
        DeviceChipMenu.items(for: ring, offers: offers, battery: battery, chosen: chosen, rediscovering: false, now: Date(), actions: actions)
            .map { $0.isSeparator ? "-" : $0.title }
    }

    func testADevicesMenuSaysHowItIsConnectedAndOffersWhatItSupports() {
        let wifi = TransferRouteChip(text: "Same Wi-Fi", style: .lan)
        let phone = DeviceChipOffers(ping: true, find: true, screen: true, photo: true, files: true)
        XCTAssertEqual(titles(ring(.connected, route: wifi), phone, battery: RemoteBatteryStatus(level: 82, isCharging: false)),
                       ["Same Wi-Fi \u{00B7} Battery 82%", "Ping", "Find", "-", "Show Screen", "Take a Photo", "Phone Files", "-", "Device Settings\u{2026}", "Disconnect"])
        XCTAssertEqual(titles(ring(.connected), DeviceChipOffers(ping: true, find: true, ringing: true, moving: true), chosen: false),
                       ["Connected", "Ping", "Stop", "-", "Use OnePlus 11", "Device Settings\u{2026}", "Disconnect (files are moving)"])
        XCTAssertEqual(titles(ring(.offline, held: true)), ["Disconnected", "Connect", "Look for devices again", "-", "Device Settings\u{2026}"])
        XCTAssertEqual(titles(ring(.offline)), ["Offline", "Device Settings\u{2026}"])
    }

    func testADevicesMenuActsOnThatDevice() throws {
        var calls: [String] = []
        var actions = PanelActions()
        actions.pingDevice = { calls.append("ping " + $0) }
        actions.findDevice = { calls.append("find " + $0) }
        actions.takePhotoWith = { calls.append("photo " + $0) }
        let items = DeviceChipMenu.items(for: ring(.connected), offers: DeviceChipOffers(ping: true, find: true, photo: true), battery: nil, chosen: nil,
                                         rediscovering: false, now: Date(), actions: actions)
        XCTAssertTrue(try XCTUnwrap(items.first).isHeader)
        for title in ["Ping", "Find", "Take a Photo"] { try XCTUnwrap(items.first { $0.title == title }).action() }
        XCTAssertEqual(calls, ["ping d1", "find d1", "photo d1"])
    }
}
