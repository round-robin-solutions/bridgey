import AppKit
import SwiftUI
import XCTest
@testable import BridgeyMac

/// What is new in 1.2, light and dark, in English and Russian: guests, invites, contacts and call history, mailboxes,
/// the marked call, sends that wait to go on, updates passed on, and accounts. Drawn by AppKit in a window that is never
/// shown, because ImageRenderer leaves out native switches, choices and fields. Runs only when BRIDGEY_SCREENSHOT_DIR is set:
///   BRIDGEY_SCREENSHOT_DIR=/tmp/shots swift test --filter NewIn12Screenshots
@MainActor
final class NewIn12Screenshots: XCTestCase {
    private var directory: URL!
    private static let resources = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("Resources")
    private let phoneID = "11111111-1111-1111-1111-111111111111"
    private let guestID = "44444444-4444-4444-4444-444444444444"

    override func setUpWithError() throws {
        guard let path = ProcessInfo.processInfo.environment["BRIDGEY_SCREENSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set BRIDGEY_SCREENSHOT_DIR to render design screenshots")
        }
        directory = URL(fileURLWithPath: path, isDirectory: true).appendingPathComponent("new-in-1.2", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDown() {
        L10n.bundle = .main
        L10n.language = nil
        super.tearDown()
    }

    // MARK: Sample state

    private var panel: PanelModel {
        var model = DesignScreenshots().connectedModel
        model.rows = Array(model.rows.prefix(3))
        return model
    }

    private var guestRing: DeviceRing {
        DeviceRing(id: guestID, deviceID: guestID, name: "Galaxy S24", state: .connected, trusted: true, platform: "android", peer: nil,
                   guest: GuestView(left: GuestLeft(endsAt: 48 * 60_000, now: 0), own: true, acceptAll: false, takesText: true))
    }

    private var guestPanel: PanelModel {
        var model = panel
        model.rings.append(guestRing)
        model.guestAsks = [GuestAsk(id: "1", deviceID: guestID, deviceName: "Galaxy S24", name: "Holiday photos.zip", size: 48_300_000)]
        model.guestText = GuestText(id: "2", deviceID: guestID, deviceName: "Galaxy S24", text: "The door code is by the lift, second floor.")
        return model
    }

    private var pairingPanel: PanelModel {
        var model = panel
        model.pairingFlow = .verification(PairingPrompt(peerName: "Galaxy S24", code: "482913", token: "t"))
        model.state = model.pairingFlow
        return model
    }

    private var callPanel: PanelModel {
        var model = panel
        model.callsAvailable = true
        model.messagesUnread = 2
        model.callMediaEnabled = true
        model.callMediaManual = true
        return model
    }

    private var waitingPanel: PanelModel {
        var model = panel
        model.waiting = [
            PanelWaiting(deviceID: phoneID, device: "OnePlus 11", reason: .away, itemIDs: ["1"], name: "Site walkthrough.mov", onlyFiles: true, onlyTexts: false, stopped: true),
            PanelWaiting(deviceID: guestID, device: "Pixel Tablet", reason: .away, itemIDs: ["2", "3"], name: nil, onlyFiles: true, onlyTexts: false),
        ]
        return model
    }

    private let providers = [
        MailProvider(id: "gmail", name: "Gmail", host: "imap.gmail.com", port: 993, auth: .password, helpUrl: "https://example.com", stripSpaces: true),
        MailProvider(id: "microsoft", name: "Outlook.com or Microsoft 365", host: "graph.microsoft.com", port: 443, auth: .microsoft, helpUrl: "", stripSpaces: false),
        MailProvider(id: MailProvider.otherID, name: "", host: "", port: 993, auth: .password, helpUrl: "", stripSpaces: false),
    ]

    private func account(_ id: String, _ provider: String, _ user: String) -> MailAccount {
        MailAccount(id: id, provider: provider, user: user, host: "imap.example.com", port: 993)
    }

    private var mail: MailAccountsDisplay {
        MailAccountsDisplay(accounts: [account("1", "gmail", "anna.kapoor@example.com"), account("2", "microsoft", "studio@example.com"),
                                       account("3", MailProvider.otherID, "anna@studio.example")],
                            states: ["1": .connected, "2": .signInAgain, "3": .offline], providers: providers)
    }

    private var settings: SettingsModel {
        var model = SettingsSearchScreenshots().model
        model.guestDevices = [TrustedDeviceInfo(id: guestID, name: "Galaxy S24")]
        model.rings.append(guestRing)
        model.globalFeatures[.contactsSync] = true
        model.globalFeatures[.callHistorySync] = true
        model.deviceFeatures[phoneID, default: [:]][.contactsSync] = true
        model.mayForwardUpdates = Set(model.trustedDevices.map(\.id))
        model.updateForwarders = [phoneID]
        model.mailAccounts = mail
        model.settingsSyncEnabled = true
        return model
    }

    private var invite: MeshInvite {
        // Looks like a code; it is none.
        let rows = (0..<45).map { y in
            (0..<45).map { x in
                let corner = [(0, 0), (38, 0), (0, 38)].first { x >= $0.0 && x < $0.0 + 7 && y >= $0.1 && y < $0.1 + 7 }
                if let corner {
                    let (cx, cy) = (x - corner.0, y - corner.1)
                    return cx == 0 || cy == 0 || cx == 6 || cy == 6 || ((2...4).contains(cx) && (2...4).contains(cy)) ? "1" : "0"
                }
                return (x * 7 + y * 13 + x * y) % 5 < 2 ? "1" : "0"
            }.joined()
        }
        return MeshInvite(label: "invite2:x", secret: Data(count: 32), hash: "", name: "Mac", platform: "macos",
                          expiresAt: Date().addingTimeInterval(587), link: "bridgey://pair#x", qr: rows)
    }

    // MARK: Renders

    func testPanel() throws {
        try each { tag in
            for (name, model) in [("guest", guestPanel), ("pairing", pairingPanel), ("on-a-call", callPanel), ("waiting", waitingPanel)] {
                try write(StreamPanelView(model: model, actions: PanelActions()), width: StreamPanelView.width, name: "panel-\(name)-\(tag)")
            }
            try write(GuestChoice(time: .fourHours, set: { _ in }).padding(14), width: 320, name: "guest-choice-\(tag)")
        }
    }

    func testSettings() throws {
        try each { tag in
            for group in [SettingsGroup.devices, .phone, .app] {
                try write(VStack(alignment: .leading, spacing: 16) { SettingsGroupView(group: group, model: settings, actions: SettingsActions()) }
                    .padding(.horizontal, 40).padding(.vertical, 24)
                    .environment(\.settingsExpandAll, true), width: SettingsWindowView.size.width - 220, name: "settings-\(group.rawValue)-\(tag)")
            }
            var old = settings
            old.codeModel.available = false
            old.codeModel.needsNewerMacOS = true
            try write(CodesCard(model: old, actions: SettingsActions()).padding(24).environment(\.settingsExpandAll, true), width: 660, name: "codes-old-macos-\(tag)")
            try write(SyncQuestionView(phone: nil, use: {}, keep: {}), width: 400, name: "sync-question-\(tag)")
        }
    }

    func testSheets() throws {
        try each { tag in
            try write(MadeInviteSheet(invite: invite, cancel: {}), width: 300, name: "invite-\(tag)")
            var failed = mail
            failed.setup = .failed(.appPasswordNeeded)
            var other = mail
            other.providers = [providers[2]]
            other.savesPlainText = true
            var code = mail
            code.providers = [providers[1]]
            code.setup = .code(url: URL(string: "https://example.com")!, code: "F7KQ2MXPD")
            for (name, display) in [("add", mail), ("failed", failed), ("other", other), ("microsoft", code)] {
                try write(MailAccountSheet(display: display, account: nil, actions: MailAccountsActions(), openURL: { _ in }, close: {}),
                          width: MailAccountSheet.width, name: "mail-\(name)-\(tag)")
            }
        }
    }

    /// Switched off in every build until accounts are released (Edition.accountsEnabled); drawn from sample state all the same.
    func testAccounts() throws {
        var display = AccountDisplay()
        display.available = true
        display.hasServices = true
        let prompt = PairingPrompt(peerName: "Pixel 9", code: "605271", token: "t", invitedPlatform: "android")
        try each { tag in
            try write(AccountCard(display: display, actions: AccountActions()).padding(24), width: 660, name: "account-card-\(tag)")
            let steps: [(String, AccountStep)] = [("sign-in", .signIn(.create)), ("key", .key("7K2M-Q9XR-4TBV-H3WN-8PDC-J5FY-6ZGA")), ("code", .code(prompt)),
                                                  ("enter-key", .enterKey), ("unchecked", .unchecked), ("done", .done(onlyOne: true)), ("delete", .deleteAccount)]
            for (name, step) in steps {
                try write(AccountStepView(step: step, display: display, actions: AccountStepActions()), width: 460, name: "account-\(name)-\(tag)")
            }
            for (name, ask) in [("ask-request", AccountAsk.request(id: "1", platform: "android")), ("ask-code", .code(prompt))] {
                try write(AccountAskView(ask: ask, actions: AccountAskActions()), width: 460, name: "account-\(name)-\(tag)")
            }
        }
    }

    // MARK: Drawing

    private var dark = false

    private func each(_ body: (String) throws -> Void) throws {
        for language in ["en", "ru"] {
            L10n.bundle = try XCTUnwrap(Bundle(path: Self.resources.appendingPathComponent("\(language).lproj").path))
            L10n.language = language
            for scheme in [false, true] {
                dark = scheme
                try body("\(language)-\(scheme ? "dark" : "light")")
            }
        }
    }

    private func write<V: View>(_ view: V, width: CGFloat, name: String) throws {
        let hosting = NSHostingView(rootView: BrandRoot(reduceMotion: true) { view.frame(width: width).fixedSize(horizontal: false, vertical: true) }
            .background(dark ? Color(hex: 0x0A101D) : BrandPalette.light.bg)
            .environment(\.colorScheme, dark ? .dark : .light)
            .environment(\.locale, Locale(identifier: L10n.language == "ru" ? "ru_RU" : "en_GB")))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: width, height: 100), styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        window.contentView = hosting
        // Two passes: what appears with the view (onAppear, measured heights) is in the second.
        for _ in 0..<2 {
            hosting.frame.size = hosting.fittingSize
            hosting.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        }
        XCTAssertLessThanOrEqual(hosting.fittingSize.width, width + 1, "\(name) is wider than its place")
        let rep = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(hosting.bounds.width * 2), pixelsHigh: Int(hosting.bounds.height * 2),
                                                 bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                                                 bytesPerRow: 0, bitsPerPixel: 0))
        rep.size = hosting.bounds.size
        hosting.cacheDisplay(in: hosting.bounds, to: rep)
        try XCTUnwrap(rep.representation(using: .png, properties: [:])).write(to: directory.appendingPathComponent("\(name).png"))
        window.contentView = nil
    }
}
