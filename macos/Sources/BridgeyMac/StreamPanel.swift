import AppKit
import Combine
import SwiftUI

/*
 * Direction B "Stream" menu-bar panel. Its sections are in PanelSections.swift; StandardPanelLayout.swift arranges them in
 * one column and WidePanelLayout.swift in two.
 *
 * The view draws from a plain `PanelModel`, so screenshots render it from sample state.
 */

enum RingingState: Equatable {
    /// The phone is ringing this Mac.
    case mac(String)
    /// This Mac is ringing the phone.
    case phone(String)
}

enum NotificationPrompt: Equatable { case request, openSettings }

struct PanelModel {
    var onboardingDone = true
    var panelLayout: PanelLayout = .standard
    /// Once after an update from before v0.10 setup: "See what's new and review your setup".
    var showsSetupReview = false
    var state: PairingState = .idle
    /// The pairing in progress only; drives the pairing card (PairingViews.swift).
    var pairingFlow: PairingState = .idle
    /// Allow pairing: seconds left (0: off), and a device that tried to pair while it was off.
    var pairingArmedSeconds = 0
    var pairingRequest: PairingRequest?
    var rings: [DeviceRing] = []
    /// Each connected phone's own battery, by device id.
    var batteries: [String: RemoteBatteryStatus] = [:]
    /// The phone single-target actions go to.
    var targetDeviceID: String?
    var transfers: [FileTransferRow] = []
    /// Finished transfers since the oldest one still moving began, newest first: how many of a batch are done.
    var recentTransfers: [TransferHistoryEntry] = []
    /// What waits for a device, one card each.
    var waiting: [PanelWaiting] = []
    /// Folder cards drawn expanded (screenshots; in the app the card's disclosure decides).
    var expandedTransfers: Set<String> = []
    /// The Clipboard and Transfers windows have something to show: their feature is on, or they still hold what was kept.
    var clipboardInDock = true
    var transfersInDock = true
    /// Files is on for this Mac, so the Tray can send what it collects.
    var trayInDock = true
    /// The phone Messages opens on, and its unread texts; nil when no phone has Text messages on or conversations kept here.
    var messagesPhone: String?
    var messagesUnread: Int?
    /// The phone Calls opens on; the Calls window is on and allowed for it at both ends.
    var callsPhone: String?
    var callsAvailable = false
    /// A device a file can be sent to, now or once it is back.
    var hasSendTargets = false
    var receivedLink: String?
    /// Guests' files waiting for an answer, and the last text a guest sent.
    var guestAsks: [GuestAsk] = []
    var guestText: GuestText?
    /// Who sent the link; nil when that device is not known any more.
    var receivedLinkFrom: String?
    var ringing: RingingState?
    var call: RemoteCallStatus?
    /// How Answer, Decline or Hang up pressed on this Mac is going.
    var callProgress: CallCardProgress?
    /// Permissions agents asked for, answered in Settings > Devices.
    var agentsWaiting: [AgentWaiting] = []
    /// Codes from messages and email: every live code (ten minutes each, at most five), newest first.
    var codes: [LiveCodeCard] = []
    /// Latest, use this one or Older, replaced, by card.
    var codeMarks: [String: CodeCardMark] = [:]
    /// Codes from messages > On this Mac: the model download, then "ready" until dismissed.
    var codeModel: CodeModelPanelState?
    var rows: [StreamRow] = []
    /// Phones that take Stop forwarding from this Mac (notification_app_off_draft1), by device ID.
    var appOffDevices: Set<String> = []
    /// Phones the Calls window can use now, by device ID: their call rows open it and call back.
    var callsDevices: Set<String> = []
    /// Phones whose files this Mac can browse now, by device ID.
    var browsablePhones: Set<String> = []
    var showPreviews = true
    var now = Date()
    var available: Set<BridgeyFeature> = []
    var clipboardLine: String?
    var clipboardHidden = false
    var status: String?
    /// The status line can be undone (Mute, Dismiss, Clear).
    var statusHasUndo = false
    var notificationPrompt: NotificationPrompt?
    /// What plays on every device (MediaCard.swift); nil when there is nothing to show.
    var mediaCard: MediaCardState?
    /// Quiet media during calls is on: the Calls button's menu can mark a call on this Mac.
    var callMediaEnabled = false
    /// A call is marked on this Mac.
    var callMediaManual = false
    /// The browser "Send the current tab" asks (Safari or Chrome), nil when none is running.
    var browserName: String?
    /// Phones whose screen this Mac can show (screen_draft1), by device ID, for Show Phone Screen.
    var screenPhones: Set<String> = []
    /// Ping, Find and Take a Photo by connected device, for its menu.
    var chipOffers: [String: DeviceChipOffers] = [:]
    /// Devices with files on the way, by ID: they cannot be disconnected just now.
    var movingDevices: Set<String> = []
    /// Automatic clipboard is running for the connected device.
    var autoClipboard = false
    /// "Look for devices again" is running.
    var rediscovering = false
    /// In-app update progress (Sparkle drives it; no system windows).
    var update: UpdateFlow = .idle
    var appVersion = ""
    /// Update all: this Mac and the phones connected to it.
    var updateAll = UpdateAllDisplay()
    /// The pairing file could not be loaded; phones wait until Try again succeeds.
    var pairingStoreIssue: PairingStoreIssue?

    var connectedName: String? {
        if case let .connected(_, name) = state { return name }
        return nil
    }

    var isConnected: Bool { connectedName != nil }

    /// More than one device is connected, so the panel says which one it sends to.
    var hasChoiceOfTarget: Bool { rings.filter { $0.state == .connected }.count > 1 }

    var transferCards: [PanelTransferCard] { panelTransferCards(transfers, history: recentTransfers) }

    var hasLiveCards: Bool {
        call != nil || !codes.isEmpty || codeModel != nil || ringing != nil || !guestAsks.isEmpty || guestText != nil || receivedLink != nil || updateAll.showsPanelCard || showsUpdateCard || !transfers.isEmpty || !waiting.isEmpty
    }

    var hasNotices: Bool {
        rings.isEmpty || showsPairingCard || showsAllowPairing || pairingStoreIssue != nil || showsSetupReview || notificationPrompt != nil
            || !agentsWaiting.isEmpty
    }

    var hasMedia: Bool { mediaCard != nil || callMediaManual }

    /// A pairing that runs or has failed, or a device that asked while pairing was off.
    var showsPairingCard: Bool {
        switch pairingFlow {
        case .idle, .connected: return pairingRequest != nil
        default: return true
        }
    }

    /// Allow pairing shows while it runs, and otherwise when pairing from a phone is likely: a device nearby that is not
    /// paired, or nothing paired yet. Not during a pairing, nor over a request card (that has its own Allow).
    var showsAllowPairing: Bool {
        switch pairingFlow {
        case .idle, .connected: break
        default: return false
        }
        if pairingArmedSeconds > 0 { return true }
        guard pairingRequest == nil else { return false }
        return rings.contains { !$0.trusted } || !rings.contains { $0.trusted }
    }

    /// The dock's buttons, in order.
    var dockItems: [PanelDockItem] {
        PanelDockItem.allCases.filter { item in
            switch item {
            case .messages: messagesUnread != nil
            case .calls: callsAvailable
            case .clipboard: clipboardInDock
            case .transfers: transfersInDock
            case .tray: trayInDock
            }
        }
    }

    /// The phone a window opens on: the picked device when it is one of `phones`, else the first of them. A click on a Mac
    /// must not take Messages and Calls away.
    static func phone(among phones: [String], picked: String?) -> String? { phones.first { $0 == picked } ?? phones.first }

    func deviceName(_ id: String?) -> String? { id.flatMap { id in rings.first { $0.deviceID == id }?.name } }

    /// Sparkle's own card, unless Update all already covers this Mac's update.
    var showsUpdateCard: Bool {
        guard update.showsInPanel else { return false }
        if updateAll.activeRun?.local != nil { return false }
        if updateAll.showsPanelCard, updateAll.plan.includesLocal {
            switch update {
            case .available, .ready: return false
            default: break
            }
        }
        return true
    }
}

struct PanelActions {
    var openSettings: () -> Void = {}
    /// Settings > Devices.
    var openDeviceSettings: () -> Void = {}
    var quit: () -> Void = {}
    var completeOnboarding: () -> Void = {}
    var openSetupReview: () -> Void = {}
    var dismissSetupReview: () -> Void = {}
    var connect: (DeviceRing) -> Void = { _ in }
    var disconnectDevice: (String) -> Void = { _ in }
    var selectDevice: (String) -> Void = { _ in }
    /// The code prompt's buttons name the prompt they belong to (its token).
    /// With a time, the other device is a guest here for that long.
    var confirm: (String, GuestTime?) -> Void = { _, _ in }
    var reject: (String) -> Void = { _ in }
    var cancel: () -> Void = {}
    var retryPairing: () -> Void = {}
    var allowPairing: () -> Void = {}
    var stopAllowingPairing: () -> Void = {}
    var dismissPairingRequest: () -> Void = {}
    var openLocalNetworkSettings: () -> Void = {}
    var sendClipboard: () -> Void = {}
    var dropFiles: ([URL]) -> Bool = { _ in false }
    var chooseFile: () -> Void = {}
    var showTransfers: () -> Void = {}
    /// The Clipboard History window (ClipboardHistoryWindow.swift).
    var openClipboardHistory: () -> Void = {}
    var sendLink: () -> Void = {}
    var sendBrowserTab: () -> Void = {}
    /// Show Phone Screen: nil is the selected phone.
    var showPhoneScreen: (String?) -> Void = { _ in }
    /// Calls the number on the clipboard.
    var call: () -> Void = {}
    /// From one device's own menu, whichever is selected.
    var pingDevice: (String) -> Void = { _ in }
    var findDevice: (String) -> Void = { _ in }
    var takePhotoWith: (String) -> Void = { _ in }
    var stopFinding: () -> Void = {}
    var media = MediaCardActions()
    var setManualCall: (Bool) -> Void = { _ in }
    var openLink: () -> Void = {}
    var dismissLink: () -> Void = {}
    var answerGuestFile: (String, Bool) -> Void = { _, _ in }
    var acceptAllFromGuest: (String, Bool) -> Void = { _, _ in }
    var guestTextDone: (String, Bool) -> Void = { _, _ in }
    var extendGuest: (String) -> Void = { _ in }
    var endGuest: (String) -> Void = { _ in }
    var cancelTransfer: (String) -> Void = { _ in }
    var cancelTransfers: ([String]) -> Void = { _ in }
    var cancelWaiting: ([String]) -> Void = { _ in }
    var dismissTransfers: ([String]) -> Void = { _ in }
    var retryTransfer: (String) -> Void = { _ in }
    var resumeTransfer: (String) -> Void = { _ in }
    var callAction: (RemoteCallAction) -> Void = { _ in }
    var copyCode: (String) -> Void = { _ in }
    var dismissCode: (String) -> Void = { _ in }
    /// Stream rows: Dismiss on every row, Clear on a day; Show Alerts, Mute, Stop forwarding and Notification Settings on
    /// alert rows; open, Show in Finder, Copy and dragging out on file rows; open and Call Back on call rows.
    var dismissActivity: (Int64) -> Void = { _ in }
    var clearActivity: ([Int64]) -> Void = { _ in }
    var openActivity: (ActivityItem) -> Void = { _ in }
    var revealActivity: (ActivityItem) -> Void = { _ in }
    var copyActivity: (ActivityItem) -> Void = { _ in }
    var activityFile: (ActivityItem) -> URL? = { _ in nil }
    var callBack: (ActivityItem) -> Void = { _ in }
    var undoStatus: () -> Void = {}
    var showAlerts: (ActivityItem) -> Void = { _ in }
    var muteAlertApp: (ActivityItem) -> Void = { _ in }
    var stopForwardingAlertApp: (ActivityItem) -> Void = { _ in }
    var openNotificationSettings: () -> Void = {}
    var codeModel = CodeModelPanelActions()
    var enableNotifications: () -> Void = {}
    var retryDevice: (String) -> Void = { _ in }
    var lookForDevices: () -> Void = {}
    var update = UpdateFlowActions()
    var updateAll = UpdateAllActions()
    var retryPairingStore: () -> Void = {}
    /// Files 2.0: the Phone files window (nil: the selected phone), the Tray, and Show in Finder for a transfer row.
    var openPhoneFiles: (String?) -> Void = { _ in }
    /// Text messages: the Messages window.
    var openMessages: () -> Void = {}
    var openCalls: () -> Void = {}
    var openTray: () -> Void = {}
    var showInFinder: (URL) -> Void = { _ in }
}

struct StreamPanelView: View {
    let model: PanelModel
    let actions: PanelActions
    /// The room on the screen; nil: as tall as it needs (screenshots).
    var maximumHeight: CGFloat? = nil
    @Environment(\.brand) private var c

    /// The Standard layout's.
    static let width: CGFloat = PanelLayout.standard.width

    var body: some View {
        layout
            .background(c.panel)
            // Menu-bar drops: device and Tray tiles while a drag hovers (SendSheet.swift).
            .overlay { DropTilesOverlay(model: model, actions: actions) }
    }

    @ViewBuilder private var layout: some View {
        switch model.panelLayout {
        case .standard: StandardPanelLayout(model: model, actions: actions, maximumHeight: maximumHeight)
        case .wide: WidePanelLayout(model: model, actions: actions, maximumHeight: maximumHeight)
        }
    }
}

// MARK: - Live panel

/// Builds the panel from the running app's objects.
struct BridgeyPanel: View {
    @ObservedObject var discovery: BonjourDiscovery
    @ObservedObject var pairing: PairingCoordinator
    @ObservedObject var waitingSends: WaitingSends
    @ObservedObject var settings: BridgeySettings
    @ObservedObject var activity: ActivityLog
    @ObservedObject var quickActions: QuickActions
    @ObservedObject var media: MediaController
    @ObservedObject var mediaDevices: MediaDevices
    @ObservedObject var updater: AppUpdater
    @ObservedObject var codeModel: CodeModelStore
    @ObservedObject var setupCenter = SetupCenter.shared
    @ObservedObject var updateAll = UpdateAllCoordinator.shared
    @ObservedObject var browserTab: BrowserTabReader
    @ObservedObject var camera: PhoneCamera
    @ObservedObject var phoneScreen: PhoneScreen
    @ObservedObject var presentation: MenuBarPanelPresentation
    @StateObject private var live: PanelLiveState
    let onOpenSettings: () -> Void
    @State private var now = Date()
    private let ticker = Timer.publish(every: 1, on: .main, in: .common).autoconnect()

    init(discovery: BonjourDiscovery, pairing: PairingCoordinator, settings: BridgeySettings, updater: AppUpdater,
         presentation: MenuBarPanelPresentation, onOpenSettings: @escaping () -> Void) {
        self.updater = updater
        self.discovery = discovery
        self.pairing = pairing
        waitingSends = pairing.waitingSends
        self.settings = settings
        activity = pairing.activity
        quickActions = pairing.quickActions
        media = pairing.mediaController
        mediaDevices = pairing.mediaDevices
        codeModel = pairing.codeModel
        browserTab = pairing.browserTab
        camera = pairing.camera
        phoneScreen = pairing.phoneScreen
        self.presentation = presentation
        _live = StateObject(wrappedValue: PanelLiveState(pairing: pairing))
        self.onOpenSettings = onOpenSettings
    }

    var body: some View {
        MenuBarPanelSurface {
            BrandRoot(reduceMotion: settings.reduceMotion) {
                StreamPanelView(model: model, actions: actions, maximumHeight: presentation.maximumHeight)
            }
        }
        .onChange(of: presentation.isPresented) { presented in
            if presented { now = Date() }
            mediaDevices.panelOpen = presented
        }
        .onAppear { mediaDevices.panelOpen = presentation.isPresented }
        .onReceive(presentation.isPresented ? ticker.eraseToAnyPublisher() : Empty<Date, Never>().eraseToAnyPublisher()) { date in
            presentation.refreshClipboard()
            // A copied code counts down "Clears in 42 s" and a code's age ("40 s ago") moves while its card is up;
            // otherwise once a minute is enough. Only when a line would change, never per frame.
            let codesMoved = pairing.liveCodeCards.contains { card in
                card.copiedLine(now: date) != card.copiedLine(now: now)
                    || codeRelativeTime(card.postedAt, now: date) != codeRelativeTime(card.postedAt, now: now)
            }
            if codesMoved || Calendar.current.component(.minute, from: date) != Calendar.current.component(.minute, from: now) { now = date }
        }
    }

    private var model: PanelModel {
        var model = PanelModel()
        model.onboardingDone = settings.hasCompletedOnboarding
        model.panelLayout = presentation.layout
        model.showsSetupReview = setupCenter.showsReviewBanner
        model.state = pairing.state
        model.pairingFlow = pairing.pairingCard
        model.pairingArmedSeconds = pairing.armedRemainingSeconds
        model.pairingRequest = pairing.pairingRequest
        model.rings = deviceRings(trusted: pairing.trustedDevices, peers: discovery.peers + pairing.tailnetPeers, connected: pairing.connectedPhones,
                                  pairing: pairing.pairingFlow, reconnecting: pairing.reconnectStates,
                                  routes: Dictionary(pairing.connectedPhones.compactMap { phone in
                                      pairing.deviceRoute(for: phone.id).map { (phone.id, $0) }
                                  }, uniquingKeysWith: { $1 }),
                                  held: pairing.disconnectHold, known: devicePlatforms(pairing)).map(pairing.withGuest)
        model.rediscovering = pairing.isRediscovering
        model.batteries = Dictionary(pairing.connectedPhones.compactMap { phone in
            pairing.isFeatureAvailable(.battery, for: phone.id) ? phone.state.battery.map { (phone.id, $0) } : nil
        }, uniquingKeysWith: { $1 })
        if case let .connected(deviceID, _) = pairing.state { model.targetDeviceID = deviceID }
        model.transfers = liveTransfers(pairing.fileTransfers).filter { $0.active || !live.dismissedTransfers.contains($0.id) }
        let moving = model.transfers.filter(\.active)
        if moving.count > 1, let start = transferRunStart(moving) {
            model.recentTransfers = Array(pairing.transferHistory.entries.prefix(while: { $0.date >= start }))
        }
        model.waiting = PanelWaiting.cards(waitingSends.items, deviceName: { pairing.phoneName($0) }, reason: { pairing.waitingReason($0) })
        // What was kept outlives the connection, a restart and the feature's switch, so its button does too.
        let files = settings.globalFeatures[.files] != false
        model.transfersInDock = files || !pairing.fileTransfers.isEmpty || !pairing.transferHistory.entries.isEmpty
        model.trayInDock = files
        model.clipboardInDock = settings.globalFeatures[.clipboard] != false || !pairing.clipboardHistory.entries.isEmpty
        let calling = pairing.connectedPhones.map(\.id).filter { pairing.callsAvailable(for: $0) }
        model.messagesPhone = PanelModel.phone(among: pairing.messagesPhones.map(\.id), picked: model.targetDeviceID)
        model.messagesUnread = model.messagesPhone.map { pairing.textMessages.unreadCount($0) }
        model.callsPhone = PanelModel.phone(among: calling, picked: model.targetDeviceID)
        model.callsAvailable = model.callsPhone != nil
        model.hasSendTargets = !allSendTargets(pairing).isEmpty
        model.movingDevices = Set(moving.compactMap(\.deviceID))
        model.callsDevices = Set(calling)
        model.browsablePhones = Set(pairing.browsePhones().filter(\.browsable).map(\.id))
        if case let .connected(deviceID, _) = pairing.state {
            model.autoClipboard = pairing.isFeatureAvailable(.clipboard) && settings.isAutoClipboardEnabled(for: deviceID)
        }
        model.guestAsks = pairing.guestAsks
        model.guestText = pairing.guestText
        model.receivedLink = quickActions.receivedLink
        model.receivedLinkFrom = quickActions.receivedLinkDeviceID.map { pairing.phoneName($0) }
        if pairing.macRinging {
            model.ringing = .mac(pairing.macRingingFrom.map { pairing.phoneName($0) } ?? L10n.text("stream.device.unknown", fallback: "your device"))
        } else if let phone = pairing.connectedPhones.first(where: \.state.ringing) {
            // Whichever phone rings, selected or not: Stop stops them all.
            model.ringing = .phone(phone.name)
        }
        model.call = pairing.remoteCall ?? pairing.lostCall
        model.callProgress = pairing.callProgress.flatMap { progress in model.call.map(progress.isAbout) == true ? progress : nil }
        model.agentsWaiting = pairing.agentsWaiting
        model.codes = Array(pairing.liveCodeCards.prefix(CodeCards.maximumLive))
        model.codeMarks = pairing.liveCodeMarks
        model.codeModel = CodeModelPanelState.shown(download: codeModel.download, finished: codeModel.justFinished)
        model.rows = streamRows(activity.items, now: now)
        model.appOffDevices = Set(pairing.connectedPhones.map(\.id).filter { pairing.notificationAppOffAvailable(for: $0) })
        model.showPreviews = settings.showActivityPreviews
        model.now = now
        model.available = Set(BridgeyFeature.allCases.filter { pairing.isFeatureAvailable($0) })
        // Send clipboard to a guest that knows guests sends the text to read there.
        if pairing.targetTakesGuestText { model.available.insert(.clipboard) }
        model.clipboardLine = presentation.clipboard.line
        model.clipboardHidden = presentation.clipboard.hidden
        model.status = live.status.map { StatusText.localized($0.text) }
        model.statusHasUndo = live.undo != nil
        if pairing.isFeatureAvailable(.notifications) && !pairing.notificationsAuthorized {
            model.notificationPrompt = pairing.notificationPermissionDetermined ? .openSettings : .request
        }
        let platforms = devicePlatforms(pairing)
        model.mediaCard = mediaDevices.card(devices: pairing.connectedPhones.map { (id: $0.id, name: pairing.phoneName($0.id), platform: platforms[$0.id]) },
                                            player: media.player, choices: media.choices, live: presentation.isPresented)
        model.callMediaEnabled = settings.globalFeatures[.callQuiet] == true
        model.callMediaManual = pairing.callMedia.manualActive
        model.browserName = browserTab.browser?.name
        model.screenPhones = Set(pairing.connectedPhones.map(\.id).filter { pairing.screenAvailable(for: $0) })
        model.chipOffers = Dictionary(uniqueKeysWithValues: pairing.connectedPhones.map { ($0.id, pairing.chipOffers(for: $0.id)) })
        model.update = updater.flow
        model.updateAll = updateAll.display(now: now)
        model.appVersion = updater.shortVersion
        model.pairingStoreIssue = pairing.pairingStoreIssue
        return model
    }

    private var actions: PanelActions {
        var actions = PanelActions()
        let rows = PanelActivityActions(pairing: pairing, live: live)
        actions.openSettings = onOpenSettings
        actions.openDeviceSettings = { pairing.openSettingsPane?(.devices) }
        actions.quit = { NSApplication.shared.terminate(nil) }
        // Get started on the first-run card opens setup (SetupWindow.swift), which completes it.
        actions.completeOnboarding = { setupCenter.startSetup() }
        actions.openSetupReview = { setupCenter.openReviewBanner() }
        actions.dismissSetupReview = { setupCenter.dismissReviewBanner() }
        actions.connect = { ring in
            guard let host = ring.peer?.host, let port = ring.peer?.port else { return }
            pairing.pair(host: host, port: port, peerName: ring.name, deviceIDHint: ring.peer?.deviceIDHint,
                         addresses: ring.peer?.addresses ?? [])
        }
        actions.disconnectDevice = { pairing.disconnect(deviceID: $0, hold: true) }
        actions.selectDevice = { pairing.selectDevice($0) }
        actions.confirm = { pairing.confirm(token: $0, guest: $1) }
        actions.answerGuestFile = { pairing.answerGuestFile($0, accept: $1) }
        actions.acceptAllFromGuest = { pairing.acceptAllFromGuest($0, on: $1) }
        actions.guestTextDone = { pairing.guestTextDone($0, copy: $1) }
        actions.extendGuest = { pairing.extendGuest($0) }
        actions.endGuest = { pairing.endGuest($0) }
        actions.reject = { pairing.reject(token: $0) }
        actions.cancel = { pairing.cancel() }
        actions.retryPairing = { pairing.retryPairing() }
        actions.allowPairing = { pairing.armPairing() }
        actions.stopAllowingPairing = { pairing.disarmPairing() }
        actions.dismissPairingRequest = { pairing.dismissPairingRequest() }
        actions.openLocalNetworkSettings = {
            if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork") {
                NSWorkspace.shared.open(url)
            }
        }
        actions.sendClipboard = { pairing.sendClipboard() }
        actions.dropFiles = { urls in
            guard let target = model.targetDeviceID else { return false }
            return SendDispatcher.send(urls: urls, to: target, pairing: pairing) != nil
        }
        actions.chooseFile = { SendSheetController.show(pairing: pairing, deviceID: model.targetDeviceID) }
        actions.showTransfers = { pairing.showFileTransferWindow() }
        actions.openClipboardHistory = { ClipboardHistoryWindowController.show(pairing: pairing) }
        actions.sendLink = { quickActions.sendClipboardLink() }
        // macOS asks for Automation to the browser on first use; the Permissions explainer comes first.
        actions.sendBrowserTab = { setupCenter.explainThen(.browserAutomation) { pairing.sendBrowserTab() } }
        actions.showPhoneScreen = { pairing.showPhoneScreen(with: $0) }
        actions.call = { pairing.sendCallFromClipboard() }
        actions.pingDevice = { id in pairing.withIntentTarget(id) { pairing.sendPing() } }
        actions.findDevice = { id in pairing.withIntentTarget(id) { pairing.findAndroid() } }
        actions.takePhotoWith = { pairing.takePhoto(with: $0) }
        actions.stopFinding = { pairing.stopFinding() }
        actions.media = MediaCardActions(select: { mediaDevices.select($0) }, send: { mediaDevices.send($0, to: $1) },
                                         setPlayer: { media.player = $0 }, dismissNote: { mediaDevices.dismissNote($0) })
        actions.setManualCall = { pairing.callMedia.setManualCall($0) }
        actions.openLink = { quickActions.openLink() }
        actions.dismissLink = { quickActions.dismissLink() }
        actions.cancelTransfer = { pairing.cancelFileTransfer(id: $0) }
        actions.cancelTransfers = { pairing.cancelTransfers($0) }
        actions.cancelWaiting = { waitingSends.remove(Set($0)) }
        actions.dismissTransfers = { live.dismissTransfers($0) }
        actions.retryTransfer = { pairing.retryFileTransfer(id: $0) }
        actions.resumeTransfer = { pairing.resumeFolderTransfer(id: $0) }
        actions.callAction = { pairing.performRemoteCallAction($0) }
        actions.copyCode = { pairing.copyCode(reference: $0) }
        actions.dismissCode = { pairing.dismissLiveCode($0) }
        actions.dismissActivity = { id in
            let removed = activity.items.filter { $0.id == id }
            guard !removed.isEmpty else { return }
            pairing.dismissActivity(id)
            live.show(L10n.text("stream.dismissed", fallback: "Dismissed")) { activity.restore(removed) }
        }
        actions.clearActivity = { ids in
            let cleared = Set(ids), removed = activity.items.filter { cleared.contains($0.id) }
            guard !removed.isEmpty else { return }
            activity.remove(ids: cleared)
            live.show(L10n.text("stream.cleared", fallback: "Cleared")) { activity.restore(removed) }
        }
        actions.openActivity = { rows.open($0) }
        actions.revealActivity = { rows.reveal($0) }
        actions.copyActivity = { rows.copy($0) }
        actions.activityFile = { rows.file($0) }
        actions.callBack = { rows.callBack($0) }
        actions.undoStatus = { live.performUndo() }
        actions.muteAlertApp = { item in
            guard let package = item.packageName else { return }
            let removed = activity.items.filter { $0.kind == .notificationsShown && $0.packageName == package }
            pairing.muteAlertApp(item)
            live.show(String(format: L10n.text("stream.muted", fallback: "%@ muted"), item.appName ?? package)) {
                settings.unmuteAlertApp(package)
                activity.restore(removed)
            }
        }
        actions.stopForwardingAlertApp = { pairing.stopForwardingAlertApp($0) }
        // Bridgey's own page: muted apps and Unmute are there, not in System Settings.
        actions.openNotificationSettings = { pairing.openSettingsPane?(.notifications) }
        actions.showAlerts = { pairing.openAlerts(for: AppAlertsFilter($0)) }
        actions.codeModel = CodeModelPanelActions(
            pause: { codeModel.pause() }, resume: { codeModel.resume() }, cancel: { codeModel.cancel() },
            retry: { codeModel.retry() }, dismiss: { codeModel.dismissFinished() }
        )
        actions.enableNotifications = { pairing.enableNotifications() }
        actions.retryDevice = { pairing.retryNow(deviceID: $0) }
        actions.lookForDevices = { pairing.lookForDevices() }
        actions.update = updater.flowActions
        actions.updateAll = updateAll.actions
        actions.retryPairingStore = { pairing.retryPairingStore() }
        actions.openPhoneFiles = { PhoneFilesWindowController.show(pairing: pairing, phoneID: $0) }
        actions.openMessages = { MessagesWindowController.show(pairing: pairing, phoneID: model.messagesPhone) }
        actions.openCalls = { CallsWindowController.show(pairing: pairing, phoneID: model.callsPhone) }
        actions.openTray = { TrayController.show(pairing: pairing) }
        actions.showInFinder = { NSWorkspace.shared.activateFileViewerSelecting([$0]) }
        return actions
    }
}

/// What the send bar shows: the first line of the clipboard, never stored.
struct PasteboardPreview: Equatable {
    var changeCount = -1
    var line: String?
    var hidden = false

    @MainActor static func current(previous: PasteboardPreview? = nil) -> PasteboardPreview {
        let pasteboard = AppPasteboard.current
        if let previous, previous.changeCount == pasteboard.changeCount { return previous }
        // A clipboard offer from the phone: describe it; reading it would fetch it.
        if ClipboardOwnWrite.matches(pasteboard.changeCount) {
            return PasteboardPreview(changeCount: pasteboard.changeCount, line: ClipboardOwnWrite.description(), hidden: false)
        }
        let types = (pasteboard.types ?? []).map(\.rawValue)
        if clipboardTypesAreSecret(types) {
            return PasteboardPreview(changeCount: pasteboard.changeCount, line: "", hidden: true)
        }
        if types.contains(NSPasteboard.PasteboardType.fileURL.rawValue) {
            let names = (pasteboard.pasteboardItems ?? []).compactMap { $0.string(forType: .fileURL).flatMap(URL.init(string:))?.lastPathComponent }
            if names.count > 1 {
                let line = String.localizedStringWithFormat(L10n.text("send.own.files", fallback: "%d files"), names.count)
                return PasteboardPreview(changeCount: pasteboard.changeCount, line: line, hidden: false)
            }
            if let name = names.first {
                return PasteboardPreview(changeCount: pasteboard.changeCount, line: ActivityHistory.preview(name), hidden: false)
            }
        }
        let text = pasteboard.string(forType: .string).map { String($0.prefix(2_000)) }
        if text == nil, ClipboardContentReader.imageTypes.contains(where: { types.contains($0.type.rawValue) }) {
            return PasteboardPreview(changeCount: pasteboard.changeCount, line: L10n.text("send.own.image", fallback: "Image"), hidden: false)
        }
        return PasteboardPreview(changeCount: pasteboard.changeCount, line: ActivityHistory.preview(text), hidden: false)
    }
}
