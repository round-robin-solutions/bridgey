import AppKit
import SwiftUI
import XCTest
@testable import BridgeyMac

/// Settings > App > Panel layout: the stored choice, when Standard is used instead, and the window at both widths.
@MainActor
final class WidePanelTests: XCTestCase {
    private let t0 = Date(timeIntervalSince1970: 1_800_000_000)

    // MARK: The setting

    func testTheChoiceIsKeptAndAnythingUnknownIsStandard() throws {
        let suite = "WidePanelTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer {
            defaults.removePersistentDomain(forName: suite)
            BridgeyLog.policy = LoggingPolicy()
        }
        let settings = BridgeySettings(defaults: defaults)
        XCTAssertEqual(settings.panelLayout, .standard, "an older install never chose")
        settings.setPanelLayout(.wide)
        XCTAssertEqual(defaults.string(forKey: "panel.layout"), "wide")
        XCTAssertEqual(BridgeySettings(defaults: defaults).panelLayout, .wide)
        defaults.set("triple", forKey: "panel.layout")
        XCTAssertEqual(BridgeySettings(defaults: defaults).panelLayout, .standard)
    }

    func testStandardIsUsedWhereWideHasNothingToShowOrNoRoom() {
        XCTAssertEqual(PanelLayout.shown(.wide, onboardingDone: true, hasPairedDevice: true), .wide)
        XCTAssertEqual(PanelLayout.shown(.wide, onboardingDone: false, hasPairedDevice: true), .standard)
        XCTAssertEqual(PanelLayout.shown(.wide, onboardingDone: true, hasPairedDevice: false), .standard)
        XCTAssertEqual(PanelLayout.shown(.standard, onboardingDone: true, hasPairedDevice: true), .standard)
        XCTAssertEqual(PanelLayout.wide.fitting(nil), .wide)
        XCTAssertEqual(PanelLayout.wide.fitting(CGSize(width: 620, height: 490)), .wide)
        XCTAssertEqual(PanelLayout.wide.fitting(CGSize(width: 619, height: 900)), .standard)
        XCTAssertEqual(PanelLayout.wide.fitting(CGSize(width: 1_400, height: 489)), .standard)
        XCTAssertEqual(PanelLayout.standard.fitting(CGSize(width: 300, height: 300)), .standard)
    }

    // MARK: The window

    func testThePanelStaysUnderTheIconAndOnTheScreen() {
        // A second display to the left of the main one, with a Dock at the bottom.
        let visible = NSRect(x: -1_440, y: 70, width: 1_440, height: 805)
        func icon(_ x: CGFloat) -> NSRect { NSRect(x: x - 12, y: 877, width: 24, height: 22) }
        for layout in PanelLayout.allCases {
            let size = NSSize(width: layout.width, height: 440)
            let middle = MenuBarPanelPlacement.frame(size: size, icon: icon(-700), visible: visible)
            XCTAssertEqual(middle.midX, -700)
            XCTAssertEqual(middle.maxY, 873)
            XCTAssertEqual(middle.size, size)
            XCTAssertEqual(MenuBarPanelPlacement.frame(size: size, icon: icon(-30), visible: visible).maxX, -8)
            XCTAssertEqual(MenuBarPanelPlacement.frame(size: size, icon: icon(-1_420), visible: visible).minX, -1_432)
            let tall = MenuBarPanelPlacement.frame(size: NSSize(width: layout.width, height: 2_000), icon: icon(-700), visible: visible)
            XCTAssertEqual(tall.minY, visible.minY + 8)
            XCTAssertEqual(tall.maxY, 873)
        }
    }

    private struct Fixture: View {
        @ObservedObject var presentation: MenuBarPanelPresentation
        var body: some View { MenuBarPanelSurface { Color.clear.frame(width: presentation.layout.width, height: 200) } }
    }

    /// The window must not wait for a later turn: content in the other layout's width would show for a frame.
    func testAnOpenPanelChangesItsWidthInOneStep() throws {
        let hosting = NSHostingController(rootView: AnyView(EmptyView()))
        let controller = MenuBarStatusController(content: hosting)
        defer {
            controller.close(animated: false)
            NSStatusBar.system.removeStatusItem(controller.statusItem)
        }
        var chosen = PanelLayout.standard
        controller.reduceMotion = { true }
        controller.currentEvent = { nil }
        controller.panelLayout = { chosen }
        hosting.rootView = AnyView(Fixture(presentation: controller.presentation))
        // The menu bar places a new icon a few turns after it is made; until then it is below the screen, with no room.
        func hasRoom() -> Bool {
            guard let icon = controller.iconFrame, let screen = controller.statusItem.button?.window?.screen ?? NSScreen.main else { return false }
            return PanelLayout.wide.fitting(MenuBarPanelPlacement.room(icon: icon, visible: screen.visibleFrame)) == .wide
        }
        let deadline = Date(timeIntervalSinceNow: 3)
        while !hasRoom(), Date() < deadline { RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05)) }
        guard hasRoom() else { throw XCTSkip("no icon on a screen with room for the Wide layout") }
        controller.open(byDrag: false)
        XCTAssertEqual(controller.panel.frame.width, 360, accuracy: 1)
        let top = controller.panel.frame.maxY
        chosen = .wide
        controller.refreshLayout()
        XCTAssertTrue(controller.isOpen)
        XCTAssertEqual(controller.panel.frame.width, 620, accuracy: 1)
        XCTAssertEqual(controller.panel.frame.maxY, top, accuracy: 1)
        chosen = .standard
        controller.refreshLayout()
        XCTAssertEqual(controller.panel.frame.width, 360, accuracy: 1)
    }

    // MARK: The columns

    private func item(_ id: Int64, daysAgo: Double) -> ActivityItem {
        ActivityItem(id: id, kind: .fileReceived, deviceID: "phone", deviceName: "OnePlus 11", fileName: "\(id).pdf", preview: nil, appName: nil,
                     sensitive: false, automatic: false, count: 1, at: t0.addingTimeInterval(-daysAgo * 86_400), transferID: nil)
    }

    func testEarlierDaysFillTheRightColumnOnlyWithoutMedia() {
        let rows = streamRows([item(4, daysAgo: 0), item(3, daysAgo: 0), item(2, daysAgo: 1), item(1, daysAgo: 3)], now: t0)
        let split = WidePanelLayout.days(rows, besideMedia: false)
        XCTAssertEqual(split.newest.map(\.id), ["header:0", "item:4", "item:3"])
        XCTAssertEqual(split.older.map(\.id), ["header:1", "item:2", "header:2", "item:1"])
        XCTAssertEqual(WidePanelLayout.days(rows, besideMedia: true).newest, rows)
        XCTAssertTrue(WidePanelLayout.days(rows, besideMedia: true).older.isEmpty)
        XCTAssertTrue(WidePanelLayout.days(split.newest, besideMedia: false).older.isEmpty)
        XCTAssertTrue(WidePanelLayout.days([], besideMedia: false).newest.isEmpty)
    }

    func testTheWidePanelIs620PointsWideAndFitsTheScreen() {
        var model = DesignScreenshots().connectedModel
        model.panelLayout = .wide
        func size(_ limit: CGFloat?) -> NSSize {
            NSHostingController(rootView: MenuBarPanelSurface {
                BrandRoot(reduceMotion: true) { StreamPanelView(model: model, actions: PanelActions(), maximumHeight: limit) }
            }).sizeThatFits(in: NSSize(width: 360, height: 3_000))
        }
        XCTAssertEqual(size(nil).width, 620, accuracy: 0.5)
        XCTAssertLessThan(size(nil).height, PanelLayout.wideMinimumHeight, "no taller than its rows")
        model.codes = (1...5).map { LiveCodeCard(id: "\($0)", code: "48291\($0)", sender: "Bank", deviceName: "OnePlus 11", receivedAt: t0) }
        XCTAssertGreaterThan(size(nil).height, 600)
        XCTAssertLessThanOrEqual(size(600).height, 600.5)
    }
}
