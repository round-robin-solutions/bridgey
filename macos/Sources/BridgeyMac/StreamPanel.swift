import AppKit
import Combine
import SwiftUI

/*
 * Direction B "Stream" menu-bar panel, 360 pt wide. Reading order: device chips (ring style
 * shows the route), then live cards that need an action now, then what moved, newest first,
 * then quick actions and the send bar (the one main action: send the clipboard, or drop a file). With more than the
 * screen has room for, everything between the brand row and the send bar scrolls.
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
    /// Once after an update from before v0.10 setup: "See what's new and review your setup".
    var showsSetupReview = false
    var state: PairingState = .idle
    /// The pairing in progress only; drives the pairing card (PairingViews.swift).
    var pairingFlow: PairingState = .idle
    /// Allow pairing: seconds left (0: off), and a device that tried to pair while it was off.
    var pairingArmedSeconds = 0
    var pairingRequest: PairingRequest?
    var rings: [DeviceRing] = []
    var battery: RemoteBatteryStatus?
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
    var hasTransferHistory = false
    /// Text messages: unread texts on the target phone; nil when Text messages is not available.
    var messagesUnread: Int?
    /// The Calls window is on and allowed for the selected phone at both ends.
    var callsAvailable = false
    var receivedLink: String?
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
    var mediaPlayer: MediaPlayer = .off
    var mediaChoices: [MediaPlayer] = MediaPlayer.fixed
    var mediaDetail = ""
    /// What plays on every device (MediaCard.swift); nil when there is nothing to show.
    var mediaCard: MediaCardState?
    var callMediaEnabled = false
    var callMediaManual = false
    /// The browser "Send the current tab" asks (Safari or Chrome), nil when none is running.
    var browserName: String?
    /// The selected phone takes photos for this Mac (camera_draft1): its name, for Phone > Take Photo.
    var cameraPhone: String?
    /// Phones whose screen this Mac can show (screen_draft1), by device ID, for Show Phone Screen.
    var screenPhones: Set<String> = []
    /// The selected phone's name when its screen can be shown, for Phone > Show Screen.
    var screenPhone: String?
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
    var confirm: (String) -> Void = { _ in }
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
    var takePhoto: () -> Void = {}
    /// Show Phone Screen: nil is the selected phone.
    var showPhoneScreen: (String?) -> Void = { _ in }
    var call: () -> Void = {}
    var ping: () -> Void = {}
    var find: () -> Void = {}
    var stopFinding: () -> Void = {}
    var setPlayer: (MediaPlayer) -> Void = { _ in }
    var refreshMedia: () -> Void = {}
    var media = MediaCardActions()
    var setManualCall: (Bool) -> Void = { _ in }
    var openLink: () -> Void = {}
    var dismissLink: () -> Void = {}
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
    /// Files 2.0: the Phone files window (nil: the selected phone), the History window, the Tray, and Show in Finder for a
    /// transfer row.
    var openPhoneFiles: (String?) -> Void = { _ in }
    var openTransferHistory: () -> Void = {}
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
    @Environment(\.brandReduceMotion) private var reduce

    static let width: CGFloat = 360
    /// The stream shows about five rows and scrolls the rest.
    static let maximumStreamHeight: CGFloat = 36 + 44 * 5 + 8
    /// The brand row, the send bar and the footer, which never scroll away.
    static let fixedHeight: CGFloat = 52 + 76 + 40

    var body: some View {
        VStack(spacing: 0) {
            PanelHeader(onOpenSettings: actions.openSettings)
            if !model.onboardingDone {
                WelcomeCard(onContinue: actions.completeOnboarding)
                    .padding(12)
            } else {
                PanelScroll(limit: maximumHeight.map { max(120, $0 - Self.fixedHeight) }) { main }
                SendBar(model: model, actions: actions)
                    .padding(12)
            }
            footer
        }
        .frame(width: Self.width)
        .background(c.panel)
        // Menu-bar drops: device and Tray tiles while a drag hovers (SendSheet.swift).
        .overlay { DropTilesOverlay(model: model, actions: actions) }
    }

    @ViewBuilder private var main: some View {
        if model.rings.isEmpty {
            SearchingCard(rediscovering: model.rediscovering, onLookAgain: actions.lookForDevices)
                .padding(.horizontal, 12)
                .padding(.top, 12)
        } else {
            DeviceChips(rings: model.rings, batteries: model.batteries, targetDeviceID: model.targetDeviceID,
                        movingDevices: model.movingDevices, rediscovering: model.rediscovering,
                        now: model.now, screenPhones: model.screenPhones, browsablePhones: model.browsablePhones, actions: actions)
                .padding(.top, 12)
        }
        stateCard
        if let issue = model.pairingStoreIssue {
            NoticeBanner(
                symbol: "key",
                text: pairingStoreIssueText(issue),
                button: L10n.text("action.retry", fallback: "Retry"),
                action: actions.retryPairingStore
            )
            .padding(.horizontal, 12)
            .padding(.top, 12)
        }
        if model.showsSetupReview {
            SetupReviewBanner(onOpen: actions.openSetupReview, onDismiss: actions.dismissSetupReview)
                .padding(.horizontal, 12)
                .padding(.top, 12)
        }
        if let prompt = model.notificationPrompt {
            NoticeBanner(
                symbol: "bell.badge",
                text: L10n.text("panel.notifications.prompt", fallback: "Allow notifications on this Mac to see your phone\u{2019}s alerts."),
                button: prompt == .request
                    ? L10n.text("panel.notifications.enable", fallback: "Allow")
                    : L10n.text("panel.notifications.settings", fallback: "Open Settings"),
                action: actions.enableNotifications
            )
            .padding(.horizontal, 12)
            .padding(.top, 12)
        }
        if !model.agentsWaiting.isEmpty {
            NoticeBanner(
                symbol: "terminal",
                text: AgentsText.waitingLine(model.agentsWaiting),
                button: L10n.text("action.open", fallback: "Open"),
                action: actions.openDeviceSettings
            )
            .padding(.horizontal, 12)
            .padding(.top, 12)
        }
        LiveCards(model: model, actions: actions)
        StreamList(rows: model.rows, showPreviews: model.showPreviews, now: model.now, hasLiveCards: hasLiveCards,
                   appOffDevices: model.appOffDevices, callsDevices: model.callsDevices, actions: actions)
        if model.callMediaEnabled {
            CallMediaManualPanelRow(active: model.callMediaManual) { actions.setManualCall(!model.callMediaManual) }
                .padding(.horizontal, 12)
                .padding(.top, 10)
        }
        if model.isConnected {
            QuickActionBar(model: model, actions: actions)
                .padding(.horizontal, 12)
                .padding(.top, 10)
        }
        // Files 2.0 entries: Phone files and History (PhoneFilesWindow.swift), send sheet and Tray (SendSheet.swift).
        PhoneFilesPanelEntry(model: model, actions: actions)
        MessagesPanelEntry(model: model, actions: actions)
        SendPanelEntry(model: model, actions: actions)
    }

    private var hasLiveCards: Bool {
        !model.transfers.isEmpty || !model.waiting.isEmpty || model.receivedLink != nil || model.ringing != nil || model.call != nil || !model.codes.isEmpty || model.codeModel != nil || model.showsUpdateCard || model.updateAll.showsPanelCard
    }

    @ViewBuilder private var stateCard: some View {
        switch model.pairingFlow {
        case .idle, .connected:
            if let request = model.pairingRequest {
                CardShell {
                    PairingRequestContent(request: request, onAllow: actions.allowPairing, onDismiss: actions.dismissPairingRequest)
                }
                .padding(.horizontal, 12)
                .padding(.top, 12)
            }
        default:
            CardShell {
                PairingFlowContent(state: model.pairingFlow, actions: PairingFlowActions(
                    confirm: actions.confirm, reject: actions.reject, cancel: actions.cancel, retry: actions.retryPairing,
                    openLocalNetworkSettings: actions.openLocalNetworkSettings
                ))
            }
            .padding(.horizontal, 12)
            .padding(.top, 12)
        }
        if showsAllowPairing {
            AllowPairingRow(armedSeconds: model.pairingArmedSeconds, onAllow: actions.allowPairing, onStop: actions.stopAllowingPairing)
                .padding(.horizontal, 12)
                .padding(.top, 8)
        }
    }

    /// Allow pairing shows while it runs, and otherwise when pairing from a phone is likely: a device nearby that is not
    /// paired, or nothing paired yet. Not during a pairing, nor over a request card (that has its own Allow).
    private var showsAllowPairing: Bool {
        switch model.pairingFlow {
        case .idle, .connected: break
        default: return false
        }
        if model.pairingArmedSeconds > 0 { return true }
        guard model.pairingRequest == nil else { return false }
        return model.rings.contains { !$0.trusted } || !model.rings.contains { $0.trusted }
    }

    private var footer: some View {
        HStack {
            // Always here, connected or not: the history is kept on this Mac.
            Button(L10n.text("cliphistory.menu", fallback: "Clipboard History\u{2026}"), action: actions.openClipboardHistory)
            Spacer()
            Button(L10n.text("panel.quit", fallback: "Quit Bridgey"), action: actions.quit)
        }
        .buttonStyle(.plain)
        .font(BrandFont.body(13))
        .foregroundStyle(c.on2)
        .padding(.horizontal, 16)
        .frame(height: 40)
        .overlay(alignment: .top) { Rectangle().fill(c.olv).frame(height: 1) }
    }
}

/// The panel between the brand row and the send bar: as tall as it needs, and scrolling once the screen has no more room,
/// so the send bar, Clipboard History and Quit are always in reach.
private struct PanelScroll<Content: View>: View {
    /// Nil: never scrolls.
    let limit: CGFloat?
    @ViewBuilder let content: Content
    @Environment(\.snapshotRendering) private var snapshot

    var body: some View {
        if let limit, !snapshot {
            ScrollView(.vertical) {
                VStack(spacing: 0) { content }
            }
            .modifier(StillWhenItFits())
            .frame(maxHeight: limit)
            .fixedSize(horizontal: false, vertical: true)
        } else {
            VStack(spacing: 0) { content }
        }
    }
}

/// No rubber band while everything is visible.
private struct StillWhenItFits: ViewModifier {
    func body(content: Content) -> some View {
        if #available(macOS 13.3, *) { content.scrollBounceBehavior(.basedOnSize) } else { content }
    }
}

// MARK: - Header

/// The brand row. In light mode it sits on the midnight band, painted once.
private struct PanelHeader: View {
    let onOpenSettings: () -> Void
    @Environment(\.brand) private var c

    var body: some View {
        let header = c.isDark ? c : BrandPalette.band
        HStack(spacing: 8) {
            AuroraMark(size: 22)
            Text("Bridgey")
                .font(BrandFont.heading(17))
                .foregroundStyle(header.on)
            Spacer()
            Button(action: onOpenSettings) {
                Image(systemName: "gearshape")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(header.on2)
                    .frame(width: 32, height: 32)
                    .contentShape(Rectangle())
            }
            .buttonStyle(PressScaleStyle())
            .help(L10n.text("panel.settings.help", fallback: "Settings"))
            .accessibilityLabel(L10n.text("panel.settings.help", fallback: "Settings"))
        }
        .padding(.leading, 16)
        .padding(.trailing, 8)
        .frame(height: 52)
        .background { if !c.isDark { AuroraBand() } }
        .environment(\.brand, header)
    }
}

/// Midnight with two soft aurora glows. Static: no blur, nothing animates.
struct AuroraBand: View {
    var body: some View {
        GeometryReader { proxy in
            ZStack {
                BrandPalette.midnight
                RadialGradient(
                    colors: [BrandPalette.auroraPurple.opacity(0.30), .clear],
                    center: .topLeading,
                    startRadius: 0,
                    endRadius: max(proxy.size.width, 1) * 0.8
                )
                RadialGradient(
                    colors: [BrandPalette.auroraBlue.opacity(0.22), .clear],
                    center: .topTrailing,
                    startRadius: 0,
                    endRadius: max(proxy.size.width, 1) * 0.8
                )
            }
        }
    }
}

// MARK: - Device chips

private struct DeviceChips: View {
    let rings: [DeviceRing]
    /// Each connected phone's own battery.
    let batteries: [String: RemoteBatteryStatus]
    let targetDeviceID: String?
    let movingDevices: Set<String>
    let rediscovering: Bool
    let now: Date
    var screenPhones: Set<String> = []
    var browsablePhones: Set<String> = []
    let actions: PanelActions
    @Environment(\.snapshotRendering) private var snapshot

    var body: some View {
        if rings.count <= 2 {
            HStack(spacing: 8) {
                ForEach(rings) { ring in chip(ring).frame(maxWidth: .infinity) }
                LookAgainButton(rediscovering: rediscovering, action: actions.lookForDevices)
            }
            .padding(.horizontal, 12)
        } else if snapshot {
            HStack(spacing: 8) {
                ForEach(rings) { chip($0).frame(width: 164) }
                LookAgainButton(rediscovering: rediscovering, action: actions.lookForDevices)
            }
                .padding(.horizontal, 12)
                .frame(width: StreamPanelView.width, alignment: .leading)
                .clipped()
        } else {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(rings) { chip($0).frame(width: 164) }
                    LookAgainButton(rediscovering: rediscovering, action: actions.lookForDevices)
                }
                    .padding(.horizontal, 12)
            }
        }
    }

    private var hasChoice: Bool { rings.filter { $0.state == .connected }.count > 1 }

    @MainActor @ViewBuilder private func chip(_ ring: DeviceRing) -> some View {
        let isTarget = hasChoice && ring.deviceID != nil && ring.deviceID == targetDeviceID
        let content = DeviceChip(ring: ring, battery: ring.state == .connected ? ring.deviceID.flatMap { batteries[$0] } : nil, now: now,
                                 isTarget: isTarget)
        switch ring.state {
        case _ where ring.canRetry:
            // A trusted device Bridgey is still trying to reach, or one disconnected here: say so, and offer to connect now.
            PopUpMenuButton(items: { retryMenu(ring) }) { content }
                .help(ringRetryHelp(ring))
        case .connected where hasChoice && !isTarget:
            // Several devices: a click picks the one that sends, calls, pings and finds go to; its menu is a right-click.
            Button { if let id = ring.deviceID { actions.selectDevice(id) } } label: { content }
                .buttonStyle(PressScaleStyle())
                .help(String(format: L10n.text("panel.chip.select.help", fallback: "Send to %@. Right-click for options."), ring.name))
                .contextMenu { PopUpMenuContent(items: connectedMenu(ring)) }
                .accessibilityAction(named: Text(L10n.text("action.more", fallback: "More"))) { PopUpMenuPresenter.show(connectedMenu(ring)) }
        case .connected:
            PopUpMenuButton(items: { connectedMenu(ring) }) { content }
                .help(L10n.text("panel.chip.connected.help", fallback: "Connected. Click for options."))
                .contextMenu { PopUpMenuContent(items: connectedMenu(ring)) }
                .accessibilityAddTraits(isTarget ? .isSelected : [])
        case .nearby where ring.canConnect:
            Button { actions.connect(ring) } label: { content }
                .buttonStyle(PressScaleStyle())
                .help(String(format: ring.trusted
                      ? L10n.text("panel.chip.reconnect.help", fallback: "Connect to %@")
                      : L10n.text("panel.chip.pair.help", fallback: "Pair with %@"), ring.name))
        default:
            content
        }
    }

    private func retryMenu(_ ring: DeviceRing) -> [PopUpMenuItem] {
        [
            PopUpMenuItem(title: ring.held ? L10n.text("panel.connect", fallback: "Connect") : L10n.text("panel.retryNow", fallback: "Retry now")) {
                if let id = ring.deviceID { actions.retryDevice(id) }
            },
            PopUpMenuItem(title: L10n.text("panel.lookAgain", fallback: "Look for devices again"), enabled: !rediscovering,
                          action: actions.lookForDevices),
            .separator,
            settingsItem,
        ]
    }

    private func connectedMenu(_ ring: DeviceRing) -> [PopUpMenuItem] {
        guard let id = ring.deviceID else { return [] }
        var items: [PopUpMenuItem] = []
        if hasChoice {
            items.append(PopUpMenuItem(title: String(format: L10n.text("panel.useDevice", fallback: "Use %@"), ring.name), checked: id == targetDeviceID) {
                actions.selectDevice(id)
            })
            items.append(.separator)
        }
        if browsablePhones.contains(id) {
            items.append(PopUpMenuItem(title: L10n.text("phonefiles.entry", fallback: "Phone files")) { actions.openPhoneFiles(id) })
        }
        if screenPhones.contains(id) {
            items.append(PopUpMenuItem(title: L10n.text("panel.phoneScreen", fallback: "Show Phone Screen")) { actions.showPhoneScreen(id) })
        }
        items.append(settingsItem)
        items.append(.separator)
        let moving = movingDevices.contains(id)
        items.append(PopUpMenuItem(
            title: String(format: moving
                ? L10n.text("panel.disconnect.moving", fallback: "Disconnect %@ (files are moving)")
                : L10n.text("panel.disconnect", fallback: "Disconnect %@"), ring.name),
            enabled: !moving,
            action: { actions.disconnectDevice(id) }
        ))
        return items
    }

    private var settingsItem: PopUpMenuItem {
        PopUpMenuItem(title: L10n.text("panel.deviceSettings", fallback: "Device Settings\u{2026}"), action: actions.openDeviceSettings)
    }
}

/// The same entries as a right-click menu.
private struct PopUpMenuContent: View {
    let items: [PopUpMenuItem]

    var body: some View {
        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
            if item.isSeparator {
                Divider()
            } else {
                Button(action: item.action) {
                    if item.checked { Label(item.title, systemImage: "checkmark") } else { Text(item.title) }
                }
                .disabled(!item.enabled)
            }
        }
    }
}

/// "Look for devices again": restarts discovery and tries every dropped device now.
private struct LookAgainButton: View {
    let rediscovering: Bool
    let action: () -> Void
    @Environment(\.brand) private var c

    var body: some View {
        let label = L10n.text("panel.lookAgain", fallback: "Look for devices again")
        Button(action: action) {
            Image(systemName: "arrow.clockwise")
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(c.on2)
                .frame(width: 32, height: 48)
                .background(Capsule().fill(c.s2))
                .contentShape(Capsule())
                .opacity(rediscovering ? 0.4 : 1)
        }
        .buttonStyle(PressScaleStyle())
        .disabled(rediscovering)
        .help(label)
        .accessibilityLabel(label)
    }
}

private struct DeviceChip: View {
    let ring: DeviceRing
    let battery: RemoteBatteryStatus?
    let now: Date
    /// The one sends go to, while there is a choice.
    var isTarget = false
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        HStack(spacing: 0) {
            DeviceRingView(state: ring.shownState, platform: ring.platform, size: 36)
                .padding(.trailing, 8)
            VStack(alignment: .leading, spacing: 1) {
                Text(ring.name)
                    .font(BrandFont.body(13, .semibold))
                    .foregroundStyle(c.on)
                    .lineLimit(1)
                    // Two chips share the row: "OnePlus 11" shrinks a little before it is cut.
                    .minimumScaleFactor(0.8)
                // The long form ("Reconnecting… (last seen 02:56)") when the chip is wide enough.
                ViewThatFits(in: .horizontal) {
                    Text(ringStatusDetail(ring, now: now))
                    Text(status)
                }
                    .font(BrandFont.body(11, .medium))
                    .foregroundStyle(statusColor)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if let battery {
                // The ring and the status line already show the route, so the trailing mark shows the battery.
                HStack(spacing: 1) {
                    if battery.isCharging { Image(systemName: "bolt.fill").font(.system(size: 8, weight: .semibold)) }
                    Text(String(format: L10n.text("progress.percent", fallback: "%d%%"), battery.level))
                        .font(BrandFont.body(11, .medium).monospacedDigit())
                        .fixedSize()
                }
                .padding(.leading, 4)
                .foregroundStyle(battery.level <= 20 && !battery.isCharging ? c.warn : c.on2)
                .help(batteryText(battery))
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(batteryText(battery))
            } else if let symbol = routeSymbol {
                Image(systemName: symbol)
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(statusColor)
                    .padding(.leading, 4)
                    // The status line already says it in words.
                    .accessibilityHidden(true)
            }
        }
        .padding(.leading, 6)
        .padding(.trailing, 10)
        .frame(height: 48)
        .background(Capsule().fill(ring.state == .connected ? c.tb : c.s2))
        .overlay(Capsule().strokeBorder(isTarget ? c.pri : Color.clear, lineWidth: 2))
        .contentShape(Capsule())
        .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: ring.shownState)
        .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: isTarget)
        .accessibilityElement(children: .combine)
    }

    private var status: String { ringStatusText(ring) }

    private func batteryText(_ battery: RemoteBatteryStatus) -> String {
        String(format: battery.isCharging
            ? L10n.text("panel.battery.charging", fallback: "Battery %d%%, charging")
            : L10n.text("panel.battery", fallback: "Battery %d%%"), battery.level)
    }

    private var statusColor: Color {
        switch ring.shownState {
        case .connected, .nearby: c.tgi
        case .connecting, .privateNetwork: c.tbi
        case .relay: c.tpi
        case .offline: c.on2
        }
    }

    private var routeSymbol: String? {
        switch ring.shownState {
        // Connected on a route not known yet: no symbol rather than a wrong one.
        case .connected: ring.route == nil ? nil : "wifi"
        case .relay: "cloud"
        case .privateNetwork: "network"
        default: nil
        }
    }
}

// MARK: - Cards

private struct CardShell<Content: View>: View {
    @ViewBuilder let content: Content
    @Environment(\.brand) private var c

    var body: some View {
        VStack(alignment: .leading, spacing: 10) { content }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(c.s2))
    }
}

private struct CardText: View {
    let title: String
    let detail: String?
    var detailLines = 2
    @Environment(\.brand) private var c

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title)
                .font(BrandFont.body(13, .semibold))
                .foregroundStyle(c.on)
                .lineLimit(1)
            if let detail, !detail.isEmpty {
                Text(detail)
                    .font(BrandFont.body(12))
                    .foregroundStyle(c.on2)
                    .lineLimit(detailLines)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct WelcomeCard: View {
    let onContinue: () -> Void
    @Environment(\.brand) private var c

    var body: some View {
        CardShell {
            AuroraMark(size: 36)
            Text(L10n.text("welcome.title", fallback: "Welcome to Bridgey"))
                .font(BrandFont.heading(17))
                .foregroundStyle(c.on)
            Text(L10n.text(
                "welcome.body",
                fallback: "Keep both devices on the same local network. Choose a device, compare the pairing code, and confirm it on both devices. Optional permissions are requested only when you use the related feature."
            ))
            .font(BrandFont.body(12))
            .foregroundStyle(c.on2)
            .fixedSize(horizontal: false, vertical: true)
            Button(action: onContinue) {
                Text(L10n.text("welcome.continue", fallback: "Get started")).frame(maxWidth: .infinity)
            }
            .buttonStyle(PillButtonStyle(kind: .gradient, height: 36))
            .accessibilityHint(L10n.text("welcome.continue.hint", fallback: "Closes the welcome guide and starts device discovery"))
        }
    }
}

private struct SearchingCard: View {
    var rediscovering = false
    var onLookAgain: () -> Void = {}

    var body: some View {
        CardShell {
            HStack(spacing: 10) {
                IconTile(symbol: "dot.radiowaves.left.and.right", tint: .blue, size: 32, corner: 10)
                CardText(
                    title: L10n.text("panel.searching", fallback: "Looking for devices"),
                    detail: L10n.text("panel.searching.detail", fallback: "Keep both devices on the same Wi-Fi network.")
                )
            }
            Button(L10n.text("panel.lookAgain", fallback: "Look for devices again"), action: onLookAgain)
                .buttonStyle(PillButtonStyle(kind: .outline, height: 28))
                .disabled(rediscovering)
        }
    }
}

/// One quiet line with an action, on a purple tint (the design's "away" banner style).
private struct NoticeBanner: View {
    let symbol: String
    let text: String
    let button: String
    let action: () -> Void
    @Environment(\.brand) private var c

    var body: some View {
        HStack(alignment: .center, spacing: 10) {
            Image(systemName: symbol)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(c.tpi)
            Text(text)
                .font(BrandFont.body(12))
                .foregroundStyle(c.on)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button(button, action: action)
                .buttonStyle(PillButtonStyle(kind: .neutral, height: 26))
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(c.tp))
    }
}

func pairingStoreIssueText(_ issue: PairingStoreIssue) -> String {
    switch issue {
    case .keychainAccessDenied:
        L10n.text("pairingStore.keychain", fallback: "Bridgey needs Keychain access one last time to move your pairing keys into a private file. After that, updates never ask. Your devices stay disconnected until then.")
    case .fileUnreadable:
        L10n.text("pairingStore.file", fallback: "Bridgey can't open its pairing file, so your devices stay disconnected.")
    }
}

// MARK: - Live cards

private struct LiveCards: View {
    let model: PanelModel
    let actions: PanelActions
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        VStack(spacing: 8) {
            if let call = model.call {
                let waitingFor = model.callProgress?.state == .waiting ? model.callProgress?.actionID : nil
                LiveCard(symbol: "phone.fill", tint: .green, title: remoteCallStatusTitle(call.type),
                         detail: [call.caller.isEmpty ? call.applicationName : call.caller, callCardLine(call, model.callProgress)]
                             .compactMap { $0 }.joined(separator: "\n"), detailLines: 3) {
                    if !call.actions.isEmpty {
                        ForEach(visibleCallActions(call.actions, limit: 3)) { action in
                            Button { actions.callAction(action) } label: {
                                if waitingFor == action.id { ProgressView().controlSize(.small) } else { Text(action.title) }
                            }
                            .buttonStyle(PillButtonStyle(kind: callKind(action.title), height: 28))
                            .disabled(waitingFor != nil)
                            .accessibilityLabel(action.title)
                        }
                    } else if model.callProgress?.state != .failed {
                        // The line above already says it when the phone went away.
                        Text(L10n.text("panel.call.usePhone", fallback: "Use the phone to control this call."))
                            .font(BrandFont.body(12))
                    }
                }
                .id("call")
                .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
            }
            ForEach(model.codes) { code in
                let mark = model.codeMarks[code.id]
                LiveCard(symbol: "key.fill", tint: .blue,
                         title: String(format: L10n.text("codes.card.title", fallback: "Code %@"), code.code),
                         detail: CodeCards.detail(code, mark: mark, now: model.now), detailLines: 3) {
                    Button(L10n.text("action.dismiss", fallback: "Dismiss")) { actions.dismissCode(code.id) }
                        .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
                    // An older, replaced code can still be copied, but the newer one is the one to use.
                    Button(L10n.text("codes.copy", fallback: "Copy code")) { actions.copyCode(code.id) }
                        .buttonStyle(PillButtonStyle(kind: mark == .older ? .neutral : .tonal, height: 28))
                }
                .opacity(mark == .older ? 0.6 : 1)
                .id("code:\(code.id)")
                .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
            }
            if let state = model.codeModel {
                LiveCard(symbol: CodeModelPanelText.symbol(state).name, tint: CodeModelPanelText.symbol(state).tint,
                         title: CodeModelPanelText.title(state), detail: CodeModelPanelText.detail(state),
                         modelProgress: state.download.flatMap { $0.showsBar ? .some($0.state == .verifying ? nil : $0.fraction) : nil }) {
                    CodeModelPanelButtons(state: state, actions: actions.codeModel)
                }
                .accessibilityElement(children: .contain)
                .id("codeModel")
                .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
            }
            if let ringing = model.ringing {
                LiveCard(symbol: "location.fill", tint: .purple, title: ringingTitle(ringing),
                         detail: L10n.text("panel.find.detail", fallback: "Find device")) {
                    Button(L10n.text("action.stop", fallback: "Stop"), action: actions.stopFinding)
                        .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                }
                .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
            }
            if let link = model.receivedLink {
                LiveCard(symbol: "link", tint: .blue,
                         title: String(format: L10n.text("panel.link.title", fallback: "Link from %@"), model.receivedLinkFrom ?? L10n.text("stream.device.unknown", fallback: "your device")),
                         detail: link) {
                    Button(L10n.text("action.dismiss", fallback: "Dismiss"), action: actions.dismissLink)
                        .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
                    Button(L10n.text("action.open", fallback: "Open"), action: actions.openLink)
                        .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                }
                .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
            }
            if model.updateAll.showsPanelCard {
                UpdateAllPanelCard(display: model.updateAll, actions: actions.updateAll)
                    .id("updateAll")
                    .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
            }
            if model.showsUpdateCard {
                let visual = updateFlowSymbol(model.update)
                LiveCard(symbol: visual.symbol, tint: visual.tint,
                         title: UpdateFlowText.title(model.update, currentVersion: model.appVersion),
                         detail: UpdateFlowText.detail(model.update),
                         progress: model.update.isBusy ? .some(model.update.progress) : nil) {
                    UpdateFlowButtons(flow: model.update, actions: actions.update)
                }
                .accessibilityElement(children: .contain)
                .accessibilityLabel(UpdateFlowText.line(model.update, currentVersion: model.appVersion))
                .id("update")
                .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
            }
            ForEach(model.transferCards) { card in
                transferCard(card)
                    .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
            }
            ForEach(model.waiting) { card in
                waitingCard(card)
                    .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
            }
        }
        .padding(.horizontal, 12)
        .padding(.top, hasCards ? 12 : 0)
        .animation(BrandMotion.animation(BrandMotion.small, reduce: reduce), value: cardKeys)
    }

    private var hasCards: Bool { !cardKeys.isEmpty }

    private var cardKeys: [String] {
        var keys: [String] = []
        if model.call != nil { keys.append("call") }
        keys += model.codes.map { "code:\($0.id)" }
        if model.codeModel != nil { keys.append("codeModel") }
        if model.ringing != nil { keys.append("ringing") }
        if model.receivedLink != nil { keys.append("link") }
        if model.updateAll.showsPanelCard { keys.append("updateAll") }
        if model.showsUpdateCard { keys.append("update") }
        keys += model.transferCards.map { "transfer:\($0.id)" }
        keys += model.waiting.map(\.id)
        return keys
    }

    private func waitingCard(_ card: PanelWaiting) -> some View {
        LiveCard(symbol: "clock", tint: .neutral, title: card.title, detail: card.line) {
            if card.reason != .held { details }
            Button(PanelTransferText.cancel(card.itemIDs.count, files: card.onlyFiles)) { actions.cancelWaiting(card.itemIDs) }
                .buttonStyle(PillButtonStyle(kind: .danger, height: 28))
            if card.reason == .held {
                Button(L10n.text("panel.connect", fallback: "Connect")) { actions.retryDevice(card.deviceID) }
                    .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
            }
        }
    }

    @ViewBuilder private func transferCard(_ card: PanelTransferCard) -> some View {
        switch card {
        case let .single(transfer):
            if let folder = transfer.folder {
                FolderLiveCard(transfer: transfer, folder: folder, now: model.now, expandedAtFirst: model.expandedTransfers.contains(transfer.id),
                               actions: actions)
            } else {
                single(transfer)
            }
        case let .moving(batch):
            BatchLiveCard(batch: batch, device: model.deviceName(batch.deviceID) ?? batch.current?.folder?.phoneName
                            ?? L10n.text("stream.device.unknown", fallback: "your device"),
                          now: model.now, actions: actions)
        case let .failed(rows):
            LiveCard(symbol: "exclamationmark.arrow.triangle.2.circlepath", tint: .neutral, title: PanelTransferText.failedTitle(rows),
                     detail: PanelTransferText.names(rows), onDismiss: { actions.dismissTransfers(rows.map(\.id)) }) {
                details
                Button(L10n.text("updateAll.retryAll", fallback: "Retry all")) { rows.forEach { again($0) } }
                    .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
            }
        }
    }

    private func single(_ transfer: FileTransferRow) -> some View {
        LiveCard(symbol: transfer.queued ? "clock" : transfer.active ? "arrow.up.arrow.down" : "exclamationmark.arrow.triangle.2.circlepath",
                 tint: transfer.active ? .green : .neutral,
                 title: transfer.name, detail: StatusText.localized(transferDetail(transfer)),
                 onDismiss: transfer.active ? nil : { actions.dismissTransfers([transfer.id]) }) {
            details
            if transfer.active {
                Button(L10n.text("action.cancel", fallback: "Cancel")) { actions.cancelTransfer(transfer.id) }
                    .buttonStyle(PillButtonStyle(kind: .danger, height: 28))
            } else {
                if let url = transfer.localURL {
                    Button(L10n.text("phonefiles.showInFinder", fallback: "Show in Finder")) { actions.showInFinder(url) }
                        .buttonStyle(PillButtonStyle(kind: transfer.retryable ? .neutral : .tonal, height: 28))
                }
                if transfer.retryable {
                    Button(L10n.text("action.retry", fallback: "Retry")) { actions.retryTransfer(transfer.id) }
                        .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                }
            }
        }
    }

    private var details: some View {
        Button(L10n.text("panel.transfer.details", fallback: "Details"), action: actions.showTransfers)
            .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
    }

    /// A folder that can go on does; anything else starts again.
    private func again(_ row: FileTransferRow) {
        if row.folder?.canResume == true { actions.resumeTransfer(row.id) } else { actions.retryTransfer(row.id) }
    }

    private func ringingTitle(_ ringing: RingingState) -> String {
        switch ringing {
        case let .mac(name): String(format: L10n.text("panel.find.mac", fallback: "%@ is ringing this Mac"), name)
        case let .phone(name): String(format: L10n.text("panel.find.phone", fallback: "Ringing %@"), name)
        }
    }

    private func callKind(_ title: String) -> PillKind {
        switch callActionRole(title) {
        case .answer: .good
        case .end: .danger
        case .other: .neutral
        }
    }
}

/// Several files on their way to or from one device: "12 files to OnePlus 11", how many are done and what moves now.
private struct BatchLiveCard: View {
    let batch: TransferBatch
    let device: String
    let now: Date
    let actions: PanelActions
    @Environment(\.snapshotRendering) private var snapshot

    var body: some View {
        // A folder that waits for an answer shows the time left for it.
        if !snapshot, batch.current?.folder?.progress.phase.hasCountdown == true {
            TimelineView(.periodic(from: .now, by: 1)) { context in card(now: context.date) }
        } else {
            card(now: now)
        }
    }

    private func card(now: Date) -> some View {
        LiveCard(symbol: "arrow.up.arrow.down", tint: .green, title: PanelTransferText.title(batch, device: device),
                 detail: PanelTransferText.detail(batch, now: now), progress: .some(batch.fraction)) {
            Button(L10n.text("panel.transfer.details", fallback: "Details"), action: actions.showTransfers)
                .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
            // Waiting files first, so stopping one never starts the next.
            Button(PanelTransferText.cancel(batch.rows.count, files: !batch.hasFolders)) { actions.cancelTransfers(batch.rows.reversed().map(\.id)) }
                .buttonStyle(PillButtonStyle(kind: .danger, height: 28))
        }
    }
}

/// A folder's live card: "Photos → OnePlus 11 › Pictures/Trip", a bar by bytes, "37 of 124 files · 812 MB of
/// 2.3 GB · 12 MB/s · 2 min left", and a disclosure for the current file, failures and the last names.
private struct FolderLiveCard: View {
    let transfer: FileTransferRow
    let folder: FolderRowSummary
    let now: Date
    let expandedAtFirst: Bool
    let actions: PanelActions
    @State private var expanded: Bool?
    @Environment(\.brand) private var c
    @Environment(\.snapshotRendering) private var snapshot

    private var isExpanded: Bool { expanded ?? expandedAtFirst }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 10) {
                IconTile(symbol: symbol, tint: tint, size: 28, corner: 8)
                VStack(alignment: .leading, spacing: 2) {
                    Text(FolderText.title(folder))
                        .font(BrandFont.body(13, .semibold))
                        .foregroundStyle(c.on)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    status
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                Button { expanded = !isExpanded } label: {
                    Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(c.on2)
                        .frame(width: 22, height: 22)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help(L10n.text("folders.details.toggle", fallback: "Show files"))
                .accessibilityLabel(L10n.text("folders.details.toggle", fallback: "Show files"))
                .accessibilityValue(isExpanded ? L10n.text("settings.more.open", fallback: "Expanded") : L10n.text("settings.more.closed", fallback: "Collapsed"))
                if !transfer.active { DismissIconButton { actions.dismissTransfers([transfer.id]) } }
            }
            if showsBar {
                UpdateProgressBar(progress: folder.progress.bytesTotal > 0 ? Double(folder.progress.bytesDone) / Double(folder.progress.bytesTotal) : (folder.hashing ?? 0))
                    .padding(.leading, 38)
            }
            if isExpanded {
                FolderExpandedDetails(progress: folder.progress, maxHeight: 110)
                    .padding(.leading, 38)
            }
            HStack(spacing: 8) {
                Spacer(minLength: 0)
                Button(L10n.text("panel.transfer.details", fallback: "Details"), action: actions.showTransfers)
                    .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
                if transfer.active {
                    Button(L10n.text("action.cancel", fallback: "Cancel")) { actions.cancelTransfer(transfer.id) }
                        .buttonStyle(PillButtonStyle(kind: .danger, height: 28))
                } else {
                    if let url = transfer.localURL, !folder.canSendAgain, !folder.canResume {
                        Button(L10n.text("phonefiles.showInFinder", fallback: "Show in Finder")) { actions.showInFinder(url) }
                            .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                    }
                    if folder.canSendAgain {
                        Button(L10n.text("folders.action.sendAgain", fallback: "Send Again")) { actions.retryTransfer(transfer.id) }
                            .buttonStyle(PillButtonStyle(kind: folder.canResume ? .neutral : .tonal, height: 28))
                    }
                    if folder.canResume {
                        Button(L10n.text("folders.action.resume", fallback: "Resume")) { actions.resumeTransfer(transfer.id) }
                            .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                    }
                }
            }
            .foregroundStyle(c.on2)
        }
        .padding(10)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(c.s2))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(c.tb, lineWidth: 1))
    }

    @ViewBuilder private var status: some View {
        if snapshot || !folder.progress.phase.hasCountdown {
            statusText(now: snapshot ? now : Date())
        } else {
            TimelineView(.periodic(from: .now, by: 1)) { context in statusText(now: context.date) }
        }
    }

    private func statusText(now: Date) -> some View {
        Text(FolderText.status(folder, now: now))
            .font(BrandFont.body(12).monospacedDigit())
            .foregroundStyle(c.on2)
            .lineLimit(2)
            .fixedSize(horizontal: false, vertical: true)
    }

    private var showsBar: Bool {
        switch folder.state {
        case .preparing: folder.hashing != nil
        case .running: folder.progress.phase == .sending || folder.progress.phase == .completing
        default: false
        }
    }

    private var symbol: String {
        switch folder.state {
        case .queued: "clock"
        case .done: "checkmark.circle"
        case .interrupted, .incomplete: "exclamationmark.arrow.triangle.2.circlepath"
        default: "folder"
        }
    }

    private var tint: TileTint {
        switch folder.state {
        case .interrupted, .incomplete: .neutral
        case .queued: .blue
        default: .green
        }
    }
}

extension FolderPhase {
    var hasCountdown: Bool {
        switch self {
        case .waiting, .asking: true
        default: false
        }
    }
}

private struct LiveCard<Buttons: View>: View {
    let symbol: String
    let tint: TileTint
    let title: String
    let detail: String?
    /// Outer nil: no bar. Inner nil: a step of unknown length.
    var progress: Double?? = nil
    /// The code model's bar (transform-only fill); same meaning as `progress`.
    var modelProgress: Double?? = nil
    var detailLines = 2
    /// Set: the card can be put away with its ×.
    var onDismiss: (() -> Void)? = nil
    @ViewBuilder let buttons: Buttons
    @Environment(\.brand) private var c

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 10) {
                IconTile(symbol: symbol, tint: tint, size: 28, corner: 8)
                CardText(title: title, detail: detail, detailLines: detailLines)
                if let onDismiss { DismissIconButton(action: onDismiss) }
            }
            if let progress {
                UpdateProgressBar(progress: progress)
                    .padding(.leading, 38)
            }
            if let modelProgress {
                CodeModelProgressBar(fraction: modelProgress)
                    .padding(.leading, 38)
            }
            HStack(spacing: 8) {
                Spacer(minLength: 0)
                buttons
            }
            .foregroundStyle(c.on2)
        }
        .padding(10)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(c.s2))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(c.tb, lineWidth: 1))
    }
}

// MARK: - Stream

private struct StreamList: View {
    let rows: [StreamRow]
    let showPreviews: Bool
    let now: Date
    let hasLiveCards: Bool
    var appOffDevices: Set<String> = []
    var callsDevices: Set<String> = []
    var actions = PanelActions()
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    static let headerHeight: CGFloat = 36
    static let rowHeight: CGFloat = 44

    var body: some View {
        if rows.isEmpty {
            if !hasLiveCards { empty }
        } else {
            BoundedScroll {
                ForEach(rows) { row in
                    switch row {
                    case let .header(section):
                        // Sentence case and untracked, as the Settings card headings: no small tracked capitals.
                        HStack(spacing: 8) {
                            Text(ActivityText.section(section))
                                .font(BrandFont.body(12, .semibold))
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .accessibilityAddTraits(.isHeader)
                            Button(L10n.text("action.clear", fallback: "Clear")) { actions.clearActivity(ids(in: section)) }
                                .buttonStyle(.plain)
                                .font(BrandFont.body(12))
                                .help(String(format: L10n.text("stream.clear.help", fallback: "Clear this list: %@"), ActivityText.section(section)))
                        }
                        .foregroundStyle(c.on2)
                        .padding(.horizontal, 16)
                        .padding(.top, 14)
                        .padding(.bottom, 6)
                        .frame(height: Self.headerHeight)
                    case let .item(item, section):
                        StreamRowView(item: item, section: section, highlighted: item.id == newestID, showPreviews: showPreviews, now: now,
                                      menu: menu(for: item), onDismiss: { actions.dismissActivity(item.id) }, onOpen: open(item),
                                      file: item.kind.hasFile ? { actions.activityFile(item) } : nil)
                            .padding(.horizontal, 8)
                            .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
                    }
                }
            }
            .frame(height: height, alignment: .top)
            .clipped()
            .animation(BrandMotion.animation(BrandMotion.small, reduce: reduce), value: rows.map(\.id))
        }
    }

    private var newestID: Int64? {
        for row in rows { if case let .item(item, _) = row { return item.id } }
        return nil
    }

    private func ids(in section: DaySection) -> [Int64] {
        rows.compactMap { row in
            if case let .item(item, day) = row, day == section { return item.id }
            return nil
        }
    }

    private func canCall(_ item: ActivityItem) -> Bool {
        item.kind.category == .calls && item.deviceID.map { callsDevices.contains($0) } == true
    }

    /// What a click does: alerts, files, folders, and calls while the Calls window can use that phone. Other rows only
    /// tell; a link's address is never kept, so its row has nothing to open.
    private func open(_ item: ActivityItem) -> (() -> Void)? {
        if item.kind == .notificationsShown { return { actions.showAlerts(item) } }
        if item.kind.category == .files || canCall(item) { return { actions.openActivity(item) } }
        return nil
    }

    /// The ⋯ menu; nil for rows that have nothing more. Mute and Stop forwarding need the app's package (kept with
    /// previews on); Stop forwarding only while the phone takes it.
    private func menu(for item: ActivityItem) -> [PopUpMenuItem]? {
        if item.kind.hasFile {
            return [
                PopUpMenuItem(title: L10n.text("phonefiles.showInFinder", fallback: "Show in Finder")) { actions.revealActivity(item) },
                PopUpMenuItem(title: L10n.text("stream.menu.copy", fallback: "Copy")) { actions.copyActivity(item) },
            ]
        }
        if item.kind == .callShown, canCall(item) {
            return [PopUpMenuItem(title: L10n.text("stream.menu.callBack", fallback: "Call Back")) { actions.callBack(item) }]
        }
        guard item.kind == .notificationsShown else { return nil }
        var entries: [PopUpMenuItem] = []
        if let app = item.appName, item.packageName != nil {
            entries.append(PopUpMenuItem(title: String(format: L10n.text("stream.menu.mute", fallback: "Mute %@ on this Mac"), app)) {
                actions.muteAlertApp(item)
            })
            if let device = item.deviceID, appOffDevices.contains(device) {
                entries.append(PopUpMenuItem(title: String(format: L10n.text("stream.menu.stopForwarding", fallback: "Stop forwarding %@"), app)) {
                    actions.stopForwardingAlertApp(item)
                })
            }
            entries.append(.separator)
        }
        entries.append(PopUpMenuItem(title: L10n.text("stream.menu.showAlerts", fallback: "Show Alerts")) { actions.showAlerts(item) })
        entries.append(PopUpMenuItem(title: L10n.text("stream.menu.notificationSettings", fallback: "Notification Settings\u{2026}"),
                                     action: actions.openNotificationSettings))
        return entries
    }

    /// Fixed row heights make the height exact, so the panel never jumps while it lays out.
    private var height: CGFloat {
        let content = rows.reduce(CGFloat(0)) { total, row in
            if case .header = row { return total + Self.headerHeight }
            return total + Self.rowHeight
        }
        return min(content, StreamPanelView.maximumStreamHeight)
    }

    private var empty: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(L10n.text("stream.empty.title", fallback: "Nothing has moved yet"))
                .font(BrandFont.body(13, .semibold))
                .foregroundStyle(c.on)
            Text(L10n.text("stream.empty.body", fallback: "Send your clipboard below, or drop a file on it. What moves between your devices shows here for 7 days."))
                .font(BrandFont.body(12))
                .foregroundStyle(c.on2)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 16)
        .padding(.top, 16)
    }
}

/// Icon and tint for a stream item.
func activityVisual(_ kind: ActivityKind) -> (symbol: String, tint: TileTint) {
    switch kind {
    case .clipboardSent, .clipboardReceived: ("doc.on.clipboard", .blue)
    case .fileSent, .fileReceived: ("doc.text", .green)
    case .fileFailed: ("exclamationmark.circle", .neutral)
    case .linkSent, .linkReceived: ("link", .blue)
    case .notificationsShown: ("bell", .purple)
    case .callShown, .callStarted: ("phone", .green)
    case .pingSent, .pingReceived: ("wave.3.right", .blue)
    case .findMac, .findPhone: ("location", .blue)
    case .paired: ("laptopcomputer.and.iphone", .purple)
    case .clipOfferSent, .clipOfferReceived, .clipPasted: ("doc.on.clipboard", .blue)
    case .clipPasteFailed: ("exclamationmark.circle", .neutral)
    case .folderSent, .folderReceived: ("folder", .green)
    case .folderIncomplete: ("folder.badge.questionmark", .neutral)
    case .updateAutoDone, .updateAutoStartedBy: ("arrow.down.circle", .purple)
    case .updateAutoWaiting: ("hourglass", .neutral)
    case .updateAutoSkipped, .updateAutoFailed: ("exclamationmark.circle", .neutral)
    case .settingsSynced: ("arrow.triangle.2.circlepath", .neutral)
    }
}

/// Clipboard offers take their icon from what was copied.
func activityVisual(_ item: ActivityItem) -> (symbol: String, tint: TileTint) {
    guard item.kind.isClipOffer, item.kind != .clipPasteFailed else { return activityVisual(item.kind) }
    switch item.content {
    case "image": return ("photo", .blue)
    case "file": return ("doc", .green)
    default: return ("doc.on.clipboard", .blue)
    }
}

private struct StreamRowView: View {
    let item: ActivityItem
    let section: DaySection
    let highlighted: Bool
    let showPreviews: Bool
    let now: Date
    /// Alert, file and call rows: the More menu (the ⋯ button), also offered as the context menu.
    var menu: [PopUpMenuItem]? = nil
    var onDismiss: () -> Void = {}
    /// A click: the app's recent alerts, the file, or the Calls window.
    var onOpen: (() -> Void)? = nil
    /// File rows: what a drag takes out.
    var file: (() -> URL?)? = nil
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce
    @Environment(\.snapshotRendering) private var snapshot
    @State private var hovering = false
    /// How far a two-finger swipe has moved the row; negative is left.
    @State private var swipe: CGFloat = 0

    /// A swipe this far to the left dismisses the row.
    static let swipeThreshold: CGFloat = 72

    /// The icon and the words. On rows that open something it is a button: a click, or Space with keyboard navigation.
    @ViewBuilder private var main: some View {
        if let onOpen {
            Button(action: onOpen) { mainContent }
                .buttonStyle(.plain)
                .overlay { if let file, !snapshot { FileRowDrag(file: file, click: onOpen) } }
        } else {
            mainContent
        }
    }

    private var mainContent: some View {
        let visual = activityVisual(item)
        let detail = ActivityText.detail(item, showPreviews: showPreviews)
        return HStack(spacing: 10) {
            IconTile(symbol: visual.symbol, tint: visual.tint, size: 28, corner: 8)
            VStack(alignment: .leading, spacing: 1) {
                Text(ActivityText.title(item, showPreviews: showPreviews))
                    .font(BrandFont.body(13, .medium))
                    .foregroundStyle(c.on)
                    .lineLimit(1)
                if let detail {
                    Text(detail)
                        .font(BrandFont.body(11.5))
                        .foregroundStyle(item.sensitive || item.preview == nil || !showPreviews ? c.on2 : c.on.opacity(0.82))
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 8)
        }
        .contentShape(Rectangle())
    }

    var body: some View {
        HStack(spacing: 10) {
            main
            // The buttons take the time's place while the pointer is over the row, so the row never changes width.
            ZStack(alignment: .trailing) {
                Text(ActivityText.time(item.at, now: now, section: section))
                    .font(BrandFont.body(12))
                    .foregroundStyle(c.on2)
                    .lineLimit(1)
                    .fixedSize()
                    .opacity(hovering ? 0 : 1)
                buttons
                    .opacity(hovering ? 1 : 0)
                    .allowsHitTesting(hovering)
                    .accessibilityHidden(!hovering)
            }
        }
        .padding(.horizontal, 8)
        .frame(height: StreamList.rowHeight)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(highlighted || hovering ? c.s2 : Color.clear))
        .contentShape(Rectangle())
        .offset(x: reduce ? 0 : swipe)
        .opacity(swipeOpacity)
        .background(alignment: .trailing) { swipeLabel }
        .onHover { hovering = $0 }
        .contextMenu { contextItems }
        .background { if !snapshot { TrackpadSwipeReader(onChange: swipeChanged, onEnd: swipeEnded) } }
        .accessibilityElement(children: .combine)
        .accessibilityAction(named: Text(L10n.text("action.dismiss", fallback: "Dismiss")), onDismiss)
        .modifier(StreamRowMoreAction(menu: menu))
    }

    private var buttons: some View {
        HStack(spacing: 2) {
            if let menu {
                PopUpMenuButton(items: { menu }) { StreamRowIcon(symbol: "ellipsis") }
                    .help(L10n.text("action.more", fallback: "More"))
                    .accessibilityLabel(L10n.text("action.more", fallback: "More"))
            }
            DismissIconButton(action: onDismiss)
        }
    }

    @ViewBuilder private var contextItems: some View {
        if let menu {
            PopUpMenuContent(items: menu)
            Divider()
        }
        Button(L10n.text("action.dismiss", fallback: "Dismiss"), action: onDismiss)
    }

    /// 0 at rest, 1 once the swipe passes the threshold.
    private var swipeProgress: CGFloat { min(1, max(0, -swipe / Self.swipeThreshold)) }

    /// With Reduce Motion the row stays put and dims once a release would dismiss it.
    private var swipeOpacity: Double {
        if reduce { return swipeProgress >= 1 ? 0.45 : 1 }
        return 1 - 0.4 * Double(swipeProgress)
    }

    /// "Dismiss" under the row's trailing edge, uncovered as the row slides left.
    @ViewBuilder private var swipeLabel: some View {
        if !reduce, swipe < 0 {
            Text(L10n.text("action.dismiss", fallback: "Dismiss"))
                .font(BrandFont.body(12, .semibold))
                .foregroundStyle(swipeProgress >= 1 ? c.on : c.on2)
                .padding(.trailing, 16)
                .opacity(Double(swipeProgress))
                .accessibilityHidden(true)
        }
    }

    private func swipeChanged(_ offset: CGFloat) {
        swipe = min(0, offset)
    }

    private func swipeEnded(_ offset: CGFloat) {
        guard offset <= -Self.swipeThreshold else {
            withAnimation(BrandMotion.animation(BrandMotion.small, reduce: reduce)) { swipe = 0 }
            return
        }
        if reduce {
            onDismiss()
            return
        }
        withAnimation(BrandMotion.animation(BrandMotion.small, reduce: reduce)) { swipe = -StreamPanelView.width }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.18) { onDismiss() }
    }
}

/// × on a stream row, and on the card of a failed transfer.
private struct DismissIconButton: View {
    let action: () -> Void

    var body: some View {
        Button(action: action) { StreamRowIcon(symbol: "xmark") }
            .buttonStyle(PressScaleStyle())
            .help(L10n.text("action.dismiss", fallback: "Dismiss"))
            .accessibilityLabel(L10n.text("action.dismiss", fallback: "Dismiss"))
    }
}

/// The small round buttons a stream row shows under the pointer.
private struct StreamRowIcon: View {
    let symbol: String
    @Environment(\.brand) private var c

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: 11, weight: .semibold))
            .foregroundStyle(c.on2)
            .frame(width: 24, height: 24)
            .background(Circle().fill(c.s1))
            .contentShape(Circle())
    }
}

/// VoiceOver's More action on a row opens its menu.
private struct StreamRowMoreAction: ViewModifier {
    let menu: [PopUpMenuItem]?

    func body(content: Content) -> some View {
        if let menu {
            content.accessibilityAction(named: Text(L10n.text("action.more", fallback: "More"))) { PopUpMenuPresenter.show(menu) }
        } else {
            content
        }
    }
}

/// Two-finger horizontal swipes on a trackpad over a row, as in Notification Centre. Scrolls that start vertical pass
/// through, so the list still scrolls; the view takes no clicks. Left out while ImageRenderer draws.
private struct TrackpadSwipeReader: NSViewRepresentable {
    let onChange: (CGFloat) -> Void
    let onEnd: (CGFloat) -> Void

    func makeNSView(context: Context) -> TrackpadSwipeView {
        let view = TrackpadSwipeView()
        view.onChange = onChange
        view.onEnd = onEnd
        return view
    }

    func updateNSView(_ view: TrackpadSwipeView, context: Context) {
        view.onChange = onChange
        view.onEnd = onEnd
    }

    static func dismantleNSView(_ view: TrackpadSwipeView, coordinator: ()) {
        view.stopMonitoring()
    }
}

final class TrackpadSwipeView: NSView {
    var onChange: (CGFloat) -> Void = { _ in }
    var onEnd: (CGFloat) -> Void = { _ in }

    private enum Axis { case undecided, horizontal, vertical }
    /// The gesture over this row; nil when none is.
    private var axis: Axis?
    /// The finger movement so far; negative is left.
    private var offset: CGFloat = 0
    /// The momentum after a swipe is this row's too, never the list's.
    private var swallowMomentum = false
    private var monitor: Any?

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        stopMonitoring()
        guard window != nil else { return }
        monitor = NSEvent.addLocalMonitorForEvents(matching: .scrollWheel) { [weak self] event in
            let consumed = MainActor.assumeIsolated { self?.consumes(event) ?? false }
            return consumed ? nil : event
        }
    }

    func stopMonitoring() {
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
    }

    /// True when the event belongs to this row's swipe, so the list never sees it.
    private func consumes(_ event: NSEvent) -> Bool {
        guard event.window === window, event.hasPreciseScrollingDeltas else { return false }
        if !event.momentumPhase.isEmpty {
            guard swallowMomentum else { return false }
            if event.momentumPhase.contains(.ended) || event.momentumPhase.contains(.cancelled) { swallowMomentum = false }
            return true
        }
        if event.phase.contains(.began) {
            // visibleRect: a row scrolled out of the list never takes a swipe meant for what is drawn there now.
            axis = visibleRect.contains(convert(event.locationInWindow, from: nil)) ? .undecided : nil
            offset = 0
            swallowMomentum = false
        }
        guard var current = axis else { return false }
        let ending = event.phase.contains(.ended) || event.phase.contains(.cancelled)
        if current == .undecided {
            let dx = abs(event.scrollingDeltaX), dy = abs(event.scrollingDeltaY)
            if dx > dy { current = .horizontal } else if dy > dx { current = .vertical }
            axis = current
        }
        guard current == .horizontal else {
            if ending { axis = nil }
            return false
        }
        // Natural scrolling already follows the fingers; otherwise the deltas are the other way round.
        offset += event.isDirectionInvertedFromDevice ? event.scrollingDeltaX : -event.scrollingDeltaX
        if ending {
            axis = nil
            swallowMomentum = true
            onEnd(offset)
        } else {
            onChange(offset)
        }
        return true
    }
}

// MARK: - Quick actions

/// Phone (camera and screen), Link, Call, Ping, Find, Media as one connected button group.
private struct QuickActionBar: View {
    let model: PanelModel
    let actions: PanelActions

    var body: some View {
        let ringing = model.ringing != nil
        HStack(spacing: 2) {
            PopUpMenuButton(items: {
                [
                    PopUpMenuItem(title: model.cameraPhone.map { String(format: L10n.text("quick.file.photo", fallback: "Take Photo with %@"), $0) }
                                    ?? L10n.text("quick.file.photo.none", fallback: "Take Photo with Phone"),
                                  enabled: model.available.contains(.files) && model.cameraPhone != nil, action: actions.takePhoto),
                    PopUpMenuItem(title: model.screenPhone.map { String(format: L10n.text("quick.file.screen", fallback: "Show Screen of %@"), $0) }
                                    ?? L10n.text("panel.phoneScreen", fallback: "Show Phone Screen"),
                                  enabled: model.screenPhone != nil, action: { actions.showPhoneScreen(nil) }),
                ]
            }) {
                QuickActionLabel(symbol: "iphone", title: L10n.text("quick.phone", fallback: "Phone"), position: .first)
            }
            .disabled(!(model.available.contains(.files) && model.cameraPhone != nil) && model.screenPhone == nil)
            .help(L10n.text("quick.phone.help", fallback: "Take a photo with the phone or see its screen"))

            PopUpMenuButton(items: {
                [
                    PopUpMenuItem(title: L10n.text("quick.link.copied", fallback: "Send the Copied Link"), action: actions.sendLink),
                    PopUpMenuItem(title: model.browserName.map { String(format: L10n.text("quick.link.tab", fallback: "Send the Current %@ Tab"), $0) }
                                    ?? L10n.text("quick.link.tab.none", fallback: "Send the Current Browser Tab"),
                                  enabled: model.browserName != nil, action: actions.sendBrowserTab),
                ]
            }) {
                QuickActionLabel(symbol: "link", title: L10n.text("quick.link", fallback: "Link"), position: .middle)
            }
            .disabled(!model.available.contains(.links))
            .help(L10n.text("quick.link.help", fallback: "Open the copied link or the current browser tab on another device"))
            // The Calls window dials any number; without it, the copied number is the one Bridgey can call.
            quick("phone.arrow.up.right", L10n.text("quick.call", fallback: "Call"), .calls,
                  help: model.callsAvailable ? L10n.text("calls.entry.help", fallback: "Call through your phone from this Mac")
                      : L10n.text("quick.call.help", fallback: "Call the phone number currently in the clipboard"),
                  enabled: model.callsAvailable || model.available.contains(.calls), action: model.callsAvailable ? actions.openCalls : actions.call)
            quick("wave.3.right", L10n.text("quick.ping", fallback: "Ping"), .ping, help: L10n.text("quick.ping.help", fallback: "Play a short alert on another device"), action: actions.ping)
            quick(ringing ? "stop.circle" : "location", ringing ? L10n.text("action.stop", fallback: "Stop") : L10n.text("quick.find", fallback: "Find"),
                  .findDevice, help: L10n.text("quick.find.help", fallback: "Ring the device until you stop it"), enabled: ringing || model.available.contains(.findDevice),
                  action: ringing ? actions.stopFinding : actions.find)

            PopUpMenuButton(items: {
                var items = model.mediaChoices.map { player in
                    PopUpMenuItem(title: player.menuTitle, checked: player == model.mediaPlayer) { actions.setPlayer(player) }
                }
                items.append(.separator)
                items.append(PopUpMenuItem(title: L10n.text("quick.media.refresh", fallback: "Refresh Player"), enabled: model.mediaPlayer != .off, action: actions.refreshMedia))
                return items
            }) {
                QuickActionLabel(symbol: "music.note", title: L10n.text("quick.media", fallback: "Media"), position: .last)
            }
            .disabled(!model.available.contains(.media))
            .help(model.mediaDetail.isEmpty ? L10n.text("quick.media.help", fallback: "Choose the player your other devices control") : model.mediaDetail)
        }
    }

    private func quick(
        _ symbol: String,
        _ title: String,
        _ feature: BridgeyFeature,
        help: String,
        enabled: Bool? = nil,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            QuickActionLabel(symbol: symbol, title: title, position: .middle)
        }
        .buttonStyle(PressScaleStyle())
        .disabled(!(enabled ?? model.available.contains(feature)))
        .help(help)
    }
}

private enum GroupPosition { case first, middle, last }

private struct QuickActionLabel: View {
    let symbol: String
    let title: String
    let position: GroupPosition
    @Environment(\.brand) private var c
    @Environment(\.isEnabled) private var isEnabled

    var body: some View {
        VStack(spacing: 3) {
            Image(systemName: symbol)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(c.tbi)
            Text(title)
                .font(BrandFont.body(11, .semibold))
                .foregroundStyle(c.on)
                .lineLimit(1)
        }
        .frame(maxWidth: .infinity)
        .frame(height: 46)
        .background(CornerShape(radii: radii).fill(c.s2))
        .contentShape(CornerShape(radii: radii))
        .opacity(isEnabled ? 1 : 0.4)
        .accessibilityElement(children: .combine)
    }

    private var radii: CornerShape.Radii {
        switch position {
        case .first: .init(topLeading: 20, bottomLeading: 20, bottomTrailing: 6, topTrailing: 6)
        case .middle: .init(topLeading: 6, bottomLeading: 6, bottomTrailing: 6, topTrailing: 6)
        case .last: .init(topLeading: 6, bottomLeading: 6, bottomTrailing: 20, topTrailing: 20)
        }
    }
}

/// A rectangle with its own radius per corner (UnevenRoundedRectangle needs macOS 14).
struct CornerShape: Shape {
    struct Radii {
        var topLeading: CGFloat
        var bottomLeading: CGFloat
        var bottomTrailing: CGFloat
        var topTrailing: CGFloat
    }

    let radii: Radii

    func path(in rect: CGRect) -> Path {
        let limit = min(rect.width, rect.height) / 2
        let tl = min(radii.topLeading, limit), tr = min(radii.topTrailing, limit)
        let bl = min(radii.bottomLeading, limit), br = min(radii.bottomTrailing, limit)
        var path = Path()
        path.move(to: CGPoint(x: rect.minX + tl, y: rect.minY))
        path.addLine(to: CGPoint(x: rect.maxX - tr, y: rect.minY))
        path.addArc(tangent1End: CGPoint(x: rect.maxX, y: rect.minY), tangent2End: CGPoint(x: rect.maxX, y: rect.minY + tr), radius: tr)
        path.addLine(to: CGPoint(x: rect.maxX, y: rect.maxY - br))
        path.addArc(tangent1End: CGPoint(x: rect.maxX, y: rect.maxY), tangent2End: CGPoint(x: rect.maxX - br, y: rect.maxY), radius: br)
        path.addLine(to: CGPoint(x: rect.minX + bl, y: rect.maxY))
        path.addArc(tangent1End: CGPoint(x: rect.minX, y: rect.maxY), tangent2End: CGPoint(x: rect.minX, y: rect.maxY - bl), radius: bl)
        path.addLine(to: CGPoint(x: rect.minX, y: rect.minY + tl))
        path.addArc(tangent1End: CGPoint(x: rect.minX, y: rect.minY), tangent2End: CGPoint(x: rect.minX + tl, y: rect.minY), radius: tl)
        path.closeSubpath()
        return path
    }
}

// MARK: - Send bar

/// The main action: send what is on the clipboard, or drop a file on the bar.
private struct SendBar: View {
    let model: PanelModel
    let actions: PanelActions
    @State private var targeted = false
    @Environment(\.brand) private var c
    @Environment(\.snapshotRendering) private var snapshot

    var body: some View {
        HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 8) {
                    Text(label)
                        .font(BrandFont.body(11))
                        .foregroundStyle(c.on2)
                        // Status lines and Russian run long: a second line rather than a cut-off sentence.
                        .lineLimit(2)
                        .fixedSize(horizontal: false, vertical: true)
                    if model.status != nil, model.statusHasUndo {
                        Button(L10n.text("drop.toast.undo", fallback: "Undo"), action: actions.undoStatus)
                            .buttonStyle(.plain)
                            .font(BrandFont.body(11, .semibold))
                            .foregroundStyle(c.tbi)
                            .fixedSize()
                    }
                }
                Text(line)
                    .font(BrandFont.body(13, .medium))
                    .foregroundStyle(model.clipboardLine == nil || model.clipboardHidden ? c.on2 : c.on)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button(action: actions.sendClipboard) {
                Circle()
                    .fill(BrandPalette.aurora)
                    .frame(width: 40, height: 40)
                    .overlay(
                        Image(systemName: "paperplane.fill")
                            .font(.system(size: 16, weight: .semibold))
                            .foregroundStyle(BrandPalette.midnight)
                    )
                    .opacity(canSendClipboard ? 1 : 0.4)
            }
            .buttonStyle(PressScaleStyle())
            .disabled(!canSendClipboard)
            .help(L10n.text("send.help", fallback: "Send the clipboard"))
            .accessibilityLabel(L10n.text("send.label", fallback: "Send clipboard"))
        }
        .padding(.leading, 16)
        .padding(.trailing, 6)
        .frame(height: 52)
        .background(Capsule().fill(c.s2))
        .overlay(Capsule().strokeBorder(targeted ? c.pri : Color.clear, lineWidth: 2))
        .modifier(FileDrop(enabled: !snapshot) { urls in
            guard canDrop, !urls.isEmpty else { return false }
            return actions.dropFiles(urls)
        } targeted: { targeted = $0 && canDrop })
    }

    private var canSendClipboard: Bool { model.isConnected && model.available.contains(.clipboard) && model.clipboardLine != nil }
    private var canDrop: Bool { model.isConnected && model.available.contains(.files) }

    private var label: String {
        if let status = model.status { return status }
        guard let name = model.connectedName else {
            return model.rings.contains(where: \.trusted)
                ? L10n.text("send.connect", fallback: "Connect a device to send")
                : L10n.text("send.pair", fallback: "Pair a device to send")
        }
        if !model.available.contains(.clipboard) && !model.available.contains(.files) {
            return String(format: L10n.text("send.off", fallback: "Sending is off for %@"), name)
        }
        if model.hasChoiceOfTarget { return String(format: L10n.text("panel.sendTo", fallback: "Send to %@"), name) }
        if model.autoClipboard {
            return model.available.contains(.files)
                ? L10n.text("send.hint.auto", fallback: "Copies send automatically, or drop a file")
                : L10n.text("send.hint.autoOnly", fallback: "Copies send automatically")
        }
        return model.available.contains(.files)
            ? L10n.text("send.hint", fallback: "Clipboard, or drop a file")
            : L10n.text("send.hint.clipboard", fallback: "Clipboard")
    }

    private var line: String {
        if model.clipboardHidden { return L10n.text("send.hidden", fallback: "Hidden (password)") }
        return model.clipboardLine ?? L10n.text("send.empty", fallback: "Nothing copied yet")
    }
}

/// Accepts dropped files; left out while ImageRenderer draws (it cannot draw drop targets).
private struct FileDrop: ViewModifier {
    let enabled: Bool
    let perform: ([URL]) -> Bool
    let targeted: (Bool) -> Void

    func body(content: Content) -> some View {
        if enabled {
            content.dropDestination(for: URL.self) { urls, _ in perform(urls) } isTargeted: { targeted($0) }
        } else {
            content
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
        model.showsSetupReview = setupCenter.showsReviewBanner
        model.state = pairing.state
        model.pairingFlow = pairing.pairingFlow
        model.pairingArmedSeconds = pairing.armedRemainingSeconds
        model.pairingRequest = pairing.pairingRequest
        model.rings = deviceRings(trusted: pairing.trustedDevices, peers: discovery.peers + pairing.tailnetPeers, connected: pairing.connectedPhones,
                                  pairing: pairing.pairingFlow, reconnecting: pairing.reconnectStates,
                                  routes: Dictionary(pairing.connectedPhones.compactMap { phone in
                                      pairing.deviceRoute(for: phone.id).map { (phone.id, $0) }
                                  }, uniquingKeysWith: { $1 }),
                                  held: pairing.disconnectHold, known: devicePlatforms(pairing))
        model.rediscovering = pairing.isRediscovering
        model.battery = pairing.isFeatureAvailable(.battery) ? pairing.remoteBattery : nil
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
        // The history outlives the connection and a restart, so its button does too.
        model.hasTransferHistory = !pairing.fileTransfers.isEmpty || !pairing.transferHistory.entries.isEmpty
        if let target = model.targetDeviceID, pairing.textMessagesAvailable(for: target) {
            model.messagesUnread = pairing.textMessages.unreadCount(target)
        }
        model.callsAvailable = model.targetDeviceID.map(pairing.callsAvailable(for:)) ?? false
        model.movingDevices = Set(moving.compactMap(\.deviceID))
        model.callsDevices = Set(pairing.connectedPhones.map(\.id).filter { pairing.callsAvailable(for: $0) })
        model.browsablePhones = Set(pairing.browsePhones().filter(\.browsable).map(\.id))
        if case let .connected(deviceID, _) = pairing.state {
            model.autoClipboard = pairing.isFeatureAvailable(.clipboard) && settings.isAutoClipboardEnabled(for: deviceID)
        }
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
        model.clipboardLine = presentation.clipboard.line
        model.clipboardHidden = presentation.clipboard.hidden
        model.status = live.status.map { StatusText.localized($0.text) }
        model.statusHasUndo = live.undo != nil
        if pairing.isFeatureAvailable(.notifications) && !pairing.notificationsAuthorized {
            model.notificationPrompt = pairing.notificationPermissionDetermined ? .openSettings : .request
        }
        model.mediaPlayer = media.player
        model.mediaChoices = media.choices
        model.mediaDetail = media.snapshot.detail
        let platforms = devicePlatforms(pairing)
        model.mediaCard = mediaDevices.card(devices: pairing.connectedPhones.map { (id: $0.id, name: pairing.phoneName($0.id), platform: platforms[$0.id]) },
                                            player: media.player, choices: media.choices, live: presentation.isPresented)
        model.callMediaEnabled = settings.globalFeatures[.callQuiet] == true
        model.callMediaManual = pairing.callMedia.manualActive
        model.browserName = browserTab.browser?.name
        if case let .connected(deviceID, name) = pairing.state, pairing.cameraAvailable(for: deviceID) { model.cameraPhone = name }
        model.screenPhones = Set(pairing.connectedPhones.map(\.id).filter { pairing.screenAvailable(for: $0) })
        if case let .connected(deviceID, name) = pairing.state, model.screenPhones.contains(deviceID) { model.screenPhone = name }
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
        actions.confirm = { pairing.confirm(token: $0) }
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
        actions.dropFiles = { pairing.sendDroppedFiles($0) }
        actions.chooseFile = { SendSheetController.show(pairing: pairing) }
        actions.showTransfers = { pairing.showFileTransferWindow() }
        actions.openClipboardHistory = { ClipboardHistoryWindowController.show(pairing: pairing) }
        actions.sendLink = { quickActions.sendClipboardLink() }
        // macOS asks for Automation to the browser on first use; the Permissions explainer comes first.
        actions.sendBrowserTab = { setupCenter.explainThen(.browserAutomation) { pairing.sendBrowserTab() } }
        actions.takePhoto = { pairing.takePhoto() }
        actions.showPhoneScreen = { pairing.showPhoneScreen(with: $0) }
        actions.call = { pairing.sendCallFromClipboard() }
        actions.ping = { pairing.sendPing() }
        actions.find = { pairing.findAndroid() }
        actions.stopFinding = { pairing.stopFinding() }
        actions.setPlayer = { media.player = $0 }
        actions.refreshMedia = { media.refresh() }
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
        actions.openTransferHistory = { TransferHistoryWindowController.show(pairing: pairing) }
        actions.openMessages = { MessagesWindowController.show(pairing: pairing, phoneID: model.targetDeviceID) }
        actions.openCalls = { CallsWindowController.show(pairing: pairing, phoneID: model.targetDeviceID) }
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
