import AppKit
import Combine
import SwiftUI

struct BridgeyApp: App {
    @NSApplicationDelegateAdaptor(BridgeyAppDelegate.self) private var appDelegate
    @StateObject private var discovery: BonjourDiscovery
    @StateObject private var pairing: PairingCoordinator
    @StateObject private var settings: BridgeySettings
    private let settingsWindow: SettingsWindowController
    private let serviceProvider: BridgeyServiceProvider
    private let updater: AppUpdater

    init() {
        LegacyPreferences.migrateIfNeeded()
        // Popovers close on clicks in other apps; closed windows that stay on screen are taken off.
        WindowWatchdog.shared.start()
        // Before BridgeySettings writes anything: a pending reset, then setup or the review banner.
        SetupCenter.shared.prepareLaunch()
        let settings = BridgeySettings()
        _settings = StateObject(wrappedValue: settings)
        let discovery = BonjourDiscovery(deviceName: settings.deviceName)
        _discovery = StateObject(wrappedValue: discovery)
        let pairing = PairingCoordinator(deviceID: discovery.localDeviceID, deviceName: discovery.localDeviceName, settings: settings)
        pairing.observe(discovery)
        IntentHost.pairing = pairing
        SpeedTest.shared.host = pairing
        _pairing = StateObject(wrappedValue: pairing)
        let callServiceProvider = CallServiceProvider { [weak pairing] number in pairing?.sendCallWhenConnected(number, source: .service) }
        // Services: Call with Bridgey RR and Send to Phone with Bridgey (ShareAndServices.swift).
        let serviceProvider = BridgeyServiceProvider(calls: callServiceProvider) { payloads in
            QuickSendController.shared.present(payloads)
        }
        self.serviceProvider = serviceProvider
        NSApplication.shared.servicesProvider = serviceProvider
        QuickSendController.shared.attach(pairing: pairing)
        let updater = AppUpdater()
        self.updater = updater
        // Update all: this Mac's version and update state for phones, their requests, and runs from here.
        // Update all devices automatically goes first, so the run restored at launch can say how it ended.
        AutoUpdateCoordinator.shared.configure(pairing: pairing, updater: updater, updateAll: UpdateAllCoordinator.shared,
                                               localDeviceID: discovery.localDeviceID)
        UpdateAllCoordinator.shared.configure(pairing: pairing, updater: updater)
        AutoUpdateCoordinator.shared.start()
        // Let Bridgey handle copy and paste: Handoff follows the choice (or comes back after a reset), and
        // `BridgeyMac --handoff` is served from here.
        HandoffTakeover.shared.start()
        pairing.localAgentCodes.start()
        pairing.browserSupport.start()
        let settingsWindow = SettingsWindowController(discovery: discovery, pairing: pairing, settings: settings, updater: updater)
        self.settingsWindow = settingsWindow
        pairing.openSettingsPane = { [weak settingsWindow] pane in settingsWindow?.show(pane: pane) }
        #if DEBUG
        SettingsTestHooks.shared.start { [weak settingsWindow] pane in
            if let pane { settingsWindow?.show(pane: pane) } else { settingsWindow?.show() }
        }
        #endif
        appDelegate.configure { [weak pairing] number in pairing?.sendCallWhenConnected(number, source: .link) }
        // The Share extension's hand-off: what it put on the private pasteboard goes to the chooser.
        appDelegate.configure(onShare: { QuickSendController.shared.present(ShareHandoff.take()) })
        // A bridgey://pair link: Settings > Devices asks before anything connects.
        InviteLinkInbox.shared.onLink = { [weak pairing] link in
            pairing?.openSettingsPane?(.devices)
            pairing?.openInvite(link)
        }
        AccountWindows.shared.start(account: pairing.account, settings: settings)
        MenuBarHost.start(discovery: discovery, pairing: pairing, settings: settings, updater: updater, openSettings: settingsWindow.show)
        SetupCenter.shared.configure(discovery: discovery, pairing: pairing, settings: settings, updater: updater,
                                     openSettings: settingsWindow.show)
    }

    var body: some Scene {
        // The menu-bar icon and panel are AppKit (MenuBarStatus.swift): they open from code and take drops.
        // An App needs a scene; an uninserted MenuBarExtra shows nothing. A lone Settings scene is opened by
        // SwiftUI at launch as an empty "Bridgey by Round Robin Settings" window (seen in the 0.8 launch smoke).
        MenuBarExtra("Bridgey", systemImage: "link.circle", isInserted: .constant(false)) { EmptyView() }
    }
}

/// Owns the menu-bar icon, its panel and drops on the icon for the life of the app.
@MainActor
enum MenuBarHost {
    private static var status: MenuBarStatusController?
    private static var subscriptions: [AnyCancellable] = []

    static var isPanelOpen: Bool { status?.isOpen ?? false }

    private static var opening: AnyCancellable?

    /// Opens the panel from a notification: once the click that opened it is over, so that click does not close it. The
    /// click also brings Bridgey forward, and with it a window that takes the keyboard and would close the panel, so the
    /// panel waits for that, but not for ever.
    static func openPanel() {
        guard !NSApp.isActive else {
            DispatchQueue.main.async { status?.open(byDrag: false) }
            return
        }
        opening = NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification).map { _ in () }
            .merge(with: Just(()).delay(for: .milliseconds(400), scheduler: DispatchQueue.main))
            .first()
            .receive(on: DispatchQueue.main)
            .sink { _ in status?.open(byDrag: false) }
    }

    static func start(discovery: BonjourDiscovery, pairing: PairingCoordinator, settings: BridgeySettings, updater: AppUpdater,
                      openSettings: @escaping () -> Void) {
        guard status == nil else { return }
        let hosting = NSHostingController(rootView: AnyView(EmptyView()))
        let controller = MenuBarStatusController(content: hosting)
        hosting.rootView = AnyView(BridgeyPanel(discovery: discovery, pairing: pairing, settings: settings, updater: updater,
                                               presentation: controller.presentation, onOpenSettings: {
            controller.close()
            openSettings()
        }))
        Task { @MainActor [weak controller] in controller?.prepareContent() }
        controller.reduceMotion = { settings.reduceMotion || NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }
        controller.panelMotion = { settings.panelMotion }
        controller.panelLayout = {
            PanelLayout.shown(settings.panelLayout, onboardingDone: settings.hasCompletedOnboarding,
                              hasPairedDevice: !pairing.trustedDeviceIDs.isEmpty)
        }
        // Right-click: the short menu Mac users expect from a menu bar icon.
        controller.iconMenu = {
            let call = CallMark.menu(enabled: settings.globalFeatures[.callQuiet] == true, active: pairing.callMedia.manualActive) {
                pairing.callMedia.setManualCall($0)
            }
            return (call.isEmpty ? [] : call + [.separator]) + [
                PopUpMenuItem(title: L10n.text("transfers.window.title", fallback: "Transfers")) { pairing.showFileTransferWindow() },
                PopUpMenuItem(title: L10n.text("panel.settings", fallback: "Settings\u{2026}"), action: openSettings),
                .separator,
                PopUpMenuItem(title: L10n.text("panel.quit", fallback: "Quit Bridgey")) { NSApp.terminate(nil) },
            ]
        }
        QuitConfirmation.filesAreMoving = { pairing.fileTransfers.values.contains { $0.isBusy(now: Date()) } }
        QuitConfirmation.isUpdating = { if case .installing = updater.flow { return true } else { return false } }
        controller.onWillOpen = { pairing.activity.prune() }
        controller.onDidOpen = { [weak controller] in
            pairing.refreshNotificationAuthorization()
            controller?.presentation.refreshClipboard()
            // Conversations kept for a phone that is away keep the Messages button.
            pairing.loadKeptMessages()
            pairing.account.wake(opened: true)
        }
        status = controller
        MenuBarDropController.shared.attach(pairing: pairing, status: controller)
        Publishers.CombineLatest3(settings.$panelLayout, settings.$hasCompletedOnboarding, pairing.$trustedDeviceIDs)
            .receive(on: DispatchQueue.main)
            .sink { _ in controller.refreshLayout() }
            .store(in: &subscriptions)
        Publishers.CombineLatest3(pairing.$state, pairing.remoteInput.$active, pairing.macScreen.$active)
            .receive(on: DispatchQueue.main)
            .sink { state, active, screen in
                let symbol: String
                if active != nil || screen?.controlling == true {
                    symbol = "cursorarrow.rays"
                } else if screen != nil {
                    symbol = "rectangle.on.rectangle"
                } else if case .connected = state {
                    symbol = "link.circle.fill"
                } else {
                    symbol = "link.circle"
                }
                controller.setSymbol(symbol)
            }
            .store(in: &subscriptions)
    }
}
