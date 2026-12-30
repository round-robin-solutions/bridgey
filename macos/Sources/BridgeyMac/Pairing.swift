import AppKit
import Combine
import CryptoKit
import Foundation
import Network
import os
import Security
import Carbon
import UserNotifications
import UniformTypeIdentifiers

/// The pairing flow as the UI draws it (Android has the same states in PairingCoordinator.kt).
enum PairingState: Equatable {
    case idle
    case connecting(String)
    /// The other device is not accepting pairings right now; this Mac retries every 3 s for two minutes.
    case waitingForAllow(String)
    case verification(PairingPrompt)
    /// A prompted pairing finished; cleared by Close or the next pairing.
    case paired(deviceID: String, peerName: String)
    case connected(deviceID: String, peerName: String)
    case failed(PairingFailure, peerName: String, detail: String? = nil)
}

/// The code prompt. `token` names the pairing it belongs to: Codes match and Don't match act only on that one.
struct PairingPrompt: Equatable {
    var peerName: String
    var code: String
    var token: String = ""
    var localConfirmed = false
    var remoteConfirmed = false
    /// With an invite: the kind of device the other end says it is, which its confirm must sign.
    var invitedPlatform: String?
}

/// A device that tried to pair while this Mac was not accepting pairings (shown for two minutes).
struct PairingRequest: Equatable {
    let deviceID: String
    let peerName: String
    /// It runs an older Bridgey (no committed pairing): allowing would not help, it needs an update.
    let oldVersion: Bool
}

struct RemoteBatteryStatus: Equatable {
    let level: Int
    let isCharging: Bool
}

struct RemoteCallAction: Identifiable, Equatable {
    let id: String
    let title: String
}

struct RemoteCallStatus: Equatable {
    let notificationID: String
    let deviceID: String
    let applicationName: String
    let caller: String
    let detail: String
    let type: String
    let actions: [RemoteCallAction]
    /// Quiet calls still maintain lifecycle/media barriers and manual controls.
    var presentation: NotificationPresentation = .alert
    /// The phone that is ringing, for the call card.
    var deviceName = ""
}

struct FileTransferRow: Identifiable, Equatable {
    let id: String
    let name: String
    let status: String
    let active: Bool
    let startedAt: Date
    let retryable: Bool
    let queued: Bool
    /// Set for a folder transfer (one row per folder): progress, destination, failures, last names.
    let folder: FolderRowSummary?
    /// The item on this Mac, for "Show in Finder": what was received, or the source of a send. Nil when unknown.
    let localURL: URL?
    /// When this row last showed progress (bytes moved, a step finished). A transfer that has not moved for
    /// `TransferStall.timeout` is failed, and no longer counts as busy for an automatic update.
    var lastProgressAt: Date
    /// The device on the other end, when known: the Transfers window's To and From, route chip and device filter.
    var deviceID: String?
    /// A single file the phone sends to this Mac (folders say so in `folder.incoming`).
    var incoming: Bool
    /// A single file's bytes moved and size, once the transfer runs (nil before).
    var bytesDone: Int64?
    var bytesTotal: Int64?
    /// When bytes first moved and how many had by then, for the average speed its history entry keeps.
    var movingSince: Date?
    var movingSinceBytes: Int64

    /// Still moving: active, and progress within the stall timeout. A stalled row is not what the person is doing.
    func isBusy(now: Date) -> Bool {
        active && !TransferStall.isStalled(lastProgressAt: lastProgressAt, now: now)
    }

    /// The transfers under way with one device, oldest first.
    static func active(in rows: [String: FileTransferRow], with deviceID: String) -> [String] {
        rows.values.filter { $0.active && $0.deviceID == deviceID }.sorted { $0.startedAt < $1.startedAt }.map(\.id)
    }

    init(
        id: String,
        name: String,
        status: String,
        active: Bool,
        startedAt: Date = Date(),
        retryable: Bool = false,
        queued: Bool = false,
        folder: FolderRowSummary? = nil,
        localURL: URL? = nil,
        lastProgressAt: Date = Date(),
        deviceID: String? = nil,
        incoming: Bool = false,
        bytesDone: Int64? = nil,
        bytesTotal: Int64? = nil,
        movingSince: Date? = nil,
        movingSinceBytes: Int64 = 0
    ) {
        self.id = id
        self.name = name
        self.status = status
        self.active = active
        self.startedAt = startedAt
        self.retryable = retryable
        self.queued = queued
        self.folder = folder
        self.localURL = localURL
        self.lastProgressAt = lastProgressAt
        self.deviceID = deviceID
        self.incoming = incoming
        self.bytesDone = bytesDone
        self.bytesTotal = bytesTotal
        self.movingSince = movingSince
        self.movingSinceBytes = movingSinceBytes
    }

    /// Keeps the first moment bytes moved (from `previous`), or starts it now when `bytes` is the first count above 0.
    mutating func markMoving(previous: FileTransferRow?, bytes: Int64?, now: Date = Date()) {
        if let since = previous?.movingSince {
            movingSince = since
            movingSinceBytes = previous?.movingSinceBytes ?? 0
        } else if let bytes, bytes > 0 {
            movingSince = now
            movingSinceBytes = bytes
        }
    }
}


struct TrustedDeviceInfo: Identifiable, Equatable {
    let id: String
    let name: String
    /// The device's own name, when this Mac calls it something else (Settings > Devices > Rename).
    var announcedName: String?
}

private struct BatteryPayload: Codable {
    let level: Int
    let isCharging: Bool
}

private struct RemoteNotificationPayload: Codable {
    let packageName: String
    let applicationName: String
    let notificationId: String
    var title: String
    let text: String
    let timestamp: Int64
    let actions: [RemoteNotificationActionPayload]?
    let applicationIcon: String?
    let callType: String?
    /// Edition (sms_codes_draft1): the notification came from the phone's default SMS app.
    var smsDefaultApp: Bool? = nil
    /// Edition (sms_codes_draft1): Android hid the text from Bridgey ("Sensitive notification content hidden").
    var redacted: Bool? = nil
    /// Edition (sms_draft1): the phone answers this notification by sms.send with its notificationId.
    /// Read leniently: a malformed value means no reply, never a closed session.
    var smsReply: LenientFlag? = nil
    /// Edition (sms_draft1): the conversation it belongs to, so a click opens it.
    var smsThreadId: LenientInteger? = nil
    /// Edition (email_codes_draft1): the notification came from one of the four supported mail apps and is
    /// not a group summary. Read leniently, like smsReply.
    var emailApp: LenientFlag? = nil
    /// Edition (email_codes_draft1), only with emailApp: the expanded text, at most 600 UTF-16 units. Never logged.
    var preview: LenientText? = nil
    /// Negotiated routing; a present value is validated strictly before decoding.
    var presentation: NotificationPresentation? = nil
    /// Opaque identity of a new message in a reused conversation notification, never a call.
    var eventId: String? = nil
    /// Set on this Mac, never by the phone: `title` as the phone sent it, before a contact's name took its place.
    /// Codes go by it, so a sender is the same one here, on the phone and in the blocked list, and a contact's name
    /// never goes to the cloud reader or to a server.
    var sentTitle: LenientText? = nil
    var codeTitle: String { sentTitle?.value ?? title }
}

private struct RemoteNotificationActionPayload: Codable {
    let actionToken: String
    let title: String
    let allowsReply: Bool
}

private struct NotificationReferencePayload: Codable {
    let notificationId: String
    /// notifications.remove only: the phone saw the call end, so its card goes at once.
    var callEnded: Bool? = nil
}

private struct NotificationActionCommandPayload: Codable {
    let notificationId: String
    let actionToken: String
    let replyText: String?
}

struct FileOfferPayload: Codable {
    let transferId: String
    let name: String
    let mimeType: String
    let size: Int64
    let sha256: String
    /// Edition (camera_draft1): the photo answers this Mac's camera.request.
    var cameraRequestId: String? = nil
    /// Edition (files_resume_draft1): true only to a peer that shows the key, on a single file over 1 MiB; the
    /// receiver may answer files.resume instead of files.accept. Absent otherwise; read leniently, so a malformed
    /// value is "not resumable", never a closed session.
    var resumable: LenientFlag? = nil
}

/// The encrypted detail of a files.cancel that refuses a file (files_parallel_draft1 busy; Android's no room): the
/// outer message stays the plain files.cancel, so a client that ignores the detail still ends the file.
struct FileCancelDetail: Codable {
    var version: Int? = 1
    let transferId: String
    let code: String
    var neededBytes: Int64? = nil
    var freeBytes: Int64? = nil
}

private struct FileCompletePayload: Codable {
    let transferId: String
    let sha256: String
}

private struct FindDevicePayload: Codable {
    let alertId: String
}

private struct PingPayload: Codable {
    let version: Int
}

private struct CallRequestPayload: Codable {
    let number: String
}

private struct FeatureStatePayload: Codable {
    let version: Int
    let features: [String: Bool]
}

private func defaultRemoteFeatureState() -> [BridgeyFeature: Bool] {
    Dictionary(uniqueKeysWithValues: BridgeyFeature.allCases.map { ($0, featureEnabledByLegacyPeer($0)) })
}

private final class NotificationPresenter: NSObject, UNUserNotificationCenterDelegate {
    var onDismiss: ((String, String) -> Void)?
    var onAction: ((String, String, String, String?, NotificationHistoryItem?) -> Void)?
    /// A click on a phone app's banner.
    var onOpenAlert: ((NotificationHistoryItem) -> Void)?
    /// A click on one of Bridgey's own notices (BridgeyNotices.swift).
    var onNotice: ((BridgeyNotice) -> Void)?
    /// Copy code, or a click on a code banner: the in-memory reference of the code to copy.
    var onCopyCode: ((String) -> Void)?
    /// Open or Show in Finder on a received-file notification (Files 2.0).
    var onReceived: ((ReceivedNotificationAction) -> Void)?
    /// Text messages: Reply on an SMS notification (notification ID, phone, text, what was answered).
    var onSmsReply: ((String, String, String, NotificationHistoryItem?) -> Void)?
    /// Text messages: a click on an SMS notification opens its conversation (phone, thread when known).
    var onOpenConversation: ((String, Int?) -> Void)?
    /// A Bridgey notification that points at Settings (the email code model prompt): the pane's raw value.
    var onOpenSettingsPane: ((String) -> Void)?

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        completionHandler([.banner, .sound])
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        defer { completionHandler() }
        let userInfo = response.notification.request.content.userInfo
        if response.notification.request.content.categoryIdentifier == receivedNotificationCategory {
            onReceived?(ReceivedNotificationAction.route(actionIdentifier: response.actionIdentifier, userInfo: userInfo))
            return
        }
        if let notice = BridgeyNotice.route(actionIdentifier: response.actionIdentifier, userInfo: userInfo) {
            onNotice?(notice)
            return
        }
        if let pane = userInfo[openSettingsPaneUserInfoKey] as? String {
            if response.actionIdentifier == UNNotificationDefaultActionIdentifier { onOpenSettingsPane?(pane) }
            return
        }
        if let codeReference = userInfo[codeReferenceUserInfoKey] as? String,
           response.actionIdentifier == codeCopyActionIdentifier || response.actionIdentifier == UNNotificationDefaultActionIdentifier {
            onCopyCode?(codeReference)
            return
        }
        guard let notificationID = response.notification.request.content.userInfo["androidNotificationId"] as? String,
              let deviceID = response.notification.request.content.userInfo["androidDeviceId"] as? String else { return }
        let alert = openedAlert(identifier: response.notification.request.identifier, content: response.notification.request.content,
                                date: response.notification.date)
        if response.actionIdentifier == smsReplyActionIdentifier {
            if let text = (response as? UNTextInputNotificationResponse)?.userText { onSmsReply?(notificationID, deviceID, text, alert) }
            return
        }
        if response.actionIdentifier == UNNotificationDefaultActionIdentifier, userInfo[smsConversationUserInfoKey] as? Bool == true {
            onOpenConversation?(deviceID, userInfo[smsThreadUserInfoKey] as? Int)
            return
        }
        if response.actionIdentifier == UNNotificationDismissActionIdentifier {
            onDismiss?(notificationID, deviceID)
        } else if response.actionIdentifier != UNNotificationDefaultActionIdentifier {
            let replyText = (response as? UNTextInputNotificationResponse)?.userText
            onAction?(notificationID, deviceID, response.actionIdentifier, replyText, alert)
        } else if let alert {
            onOpenAlert?(alert)
        }
    }
}

@MainActor
final class PairingCoordinator: ObservableObject {
    /// Aggregate: connected (to the selected phone) while any phone is connected, else the pairing flow.
    @Published private(set) var state: PairingState = .idle {
        didSet { refreshAutoClipboard() }
    }
    /// The pairing in progress only: connecting, waiting for Allow pairing, verification, paired or failed, else idle.
    /// Owns the prompt.
    @Published private(set) var pairingFlow: PairingState = .idle {
        didSet {
            if pairingFlow != oldValue { account.pairingChanged(pairingFlow) }
            updatePairingAttention()
        }
    }
    /// The pairing card of the panel, Settings and setup: nothing while an account window has the pairing.
    var pairingCard: PairingState { account.ownsPairing ? .idle : pairingFlow }
    /// Optional account and Continue with Tailscale (AccountController.swift).
    let account = AccountController()
    private lazy var accountSettings = AccountSettings(account: account, settings: settings, sync: settingsSync)
    /// Paired here with a code for the first time, until an account says what for.
    fileprivate var accountNew: Set<String> = []
    /// Allow pairing: whether committed offers are answered now, the seconds left on the button's two minutes (0 when
    /// off or only held by an open pairing screen), and a device that tried while they were not.
    @Published private(set) var pairingArmed = false
    @Published private(set) var armedRemainingSeconds = 0
    @Published private(set) var pairingRequest: PairingRequest? { didSet { updatePairingAttention() } }
    private let pairingAttention = PairingAttention()
    /// Setup's pair step is on screen (it draws the pairing itself).
    private var pairingScreenOpen = false
    /// Guests (Guests.swift): files waiting for an answer, the last text, and what each guest has used of its limits.
    @Published private(set) var guestAsks: [GuestAsk] = []
    @Published private(set) var guestText: GuestText?
    /// Bumped as a guest's time left moves on, so the screens draw it again.
    @Published private(set) var guestRevision = 0
    private var guestUsage: [String: GuestUsage] = [:]
    private var guestOffers: [String: (session: Session, offer: FileOfferPayload)] = [:]
    private var guestsEnding: Set<String> = []
    private var guestTexts: [String: String] = [:]
    private var guestTicker: Task<Void, Never>?
    /// Bridgey devices on the tailnet that answered on Bridgey's port (TailnetDiscovery.swift), for "Pair a new device".
    @Published private(set) var tailnetPeers: [DiscoveredPeer] = []
    private var tailnetRefresh: Task<Void, Never>?
    @Published private(set) var tailscaleSetup = TailscaleSetupDisplay()
    private let tailscaleRefreshGate = TailscaleRefreshGate()
    private var waitingForTailscaleReturn = false
    /// Every connected phone with its own features, battery and ringing state, in connection order.
    @Published private(set) var connectedPhones: [PhoneConnection] = []
    /// The phone outgoing actions aim at (nil: the latest connection).
    @Published private(set) var selectedDeviceID: String?
    @Published private(set) var trustedDeviceIDs: Set<String>
    /// Set while the pairing file cannot be loaded (for example the one-time Keychain move was
    /// denied). Pairing and reconnects wait until it clears; the panel explains why.
    @Published private(set) var pairingStoreIssue: PairingStoreIssue?
    @Published private(set) var clipboardStatus: String? = nil
    @Published private(set) var notificationsAuthorized = false
    @Published private(set) var notificationPermissionDetermined = false
    @Published private(set) var fileTransferStatus: String? = nil
    @Published private(set) var fileTransferActive = false
    @Published private(set) var fileTransfers: [String: FileTransferRow] = [:]
    @Published private(set) var macRinging = false
    @Published private(set) var androidRinging = false
    @Published private(set) var remoteFeatures = defaultRemoteFeatureState()
    @Published private(set) var notificationHistory: [NotificationHistoryItem] = []
    @Published private(set) var remoteCall: RemoteCallStatus?
    @Published private(set) var callStatus: String?
    /// Answer, Decline or Hang up pressed on this Mac, until the phone does it or does not (CallCardProgress.swift).
    @Published private(set) var callProgress: CallCardProgress?
    /// A call whose phone went away while it was being answered or ended: its card stays a moment to say so. Changes with
    /// `callProgress`.
    private(set) var lostCall: RemoteCallStatus?
    @Published private(set) var pingStatus: String?
    /// The panel's status line for the per-app actions on alert rows (Stop forwarding, Show Alerts).
    @Published private(set) var notificationAppStatus: String?
    let quickActions = QuickActions()
    /// The private local activity stream shown in the panel.
    let activity: ActivityLog
    /// Text and images Bridgey moved, for the Clipboard History window (ClipboardHistory.swift). Never synced or logged.
    let clipboardHistory: ClipboardHistory
    let mediaController = MediaController()
    /// What plays on every device, this Mac included, for the media card (draft media_peers_draft1, MediaDevices.swift).
    let mediaDevices = MediaDevices()
    /// Minimal call-state sharing and locally owned media effects, separately granted per peer.
    let callMedia = CallMediaPeers()
    private var callMediaCancellables = Set<AnyCancellable>()
    let shortcuts = ShortcutSettings()
    /// Remote input (draft): a paired phone as touchpad, keyboard and presentation remote.
    let remoteInput: RemoteInputHost
    /// Mac screen to phone (draft screen_control_draft1): this Mac's screen on a phone, off per phone until chosen.
    let macScreen: MacScreenShare
    /// Test instances with the synthetic screen source: what control would have injected (never posted).
    private(set) var macScreenTestInjector: RecordingScreenInjector?
    private var macScreenTestDisplays: SyntheticDisplays?
    /// Files 2.0: every finished transfer, for the History window and Show in Finder (owner-only, 30 days).
    let transferHistory = TransferHistoryStore()
    /// Sends to paired devices that are away: they go when the device is back (WaitingSends.swift).
    let waitingSends = WaitingSends()
    /// Files and folders cancelled here while their device was away: it hears when it is back (LateCancels.swift).
    private let lateCancels = LateCancels()
    private var waitingObserver: AnyCancellable?
    /// Notifications for files and folders that arrive from a phone (Files 2.0 quick win).
    private let receivedNotifier = ReceivedNotifier()
    /// Without notification permission: what arrives together is revealed in Finder once, together.
    private lazy var receivedReveals = ReceivedRevealBatcher(busy: { [weak self] in self?.receivingFiles(now: Date()) ?? false },
                                                             reveal: { [weak self] urls in self?.revealReceived(urls) })
    private var freeSpaceThrottle = FreeSpaceThrottle()
    private var freeSpaceTrailing: [String: DispatchWorkItem] = [:]
    /// Free space each connected phone reported for its default destination (FreeSpace.swift).
    @Published private(set) var phoneFreeSpace: [String: PhoneFreeSpace] = [:]
    /// Files 2.0: browsing, thumbnails, downloads and uploads for the Phone files window.
    var phoneFiles: PhoneFilesService { phoneFilesController }
    private(set) lazy var phoneFilesController = PhoneFilesController(host: self)
    /// Mac actions (draft): lock, sleep, screen saver, volume, listed apps and Shortcuts for phones you allow.
    let macActions: MacActionsHost
    /// Send the current Safari or Chrome tab to the phone.
    let browserTab = BrowserTabReader()
    /// "OnePlus 11 at 15%" and "OnePlus 11 fully charged", per phone thresholds.
    let batteryAlerts = BatteryAlerts()
    /// Focus and Do Not Disturb sync with phones (draft focus_sync_draft1), off by default.
    let focusSync = FocusSync()
    /// Settings sync with phones (draft settings_sync_draft1): folder, preview and motion preferences.
    private(set) lazy var settingsSync = SettingsSyncController.live(
        localDeviceID: deviceID, settings: settings, focus: focusSync, codes: codesSyncGate, screen: phoneScreen,
        setTextMessages: { [unowned self] in self.setTextMessagesEnabled($0) }, autoUpdate: AutoUpdateCoordinator.shared,
        handoff: HandoffTakeover.shared)
    /// Codes from messages turned on from another device waits here until this Mac gives its own consent.
    private(set) lazy var codesSyncGate = CodesSyncGate(
        isOn: { [unowned self] in self.settings.codesEnabled },
        setOn: { [unowned self] in self.settings.setCodesEnabled($0) },
        // The cloud relay asks every time it is turned on; the local engine needs its model (terms accepted on download).
        canEnable: { [unowned self] in self.settings.codesEngine == .local && self.codeModel.installed != nil }
    )
    private var settingsSyncCancellables: Set<AnyCancellable> = []
    private let syncQuestionWindows = SyncQuestionWindows()
    /// "Take Photo with OnePlus 11" (draft camera_draft1).
    let camera = PhoneCamera()
    /// Connect anywhere (draft connect_draft1): phones away from home, through the core's QUIC tunnels.
    let connect = ConnectAnywhere()
    private var connectCancellable: AnyCancellable?
    /// Incoming transfers that are camera photos, by transfer ID, with their request ID.
    private var cameraTransfers: [String: String] = [:]
    /// "Show Phone Screen" (draft screen_draft1): view only, off by default.
    let phoneScreen = PhoneScreen()
    private let phoneScreenWindows = PhoneScreenWindows()
    /// Text messages (draft sms_draft1): each phone's conversations, synced and cached here.
    let textMessages = TextMessages()
    /// Calls window (draft dialer_draft1): each phone's status, contact search and recent calls, in memory only.
    let phoneCalls = PhoneCalls()
    /// Contacts and call history kept on this Mac (drafts contacts_sync_draft1, call_history_sync_draft1), per phone.
    let phonebook = Phonebook()
    /// Connection health per paired phone (no addresses, names or content).
    @Published private(set) var connectionHealth: [String: ConnectionHealthSnapshot] = [:]
    private var healthRecords: [String: DeviceHealthRecord] = [:]
    /// Bonjour's state, for the health view.
    var discoveryHealth: () -> DiscoveryHealth = { .browsing }

    var trustedDevices: [TrustedDeviceInfo] {
        trustRegistry.devices.map { device in
            TrustedDeviceInfo(id: device.id, name: settings.localDeviceNames[device.id] ?? device.name, announcedName: device.name)
        }.sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
    }

    private let deviceID: String
    private var deviceName: String
    private let settings: BridgeySettings
    private var identity: MacIdentity?
    private let pairingStore: MacPairingStore
    private let trustRegistry: MacTrustRegistry
    private let protocolPins = ProtocolPins()
    /// Trusted devices that advertised lan_first_draft2: the LAN first rule holds with them before features.update.
    private let lanFirstMemory = LanFirstMemory()
    private var inboundPairingLimiter = InboundPairingLimiter()
    private var arming = PairingArming()
    private var sleepObserver: NSObjectProtocol?
    private var armingTicker: Timer?
    private var pairingRequestExpiry: DispatchWorkItem?
    /// A request card the user dismissed stays hidden while that device keeps retrying (two minutes).
    private var dismissedRequest: (deviceID: String, until: TimeInterval)?
    /// WaitingForAllow on this Mac: when the two minutes started (monotonic) and the next dial.
    private var allowWait: (startedAt: TimeInterval, retry: DispatchWorkItem?)?
    /// What Try again restarts: the peer of the last pairing.
    private var lastPairingPeer: PairingPeer?
    /// The device the user tapped to pair, for crossed pairing: its ID and addresses (PairingRules.crossedPairing).
    private var crossedTarget: CrossedPairingTarget?
    /// The user's own pairing, set aside while a crossed offer from that device runs; it resumes if that offer ends
    /// before its code shows.
    private var parkedPairing: ParkedPairing?
    private var listener: NWListener?
    /// TestInstance only: "drop-lan" closed every LAN session and refuses new ones (the phone left home).
    fileprivate var testLanBlocked = false
    fileprivate var testControlTimer: Timer?
    /// TestInstance only: codes.found sent since launch, in status.json (never the codes).
    fileprivate var testCodesFoundSent = 0
    /// TestInstance only: Finder reveals of received files (counted, never performed) and how many items they held, and
    /// how often a transfer brought the Transfers window forward, in status.json.
    fileprivate var testReveals = 0
    fileprivate var testRevealedItems = 0
    fileprivate var testTransfersWindowShown = 0
    /// TestInstance only: the last `read-code` check (outcome and seconds, never the code).
    fileprivate var testLastRead: [String: Any]?
    /// Multi-device sessions: pending (handshaking or pairing) and one per phone.
    private lazy var registry = SessionRegistry<Session>(localDeviceID: deviceID)
    private lazy var sessionTrust = SessionTrust(devices: trustRegistry, sessions: registry)
    /// The session whose code is on screen, or the pairing the user started.
    private var pairingSession: Session?
    private var publishedTarget: String?
    /// The selected phone's session: what single-target actions (send, ping, find, files) use.
    private var session: Session? {
        registry.target(selected: selectedDeviceID).flatMap { registry.session(for: $0) }
    }
    private var discoveryCancellable: AnyCancellable?
    private var settingsCancellable: AnyCancellable?
    private var presenceSettingsCancellable: AnyCancellable?
    private let devicePresence = DevicePresenceMonitor()
    private var notificationPresentations = NotificationPresentationLedger()
    private var floatedNotificationIdentifier: String?
    private var lastPeers: [DiscoveredPeer] = []
    /// Reconnects. Both sides keep trying a dropped trusted phone at its known addresses, whoever
    /// dialled before; the session registry keeps one socket when both dial at once.
    private let clock: ReconnectClock = MainQueueClock()
    private lazy var reconnect = ReconnectEngine(addressBook: KnownAddressBook(store: UserDefaultsAddressBookStore()), clock: clock)
    private var discoveryRestartTimer: ScheduledTask?
    /// LAN first upgrade dials (LanFirst.swift).
    private let lanUpgrade = LanUpgradeScheduler()
    private var lanUpgradeTimer: ScheduledTask?
    private var lanUpgradeCheckQueued = false
    private var lastDiscoveryRestart = Date.distantPast
    /// Periodic discovery restarts run for `discoveryRestartWindow` after this moment.
    private var discoveryWindowStart: Date?
    private let linkMonitor = LinkEventMonitor()
    private lazy var linkDebouncer = EventDebouncer(clock: clock) { [weak self] reasons in self?.linkChanged(reasons) }
    private var restartDiscovery: ((String) -> Void)?
    /// Each disconnected trusted phone's reconnect state, for the rings and chips.
    @Published private(set) var reconnectStates: [String: ReconnectDisplay] = [:]
    /// Devices disconnected here until Connect (DisconnectHold.swift).
    @Published private(set) var disconnectHold = DisconnectHold.load()
    /// "Look for devices again": its feedback line, and the run in progress.
    @Published private(set) var rediscoverStatus: String?
    private var rediscoverRun: (missing: [String: String], nearbyBefore: Set<String>, finish: ScheduledTask)?
    private var rediscoverStatusClear: ScheduledTask?
    /// Which phone each file transfer belongs to.
    private var transferDevices: [String: String] = [:]
    private(set) var macRingingFrom: String?
    private var quickReplyTarget: Session?
    private var callRequestID: String?
    private var callTimeoutWorkItem: DispatchWorkItem?
    private var callStatusClearWorkItem: DispatchWorkItem?
    private var notificationAppStatusClearWorkItem: DispatchWorkItem?
    /// Stop forwarding requests waiting for the phone's answer, by request ID.
    private var notificationAppOffRequests: [String: (deviceID: String, app: String, phone: String)] = [:]
    private var pingRequestID: String?
    private var pingStatusClearWorkItem: DispatchWorkItem?
    private var pendingCallNumber: String?
    private var pendingCallExpiryWorkItem: DispatchWorkItem?
    /// The selected phone sent its features.update. Per phone: `connectedPhones`.
    private var remoteFeatureStateReceived = false
    /// The selected phone advertised `clipboard_files_draft1` in its last features.update.
    private(set) var remoteClipboardFiles = false
    private let clipboardCache = ClipboardCache()
    private lazy var clipboardInbox = ClipboardInbox(cache: clipboardCache)
    private lazy var clipboardOutbox = ClipboardOutbox(cache: clipboardCache)
    private var clipboardFilesCancellable: AnyCancellable?
    /// Clipboard sends waiting for clipboard.ack, per device and per copy (ClipboardDelivery.swift).
    private var clipDeliveries = ClipboardDeliveryTracker()
    /// Each waiting message's 6 s timeout.
    private var clipDeliveryTimeouts: [String: DispatchWorkItem] = [:]
    /// Clips sent here wait for their first delivery before the clipboard history keeps them (one per copy, the last 8).
    private var pendingClipHistory: [(group: String, contents: [ClipboardHistoryContent], automatic: Bool)] = []
    /// The latest copy: only its answers change the send bar's status.
    private var latestClipGroupID: String?
    /// Recent arrivals, so one clip passed on by two devices is one item.
    private var clipArrivals = ClipboardArrivals()
    private let notificationPresenter = NotificationPresenter()
    /// Codes from messages: the live code cards for the panel (ten minutes each, at most five, newest first,
    /// without the ones dismissed there), and its link status line.
    @Published private(set) var liveCodeCards: [LiveCodeCard] = []
    /// The newest code card in the panel.
    var liveCode: LiveCodeCard? { liveCodeCards.first }
    @Published private(set) var codeLinkStatus: String?
    /// Codes from messages > On this Mac: the model file, its download and the engine.
    let codeModel: CodeModelStore
    /// Agent devices on each phone (agents_mirror_draft1): their last agents.state, switches waiting for the phone,
    /// and the codes.read log.
    let agentsMirror = AgentsMirror()
    let localAgentCodes = LocalAgentCodes()
    /// Codes from messages > Email accounts: mailboxes this Mac watches itself (MailWatcher.swift).
    let mail = MailWatcher()
    /// Settings > Media and actions > Browsers: the extension's host manifests and socket (BrowserSupport.swift).
    let browserSupport = BrowserSupport()
    /// Reads waiting for the engine, by notification request identifier.
    private var codeReads: [String: Task<Void, Never>] = [:]
    private var codeReadPermissions = CodeReadPermissionFence()
    /// Codes that can still be copied, in memory only.
    private var liveCodes: [String: LiveCodeCard] = [:]
    /// Cards dismissed in the panel: still live for Copy code, duplicates and Latest or Older.
    private var dismissedCodes: Set<String> = []
    /// Arrival order of code cards on this Mac (CodeCards.swift breaks post-time ties with it).
    private var codeArrivals = 0
    /// The card the floating panel shows, if any.
    private var floatedCode: String?
    /// Opens a Settings pane (BridgeyApp wires the Settings window).
    var openSettingsPane: ((SettingsPane) -> Void)?
    private let codeClipboard = CodeClipboard()
    /// The floating Copy code card (Settings > Codes from messages > Keep the copy button on screen for).
    private lazy var codeFloat: CodeFloatWindowController = {
        let controller = CodeFloatWindowController()
        controller.onCopy = { [weak self] reference in self?.copyCode(reference: reference) }
        controller.avoid = { [weak self] in
            guard let panel = self?.callOverlayWindow.panel, panel.isVisible else { return nil }
            return panel.frame
        }
        return controller
    }()
    private let companionAdvertiser = CompanionLinkAdvertiser()
    private var lastCodesAdvertiseAt = Date.distantPast
    private var remoteNotificationCategories: [String: UNNotificationCategory] = [:]
    private var incomingFiles: [String: IncomingFileTransfer] = [:]
    /// files_resume_draft1: kept partials of single files and their private records (FileResume.swift).
    private let resumePartials = ResumePartials()
    /// Kept partials being read again before files.resume, by transfer.
    private var resumeChecks: [String: ResumeCheck] = [:]
    /// Single files a disconnect interrupted, sent again when their phone reconnects (Resume interrupted files
    /// automatically).
    private var autoResume = AutoResumeList()
    /// Phones whose latest map shows files_resume_draft1 on a protocol 2 session.
    private var fileResumePhones: Set<String> = []
    private var terminateObserver: NSObjectProtocol?
    /// Runs while a single-file transfer is active: fails one that has made no progress (TransferStall).
    private var transferStallTimer: Timer?
    private var outgoingFiles: [String: OutgoingFileTransfer] = [:]
    private var outgoingFileSources: [String: URL] = [:]
    /// One sequential send queue per phone: a phone gets one file at a time.
    private var fileSendQueues: [String: FileSendQueue<OutgoingQueueItem>] = [:]
    /// Folders this Mac sends (Files 2.0); one item each in the phone's queue.
    private lazy var folders = FolderSender(host: self)
    /// Folders sent to this Mac, and downloads from the Phone files window (Files 2.0 browse).
    private lazy var folderReceiver = FolderReceiver(host: self)
    /// Hashing in progress, per queued file, so Cancel stops it.
    private var filePreparationCancellations: [String: FileCancellationToken] = [:]
    private var fileTransferWindow: FileTransferWindowController?
    private lazy var callOverlayWindow: CallOverlayWindowController = {
        let controller = CallOverlayWindowController()
        controller.onHide = { [weak self] in self?.hideCallOverlay() }
        controller.onAction = { [weak self] action in
            guard let self, let call = self.activeRemoteCalls.mostRelevantPresented else { return }
            self.performRemoteCallAction(action, for: call)
        }
        controller.onRepair = { [weak self] reason, call in
            self?.logCall("overlay_repaired", notificationID: call?.notificationID ?? "", deviceID: call?.deviceID ?? "", reason: reason)
        }
        return controller
    }()
    private var activeRemoteCalls = ActiveRemoteCalls()
    private var hiddenCallOverlayIdentities = Set<String>()
    private var audibleCallIdentities = Set<String>()
    private var recordedCallIdentities = Set<String>()
    /// The activity items of calls still ringing, to say how each ended, and the ones declined here.
    private var ringingCallItems: [String: Int64] = [:]
    private var declinedCallIdentities = Set<String>()
    /// Calls the user hid or acted on from the Mac: they no longer ring.
    private var silencedCallIdentities = Set<String>()
    private let callRinger = CallRinger()
    private let autoClipboard = AutoClipboardWatcher()
    private var autoClipboardCancellable: AnyCancellable?
    /// Accessibility allowed or removed: Lock's "needs permission" mark changes in the catalogs.
    private var accessibilityCancellable: AnyCancellable?
    private var alertedNotificationIdentifiers = AlertedNotificationIdentifiers()
    /// Replies typed in notifications: the ones the phone has not been heard from since, and the text notifications
    /// answered through sms.send, so a failure can say what was typed and where (BridgeyNotices.swift). Memory only.
    private var replyReceipts = ReplyReceipts()
    fileprivate var smsReplySources: [String: NotificationHistoryItem] = [:]
    private let sendFailures = SendFailureWatcher()
    private var cancelledTransferIDs = Set<String>()
    private let findMacAlarm = FindMacAlarm()
    private let findMacPill = RemoteControlIndicator()
    private var lastSentBattery: LocalBatteryStatus?
    /// Kept on disk, so the night's drops and retries are still in a report exported next morning.
    private let diagnostics = BridgeyDiagnostics(limit: 1_000, fileURL: BridgeyDiagnostics.defaultFileURL())
    private let notificationHistoryStore: NotificationHistoryStore

    init(deviceID: String, deviceName: String, settings: BridgeySettings) {
        self.deviceID = deviceID
        self.deviceName = deviceName
        self.settings = settings
        defer {
            sleepObserver = NSWorkspace.shared.notificationCenter.addObserver(
                forName: NSWorkspace.willSleepNotification, object: nil, queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.pairingSystemWillSleep() }
            }
            // Quitting keeps resumable partials, synced and recorded, for the next attempt (files_resume_draft1), and
            // waits for the transfer history's last save.
            terminateObserver = NotificationCenter.default.addObserver(
                forName: NSApplication.willTerminateNotification, object: nil, queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated {
                    self?.stopMacSound()
                    self?.clearMailCodeBanners()
                    self?.keepResumableIncoming()
                    self?.recordUnfinishedSends()
                    self?.transferHistory.flush()
                    SmsPictureFiles.clear()
                }
            }
        }
        let notificationHistoryStore = NotificationHistoryStore()
        self.notificationHistoryStore = notificationHistoryStore
        activity = ActivityLog(store: ActivityStore())
        clipboardHistory = ClipboardHistory(disk: ClipboardHistoryDisk())
        ClipboardPasteTarget.shared.start()
        remoteInput = RemoteInputHost.live()
        let screenSetup = MacScreenShare.live()
        macScreen = screenSetup.share
        macScreenTestInjector = screenSetup.testInjector
        macScreenTestDisplays = screenSetup.testDisplays
        macActions = MacActionsHost.live()
        codeModel = CodeModelStore.live()
        if settings.notificationHistoryEnabled {
            notificationHistory = notificationHistoryStore.load()
        }
        // Identity and trust come from the private pairing file, never the Keychain (no prompts
        // after updates). The first launch after a Keychain build moves the old items once.
        let pairingStore = MacPairingStore.shared
        self.pairingStore = pairingStore
        identity = pairingStore.contents.flatMap { MacIdentity(rawKey: $0.identityKey) }
        pairingStoreIssue = pairingStore.issue
        let trustRegistry = MacTrustRegistry(store: pairingStore)
        self.trustRegistry = trustRegistry
        trustedDeviceIDs = trustRegistry.deviceIDs
        settings.guestOpen = { [weak self] in self?.trustRegistry.guestPhase($0).map { $0 == .open } }
        settings.accountOnly = { [weak self] in self?.trustRegistry.isAccountOnly($0) == true }
        notificationPresenter.onDismiss = { [weak self] notificationID, deviceID in
            Task { @MainActor [weak self] in
                self?.dismissAndroidNotification(notificationID, deviceID: deviceID)
            }
        }
        notificationPresenter.onCopyCode = { [weak self] reference in
            Task { @MainActor [weak self] in self?.copyCode(reference: reference) }
        }
        notificationPresenter.onOpenSettingsPane = { [weak self] raw in
            Task { @MainActor [weak self] in
                if let pane = SettingsPane(rawValue: raw) { self?.openSettingsPane?(pane) }
            }
        }
        waitingSends.onExpired = { [weak self] items in self?.waitingEnded(items, .expired) }
        waitingSends.onGivenUp = { [weak self] items in
            for item in items where item.kind == .file { if let id = item.stoppedID { self?.tellCancelled(id, folder: false, deviceID: item.deviceID) } }
        }
        DispatchQueue.main.async { [weak self] in
            self?.startWaitingSends()
            self?.startGuestTicker()
            DroppedData.pruneHourly()
        }
        notificationPresenter.onSmsReply = { [weak self] notificationID, deviceID, text, source in
            Task { @MainActor [weak self] in self?.sendSmsReply(notificationID, deviceID: deviceID, text: text, source: source) }
        }
        notificationPresenter.onOpenAlert = { [weak self] item in
            Task { @MainActor [weak self] in self?.openAlert(item) }
        }
        notificationPresenter.onNotice = { [weak self] notice in
            Task { @MainActor [weak self] in self?.perform(notice) }
        }
        notificationPresenter.onOpenConversation = { [weak self] deviceID, threadID in
            Task { @MainActor [weak self] in
                guard let self else { return }
                MessagesWindowController.show(pairing: self, phoneID: deviceID, threadID: threadID)
            }
        }
        notificationPresenter.onAction = { [weak self] notificationID, deviceID, actionToken, replyText, source in
            Task { @MainActor [weak self] in
                self?.performAndroidNotificationAction(
                    notificationID,
                    deviceID: deviceID,
                    actionToken: actionToken,
                    replyText: replyText,
                    source: source
                )
            }
        }
        let remoteNotificationCategory = UNNotificationCategory(
            identifier: "bridgey.android.notification",
            actions: [],
            intentIdentifiers: [],
            options: [.customDismissAction]
        )
        remoteNotificationCategories[remoteNotificationCategory.identifier] = remoteNotificationCategory
        remoteNotificationCategories[receivedNotificationCategory] = ReceivedNotifier.category
        remoteNotificationCategories[BridgeyNotice.replyCategory] = BridgeyNotice.replyNotificationCategory
        remoteNotificationCategories[mailCodeNotificationCategory] = UNNotificationCategory(
            identifier: mailCodeNotificationCategory,
            actions: [UNNotificationAction(identifier: codeCopyActionIdentifier, title: L10n.text("codes.copy", fallback: "Copy code"), options: [])],
            intentIdentifiers: [], options: []
        )
        startMail()
        notificationPresenter.onReceived = { action in
            Task { @MainActor in action.perform() }
        }
        UNUserNotificationCenter.current().setNotificationCategories(Set(remoteNotificationCategories.values))
        UNUserNotificationCenter.current().delegate = notificationPresenter
        refreshNotificationAuthorization()
        if identity != nil { startListener() }
        if TestInstance.enabled { startTestControl() }
        folders.loadJournals()
        folderReceiver.loadJournals()
        loadResumePartials()
        browserSupport.host = self
        quickActions.available = { [weak self] in self?.isFeatureAvailable($0) == true }
        quickActions.availableFor = { [weak self] feature, id in self?.isFeatureAvailable(feature, for: id) == true }
        quickActions.send = { [weak self] in self?.sendQuickPayload(kind: $0, payload: $1) == true }
        quickActions.onActivity = { [weak self] kind, deviceID in
            guard let self else { return }
            let id = deviceID.isEmpty ? self.session?.remoteDeviceID : deviceID
            guard let id else { return }
            self.recordActivity(kind, deviceID: id, deviceName: self.registry.session(for: id)?.peerName ?? self.trustedName(id))
        }
        quickActions.openRightAway = { [weak self] in self?.settings.openLinksRightAway == true }
        macActions.isAllowed = { [weak self] id in self?.isFeatureAvailable(.macActions, for: id) == true }
        macActions.send = { [weak self] id, kind, payload in
            guard let self, let current = self.registry.session(for: id) else { return false }
            return self.sendQuickPayload(kind: kind, payload: payload, to: current)
        }
        macActions.onCatalogChange = { [weak self] in self?.sendActionsCatalogs() }
        focusSync.broadcast = { [weak self] active in
            guard let self else { return }
            for (_, current) in self.registry.broadcastTargets({ _, link in link.remoteFocusSync }) {
                _ = self.sendQuickPayload(kind: "focus.state", payload: focusStatePayload(active), to: current)
            }
        }
        focusSync.onSettingsChange = { [weak self] in self?.sendFeatureState() }
        devicePresence.send = { [weak self] peer, packet in
            guard let self, let current = self.registry.session(for: peer.deviceID),
                  current.id == peer.sessionID, self.devicePresencePermitted(current) else { return }
            _ = self.sendQuickPayload(kind: "presence.state", payload: packet.payload, to: current)
        }
        presenceSettingsCancellable = settings.$shareActivityStatus.removeDuplicates().dropFirst()
            .sink { [weak self] _ in
                DispatchQueue.main.async { self?.sendFeatureState() }
            }
        wireSettingsSync()
        camera.send = { [weak self] id, payload in
            guard let self, let current = self.registry.session(for: id) else { return false }
            return self.sendQuickPayload(kind: "camera.request", payload: payload, to: current)
        }
        phoneScreen.presenter = phoneScreenWindows
        phoneScreenWindows.controlling = phoneScreen
        phoneScreenWindows.reduceMotion = { [weak self] in self?.settings.reduceMotion == true }
        phoneScreenWindows.sendFiles = { [weak self] urls, id in self?.sendToDefaultFolder(urls, phoneID: id) == true }
        phoneScreen.unavailable = { [weak self] id, name in
            guard let self, !self.screenAvailable(for: id) else { return nil }
            let known = self.registry.state(for: id)?.featureStateReceived == true
            return String(format: known ? L10n.text("screen.status.disabled", fallback: "\u{201C}Share screen with other devices\u{201D} is off on %@")
                              : L10n.text("screen.status.notConnected", fallback: "%@ is not connected"), name)
        }
        phoneScreen.phoneControlAvailable = { [weak self] id in self?.registry.state(for: id)?.remotePhoneControl == true }
        phoneScreen.send = { [weak self] id, kind, payload in
            guard let self, let current = self.registry.session(for: id) else { return false }
            return self.sendQuickPayload(kind: kind, payload: payload, to: current)
        }
        phoneScreen.onSettingsChange = { [weak self] in
            self?.sendFeatureState()
            self?.publish()
        }
        SmsPictureFiles.clear()
        textMessages.send = { [weak self] id, kind, payload in
            guard let self, self.textMessagesAvailable(for: id),
                  let current = self.registry.session(for: id) else { return false }
            return self.sendQuickPayload(kind: kind, payload: payload, to: current)
        }
        textMessages.isAvailable = { [weak self] id in self?.textMessagesAvailable(for: id) == true }
        textMessages.keepOnDisk = { [weak self] in self?.settings.smsKeepOnMac ?? false }
        textMessages.onReplyFailed = { [weak self] item in self?.postReplyFailed(item) }
        phoneCalls.send = { [weak self] id, kind, payload in
            guard let self, self.callsAvailable(for: id), let current = self.registry.session(for: id) else { return false }
            return self.sendQuickPayload(kind: kind, payload: payload, to: current)
        }
        phoneCalls.isAvailable = { [weak self] id in self?.callsAvailable(for: id) == true }
        phoneCalls.recentCount = { [weak self] in self?.settings.callsRecentCount ?? 20 }
        phonebook.isOn = { [weak self] id, book in self?.settings.isEnabled(book.feature, for: id) == true }
        phonebook.isAvailable = { [weak self] id, book in self?.phonebookAvailable(for: id, book) == true }
        phonebook.send = { [weak self] id, kind, payload in
            guard let self, self.phonebookAvailable(for: id, .of(kind: kind)), let current = self.registry.session(for: id) else { return false }
            return self.sendQuickPayload(kind: kind, payload: payload, to: current)
        }
        phonebook.onNamesChanged = { [weak self] id in self?.textMessages.namesChanged(id) }
        textMessages.nameFor = { [weak self] id, address in self?.phonebook.name(for: address, phoneID: id) }
        textMessages.keptContacts = { [weak self] id, query in
            (self?.phonebook.search(query, phoneID: id, limit: 20) ?? []).flatMap { contact in
                contact.numbers.map { SmsContact(name: contact.name, address: $0.address, label: $0.label) }
            }
        }
        remoteInput.isAllowed = { [weak self] id in self?.isFeatureAvailable(.remoteInput, for: id) == true }
        remoteInput.send = { [weak self] id, kind, payload in
            guard let self, let current = self.registry.session(for: id) else { return false }
            return self.sendQuickPayload(kind: kind, payload: payload, to: current)
        }
        // One controller at a time: the touchpad waits while another phone controls through a stream, and back.
        remoteInput.controlledElsewhere = { [weak self] id in self?.macScreen.controllerDevice.map { $0 != id } ?? false }
        wireMacScreen()
        mediaController.allowed = { [weak self] in
            guard let self, self.settings.globalFeatures[.media] == true else { return false }
            // Read for the devices that show it, or for the media card while the panel is open.
            return self.mediaDevices.panelOpen || self.registry.connectedIDs.contains { self.isFeatureAvailable(.media, for: $0) }
        }
        mediaController.onState = { [weak self] payload in
            // Every device with Media on shows this Mac's player, and so does its own media card.
            guard let self else { return }
            self.mediaDevices.receive(payload, from: MediaDevices.thisMac)
            for (_, current) in self.registry.broadcastTargets({ id, _ in self.isFeatureAvailable(.media, for: id) }) {
                _ = self.sendQuickPayload(kind: "media.state", payload: payload, to: current)
            }
        }
        wireMediaDevices()
        callMedia.enabled = { [weak self] in self?.settings.globalFeatures[.callQuiet] == true }
        callMedia.allowed = { [weak self] id in self?.isFeatureAvailable(.callQuiet, for: id) == true }
        callMedia.policy = { [weak self] in self?.settings.callMediaPolicy ?? CallMediaPolicy() }
        callMedia.send = { [weak self] id, kind, payload in
            guard let self, let current = self.registry.session(for: id), self.callMediaPermitted(current) else { return false }
            return self.sendQuickPayload(kind: kind, payload: payload, to: current)
        }
        callMedia.onChanged = { [weak self] in self?.objectWillChange.send() }
        callMedia.settingsChanged()
        settings.$callMediaMode.combineLatest(settings.$callMediaRestoration).dropFirst()
            .sink { [weak self] _ in DispatchQueue.main.async { self?.callMedia.settingsChanged() } }
            .store(in: &callMediaCancellables)
        mediaController.$pauseForCalls.dropFirst()
            .sink { [weak self] _ in DispatchQueue.main.async { self?.publishRemoteCall() } }
            .store(in: &callMediaCancellables)
        shortcuts.perform = { [weak self] action in
            switch action {
            case .clipboard: self?.sendClipboard()
            case .call: self?.sendCallFromClipboard()
            case .link: self?.quickActions.sendClipboardLink()
            case .ping: self?.sendPing()
            }
        }
        shortcuts.register()
        autoClipboard.onDecision = { [weak self] decision in self?.handleAutomaticClipboard(decision) }
        autoClipboard.onUniversalClipboard = { [weak self] in
            // Its own Mac sends it; passing it on again would make two copies of one.
            self?.diagnostics.record(category: "clipboard", event: "universal_clipboard_skipped")
            BridgeyLog.line(BridgeyLog.clipboard, LogLines.clipboard(BridgeyLog.policy, event: "skipped universal_clipboard"))
        }
        autoClipboard.offersAvailable = { [weak self] in self?.clipboardOffersAvailable == true }
        configureClipboardOffers()
        clipboardFilesCancellable = Publishers.CombineLatest(settings.$clipboardFilesEnabled, settings.$clipboardEagerLimit)
            .dropFirst()
            .sink { [weak self] _ in
                DispatchQueue.main.async { self?.sendFeatureState() }
            }
        accessibilityCancellable = remoteInput.$accessibilityTrusted.removeDuplicates().dropFirst()
            .sink { [weak self] _ in DispatchQueue.main.async { self?.sendActionsCatalogs() } }
        autoClipboardCancellable = Publishers.CombineLatest(settings.$autoClipboardEnabled, settings.$autoClipboardDevices)
            .dropFirst()
            .sink { [weak self] _ in
                DispatchQueue.main.async { self?.refreshAutoClipboard() }
            }
        settingsCancellable = Publishers.CombineLatest3(
            settings.$globalFeatures,
            settings.$deviceFeatures,
            settings.$notificationHistoryEnabled
        )
            .dropFirst()
            .sink { [weak self] value in
                DispatchQueue.main.async {
                    guard let self else { return }
                    for id in self.registry.connectedIDs where !self.settings.isEnabled(.battery, for: id) {
                        self.registry.update(id) { $0.battery = nil }
                    }
                    self.macScreen.policyChanged()
                    self.publish()
                    if !self.featureEnabled(.ping) { self.clearPingStatus() }
                    if !self.isFeatureAvailable(.links) { self.quickActions.reset() }
                    self.mediaController.reset()
                    self.mediaDevicesChanged()
                    if !self.featureEnabled(.clipboard) { self.clearClipboardSendStatus() }
                    for id in self.registry.connectedIDs where !self.settings.isEnabled(.notifications, for: id) {
                        self.clearRemoteCall(for: id, reason: "notifications_off_mac")
                    }
                    if !self.featureEnabled(.calls) {
                        self.clearPendingCall()
                        self.clearCallStatus()
                    }
                    if value.2 {
                        self.notificationHistory = self.notificationHistoryStore.load()
                    } else {
                        self.clearNotificationHistory()
                    }
                    self.sendFeatureState()
                    // Calls window: a phone no longer allowed here loses what this Mac kept for it.
                    for id in self.phoneCalls.phones.keys where !self.callsAvailable(for: id) { self.phoneCalls.forget(id) }
                    // Contacts and call history: a copy whose switch is off here goes, with the phone away too.
                    for device in self.trustedDevices { self.phonebookPolicyChanged(device.id) }
                    self.refreshCallMediaPeers()
                    self.callMedia.settingsChanged()
                    self.publishRemoteCall()
                    self.sendActionsCatalogs()
                    self.mediaController.refresh()
                    self.publishLocalBattery(force: true)
                    self.refreshAutoClipboard()
                    // Files or Clipboard may be back on: what waited for that goes now.
                    for id in self.registry.connectedIDs where self.registry.state(for: id)?.featureStateReceived == true { self.sendWaiting(to: id) }
                }
            }
        configureConnect()
        sendFailures.watch(self)
        startReconnecting()
        accountSettings.start()
        // Before anything can connect: a device the list has dropped is gone from here on.
        account.attach(self)
    }

    func refreshNotificationAuthorization() {
        let notificationCenter = UNUserNotificationCenter.current()
        notificationCenter.getNotificationSettings { [weak self] settings in
            let authorized = settings.authorizationStatus == .authorized || settings.authorizationStatus == .provisional
            DispatchQueue.main.async {
                self?.notificationsAuthorized = authorized
                self?.notificationPermissionDetermined = settings.authorizationStatus != .notDetermined
            }
        }
    }

    func enableNotifications() {
        let notificationCenter = UNUserNotificationCenter.current()
        notificationCenter.getNotificationSettings { [weak self] settings in
            guard let self else { return }
            if settings.authorizationStatus != .notDetermined {
                DispatchQueue.main.async { self.openNotificationSettings() }
                return
            }
            Task { @MainActor in self.requestNotificationAuthorization() }
        }
    }

    private func requestNotificationAuthorization() {
        let notificationCenter = UNUserNotificationCenter.current()
        notificationCenter.requestAuthorization(options: [.alert, .sound]) { [weak self] granted, error in
            DispatchQueue.main.async {
                self?.notificationsAuthorized = granted
                self?.notificationPermissionDetermined = true
            }
            if let error {
                BridgeyLog.notifications.error("notifications authorization failed error=\(String(describing: error), privacy: .public)")
            } else {
                BridgeyLog.notifications.notice("notifications authorization granted=\(granted, privacy: .public)")
            }
        }
    }

    func openNotificationSettings() {
        guard let url = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension") else { return }
        NSWorkspace.shared.open(url)
    }

    func observe(_ discovery: BonjourDiscovery) {
        restartDiscovery = { [weak discovery] reason in discovery?.restart(reason: reason) }
        discoveryHealth = { [weak discovery] in discovery?.health ?? .stopped }
        discoveryCancellable = discovery.$peers.sink { [weak self] peers in
            self?.connectTrustedPeerIfNeeded(peers)
        }
        startTailnetDiscovery()
    }

    /// Try again from the panel card: reads the pairing file or the old Keychain items again
    /// (macOS may ask once), then starts pairing as a normal launch would.
    func retryPairingStore() {
        pairingStore.load()
        pairingStoreIssue = pairingStore.issue
        guard identity == nil, let contents = pairingStore.contents,
              let loaded = MacIdentity(rawKey: contents.identityKey) else {
            publish()
            return
        }
        identity = loaded
        trustRegistry.dropEndedGuests()
        trustedDeviceIDs = trustRegistry.deviceIDs
        startGuestTicker()
        if listener == nil { startListener() }
        publish()
        connectTrustedPeerIfNeeded(lastPeers)
    }

    /// A pairing (or reconnect) the user started. Never disturbs other connected phones. `deviceIDHint` and
    /// `addresses`: what discovery showed for the device the user tapped (crossed pairing checks both).
    func pair(host: String, port: Int, peerName: String, deviceIDHint: String? = nil, addresses: [String] = []) {
        // Without the stored identity a pairing would bind the phone to a key we cannot keep.
        guard identity != nil else { return }
        if let deviceIDHint { setDisconnectHold(deviceIDHint, false) }
        diagnostics.record(category: "pairing", event: "connection_started")
        guard let endpointPort = NWEndpoint.Port(rawValue: UInt16(port)) else {
            failPairing(.couldNotConnect, peerName: peerName, detail: "Invalid peer port")
            return
        }
        endAllowWait()
        endPairingSession(reason: .cancelled)
        // The tapped device's ID from discovery, when it is there: a committed offer meanwhile that claims that ID and
        // comes from one of its addresses is a crossed pairing. This dial always commits (a first pairing or a pairing
        // again with a code), never a trusted reconnect, which dials with `deviceID`.
        crossedTarget = deviceIDHint.map { CrossedPairingTarget(deviceID: $0, addresses: [host] + addresses) }
        lastPairingPeer = PairingPeer(dialled: true, host: host, port: port, peerName: peerName, deviceID: deviceIDHint?.lowercased())
        pairingFlow = .connecting(peerName)
        publish()
        BridgeyLog.pairing.notice("pairing started peer=\(peerName, privacy: .private)")
        pairingSession = dial(host: host, port: endpointPort, peerName: peerName, deviceID: nil)
    }

    /// Opens a session to a phone. `deviceID` marks a reconnect to a trusted phone (no prompt).
    @discardableResult
    private func dial(host: String, port: NWEndpoint.Port, peerName: String, deviceID dialDeviceID: String?) -> Session {
        let parameters: NWParameters
        if dialDeviceID != nil {
            // A reconnect gives up quickly on an address that does not answer; the schedule retries.
            let tcp = NWProtocolTCP.Options()
            tcp.connectionTimeout = Int(ReconnectPolicy.connectTimeout)
            parameters = NWParameters(tls: nil, tcp: tcp)
        } else {
            parameters = .tcp
        }
        let connection = NWConnection(host: NWEndpoint.Host(host), port: port, using: parameters)
        let current = Session(connection: connection, peerName: peerName)
        current.initiatedLocally = true
        current.endpoint = (host, Int(port.rawValue), peerName)
        current.remoteHost = host
        current.dialDeviceID = dialDeviceID
        current.id = UUID().uuidString.lowercased()
        current.privateKey = P256.KeyAgreement.PrivateKey()
        current.localEphemeralKey = current.privateKey!.publicKey.x963Representation.base64EncodedString()
        current.tagSender = deviceID
        // A first pairing commits to its key and reveals it after the answer (protocol 2); a reconnect to a
        // trusted phone sends the key, because that phone's pinned identity signature authenticates it.
        // A background reconnect never commits (it can never become a code prompt), and goes out only to a phone that
        // is still trusted: one forgotten since the reconnect was scheduled gets no offer at all.
        let backgroundTrusted = dialDeviceID.map { trustedIdentityKey($0) != nil } ?? false
        current.committed = PairingRules.diallerCommits(userStarted: dialDeviceID == nil, targetTrusted: dialDeviceID != nil)
        let offerAllowed = dialDeviceID == nil || PairingRules.backgroundDialAllowed(targetTrusted: backgroundTrusted)
        registry.addPending(current, initiatedLocally: true)
        scheduleConnectionTimeout(for: current)
        configure(current) { [weak self, weak current] in
            guard let self, let current, current.privateKey != nil else { return }
            guard offerAllowed else {
                BridgeyLog.reconnect.notice("dial dropped: no longer trusted")
                current.dropReason = "not_trusted"
                current.close()
                return
            }
            current.send(PairingMessage(
                kind: "pairing.offer",
                sessionId: current.id,
                deviceId: self.deviceID,
                deviceName: self.deviceName,
                publicKey: current.committed ? nil : current.localEphemeralKey,
                targetDeviceId: current.dialDeviceID,
                commitment: current.committed
                    ? SessionSecurity.commitment(sessionID: current.id, publicKey: current.localEphemeralKey) : nil,
                protocolVersion: SessionSecurity.protocolVersion
            ))
        }
        return current
    }

    /// Codes match, for the prompt with this token only (a prompt replaced meanwhile is never confirmed by mistake).
    /// With `guest`, the other device is a guest here for that long; the check of the code is the same either way.
    func confirm(token: String, guest: GuestTime? = nil) {
        guard let current = pairingSession, PairingRules.promptMatches(sessionToken: current.token, requested: token),
              current.pairingKey != nil, !current.localConfirmed else { return }
        current.guestLength = guest?.milliseconds()
        confirm(current)
    }

    /// Don't match: tells the other device (`mismatch`) and shows MISMATCH_LOCAL. Nothing is stored.
    func reject(token: String) {
        guard let current = pairingSession, PairingRules.promptMatches(sessionToken: current.token, requested: token) else { return }
        BridgeyLog.pairing.notice("codes rejected by the user")
        endPairingSession(reason: .mismatch)
        failPairing(.mismatchLocal, peerName: current.peerName)
    }

    /// Try again on a failure card: the dialler dials the same address again; the end that was dialled dials the
    /// other device where discovery sees it now. Not found: back to the nearby list.
    func retryPairing() {
        guard let peer = lastPairingPeer else {
            cancel()
            return
        }
        if peer.dialled, let host = peer.host, let port = peer.port {
            pair(host: host, port: port, peerName: peer.peerName, deviceIDHint: peer.deviceID,
                 addresses: crossedTarget.map { Array($0.addresses) } ?? [])
            return
        }
        if let id = peer.deviceID?.lowercased(),
           let found = lastPeers.first(where: { $0.deviceIDHint?.lowercased() == id }),
           let host = found.host, let port = found.port {
            pair(host: host, port: port, peerName: peer.peerName, deviceIDHint: id, addresses: found.addresses)
            return
        }
        cancel()
    }

    /// Allow pairing: committed offers are answered for two minutes (a second tap starts them again).
    func armPairing() {
        arming.arm()
        if pairingRequest?.oldVersion == false { clearPairingRequest() }
        dismissedRequest = nil
        refreshArming()
    }

    func disarmPairing() {
        arming.disarm()
        refreshArming()
    }

    /// Allow pairing does not survive sleep.
    private func pairingSystemWillSleep() {
        arming.systemWillSleep()
        refreshArming()
    }

    /// A pairing screen (setup's pair step) keeps pairing allowed while it is open.
    func holdPairingArmed(_ on: Bool) {
        pairingScreenOpen = on
        arming.hold(on)
        refreshArming()
    }

    func dismissPairingRequest() {
        if let request = pairingRequest { dismissedRequest = (request.deviceID.lowercased(), systemUptimeClock() + PairingArming.duration) }
        clearPairingRequest()
    }

    private func refreshArming() {
        let remaining = arming.remainingSeconds
        if armedRemainingSeconds != remaining { armedRemainingSeconds = remaining }
        if pairingArmed != arming.isArmed { pairingArmed = arming.isArmed }
        if remaining > 0, armingTicker == nil {
            armingTicker = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
                Task { @MainActor in self?.refreshArming() }
            }
        } else if remaining == 0 {
            armingTicker?.invalidate()
            armingTicker = nil
        }
    }

    /// "<name> wants to pair", for two minutes, unless the user dismissed this device's card.
    private func showPairingRequest(_ request: PairingRequest) {
        if let dismissed = dismissedRequest, dismissed.deviceID == request.deviceID.lowercased(), systemUptimeClock() < dismissed.until {
            return
        }
        if pairingRequest != request { pairingRequest = request }
        pairingRequestExpiry?.cancel()
        let expiry = DispatchWorkItem { [weak self] in self?.clearPairingRequest() }
        pairingRequestExpiry = expiry
        DispatchQueue.main.asyncAfter(deadline: .now() + PairingArming.duration, execute: expiry)
    }

    private func updatePairingAttention() {
        pairingAttention.update(request: pairingRequest, flow: pairingFlow, onScreen: MenuBarHost.isPanelOpen || pairingScreenOpen || account.ownsPairing)
    }

    private func clearPairingRequest() {
        pairingRequestExpiry?.cancel()
        pairingRequestExpiry = nil
        if pairingRequest != nil { pairingRequest = nil }
    }

    private func confirm(_ current: Session) {
        guard !current.localConfirmed, !current.ended else { return }
        guard let identity else {
            current.close()
            return
        }
        current.localConfirmed = true
        let identityKey = identity.publicKey
        current.send(PairingMessage(
            kind: "pairing.confirm",
            sessionId: current.id,
            deviceId: deviceID,
            identityKey: identityKey,
            proof: confirmationProof(
                key: current.pairingKey!,
                sessionID: current.id,
                deviceID: deviceID,
                identityKey: identityKey
            ),
            signature: identity.sign(authTranscript(current)),
            platform: current.ownInvitePlatform
        ))
        publishPrompt(current)
        completeIfConfirmed(current)
    }

    /// Cancels the pairing in progress (`cancelled`), or closes its failure or success card. Connected phones stay connected.
    func cancel() {
        endInvite()
        endAllowWait()
        endPairingSession(reason: .cancelled)
        pairingFlow = .idle
        publish()
    }

    /// Ends the pairing on screen: tells the other device why and closes. Its onFailure then finds no pairing to fail.
    private func endPairingSession(reason: PairingCancelReason) {
        guard let current = pairingSession else { return }
        pairingSession = nil
        current.sendThenClose(PairingMessage(kind: "pairing.cancel", sessionId: current.id, reason: reason.rawValue))
    }

    /// Disconnect (panel, Settings): clears a pairing failure or success, else disconnects the selected phone.
    func dismiss() {
        switch pairingFlow {
        case .failed, .paired:
            cancel()
            return
        default:
            break
        }
        guard let id = registry.target(selected: selectedDeviceID) else {
            cancel()
            return
        }
        disconnect(deviceID: id, hold: true)
    }

    /// Disconnects one phone; the others stay connected. `hold`: the person chose Disconnect, so it stays off until
    /// Connect; without it the link comes back through the normal reconnect.
    func disconnect(deviceID id: String, hold: Bool = false) {
        if hold { setDisconnectHold(id, true) }
        guard let current = registry.session(for: id) else { return }
        current.ended = true
        current.connectionTimeout?.cancel()
        current.heartbeat?.cancel()
        registry.remove(current)
        // A last word on its way (sendThenClose) closes the connection itself once it has gone out.
        if !current.closing { current.close() }
        deviceDisconnected(id, reason: "user_disconnect")
    }

    /// Closes a session that has not authenticated yet. The pairing on screen ends as with Cancel, so the other device
    /// hears it and no failure card shows.
    private func closeWaiting(_ current: Session, reason: String) {
        if pairingSession === current || parkedPairing?.session == ObjectIdentifier(current) { cancel() }
        // Its last word is going out already, and nothing more is read from it.
        guard !current.closing else { return }
        current.dropReason = reason
        current.ended = true
        current.connectionTimeout?.cancel()
        registry.remove(current)
        dialFinished(current)
        current.close()
    }

    /// Reset > Everything: every session ends, the waiting ones too, before the pairings go.
    func endSessionsForReset() {
        cancel()
        registry.pendingSessions.forEach { closeWaiting($0, reason: "reset") }
        for id in registry.connectedIDs { disconnect(deviceID: id) }
    }

    private func setDisconnectHold(_ id: String, _ held: Bool) {
        guard held ? disconnectHold.hold(id) : disconnectHold.release(id) else { return }
        disconnectHold.save()
        publishReconnectStates()
        connectSync()
    }

    /// The send target for single-phone actions (panel chip menu).
    func selectDevice(_ id: String?) {
        selectedDeviceID = id
        publish()
    }

    func forget(deviceID: String) {
        if isGuest(deviceID) { return endGuest(deviceID) }
        forgetNow(deviceID)
        account.forgot(deviceID)
    }

    /// Everything that could go on or go again for a device: when it is forgotten, and when it becomes a guest, which resumes
    /// nothing. Its kept partials (files_resume_draft1) go too, the one arriving now included.
    fileprivate func dropResumable(_ deviceID: String) {
        for transferID in transferDevices.filter({ $0.value == deviceID }).map(\.key) where incomingFiles[transferID] != nil {
            _ = dropIncoming(transferID)
        }
        resumePartials.forget(peer: deviceID)
        _ = autoResume.due(phone: deviceID, now: Date(), enabled: false)
        fileResumePhones.remove(deviceID)
        folders.forget(deviceID)
        folderReceiver.forget(deviceID)
        waitingSends.forget(deviceID: deviceID)
        lateCancels.forget(deviceID)
    }

    private func forgetNow(_ deviceID: String) {
        macScreen.forget(deviceID)
        dropResumable(deviceID)
        alertedNotificationIdentifiers.remove(deviceID: deviceID)
        notificationPresentations.remove(deviceID: deviceID)
        transferHistory.forget(deviceID: deviceID)
        clearClipboardCache()
        let waiting = sessionTrust.forget(deviceID)
        protocolPins.remove(deviceID)
        lanFirstMemory.remove(deviceID)
        trustedDeviceIDs.remove(deviceID)
        waiting.forEach { closeWaiting($0, reason: "forgotten") }
        settings.removeDevice(deviceID)
        batteryAlerts.forget(deviceID)
        focusSync.forget(deviceID)
        textMessages.forget(deviceID)
        phoneCalls.forget(deviceID)
        phonebook.forget(deviceID)
        settingsSync.forget(deviceID)
        reconnect.forget(deviceID)
        setDisconnectHold(deviceID, false)
        connect.store.forget(deviceID)
        agentsMirror.forget(deviceID)
        callMedia.drop(deviceID, reason: .permissionLost)
        disconnect(deviceID: deviceID)
        PhoneFilesWindowController.forget(deviceID)
        connectSync()
        BridgeyLog.pairing.notice("pairing revoked peer=\(shortDeviceID(deviceID), privacy: .public)")
    }

    /// Recomputes the per-phone list and the selected phone's mirrors (state, features, battery).
    private func publish() {
        defer { phoneFilesController.phonesChanged(); refreshDevicePresence() }
        publishHealth()
        let phones = registry.connections.filter { !trustRegistry.isAccountOnly($0.id) }
        if connectedPhones != phones { connectedPhones = phones }
        let targetID = registry.target(selected: selectedDeviceID)
        let target = phones.first { $0.id == targetID }
        let newState: PairingState = target.map { .connected(deviceID: $0.id, peerName: $0.name) } ?? pairingFlow
        if state != newState { state = newState }
        let link = target?.state ?? PhoneLinkState()
        if remoteFeatures != link.remoteFeatures { remoteFeatures = link.remoteFeatures }
        if androidRinging != link.ringing { androidRinging = link.ringing }
        remoteFeatureStateReceived = link.featureStateReceived
        remoteClipboardFiles = link.remoteClipboardFiles
        if targetID != publishedTarget {
            publishedTarget = targetID
            quickActions.targetChanged(connected: Set(registry.connectedIDs))
            refreshAutoClipboard()
        }
    }

    /// One phone's session ended: only its calls, transfers and clipboard fetches go, and its
    /// reconnect starts.
    /// `detail`: the session's route, direction, age and silence (`disconnectDetail`), for diagnostics.
    private func deviceDisconnected(_ id: String, reason: String, detail: String? = nil) {
        callMedia.drop(id)
        mediaDevices.remove(id)
        notificationPresentations.remove(deviceID: id)
        ConnectTiming.mark("app.disconnected", peer: id, detail: reason)
        cancelTransfers(for: id)
        dropGuestOffers(of: id)
        focusSync.forget(id)
        remoteInput.disconnected(deviceID: id)
        macActions.disconnected(deviceID: id)
        camera.disconnected(id)
        updatesPhoneDisconnected(id)
        phoneScreen.disconnected(id)
        macScreen.disconnected(id)
        speedTest.phoneDisconnected(id)
        replyReceipts.lost(deviceID: id).forEach { BridgeyNotice.post($0) }
        textMessages.disconnected(id)
        phoneCalls.disconnected(id)
        phonebook.disconnected(id)
        settingsSync.sessionEnded(id)
        var record = healthRecords[id] ?? DeviceHealthRecord()
        record.connectedSince = nil
        record.lastDropReason = healthToken(reason)
        record.lastDropAt = Date()
        record.roundTrips = HeartbeatRoundTrips()
        healthRecords[id] = record
        clipboardConnectionLost(id)
        clearRemoteCall(for: id, reason: "disconnected")
        if macRingingFrom == id { stopMacSound() }
        if registry.connectedIDs.isEmpty {
            clearClipboardSendStatus()
            clearCallStatus()
            clearPingStatus()
            mediaController.reset()
            lastSentBattery = nil
        }
        publish()
        connectSync()
        BridgeyLog.transport.notice("disconnected peer=\(shortDeviceID(id), privacy: .public) reason=\(reason, privacy: .public)")
        diagnostics.record(category: "transport", event: "disconnected", outcome: reason, device: id, detail: detail)
        guard trustedDeviceIDs.contains(id) else { return }
        reconnect.disconnected(id)
        discoveryWindowStart = clock.now
        armDiscoveryRestartTimer()
    }

    /// Shows `reason` for the user's pairing; never touches connected phones.
    private func failPairing(_ reason: PairingFailure, peerName: String? = nil, detail: String? = nil) {
        endInvite()
        let name = peerName ?? pairingSession?.peerName ?? lastPairingPeer?.peerName ?? "Bridgey device"
        endAllowWait()
        pairingSession = nil
        pairingFlow = .failed(reason, peerName: name, detail: detail)
        diagnostics.record(category: "pairing", event: "failed", outcome: reason.rawValue)
        publish()
    }

    /// The other device answered `not_armed`: dial it again every 3 s on a fresh connection for up to two minutes,
    /// until someone taps Allow pairing there (the answer then arrives and the code appears).
    private func waitForAllow(after current: Session) {
        guard let endpoint = current.endpoint, let port = NWEndpoint.Port(rawValue: UInt16(clamping: endpoint.port)) else {
            failPairing(.couldNotConnect, peerName: current.peerName)
            return
        }
        let now = systemUptimeClock()
        let startedAt = allowWait?.startedAt ?? now
        guard now - startedAt < PairingArming.duration else {
            failPairing(.notAllowed, peerName: current.peerName)
            return
        }
        pairingSession = nil
        allowWait?.retry?.cancel()
        let peerName = current.peerName
        let retry = DispatchWorkItem { [weak self] in
            guard let self, self.allowWait != nil, self.pairingSession == nil else { return }
            self.pairingSession = self.dial(host: endpoint.host, port: port, peerName: peerName, deviceID: nil)
        }
        allowWait = (startedAt, retry)
        if pairingFlow != .waitingForAllow(peerName) {
            pairingFlow = .waitingForAllow(peerName)
            publish()
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 3, execute: retry)
    }

    private func endAllowWait() {
        allowWait?.retry?.cancel()
        allowWait = nil
        parkedPairing = nil
    }

    /// The user's own committed pairing, until the device it dials answers: the dial is in flight or it waits for Allow
    /// pairing there. Nil for a pairing the other device started, or when discovery gave no ID.
    private var ownPairingPending: Bool {
        guard let peer = lastPairingPeer, peer.dialled, let target = crossedTarget, peer.deviceID == target.deviceID else {
            return false
        }
        if allowWait != nil { return true }
        guard let own = pairingSession, own.initiatedLocally, own.dialDeviceID == nil, !own.ended, own.pairingKey == nil else {
            return false
        }
        return true
    }

    /// Crossed pairing, the other device's dial won: this Mac's own dial (or wait for Allow pairing) is parked, and the
    /// offer just answered becomes the user's pairing, so its code shows here. If that offer ends before its code shows,
    /// the parked pairing resumes (`resumeParkedPairing`); a later failure shows on the pairing card.
    private func yieldOwnPairing(to current: Session) {
        let parked = lastPairingPeer.map { ParkedPairing(peer: $0, allowStartedAt: allowWait?.startedAt, session: ObjectIdentifier(current)) }
        allowWait?.retry?.cancel()
        allowWait = nil
        if let own = pairingSession, own !== current {
            // The own dial in flight closes quietly; resuming dials again.
            pairingSession = nil
            own.dropReason = "pairing_crossed"
            own.close()
        }
        parkedPairing = parked
        if pairingRequest?.deviceID.lowercased() == current.remoteDeviceID.lowercased() { clearPairingRequest() }
        pairingSession = current
        pairingFlow = .connecting(current.peerName)
        publish()
    }

    /// The crossed offer ended before its code showed: the user's own pairing goes on where it was (dialling again, and
    /// still inside the two minutes of a wait for Allow pairing).
    private func resumeParkedPairing(_ parked: ParkedPairing) {
        parkedPairing = nil
        pairingSession = nil
        guard let host = parked.peer.host, let port = parked.peer.port, let endpointPort = NWEndpoint.Port(rawValue: UInt16(clamping: port)) else {
            failPairing(.couldNotConnect, peerName: parked.peer.peerName)
            return
        }
        BridgeyLog.pairing.notice("crossed pairing ended before its code: own pairing resumes")
        diagnostics.record(category: "pairing", event: "crossed", outcome: "resumed", device: parked.peer.deviceID)
        lastPairingPeer = parked.peer
        if let startedAt = parked.allowStartedAt {
            allowWait = (startedAt, nil)
            pairingFlow = .waitingForAllow(parked.peer.peerName)
        } else {
            pairingFlow = .connecting(parked.peer.peerName)
        }
        publish()
        pairingSession = dial(host: host, port: endpointPort, peerName: parked.peer.peerName, deviceID: nil)
    }

    func updateDeviceName(_ value: String) {
        deviceName = String(value.trimmingCharacters(in: .whitespacesAndNewlines).prefix(64))
    }

    func sendCallFromClipboard() {
        guard !ClipboardOwnWrite.isLazy(AppPasteboard.current.changeCount),
              let value = AppPasteboard.current.string(forType: .string) else {
            setTransientCallStatus("Copy a phone number first")
            return
        }
        sendCall(value)
    }

    func sendCallWhenConnected(_ value: String, source: CallRequestSource) {
        guard let number = normalizedPhoneNumber(value) else {
            setTransientCallStatus("Phone link does not contain a valid number")
            return
        }
        switch otherAppCallDecision(source: source, policy: settings.otherAppCallPolicy) {
        case .refuse:
            setTransientCallStatus(L10n.text("call.refused", fallback: "Calls from other apps are off in Settings > Phone > Calls"))
            return
        case .ask:
            // Asked once the Service or the link handler has returned, so the other app does not wait on it.
            DispatchQueue.main.async { [weak self] in
                guard let self, self.confirmCall(number) else { return }
                self.sendCallWhenConnected(number, source: .bridgey)
            }
            return
        case .callNow:
            break
        }
        pendingCallNumber = number
        pendingCallExpiryWorkItem?.cancel()
        if flushPendingCallIfPossible() { return }
        callStatusClearWorkItem?.cancel()
        callStatusClearWorkItem = nil
        callStatus = "Waiting for your phone to connect…"
        let expiry = DispatchWorkItem { [weak self] in
            guard let self, self.pendingCallNumber == number else { return }
            self.pendingCallNumber = nil
            self.pendingCallExpiryWorkItem = nil
            self.setTransientCallStatus("Your phone did not connect in time")
        }
        pendingCallExpiryWorkItem = expiry
        DispatchQueue.main.asyncAfter(deadline: .now() + 30, execute: expiry)
    }

    /// Asks on this Mac before a call another app started goes to the phone. Call with Don't ask again
    /// checked sets Settings > Calls to Call right away; Cancel never changes the setting.
    private func confirmCall(_ number: String, phoneName: String? = nil) -> Bool {
        let alert = makeCallConfirmationAlert(number: number, phoneName: phoneName ?? session?.peerName)
        NSApp.activate(ignoringOtherApps: true)
        guard alert.runModal() == .alertFirstButtonReturn else { return false }
        if alert.suppressionButton?.state == .on { settings.setOtherAppCallPolicy(.callNow) }
        return true
    }

    /// Asks the selected phone, or `target` (a call from the browser extension), to place a call. False when nothing
    /// was sent.
    @discardableResult
    func sendCall(_ value: String, to target: Session? = nil) -> Bool {
        callStatusClearWorkItem?.cancel()
        callStatusClearWorkItem = nil
        guard target.map({ isFeatureAvailable(.calls, for: $0.remoteDeviceID) }) ?? isFeatureAvailable(.calls) else {
            setTransientCallStatus("Calls are turned off or require Bridgey alpha.5 on both devices")
            return false
        }
        guard let number = normalizedPhoneNumber(value) else {
            setTransientCallStatus("Clipboard does not contain a valid phone number")
            return false
        }
        let connected: Bool
        if let target { connected = registry.isActive(target) } else if case .connected = state { connected = true } else { connected = false }
        guard let current = target ?? session, connected, let key = current.pairingKey,
              let plaintext = try? JSONEncoder().encode(CallRequestPayload(number: number)),
              let encrypted = try? encrypt(plaintext, key: key) else {
            setTransientCallStatus("Your phone is not connected")
            return false
        }
        let messageID = UUID().uuidString.lowercased()
        callRequestID = messageID
        callStatus = "Sending call request…"
        current.send(PairingMessage(
            kind: "calls.request",
            sessionId: current.id,
            messageId: messageID,
            nonce: encrypted.nonce,
            ciphertext: encrypted.ciphertext
        ))
        callTimeoutWorkItem?.cancel()
        let peerName = current.peerName
        let timeout = DispatchWorkItem { [weak self] in
            guard self?.callRequestID == messageID else { return }
            self?.callRequestID = nil
            self?.setTransientCallStatus("\(peerName) did not confirm the call request")
        }
        callTimeoutWorkItem = timeout
        DispatchQueue.main.asyncAfter(deadline: .now() + 10, execute: timeout)
        return true
    }

    /// The same, to one phone whichever is selected.
    func sendCall(_ number: String, toDevice id: String) -> Bool {
        guard let target = registry.session(for: id) else { return false }
        return sendCall(number, to: target)
    }

    private func clearCallStatus() {
        callTimeoutWorkItem?.cancel()
        callTimeoutWorkItem = nil
        callStatusClearWorkItem?.cancel()
        callStatusClearWorkItem = nil
        callRequestID = nil
        callStatus = nil
    }

    @discardableResult
    private func flushPendingCallIfPossible() -> Bool {
        let isConnected: Bool
        if case .connected = state { isConnected = true } else { isConnected = false }
        guard let number = pendingCallNumber,
              pendingPhoneCallCanDispatch(
                isConnected: isConnected,
                featureStateReceived: remoteFeatureStateReceived
              ) else { return false }
        pendingCallNumber = nil
        pendingCallExpiryWorkItem?.cancel()
        pendingCallExpiryWorkItem = nil
        sendCall(number)
        return true
    }

    private func clearPendingCall() {
        pendingCallNumber = nil
        pendingCallExpiryWorkItem?.cancel()
        pendingCallExpiryWorkItem = nil
    }

    private func setTransientCallStatus(_ status: String) {
        callStatusClearWorkItem?.cancel()
        callStatus = status
        let work = DispatchWorkItem { [weak self] in
            self?.callStatus = nil
            self?.callStatusClearWorkItem = nil
        }
        callStatusClearWorkItem = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 6, execute: work)
    }

    private func featureEnabled(_ feature: BridgeyFeature, current: Session? = nil) -> Bool {
        let id = (current ?? session)?.remoteDeviceID
        return settings.isEnabled(feature, for: id?.isEmpty == false ? id : nil)
    }

    func isFeatureAvailable(_ feature: BridgeyFeature) -> Bool {
        effectiveFeatureAvailable(
            localEnabled: featureEnabled(feature),
            remoteEnabled: remoteFeatures[feature] != false
        )
    }

    /// `feature` is on here for the phone and on the phone itself.
    func isFeatureAvailable(_ feature: BridgeyFeature, for id: String) -> Bool {
        guard let link = registry.state(for: id) else { return false }
        return effectiveFeatureAvailable(
            localEnabled: settings.isEnabled(feature, for: id),
            remoteEnabled: link.remoteFeatures[feature] != false
        )
    }

    func sendClipboard() {
        guard let current = session, case .connected = state else { return }
        if isGuest(current.remoteDeviceID) {
            _ = sendGuestText(AppPasteboard.current.string(forType: .string) ?? "", to: current)
            return
        }
        guard isFeatureAvailable(.clipboard) else {
            clipboardStatus = "Clipboard is turned off on one of your devices"
            return
        }
        let pasteboard = AppPasteboard.current
        if ClipboardOwnWrite.matches(pasteboard.changeCount) {
            // It came from the phone; reading it would fetch it back.
            clipboardStatus = "This clip came from \(current.peerName)"
            return
        }
        if clipboardOffersAvailable {
            let snapshot = ClipboardContentReader.snapshot(of: pasteboard, changeCount: pasteboard.changeCount, offersAvailable: true)
            let concealed = pasteboardIsConcealed(pasteboard)
            let decision = AutoClipboardFilter.marked(AutoClipboardFilter.content(of: snapshot), concealed: concealed)
            switch decision {
            case .offerText, .offerImages, .offerFiles:
                autoClipboard.noteSent(decision)
                sendClipboardOffer(decision, sensitive: concealed, automatic: false, to: [current],
                                   types: (pasteboard.types ?? []).map(\.rawValue))
                return
            case .skip(.folder):
                clipboardStatus = "Folders aren\u{2019}t sent yet"
                return
            default:
                break
            }
        }
        guard let text = AppPasteboard.current.string(forType: .string), !text.isEmpty else {
            clipboardStatus = "Clipboard is empty or unavailable"
            return
        }
        guard clipboardTextFits(text) else {
            clipboardStatus = "Clipboard exceeds 32 KiB. Send large text or diagnostics as a file."
            return
        }
        let html = AppPasteboard.current.data(forType: .html)
            .flatMap { String(data: $0, encoding: .utf8) }
        sendClipboardContent(text: text, html: html, concealed: pasteboardIsConcealed(AppPasteboard.current), automatic: false, to: [current],
                             types: (AppPasteboard.current.types ?? []).map(\.rawValue))
    }

    /// Automatic clipboard targets: every connected device, phones and Macs, with Clipboard and
    /// Automatic clipboard on. A clip that arrived from a device is never sent on (noteReceived), so
    /// three or more devices do not loop it.
    private func automaticClipboardTargets(offers: Bool = false) -> [Session] {
        registry.broadcastTargets { id, link in
            self.isFeatureAvailable(.clipboard, for: id) && self.settings.isAutoClipboardEnabled(for: id) &&
                (!offers || (self.settings.clipboardFilesEnabled && link.remoteClipboardFiles))
        }.map(\.1)
    }

    /// Automatic clipboard: a settled pasteboard change that passed AutoClipboardFilter.
    /// Text goes to every target as one copy (one activity item).
    private func sendAutomaticClipboard(text: String, html: String?) {
        let targets = automaticClipboardTargets()
        guard !targets.isEmpty else { return }
        sendClipboardContent(text: text, html: html, concealed: false, automatic: true, to: targets)
    }

    /// A settled pasteboard change that passed AutoClipboardFilter.
    private func handleAutomaticClipboard(_ decision: AutoClipboardDecision) {
        switch decision {
        case let .send(text, html):
            sendAutomaticClipboard(text: text, html: html)
        case .offerText, .offerImages, .offerFiles:
            // One offer to every device that takes offers; the outbox serves each one's fetches.
            let targets = automaticClipboardTargets(offers: true)
            guard !targets.isEmpty else { return }
            sendClipboardOffer(decision, sensitive: false, automatic: true, to: targets)
        case .skip(.tooLarge):
            clipboardStatus = "Clipboard is over 32 KiB, so it was not sent automatically"
        case .skip(.folder):
            clipboardStatus = "Folders aren\u{2019}t sent yet"
        case .skip:
            break
        }
    }

    /// Clipboard offers (docs/protocol.md) with the connected phone: Clipboard on for both, and
    /// Copy images and files on here and advertised by the phone.
    var clipboardOffersAvailable: Bool {
        guard case .connected = state, session != nil else { return false }
        return isFeatureAvailable(.clipboard) && settings.clipboardFilesEnabled && remoteClipboardFiles
    }

    /// Clipboard offers are allowed here for the session's device (what features.update says).
    private func clipboardOffersEnabledLocally(_ current: Session? = nil) -> Bool {
        featureEnabled(.clipboard, current: current) && settings.clipboardFilesEnabled
    }

    private func configureClipboardOffers() {
        clipboardCache.removePartials()
        clipboardCache.enforceLimits()
        clipboardInbox.progress = ClipboardPasteProgressPanel()
        clipboardInbox.eagerLimit = { [weak self] in self?.settings.clipboardEagerLimit ?? 0 }
        clipboardInbox.pasteWaitLimit = { [weak self] in self?.settings.clipboardPasteWait ?? ClipboardPasteWait.default }
        clipboardInbox.protectedOfferIDs = { [weak self] in
            self?.clipboardOutbox.current.map { [$0.offer.offerId] } ?? []
        }
        // Fetches go to the phone the clip came from, whichever phone is selected.
        clipboardInbox.transport = ClipboardInboxTransport(
            isConnected: { [weak self] in self?.inboxSession != nil },
            sendFetch: { [weak self] fetch in
                guard let self, let data = try? JSONEncoder().encode(fetch) else { return false }
                return self.sendEncryptedClipboardMessage(kind: "clipboard.fetch", payload: data, transferID: fetch.transferId, to: self.inboxSession)
            },
            sendAccept: { [weak self] in self?.sendTransferControl(kind: "files.accept", transferID: $0, to: self?.inboxSession) },
            sendCompleteAck: { [weak self] in self?.sendTransferControl(kind: "files.complete.ack", transferID: $0, to: self?.inboxSession) },
            sendCancel: { [weak self] in self?.sendTransferControl(kind: "files.cancel", transferID: $0, to: self?.inboxSession) }
        )
        clipboardInbox.onPasteboardWritten = { [weak self] changeCount, received in
            self?.autoClipboard.noteOwnWrite(changeCount: changeCount)
            ClipboardOwnWrite.record(changeCount: changeCount, offer: received.offer, peerName: received.peerName)
        }
        clipboardInbox.onPasted = { [weak self] summary, received in
            self?.diagnostics.record(category: "clipboard", event: "paste_fetched")
            self?.recordClipActivity(.clipPasted, summary: summary, deviceID: received.deviceID, deviceName: received.peerName)
        }
        clipboardInbox.onPasteFailed = { [weak self] failure, received in
            self?.diagnostics.record(category: "clipboard", event: "paste_failed", outcome: failure.diagnosticToken, device: received.deviceID)
            self?.recordClipActivity(.clipPasteFailed, summary: ClipboardOfferSummary(received.offer),
                                     deviceID: received.deviceID, deviceName: received.peerName)
            self?.postPasteFailure(failure, peerName: received.peerName)
        }
        clipboardInbox.onItemArrived = { [weak self] file, item, received in
            self?.keepReceivedClip(item, data: { try? Data(contentsOf: file) }, offer: received.offer,
                                   deviceID: received.deviceID, deviceName: received.peerName)
        }
        clipboardInbox.onReaderGaveUp = { [weak self] received in
            self?.diagnostics.record(category: "clipboard", event: "paste_failed", outcome: "still_receiving_reader", device: received.deviceID)
        }
        clipboardOutbox.available = { [weak self] in self?.clipboardOffersEnabledLocally() == true }
        // The outbox serves each device its offer went to; every call names the device.
        clipboardOutbox.transport = ClipboardOutboxTransport(
            isConnected: { [weak self] in self?.registry.session(for: $0) != nil },
            sendEncrypted: { [weak self] kind, payload, transferID, deviceID in
                guard let self else { return false }
                return self.sendEncryptedClipboardMessage(kind: kind, payload: payload, transferID: transferID, to: self.registry.session(for: deviceID))
            },
            sendCancel: { [weak self] transferID, deviceID in
                self?.sendTransferControl(kind: "files.cancel", transferID: transferID, to: self?.registry.session(for: deviceID))
            },
            chunkSender: { [weak self] deviceID in
                guard let self, let current = self.registry.session(for: deviceID), let key = current.pairingKey else { return nil }
                if current.fastTransfers {
                    return ClipboardChunkSender(fast: true) { chunk, sequence, transferID in
                        current.sendFast(kind: FastFrame.chunkKind, id: transferID, sequence: sequence, plaintext: chunk)
                    }
                }
                return ClipboardChunkSender { chunk, sequence, transferID in
                    guard let sealed = try? encrypt(chunk, key: key) else { return false }
                    return current.sendAndWait(PairingMessage(
                        kind: "files.chunk",
                        sessionId: current.id,
                        messageId: UUID().uuidString.lowercased(),
                        nonce: sealed.nonce,
                        ciphertext: sealed.ciphertext,
                        transferId: transferID,
                        sequence: sequence
                    ))
                }
            }
        )
    }

    /// The session of the phone whose clip the inbox holds.
    private var inboxSession: Session? {
        clipboardInbox.current.flatMap { registry.session(for: $0.deviceID) }
    }


    /// Encrypts a clipboard-offer payload for `target` (a live phone session) and sends it.
    @discardableResult
    private func sendEncryptedClipboardMessage(kind: String, payload: Data, transferID: String?, messageID: String? = nil, to target: Session?) -> Bool {
        guard let current = target, registry.isActive(current), let key = current.pairingKey,
              let encrypted = try? encrypt(payload, key: key) else { return false }
        current.send(PairingMessage(
            kind: kind,
            sessionId: current.id,
            messageId: messageID ?? UUID().uuidString.lowercased(),
            nonce: encrypted.nonce,
            ciphertext: encrypted.ciphertext,
            transferId: transferID
        ))
        return true
    }

    private func sendTransferControl(kind: String, transferID: String, to target: Session?) {
        guard let current = target, registry.isActive(current) else { return }
        current.send(PairingMessage(kind: kind, sessionId: current.id, transferId: transferID))
    }

    /// Builds and sends one clipboard offer to `targets`; the stream records it once a device acknowledges.
    /// `copied` false: what is sent is not what this Mac's pasteboard holds, so a clip waiting there stays pasteable.
    private func sendClipboardOffer(_ decision: AutoClipboardDecision, sensitive: Bool, automatic: Bool, to targets: [Session], types: [String] = [],
                                    copied: Bool = true) {
        guard let first = targets.first else { return }
        let built: (ClipboardOffer, [ClipboardOutgoingSource])?
        switch decision {
        case let .offerText(text, html): built = ClipboardOfferBuilder.text(text, html: html, sensitive: sensitive)
        case let .offerImages(images): built = ClipboardOfferBuilder.images(images, cache: clipboardCache)
        case let .offerFiles(files, skippedFolders):
            built = ClipboardOfferBuilder.files(files)
            if skippedFolders { clipboardStatus = "Folders aren\u{2019}t sent yet" }
        default: built = nil
        }
        // Pictures and files carry the mark too.
        guard let (draft, allSources) = built, let (offer, plaintext) = draft.marked(sensitive: sensitive).encodedForSending() else {
            clipboardStatus = "Could not prepare the clipboard"
            return
        }
        let sources = Array(allSources.prefix(offer.items.count))
        if copied { clipboardInbox.supersede() }
        clipboardOutbox.begin(offer: offer, sources: sources, changeCount: AppPasteboard.current.changeCount, deviceID: first.remoteDeviceID)
        clearClipboardSendStatus()
        let group = beginClipGroup(kind: .clipOfferSent, preview: nil, sensitive: sensitive, automatic: automatic, summary: ClipboardOfferSummary(offer))
        switch decision {
        case let .offerText(text, _): holdClipHistory([.text(text)], group: group, sensitive: sensitive, automatic: automatic, types: types)
        case let .offerImages(images):
            holdClipHistory(images.map { .image($0.data, mime: $0.mime) }, group: group, sensitive: sensitive, automatic: automatic, types: types)
        default: break
        }
        var sent = 0
        for current in targets {
            let messageID = UUID().uuidString.lowercased()
            guard sendEncryptedClipboardMessage(kind: "clipboard.offer", payload: plaintext, transferID: nil, messageID: messageID, to: current) else { continue }
            clipboardOutbox.add(deviceID: current.remoteDeviceID)
            trackClipMessage(messageID, group: group, to: current)
            sent += 1
        }
        guard sent > 0 else {
            clipboardStatus = "Encryption failed"
            return
        }
        clipboardStatus = automatic ? nil : "Sending\u{2026}"
        diagnostics.record(category: "clipboard", event: "offer_sent")
        BridgeyLog.line(BridgeyLog.clipboard, LogLines.clipboard(BridgeyLog.policy, event: "offer sent automatic=\(automatic)"))
    }

    private func receiveClipboardOffer(_ message: PairingMessage, in current: Session) {
        guard clipboardOffersEnabledLocally(current) else {
            current.send(PairingMessage(kind: "clipboard.rejected", sessionId: current.id, messageId: message.messageId))
            sendFeatureState()
            return
        }
        guard registry.isActive(current), message.sessionId == current.id,
              let messageID = message.messageId, current.acceptMessageID(messageID),
              let nonce = message.nonce, let ciphertext = message.ciphertext, let key = current.pairingKey,
              let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key),
              let offer = ClipboardOffer.decode(plaintext),
              offer.offerId != clipboardInbox.current?.offer.offerId else { return }
        clipboardOutbox.supersede()
        clearClipboardSendStatus()
        clipboardInbox.accept(offer, deviceID: current.remoteDeviceID, peerName: current.peerName)
        for item in offer.items where item.inline != nil {
            keepReceivedClip(item, data: { offer.inlineData(at: item.index) }, offer: offer, deviceID: current.remoteDeviceID, deviceName: current.peerName)
        }
        let summary = ClipboardOfferSummary(offer)
        // Offers without hashes never match another arrival.
        let hashes = offer.items.compactMap(\.sha256)
        let clipHash = hashes.count == offer.items.count ? hashes.joined(separator: ",") : "offer:" + offer.offerId
        recordClipArrival(hash: clipHash, in: current) {
            activity.record(.clipOfferReceived, deviceID: current.remoteDeviceID, deviceName: current.peerName,
                            fileName: summary.fileName, count: summary.count, bytes: summary.bytes, content: summary.content,
                            previews: settings.showActivityPreviews)
        }
        diagnostics.record(category: "clipboard", event: "offer_received")
        current.send(PairingMessage(kind: "clipboard.ack", sessionId: current.id, messageId: messageID))
        BridgeyLog.line(BridgeyLog.clipboard, LogLines.clipboard(BridgeyLog.policy, event: "offer received"))
    }

    private func receiveClipboardFetch(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id,
              let messageID = message.messageId, current.acceptMessageID(messageID),
              let nonce = message.nonce, let ciphertext = message.ciphertext, let key = current.pairingKey,
              let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key),
              let fetch = ClipboardFetchPayload.received(plaintext),
              message.transferId == nil || message.transferId == fetch.transferId else { return }
        guard clipboardOutbox.current?.includes(current.remoteDeviceID) == true else {
            if let data = try? JSONEncoder().encode(ClipboardErrorPayload(offerId: fetch.offerId, index: fetch.index, transferId: fetch.transferId, code: .expired)) {
                sendEncryptedClipboardMessage(kind: "clipboard.error", payload: data, transferID: fetch.transferId, to: current)
            }
            return
        }
        diagnostics.record(category: "clipboard", event: "fetch_received")
        clipboardOutbox.handleFetch(fetch, from: current.remoteDeviceID)
    }

    private func receiveClipboardError(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id,
              let messageID = message.messageId, current.acceptMessageID(messageID),
              let nonce = message.nonce, let ciphertext = message.ciphertext, let key = current.pairingKey,
              let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key),
              let payload = ClipboardErrorPayload.received(plaintext),
              clipboardInbox.isTransfer(payload.transferId, from: current.remoteDeviceID) else { return }
        clipboardInbox.handleError(payload)
    }

    /// A `files.offer` that belongs to the clipboard: the answer to a fetch, or an eager push.
    /// Returns false for an ordinary file offer, which then goes through the Files path. The
    /// message ID is only consumed for clipboard offers, so the Files path still accepts it.
    private func receiveClipboardTransferOffer(_ message: PairingMessage, in current: Session) -> Bool {
        guard registry.isActive(current), message.sessionId == current.id,
              let nonce = message.nonce, let ciphertext = message.ciphertext, let key = current.pairingKey,
              let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { return false }
        let owned = clipboardInbox.owns(message.transferId)
        guard owned || (try? JSONDecoder().decode(FileOfferPurposeProbe.self, from: plaintext))?.purpose == "clipboard" else { return false }
        guard let messageID = message.messageId, current.acceptMessageID(messageID) else { return true }
        guard let offer = try? JSONDecoder().decode(ClipboardTransferOffer.self, from: plaintext), offer.purpose == "clipboard" else {
            if let transferID = message.transferId { sendTransferControl(kind: "files.cancel", transferID: transferID, to: current) }
            return true
        }
        // Only the phone whose clip is on this Mac's pasteboard sends its data.
        guard clipboardOffersEnabledLocally(current), clipboardInbox.current?.deviceID == current.remoteDeviceID else {
            sendTransferControl(kind: "files.cancel", transferID: offer.transferId, to: current)
            return true
        }
        clipboardInbox.handleTransferOffer(offer, outerTransferID: message.transferId)
        return true
    }

    private func recordClipActivity(_ kind: ActivityKind, summary: ClipboardOfferSummary, deviceID: String, deviceName: String, automatic: Bool = false) {
        recordActivity(kind, deviceID: deviceID, deviceName: deviceName, fileName: summary.fileName,
                       automatic: automatic, count: summary.count, bytes: summary.bytes, content: summary.content)
    }

    private func postPasteFailure(_ failure: ClipboardPasteFailure, peerName: String) {
        let content = UNMutableNotificationContent()
        content.title = failure == .notConnected
            ? String(format: L10n.text("paste.failed.offline", fallback: "Couldn\u{2019}t paste: %@ is not connected"), peerName)
            : String(format: L10n.text("paste.failed", fallback: "Couldn\u{2019}t paste from %@"), peerName)
        // Still on its way: the transfer goes on, so pasting again works; copying again would start it over.
        content.body = failure == .stillReceiving
            ? L10n.text("paste.failed.receiving", fallback: "Still on its way. Paste again in a moment.")
            : L10n.text("stream.clip.failed.detail", fallback: "Copy it again and paste")
        let request = UNNotificationRequest(identifier: "bridgey.clipboard.paste-failed", content: content, trigger: nil)
        UNUserNotificationCenter.current().add(request)
    }

    /// The device's session is gone: its clipboard transfers stop and its unanswered sends count as
    /// not delivered; the offers stay for the next connection.
    private func clipboardConnectionLost(_ deviceID: String) {
        if clipboardInbox.current?.deviceID == deviceID { clipboardInbox.connectionLost() }
        clipboardOutbox.connectionLost(deviceID: deviceID)
        for group in clipDeliveries.sessionEnded(deviceID: deviceID) {
            for messageID in Array(clipDeliveryTimeouts.keys) where !clipDeliveries.contains(messageID: messageID) {
                clipDeliveryTimeouts.removeValue(forKey: messageID)?.cancel()
            }
            clipGroupChanged(group)
        }
    }

    // MARK: One copy, one activity item (ClipboardDelivery.swift)

    private func beginClipGroup(kind: ActivityKind, preview: String?, sensitive: Bool, automatic: Bool,
                                summary: ClipboardOfferSummary?) -> String {
        let id = UUID().uuidString.lowercased()
        clipDeliveries.begin(ClipboardSendGroup(id: id, kind: kind, preview: preview, sensitive: sensitive,
                                                automatic: automatic, summary: summary))
        latestClipGroupID = id
        return id
    }

    /// One device's message of a copy: answered by clipboard.ack or clipboard.rejected, or failed after 6 s.
    private func trackClipMessage(_ messageID: String, group: String, to current: Session) {
        clipDeliveries.add(messageID: messageID, deviceID: current.remoteDeviceID, deviceName: current.peerName, to: group)
        let timeout = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.clipDeliveryTimeouts[messageID] = nil
            guard let group = self.clipDeliveries.resolve(messageID: messageID, state: .failed) else { return }
            self.clipGroupChanged(group)
            self.sendFeatureState()
        }
        clipDeliveryTimeouts[messageID] = timeout
        DispatchQueue.main.asyncAfter(deadline: .now() + 6, execute: timeout)
    }

    /// clipboard.ack or clipboard.rejected from `current` for one of our copies.
    private func answerClipMessage(_ messageID: String?, state: ActivityPeer.State, from current: Session) -> ClipboardSendGroup? {
        guard let messageID, let group = clipDeliveries.resolve(messageID: messageID, state: state, from: current.remoteDeviceID) else { return nil }
        clipDeliveryTimeouts.removeValue(forKey: messageID)?.cancel()
        clipGroupChanged(group)
        return group
    }

    /// The copy's item appears with its first delivery and then follows each device's answer.
    private func clipGroupChanged(_ group: ClipboardSendGroup) {
        if let id = group.activityID {
            activity.updatePeers(id: id, peers: group.peers)
        } else if let first = group.delivered.first {
            let summary = group.summary
            let id = activity.record(
                group.kind, deviceID: first.deviceID, deviceName: first.deviceName,
                fileName: summary?.fileName, preview: group.preview, sensitive: group.sensitive, automatic: group.automatic,
                count: summary?.count ?? 1, bytes: summary?.bytes, content: summary?.content, peers: group.peers,
                previews: settings.showActivityPreviews
            )
            if let id { clipDeliveries.setActivityID(id, for: group.id) }
            keepClipHistory(for: group)
        }
        if group.id == latestClipGroupID { clipboardStatus = ClipDeliveryText.status(group) }
    }

    // MARK: Clipboard history (ClipboardHistory.swift)

    /// A copy being sent: kept in the history once a device takes it. What the history would refuse is not held.
    private func holdClipHistory(_ contents: [ClipboardHistoryContent], group: String, sensitive: Bool, automatic: Bool, types: [String]) {
        let kept = contents.filter { ClipboardHistoryRules.skip($0, types: types, sensitive: sensitive, paused: clipboardHistory.paused) == nil }
        guard !kept.isEmpty else { return }
        pendingClipHistory.append((group, kept, automatic))
        if pendingClipHistory.count > ClipboardDeliveryTracker.keptGroups { pendingClipHistory.removeFirst() }
    }

    /// The copy's first delivery: "To" the devices that took it.
    private func keepClipHistory(for group: ClipboardSendGroup) {
        guard let index = pendingClipHistory.firstIndex(where: { $0.group == group.id }) else { return }
        let held = pendingClipHistory.remove(at: index)
        let delivered = group.delivered
        guard let first = delivered.first else { return }
        let names = DeviceList.join(delivered.map(\.deviceName))
        for content in held.contents {
            clipboardHistory.record(content, direction: .sent, deviceID: first.deviceID, deviceName: names, automatic: held.automatic)
        }
    }

    /// A clipboard offer's item that is here: an inline one when the offer arrives, or a pushed or fetched one once
    /// its transfer completes. Text and images only; files never.
    private func keepReceivedClip(_ item: ClipboardOfferItem, data: () -> Data?, offer: ClipboardOffer, deviceID: String, deviceName: String) {
        guard offer.sensitive != true, item.size <= ClipboardHistoryRules.maximumItemBytes, !clipboardHistory.paused else { return }
        switch item.kind {
        case .text:
            guard let data = data() else { return }
            clipboardHistory.record(.text(String(decoding: data, as: UTF8.self)), direction: .received, deviceID: deviceID, deviceName: deviceName)
        case .image:
            guard let data = data() else { return }
            clipboardHistory.record(.image(data, mime: item.mime), direction: .received, deviceID: deviceID, deviceName: deviceName)
        case .html, .file:
            break
        }
    }

    /// Puts a history item back on this Mac's pasteboard. Automatic clipboard does not send it on. False when its
    /// content is gone.
    @discardableResult
    func copyFromClipboardHistory(_ entry: ClipboardHistoryEntry) -> Bool {
        guard let data = clipboardHistory.data(of: entry) else { return false }
        clipboardInbox.performPasteboardWrite { [weak self] in
            let pasteboard = AppPasteboard.current
            pasteboard.clearContents()
            switch entry.kind {
            case .text:
                let text = String(decoding: data, as: UTF8.self)
                pasteboard.setString(text, forType: .string)
                self?.autoClipboard.noteReceived(text: text, changeCount: pasteboard.changeCount)
            case .image:
                let mime = entry.mime ?? "image/png"
                let type = UTType(mimeType: mime).map { NSPasteboard.PasteboardType($0.identifier) } ?? .png
                pasteboard.setData(data, forType: type)
                if type != .png, let png = ClipboardInbox.pngData(from: data) { pasteboard.setData(png, forType: .png) }
                self?.autoClipboard.noteOwnWrite(changeCount: pasteboard.changeCount)
            }
        }
        return true
    }

    /// Sends a history item to one connected device, as copying it here would. Nil when it is on its way, else why not.
    func sendClipboardHistory(_ entry: ClipboardHistoryEntry, to deviceID: String) -> String? {
        guard let current = registry.session(for: deviceID), registry.isActive(current) else {
            return L10n.text("sendsheet.failed", fallback: "Could not send. Check the connection.")
        }
        guard let data = clipboardHistory.data(of: entry) else { return StatusText.localized("Could not prepare the clipboard") }
        guard isFeatureAvailable(.clipboard, for: deviceID) else { return StatusText.localized("Clipboard is turned off on one of your devices") }
        let offers = settings.clipboardFilesEnabled && registry.state(for: deviceID)?.remoteClipboardFiles == true
        switch entry.kind {
        case .text:
            let text = String(decoding: data, as: UTF8.self)
            if clipboardTextFits(text) {
                sendClipboardContent(text: text, html: nil, concealed: false, automatic: false, to: [current], copied: false)
            } else if offers {
                sendClipboardOffer(.offerText(text: text, html: nil), sensitive: false, automatic: false, to: [current], copied: false)
            } else {
                return StatusText.localized("Clipboard exceeds 32 KiB. Send large text or diagnostics as a file.")
            }
        case .image:
            if offers {
                sendClipboardOffer(.offerImages([ClipboardImageClip(data: data, mime: entry.mime ?? "image/png")]), sensitive: false, automatic: false, to: [current],
                                   copied: false)
            } else {
                // A device that takes no copied images gets the picture as a file.
                let payload = DropPayload.image(data, ext: clipboardFileExtension(forMime: entry.mime ?? "image/png"))
                guard SendDispatcher.send([payload], to: deviceID, pairing: self, optimization: .original) != nil else {
                    return SendDispatcher.failure([payload], to: deviceID, pairing: self)
                }
            }
        }
        return nil
    }

    /// A clip arrived from `current`. The same clip passed on by another device within a minute
    /// joins the first item instead of adding a row.
    private func recordClipArrival(hash: String, in current: Session, record: () -> Int64?) {
        let now = Date()
        let peer = ActivityPeer(deviceID: current.remoteDeviceID, deviceName: current.peerName, state: .delivered)
        // An earlier item that was cleared or pruned meanwhile no longer counts: this arrival gets its own.
        if let earlier = clipArrivals.match(hash: hash, deviceID: current.remoteDeviceID, now: now),
           let peers = clipArrivals.add(peer: peer, to: earlier.activityID),
           activity.updatePeers(id: earlier.activityID, peers: peers) {
            return
        }
        guard let id = record() else { return }
        clipArrivals.record(hash: hash, activityID: id, peer: peer, now: now)
    }

    /// Clear activity and Forget device delete the clipboard cache.
    private func clearClipboardCache() {
        clipboardInbox.clearAll()
        clipboardOutbox.clearAll()
        clipboardCache.clear()
    }

    /// Sends one copy through the existing clipboard.update / clipboard.rich messages to each
    /// target, each with its own message id and acknowledgement; the stream shows one item.
    private func sendClipboardContent(text: String, html: String?, concealed: Bool, automatic: Bool, to targets: [Session], types: [String] = [],
                                      copied: Bool = true) {
        // Any copied text supersedes the clipboard offers in both directions. Text from elsewhere (the history, the Tray, a
        // send that waited) leaves this Mac's pasteboard as it is, and what waits there must still paste.
        if copied {
            clipboardOutbox.supersede()
            clipboardInbox.supersede()
        }
        let richContent = RichClipboardContent(text: text, html: html)
        let plaintext = richContent.flatMap { try? JSONEncoder().encode($0) } ?? Data(text.utf8)
        let group = beginClipGroup(kind: .clipboardSent, preview: concealed ? nil : ActivityHistory.preview(text),
                                   sensitive: concealed, automatic: automatic, summary: nil)
        holdClipHistory([.text(text)], group: group, sensitive: concealed, automatic: automatic, types: types)
        var sent = 0
        for current in targets {
            guard let key = current.pairingKey, let encrypted = try? encrypt(plaintext, key: key) else { continue }
            let messageID = UUID().uuidString.lowercased()
            current.send(PairingMessage(
                kind: richContent == nil ? "clipboard.update" : "clipboard.rich",
                sessionId: current.id,
                messageId: messageID,
                nonce: encrypted.nonce,
                ciphertext: encrypted.ciphertext
            ))
            trackClipMessage(messageID, group: group, to: current)
            sent += 1
        }
        guard sent > 0 else {
            clipboardStatus = "Encryption failed"
            return
        }
        autoClipboard.noteSent(text: text)
        // Automatic sends stay quiet; only problems show in the send bar.
        clipboardStatus = automatic ? nil : "Sending…"
        BridgeyLog.line(BridgeyLog.clipboard, LogLines.clipboard(BridgeyLog.policy, event: "sent automatic=\(automatic) devices=\(sent)"))
    }

    /// Runs the pasteboard watcher only while connected, with Clipboard available on both sides
    /// and Automatic clipboard on for this device.
    private func refreshAutoClipboard() {
        // Any connected phone with Automatic clipboard on keeps the watcher running.
        let active = registry.connectedIDs.contains {
            isFeatureAvailable(.clipboard, for: $0) && settings.isAutoClipboardEnabled(for: $0)
        }
        autoClipboard.setActive(active)
    }

    /// A newer clip in either direction: the send bar forgets the older copy. Its devices' answers
    /// still update its activity item.
    private func clearClipboardSendStatus() {
        latestClipGroupID = nil
        clipboardStatus = nil
    }

    func sendPing() {
        guard let current = session, case .connected = state else {
            setTransientPingStatus("No device is connected")
            return
        }
        guard isFeatureAvailable(.ping) else {
            setTransientPingStatus("Ping requires Bridgey 0.6 on both devices")
            return
        }
        guard let plaintext = try? JSONEncoder().encode(PingPayload(version: 1)),
              let encrypted = try? encrypt(plaintext, key: current.pairingKey!) else {
            setTransientPingStatus("Ping could not be encrypted")
            return
        }
        let messageID = UUID().uuidString.lowercased()
        pingRequestID = messageID
        pingStatusClearWorkItem?.cancel()
        let peerName = current.peerName
        pingStatus = "Pinging \(peerName)…"
        current.send(PairingMessage(
            kind: "ping.request",
            sessionId: current.id,
            messageId: messageID,
            nonce: encrypted.nonce,
            ciphertext: encrypted.ciphertext
        ))
        let timeout = DispatchWorkItem { [weak self] in
            guard self?.pingRequestID == messageID else { return }
            self?.pingRequestID = nil
            self?.setTransientPingStatus("\(peerName) did not acknowledge the ping")
        }
        pingStatusClearWorkItem = timeout
        DispatchQueue.main.asyncAfter(deadline: .now() + 5, execute: timeout)
    }

    private func receivePing(_ message: PairingMessage, in current: Session) throws {
        guard featureEnabled(.ping, current: current) else {
            sendFeatureState()
            return
        }
        guard registry.isActive(current),
              message.sessionId == current.id,
              let messageID = message.messageId,
              current.acceptMessageID(messageID),
              let nonce = message.nonce,
              let ciphertext = message.ciphertext,
              let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: current.pairingKey!),
              let payload = try? JSONDecoder().decode(PingPayload.self, from: plaintext),
              payload.version == 1 else { throw PairingError.invalidMessage }
        NSSound(named: NSSound.Name("Glass"))?.play()
        setTransientPingStatus("Ping from \(current.peerName)")
        recordActivity(.pingReceived, in: current)
        current.send(PairingMessage(kind: "ping.ack", sessionId: current.id, messageId: messageID))
        BridgeyLog.plugin.info("ping received")
    }

    private func setTransientPingStatus(_ value: String) {
        pingStatusClearWorkItem?.cancel()
        pingStatus = value
        let work = DispatchWorkItem { [weak self] in
            self?.pingStatus = nil
            self?.pingStatusClearWorkItem = nil
        }
        pingStatusClearWorkItem = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 6, execute: work)
    }

    private func clearPingStatus() {
        pingRequestID = nil
        pingStatusClearWorkItem?.cancel()
        pingStatusClearWorkItem = nil
        pingStatus = nil
    }

    /// Quick actions go to the selected phone, or to `target` (a reply to the phone that asked).
    private func sendQuickPayload(kind: String, payload: [String: Any], to target: Session? = nil) -> Bool {
        guard let current = target ?? quickReplyTarget ?? session, registry.isActive(current), let key = current.pairingKey,
              let data = try? JSONSerialization.data(withJSONObject: payload), data.count <= 32768,
              let encrypted = try? encrypt(data, key: key) else { return false }
        current.send(PairingMessage(kind: kind, sessionId: current.id,
            messageId: UUID().uuidString.lowercased(), nonce: encrypted.nonce, ciphertext: encrypted.ciphertext))
        return true
    }

    /// Remote input: decrypted here, checked and sequenced by the host. These high-rate messages
    /// skip the shared message-ID window (see docs/protocol.md) and never close the session.
    private func receiveRemoteInput(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id, let key = current.pairingKey,
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { return }
        remoteInput.receive(kind: message.kind, payload: data, deviceID: current.remoteDeviceID, deviceName: current.peerName)
    }

    private func receiveQuickPayload(_ message: PairingMessage, current: Session) {
        guard registry.isActive(current), message.sessionId == current.id,
              let key = current.pairingKey, let id = message.messageId, current.acceptMessageID(id),
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key), data.count <= 8192,
              var payload = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              payload["version"] as? Int == 1 else { return }
        if current.guest.isGuest, message.kind == "quick.request" {
            // A guest's quick request is a link, within the rate; it waits for the person and never opens by itself.
            guard payload["feature"] as? String == "links",
                  guestUsage[current.remoteDeviceID, default: GuestUsage()].note(systemUptimeClock()) else { return }
            payload["action"] = "offer"
        }
        if message.kind == "quick.request" {
            guard let feature = payload["feature"] as? String, let sequence = payload["sequence"] as? Int,
                  current.quickSequence.accept(feature: feature, sequence: sequence) else { return }
        }
        if message.kind == "quick.request", payload["feature"] as? String == "media" {
            guard let requestID = payload["requestId"] as? String, UUID(uuidString: requestID) != nil else { return }
            let reply: (Bool) -> Void = { [weak self, weak current] accepted in
                guard let self, let current, self.registry.isActive(current) else { return }
                _ = self.sendQuickPayload(kind: "quick.result", payload: [
                    "version": 1, "requestId": requestID, "feature": "media", "accepted": accepted
                ], to: current)
            }
            guard isFeatureAvailable(.media, for: current.remoteDeviceID), let action = payload["action"] as? String,
                  let value = payload["value"] as? String else { reply(false); return }
            // This Mac may be reading its player just now: the command waits for that.
            mediaController.commandWhenReady(action: action, value: value, completion: reply)
        } else if message.kind == "quick.result", payload["feature"] as? String == "media" {
            // The answer to this Mac's media card.
            if let requestID = payload["requestId"] as? String {
                mediaDevices.result(requestID.lowercased(), accepted: jsonBool(payload["accepted"]) == true, from: current.remoteDeviceID)
            }
        } else {
            // A link from any phone shows; QuickActions answers it through sendQuickPayload,
            // which goes back to the phone that asked.
            quickReplyTarget = current
            quickActions.receive(message.kind, payload: payload, from: current.remoteDeviceID)
            quickReplyTarget = nil
        }
    }

    /// The Mac's battery goes to every connected phone with Battery on.
    private func publishLocalBattery(force: Bool = false) {
        let targets = registry.broadcastTargets { id, _ in self.isFeatureAvailable(.battery, for: id) }
        guard !targets.isEmpty,
              let status = currentMacBatteryStatus(),
              force || status != lastSentBattery,
              let plaintext = try? JSONEncoder().encode(BatteryPayload(
                level: status.level,
                isCharging: status.isCharging
              )) else { return }
        lastSentBattery = status
        for (_, current) in targets {
            guard let key = current.pairingKey, let encrypted = try? encrypt(plaintext, key: key) else { continue }
            current.send(PairingMessage(
                kind: "battery.update",
                sessionId: current.id,
                messageId: UUID().uuidString.lowercased(),
                nonce: encrypted.nonce,
                ciphertext: encrypted.ciphertext
            ))
        }
        BridgeyLog.plugin.debug("battery sent level=\(status.level, privacy: .public) charging=\(status.isCharging, privacy: .public)")
    }

    func findAndroid() {
        _ = sendFindCommand(kind: "find.start")
    }

    /// Stops this Mac ringing and every phone that rings.
    func stopFinding() {
        stopMacSound()
        for (_, current) in registry.broadcastTargets({ _, _ in true }) {
            _ = sendFindCommand(kind: "find.stop", to: current)
        }
    }

    private func sendFindCommand(kind: String, to target: Session? = nil) -> Bool {
        guard let current = target ?? session, registry.isActive(current),
              (kind != "find.start" || isFeatureAvailable(.findDevice, for: current.remoteDeviceID)),
              let payload = try? JSONEncoder().encode(FindDevicePayload(alertId: "active")),
              let encrypted = try? encrypt(payload, key: current.pairingKey!) else { return false }
        current.send(PairingMessage(
            kind: kind,
            sessionId: current.id,
            messageId: UUID().uuidString.lowercased(),
            nonce: encrypted.nonce,
            ciphertext: encrypted.ciphertext
        ))
        return true
    }

    private func receiveFindCommand(_ message: PairingMessage, in current: Session, start: Bool) throws {
        if start && !featureEnabled(.findDevice, current: current) { return }
        guard registry.isActive(current),
              message.sessionId == current.id,
              let messageID = message.messageId,
              current.acceptMessageID(messageID),
              let nonce = message.nonce,
              let ciphertext = message.ciphertext,
              let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: current.pairingKey!),
              let payload = try? JSONDecoder().decode(FindDevicePayload.self, from: plaintext),
              payload.alertId == "active" else { throw PairingError.invalidMessage }
        if start {
            if !macRinging && featureEnabled(.findDevice, current: current) { recordActivity(.findMac, in: current) }
            startMacSound(for: current.peerName)
            if macRinging { macRingingFrom = current.remoteDeviceID }
            _ = sendFindCommand(kind: macRinging ? "find.started" : "find.stopped", to: current)
        } else {
            stopMacSound()
            registry.update(current.remoteDeviceID) { $0.ringing = false }
            publish()
            _ = sendFindCommand(kind: "find.stopped", to: current)
        }
        BridgeyLog.plugin.notice("find-device \(start ? "started" : "stopped", privacy: .public)")
    }

    private func receiveFindAcknowledgement(
        _ message: PairingMessage,
        in current: Session,
        started: Bool
    ) throws {
        guard registry.isActive(current),
              message.sessionId == current.id,
              let messageID = message.messageId,
              current.acceptMessageID(messageID),
              let nonce = message.nonce,
              let ciphertext = message.ciphertext,
              let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: current.pairingKey!),
              let payload = try? JSONDecoder().decode(FindDevicePayload.self, from: plaintext),
              payload.alertId == "active" else { throw PairingError.invalidMessage }
        let wasRinging = registry.state(for: current.remoteDeviceID)?.ringing == true
        if started && !wasRinging { recordActivity(.findPhone, in: current) }
        registry.update(current.remoteDeviceID) { $0.ringing = started }
        publish()
    }

    /// Rings aloud, with Stop on screen, for a minute at most (FindMacAlarm.swift).
    private func startMacSound(for name: String) {
        guard !macRinging, findMacAlarm.start(onTimeout: { [weak self] in self?.macRingTimedOut() }) else { return }
        macRinging = true
        findMacPill.show(title: String(format: L10n.text("panel.find.mac", fallback: "%@ is ringing this Mac"), name),
                         symbol: "location.fill", screen: nil, topInset: FindMacAlarm.pillInset) { [weak self] in self?.stopFinding() }
    }

    private func macRingTimedOut() {
        let caller = macRingingFrom.flatMap { registry.session(for: $0) }
        stopMacSound()
        // The device that asked stops showing that this Mac rings.
        if let caller { _ = sendFindCommand(kind: "find.stopped", to: caller) }
    }

    private func stopMacSound() {
        guard macRinging else { return }
        macRingingFrom = nil
        findMacAlarm.stop()
        findMacPill.hide()
        macRinging = false
    }

    func chooseAndSendFile() {
        guard session != nil, case .connected = state else {
            fileTransferStatus = "Not connected, so the file was not sent"
            return
        }
        guard isFeatureAvailable(.files) else {
            fileTransferStatus = "File transfer is turned off on one of your devices"
            return
        }
        // MenuBarExtra closes its transient window after invoking the action.
        // Present the picker on the next run-loop turn as an app-modal panel so
        // an LSUIElement app can reliably bring it in front of other windows.
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            NSApp.activate(ignoringOtherApps: true)
            let panel = NSOpenPanel()
            panel.title = L10n.text("files.panel.title", fallback: "Send Files or Folders")
            panel.prompt = L10n.text("folders.sheet.send", fallback: "Send")
            panel.canChooseFiles = true
            panel.canChooseDirectories = true
            panel.treatsFilePackagesAsDirectories = false
            panel.allowsMultipleSelection = true
            panel.level = .floating
            guard panel.runModal() == .OK, !panel.urls.isEmpty else { return }
            guard self.session != nil, case .connected = self.state, self.isFeatureAvailable(.files) else { return }
            self.sendItems(panel.urls)
        }
    }

    /// Files go to the queue one by one; each folder becomes one queue item (packages are folders too).
    @discardableResult
    private func sendItems(_ urls: [URL]) -> Bool {
        guard let targetID = session?.remoteDeviceID, case .connected = state else { return false }
        return sendItems(urls, to: targetID)
    }

    @discardableResult
    private func sendItems(_ urls: [URL], to targetID: String, quietly: Bool = false) -> Bool {
        var files: [URL] = []
        var directories: [URL] = []
        for url in urls where url.isFileURL {
            let values = try? url.resourceValues(forKeys: [.isRegularFileKey, .isDirectoryKey, .isSymbolicLinkKey])
            if values?.isDirectory == true {
                directories.append(url)
            } else if values?.isRegularFile == true {
                files.append(url)
            } else if values?.isSymbolicLink == true, (try? url.resolvingSymlinksInPath().resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true {
                // A link the user dropped on purpose: send the folder it points to. Links inside are skipped.
                directories.append(url.resolvingSymlinksInPath())
            } else if values?.isSymbolicLink == true {
                files.append(url.resolvingSymlinksInPath())
            }
        }
        guard !files.isEmpty || !directories.isEmpty else { return false }
        if !files.isEmpty { queueFiles(files, to: targetID, quietly: quietly) }
        // A phone without folder support gets the files only; the status says why the folders stayed here.
        let foldersAccepted = !directories.isEmpty && folders.send(directories, to: targetID, quietly: quietly)
        if foldersAccepted, !quietly { beginFileTransferUI() }
        // Until the device accepts one; then its own journal brings it back.
        if foldersAccepted, !quietly { trackSends(queue: directories, to: targetID) }
        return !files.isEmpty || foldersAccepted
    }

    @discardableResult
    func sendDroppedFiles(_ urls: [URL]) -> Bool {
        guard session != nil, case .connected = state else {
            fileTransferStatus = "Not connected, so the file was not sent"
            return false
        }
        guard isFeatureAvailable(.files) else {
            fileTransferStatus = "File transfer is turned off on one of your devices"
            return false
        }
        return sendItems(urls)
    }

    /// Sends files and folders to one phone (drop tiles, Tray, send sheet). Nil: the selected phone. `quietly`: nobody
    /// asked just now (a send that waited), so no window comes forward.
    @discardableResult
    func sendDroppedFiles(_ urls: [URL], to deviceID: String?, quietly: Bool = false) -> Bool {
        guard let id = deviceID else { return sendDroppedFiles(urls) }
        guard registry.session(for: id) != nil else {
            fileTransferStatus = "Not connected, so the file was not sent"
            return false
        }
        guard isFeatureAvailable(.files, for: id) else {
            fileTransferStatus = "File transfer is turned off on one of your devices"
            return false
        }
        return sendItems(urls, to: id, quietly: quietly)
    }

    /// Sends text as a clipboard update to one phone (Tray text and links). Nil: the selected phone.
    @discardableResult
    func sendText(_ text: String, to deviceID: String?) -> Bool {
        let target = deviceID.flatMap { registry.session(for: $0) } ?? session
        guard let current = target, registry.isActive(current), !text.isEmpty else { return false }
        if isGuest(current.remoteDeviceID) { return sendGuestText(text, to: current) }
        guard isFeatureAvailable(.clipboard, for: current.remoteDeviceID) else {
            clipboardStatus = "Clipboard is turned off on one of your devices"
            return false
        }
        guard clipboardTextFits(text) else {
            clipboardStatus = "Clipboard exceeds 32 KiB. Send large text or diagnostics as a file."
            return false
        }
        sendClipboardContent(text: text, html: nil, concealed: false, automatic: false, to: [current], copied: false)
        return true
    }

    /// Asks the phone for its free space (places.list), at most once per 20 s per phone. Send surfaces call it
    /// when they open; the answer lands in `phoneFreeSpace`. A call inside the window asks once at its end.
    func refreshPhoneFreeSpace(_ phoneID: String) {
        // Only phones that serve places answer places.list (any destination mode).
        guard folderSupport(for: phoneID)?.places == true else { return }
        switch freeSpaceThrottle.request(phoneID, now: Date()) {
        case .alreadyWaiting:
            return
        case let .later(delay):
            freeSpaceTrailing[phoneID]?.cancel()
            let work = DispatchWorkItem { [weak self] in
                guard let self else { return }
                self.freeSpaceTrailing.removeValue(forKey: phoneID)
                self.freeSpaceThrottle.trailingDone(phoneID)
                self.refreshPhoneFreeSpace(phoneID)
            }
            freeSpaceTrailing[phoneID] = work
            DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: work)
        case .ask:
            guard let wire = folderTransport(for: phoneID) else { return }
            folders.places.list(phoneID: phoneID, send: { kind, payload in
                wire.transport.send(kind: kind, payload: payload, transferID: nil, sequence: nil)
            }) { [weak self] result in
                guard let self, case let .success(listed) = result, let free = FreeSpaceReading.bytes(from: listed) else { return }
                self.phoneReportedFreeSpace(phoneID, bytes: free)
            }
        }
    }

    func phoneReportedFreeSpace(_ phoneID: String, bytes: Int64) {
        guard registry.session(for: phoneID) != nil else { return }
        phoneFreeSpace[phoneID] = PhoneFreeSpace(bytes: bytes, checkedAt: Date())
    }

    /// Disconnect: the value is stale at once, and nothing is asked for that phone any more.
    private func forgetPhoneFreeSpace(_ phoneID: String) {
        phoneFreeSpace.removeValue(forKey: phoneID)
        freeSpaceTrailing.removeValue(forKey: phoneID)?.cancel()
        freeSpaceThrottle.forget(phoneID)
    }

    /// A row in the transfer list for work before a send (Tray and send-sheet optimisation: "Optimising 3 of 12").
    func showPreparationRow(id: String, name: String, status: String, active: Bool) {
        updateFileTransfer(id: id, name: name, status: status, active: active)
    }

    func removePreparationRow(id: String) {
        fileTransfers.removeValue(forKey: id)
        fileTransferActive = fileTransfers.values.contains(where: { $0.active })
    }

    /// Settings > Privacy > Logging > Clear logs: the diagnostics log on this Mac. The unified log
    /// is the system's and ages out on its own.
    func clearDiagnostics() {
        diagnostics.clear()
    }

    func exportDiagnostics() {
        let stateName: String
        switch state {
        case .idle: stateName = "idle"
        case .connecting: stateName = "connecting"
        case .waitingForAllow: stateName = "waiting_for_allow"
        case .verification: stateName = "verification"
        case .paired: stateName = "paired"
        case .connected: stateName = "connected"
        case .failed: stateName = "failed"
        }
        let localFeatures = Dictionary(uniqueKeysWithValues: BridgeyFeature.allCases.map {
            ($0, settings.isEnabled($0, for: nil))
        })
        guard let report = try? diagnostics.report(
            connectionState: stateName,
            transfers: Array(fileTransfers.values),
            localFeatures: localFeatures,
            remoteFeatures: remoteFeatures,
            devices: diagnosticDevices()
        ) else { return }
        let panel = NSSavePanel()
        panel.title = L10n.text("diagnostics.export.title", fallback: "Export Bridgey diagnostics")
        panel.nameFieldStringValue = "Bridgey-Diagnostics.json"
        panel.allowedContentTypes = [.json]
        NSApp.activate(ignoringOtherApps: true)
        guard panel.runModal() == .OK, let url = panel.url else { return }
        try? report.write(to: url, options: .atomic)
    }

    /// Adds files to the selected phone's outgoing queue. Files are offered one after another (up to 4 at once with
    /// parallel files), each as its own transfer, so a failure or cancellation affects only that file.
    private func queueFiles(_ urls: [URL]) {
        guard let targetID = session?.remoteDeviceID, case .connected = state else { return }
        queueFiles(urls, to: targetID)
    }

    private func queueFiles(_ urls: [URL], to targetID: String, quietly: Bool = false) {
        let queuedAt = Date()
        let status = L10n.text("files.queued", fallback: "Queued")
        var queue = fileSendQueues[targetID] ?? FileSendQueue<OutgoingQueueItem>()
        for (index, url) in urls.enumerated() {
            let transferID = UUID().uuidString.lowercased()
            outgoingFileSources[transferID] = url
            transferDevices[transferID] = targetID
            fileTransfers[transferID] = FileTransferRow(
                id: transferID,
                name: url.lastPathComponent,
                status: status,
                active: true,
                startedAt: queuedAt.addingTimeInterval(Double(index) / 1_000),
                queued: true,
                localURL: url,
                deviceID: targetID
            )
            queue.enqueue(id: transferID, item: .file(url))
        }
        fileSendQueues[targetID] = queue
        pruneTransferHistory()
        fileTransferActive = true
        if !quietly { beginFileTransferUI() }
        // Quietly: something that waited, which is on the list already.
        if !quietly { trackSends(queue: urls, to: targetID) }
        startNextQueuedFile(for: targetID)
    }

    /// The files and folders just queued stay on the list on disk until they end, so an interruption or a restart does not lose them. Only while
    /// they go on by themselves (Resume interrupted files automatically), to a device that can go on inside a file.
    private func trackSends(queue urls: [URL], to targetID: String) {
        guard settings.autoResumeFiles, fileResumePhones.contains(targetID) else { return }
        var left = urls.map(\.path)
        let files = fileTransfers.values.filter { $0.active && ($0.queued || $0.folder != nil) && $0.deviceID == targetID }.compactMap { row -> (url: URL, transferID: String)? in
            guard row.folder?.incoming != true, !folders.isJournalled(row.id), !waitingSends.follows(transferID: row.id), let url = row.localURL, let index = left.firstIndex(of: url.path) else { return nil }
            left.remove(at: index)
            return (url, row.id)
        }
        waitingSends.track(files, deviceID: targetID, deviceName: phoneName(targetID))
    }

    /// `deviceID` drops what it kept of a transfer cancelled here, now or when it is back.
    fileprivate func tellCancelled(_ id: String, folder: Bool, deviceID: String) {
        guard let current = registry.session(for: deviceID), registry.isActive(current), current.pairingKey != nil else {
            lateCancels.add(peer: deviceID, folder: folder, id: id)
            return
        }
        sendCancel(LateCancel(peer: deviceID, folder: folder, id: id, at: Date()))
    }

    private func sendCancel(_ cancel: LateCancel) {
        guard cancel.folder else {
            sendTransferControl(kind: "files.cancel", transferID: cancel.id, to: registry.session(for: cancel.peer))
            return
        }
        let payload = FolderCancelPayload(folderTransferId: cancel.id, reason: FolderCancelPayload.user, code: FolderCode.cancelled)
        guard let wire = folderTransport(for: cancel.peer), let data = try? FolderJSON.encoder.encode(payload) else { return }
        wire.transport.send(kind: FolderKind.cancel, payload: data, transferID: cancel.id, sequence: nil)
    }

    func folderCancelledWaiting(_ id: String, phoneID: String) { tellCancelled(id, folder: true, deviceID: phoneID) }

    private func startNextQueuedFile(for targetID: String) {
        guard registry.session(for: targetID) != nil else { return }
        guard isFeatureAvailable(.files, for: targetID) else {
            stopFileQueue(for: targetID, status: "File transfer is turned off on one of your devices")
            return
        }
        // files_parallel_draft1: up to 4 single files in progress with a peer that shows the key, else one.
        fileSendQueues[targetID]?.capacity = registry.session(for: targetID)?.parallelFiles == true ? ParallelFiles.limit : 1
        while let next = fileSendQueues[targetID]?.startNext() {
            switch next.item {
            case let .file(url): prepareFile(url, transferID: next.id, targetID: targetID)
            case .folder: folders.start(next.id)
            }
        }
    }

    private func finishQueuedFile(_ transferID: String) {
        filePreparationCancellations.removeValue(forKey: transferID)
        guard let targetID = transferDevices[transferID],
              fileSendQueues[targetID]?.finish(id: transferID) == true else { return }
        startNextQueuedFile(for: targetID)
    }

    /// Ends every file of one phone that has not started yet with the given status. They remain retryable.
    private func stopFileQueue(for targetID: String, status: String) {
        let ids = fileSendQueues[targetID]?.removeAllPending() ?? []
        let waiting = waitAgain(Set(ids))
        for id in ids where !waiting.contains(id) {
            if folders.owns(id) {
                folders.removedFromQueue(id, text: status)
            } else {
                markFileTransferFinished(id: id, status: status)
            }
        }
    }

    private func prepareFile(_ url: URL, transferID: String, targetID: String) {
        // 10 GiB, or 256 GiB while the device shows files_large_draft1; checked before the file is read.
        let limit = FileLimits.maximum(large: registry.session(for: targetID)?.largeFiles == true)
        let preparationCancellation = FileCancellationToken()
        filePreparationCancellations[transferID] = preparationCancellation
        fileTransferStatus = "Preparing \(url.lastPathComponent)…"
        updateFileTransfer(id: transferID, name: url.lastPathComponent, status: fileTransferStatus!, active: true)
        diagnostics.record(category: "transfer", event: "send_started")
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            do {
                let transfer = try OutgoingFileTransfer(url: url, transferID: transferID, cancellation: preparationCancellation, limit: limit)
                DispatchQueue.main.async {
                    // The file goes to the phone it was meant for, even if another is selected now.
                    guard let self, self.fileSendQueues[targetID]?.isCurrent(transferID) == true else { return }
                    self.filePreparationCancellations.removeValue(forKey: transferID)
                    guard let current = self.registry.session(for: targetID) else {
                        self.markFileTransferFinished(id: transferID, status: "Transfer interrupted; reconnect to retry")
                        self.finishQueuedFile(transferID)
                        return
                    }
                    do {
                        // files_resume_draft1: a file over one block may resume from what the phone kept of an earlier attempt.
                        transfer.resumable = FileResume.isResumable(size: transfer.offer.size) && current.fileResume
                        let payload = try transfer.offerPayload()
                        let encrypted = try encrypt(payload, key: current.pairingKey!)
                        self.outgoingFiles[transfer.transferID] = transfer
                        self.outgoingFileSources[transfer.transferID] = url
                        self.transferDevices[transfer.transferID] = current.remoteDeviceID
                        self.updateFileTransfer(
                            id: transfer.transferID,
                            name: transfer.displayName,
                            status: "Waiting for \(current.peerName)…",
                            active: true
                        )
                        current.send(PairingMessage(
                            kind: "files.offer",
                            sessionId: current.id,
                            messageId: UUID().uuidString.lowercased(),
                            nonce: encrypted.nonce,
                            ciphertext: encrypted.ciphertext,
                            transferId: transfer.transferID
                        ))
                        self.fileTransferStatus = "Waiting for \(current.peerName)…"
                    } catch {
                        self.fileTransferStatus = "Could not prepare the selected file"
                        self.markFileTransferFinished(id: transferID, status: self.fileTransferStatus!)
                        self.finishQueuedFile(transferID)
                    }
                }
            } catch {
                // Too large and changed say so; anything else could not be read.
                let status = (error as? FileSendError)?.status ?? "Could not read the selected file"
                DispatchQueue.main.async {
                    guard let self, self.fileSendQueues[targetID]?.isCurrent(transferID) == true else { return }
                    self.fileTransferStatus = status
                    self.markFileTransferFinished(id: transferID, status: status)
                    self.finishQueuedFile(transferID)
                }
            }
        }
    }

    /// Files went off on a device: what moves to or from it ends, and nothing of any other device.
    private func cancelFileTransfers(with deviceID: String) {
        let waited = waitingSends.transfers(to: deviceID)
        guard !waited.isEmpty || !FileTransferRow.active(in: fileTransfers, with: deviceID).isEmpty else { return }
        for id in waited where outgoingFiles[id] != nil {
            markTransferCancelled(id)
            sendFileCancel(id)
        }
        waitAgain(waited)
        FileTransferRow.active(in: fileTransfers, with: deviceID).forEach { cancelFileTransfer(id: $0) }
        fileTransferStatus = nil
    }

    func cancelFileTransfer() {
        filePreparationCancellations.values.forEach { $0.cancel() }
        filePreparationCancellations.removeAll()
        let queued = fileSendQueues.values.flatMap { queue in
            var queue = queue
            return queue.removeAll()
        }
        fileSendQueues.removeAll()
        queued.filter { !folders.owns($0) }.forEach { autoResume.remove($0); markFileTransferFinished(id: $0, status: "Transfer cancelled") }
        // Folders: the running one sends folders.cancel; the waiting ones end here.
        folders.cancelAll()
        folderReceiver.cancelAll()
        let transferIDs = Set(incomingFiles.keys).union(outgoingFiles.keys)
        transferIDs.forEach { transferID in
            markTransferCancelled(transferID)
            sendFileCancel(transferID)
        }
        for transferID in Array(incomingFiles.keys) { _ = dropIncoming(transferID) }
        outgoingFiles.values.forEach { $0.cancel() }
        outgoingFiles.removeAll()
        transferIDs.forEach { autoResume.remove($0); markFileTransferFinished(id: $0, status: "Transfer cancelled") }
        fileTransferActive = false
        fileTransferStatus = "Transfer cancelled"
    }

    /// Sends a single file the phone accepted, from `offset` (files_resume_draft1: the agreed offset; 0 otherwise).
    private func startSendingFile(_ transfer: OutgoingFileTransfer, transferID: String, in current: Session, from offset: Int64) {
        updateFileTransfer(id: transferID, name: transfer.displayName, status: "Sending \(transfer.displayName)…", active: true)
        if offset > 0 {
            updateFileTransfer(id: transferID, name: transfer.displayName, status: "Continuing from \(FolderText.bytes(offset))", active: true)
        }
        transfer.send(
            through: current,
            key: current.pairingKey!,
            from: offset,
            status: { [weak self] value in
                guard let self, self.outgoingFiles[transferID] === transfer,
                      !transfer.isCancelled,
                      !self.cancelledTransferIDs.contains(transferID) else { return }
                self.fileTransferStatus = value
                self.updateFileTransfer(id: transferID, name: transfer.displayName, status: value, active: true)
            },
            completion: { [weak self, weak current] result in
                guard let self, let current, self.registry.isActive(current) else { return }
                switch result {
                case let .success(completion):
                    guard !transfer.isCancelled,
                          self.outgoingFiles[transferID] === transfer,
                          !self.cancelledTransferIDs.contains(transferID) else { return }
                    self.waitingSends.confirming(transferID: transferID)
                    current.send(completion)
                case .failure:
                    self.outgoingFiles.removeValue(forKey: transferID)
                    // Stopped by `waitAgain`: it is back on the waiting list, and this attempt leaves no trace.
                    if transfer.isCancelled, self.outgoingFileSources[transferID] == nil { return }
                    // One that had waited for the device waits again, so it is still there after a restart.
                    if !transfer.isCancelled, self.waitingSends.follows(transferID: transferID) {
                        self.markTransferCancelled(transferID)
                        if !transfer.resumable { self.sendFileCancel(transferID) }
                        self.waitAgain([transferID])
                        self.startNextQueuedFile(for: current.remoteDeviceID)
                        return
                    }
                    if transfer.resumable && !transfer.isCancelled {
                        // A resumable file that stopped moving (no acknowledgement in time, or the connection failed)
                        // was interrupted, not refused: the phone keeps what it has until its own timeout or the end
                        // of the session, so no files.cancel, which would delete it. It goes again when the phone
                        // reconnects (Resume interrupted files automatically), or with Retry.
                        self.markTransferCancelled(transferID)
                        if self.fileResumePhones.contains(current.remoteDeviceID) {
                            self.autoResume.interrupted([(id: transferID, startedAt: self.fileTransfers[transferID]?.startedAt ?? Date())],
                                                        phone: current.remoteDeviceID, at: Date())
                        }
                        self.fileTransferStatus = "File transfer interrupted"
                        self.markFileTransferFinished(id: transferID, status: "Transfer interrupted; reconnect to retry")
                        self.recordUnfinishedSend(transferID, phoneID: current.remoteDeviceID)
                        self.fileTransferActive = self.fileTransfers.values.contains(where: { $0.active })
                        self.finishQueuedFile(transferID)
                        return
                    }
                    // The phone accepted this file and may still be waiting for it: tell it to let go.
                    if !transfer.isCancelled { self.markTransferCancelled(transferID); self.sendFileCancel(transferID) }
                    self.recordFileHistory(transferID, direction: .sent, outcome: transfer.isCancelled ? .cancelled : .failed, name: transfer.displayName,
                                           bytes: 0, localURL: self.outgoingFileSources[transferID], phoneID: current.remoteDeviceID)
                    if transfer.isCancelled {
                        self.fileTransferStatus = "Transfer cancelled"
                        self.markFileTransferFinished(id: transferID, status: "Transfer cancelled")
                        self.finishQueuedFile(transferID)
                        return
                    } else {
                        self.fileTransferStatus = "File transfer failed"
                    }
                    self.fileTransferActive = self.fileTransfers.values.contains(where: { $0.active })
                    self.updateFileTransfer(id: transferID, name: transfer.displayName, status: self.fileTransferStatus!, active: false)
                    self.finishQueuedFile(transferID)
                }
            }
        )
    }

    /// Frames of a single-file transfer count only from the phone it belongs to.
    private func transferOwned(_ transferID: String, by current: Session) -> Bool {
        transferBelongs(owner: transferDevices[transferID], to: current.remoteDeviceID)
    }

    /// Another phone's transfer. Unknown IDs (already finished) are not, so their answers stay idempotent.
    private func transferIsForeign(_ transferID: String, to current: Session) -> Bool {
        transferDevices[transferID].map { $0 != current.remoteDeviceID } ?? false
    }

    /// files.cancel goes to the phone the transfer belongs to.
    private func sendFileCancel(_ transferID: String) {
        guard let current = transferDevices[transferID].flatMap({ registry.session(for: $0) }) ?? session else { return }
        current.send(PairingMessage(kind: "files.cancel", sessionId: current.id, transferId: transferID))
    }

    func cancelFileTransfer(id transferID: String) {
        if folderReceiver.owns(transferID) {
            folderReceiver.cancel(transferID)
            return
        }
        if folders.owns(transferID) {
            if let targetID = transferDevices[transferID], fileSendQueues[targetID]?.removePending(id: transferID) == true {
                folders.removedFromQueue(transferID, text: nil)
            } else {
                folders.cancel(transferID)
            }
            return
        }
        if let targetID = transferDevices[transferID], fileSendQueues[targetID]?.removePending(id: transferID) == true {
            autoResume.remove(transferID)
            markFileTransferFinished(id: transferID, status: "Transfer cancelled")
            return
        }
        filePreparationCancellations.removeValue(forKey: transferID)?.cancel()
        markTransferCancelled(transferID)
        sendFileCancel(transferID)
        autoResume.remove(transferID)
        _ = dropIncoming(transferID)
        outgoingFiles.removeValue(forKey: transferID)?.cancel()
        markFileTransferFinished(id: transferID, status: "Transfer cancelled")
        fileTransferStatus = "Transfer cancelled"
        finishQueuedFile(transferID)
    }

    func retryFileTransfer(id transferID: String, quietly: Bool = false) {
        if let targetID = transferDevices[transferID] ?? fileTransfers[transferID]?.deviceID ?? session?.remoteDeviceID,
           registry.session(for: targetID) == nil {
            retryWhenBack(transferID, to: targetID)
            return
        }
        if folders.owns(transferID) {
            transferDevices.removeValue(forKey: transferID)
            transferHistory.remove(transferID)
            folders.sendAgain(transferID)
            return
        }
        guard let url = outgoingFileSources[transferID] else { return }
        autoResume.remove(transferID)
        // A retry goes to the phone the file first went to.
        guard let targetID = transferDevices[transferID] ?? session?.remoteDeviceID,
              registry.session(for: targetID) != nil else {
            markFileTransferFinished(id: transferID, status: "Reconnect before retrying")
            return
        }
        guard isFeatureAvailable(.files, for: targetID) else {
            markFileTransferFinished(id: transferID, status: "File transfer is turned off on one of your devices")
            return
        }
        fileTransfers.removeValue(forKey: transferID)
        outgoingFileSources.removeValue(forKey: transferID)
        transferDevices.removeValue(forKey: transferID)
        // The new attempt has an entry of its own.
        transferHistory.remove(transferID)
        diagnostics.record(category: "transfer", event: "retry_started")
        queueFiles([url], to: targetID, quietly: quietly)
    }

    /// Retry while the device is away: the file or folder goes when the device is back (WaitingSends.swift).
    private func retryWhenBack(_ transferID: String, to deviceID: String) {
        // An interrupted folder resumes by itself then, from where it stopped.
        guard !folders.canResume(transferID) else {
            fileTransferStatus = WaitingText.line(phoneName(deviceID), waitingReason(deviceID))
            return
        }
        guard let url = folders.owns(transferID) ? folders.root(of: transferID) : outgoingFileSources[transferID] else { return }
        // What went out before is sent as it is.
        guard hold([.files([url])], for: deviceID, optimization: .original) else {
            if !folders.owns(transferID) {
                markFileTransferFinished(id: transferID, status: isAway(deviceID) ? "Could not read the selected file"
                    : "File transfer is turned off on one of your devices")
            }
            return
        }
        autoResume.remove(transferID)
        transferHistory.remove(transferID)
        if folders.owns(transferID) {
            folders.release(transferID)
        } else {
            fileTransfers.removeValue(forKey: transferID)
            outgoingFileSources.removeValue(forKey: transferID)
            transferDevices.removeValue(forKey: transferID)
        }
        fileTransferStatus = WaitingText.line(phoneName(deviceID), waitingReason(deviceID))
    }

    /// A send that stopped before its end is in the history too, so Retry is still there after a restart.
    private func recordUnfinishedSend(_ transferID: String, phoneID: String) {
        // Forgetting a device disconnects it after its history went.
        guard trustedDeviceIDs.contains(phoneID), let source = outgoingFileSources[transferID] else { return }
        // In a large batch the oldest rows may be gone already.
        recordFileHistory(transferID, direction: .sent, outcome: .incomplete, name: fileTransfers[transferID]?.name ?? source.lastPathComponent,
                          bytes: 0, localURL: source, phoneID: phoneID)
    }

    /// Sends that had waited for their device and were stopped by a dropped connection, or by Files going off: they go
    /// back to the waiting list, which survives a restart, and nothing here holds them any more, so they go once.
    /// Returns the transfers this ended.
    @discardableResult
    private func waitAgain(_ transferIDs: Set<String>) -> Set<String> {
        // A folder the device accepted resumes from its journal instead.
        let (ended, unsure) = waitingSends.interrupted(transferIDs.filter { !folders.isJournalled($0) })
        guard !ended.isEmpty else { return [] }
        for id in ended {
            if let deviceID = transferDevices[id], fileSendQueues[deviceID]?.finish(id: id) != true {
                fileSendQueues[deviceID]?.removePending(id: id)
            }
            if folders.owns(id) {
                folders.release(id)
                continue
            }
            filePreparationCancellations.removeValue(forKey: id)?.cancel()
            outgoingFiles.removeValue(forKey: id)?.cancel()
            autoResume.remove(id)
            outgoingFileSources.removeValue(forKey: id)
            transferDevices.removeValue(forKey: id)
            fileTransfers.removeValue(forKey: id)
        }
        fileTransferActive = fileTransfers.values.contains(where: { $0.active })
        fileTransferStatus = "File transfer interrupted"
        waitingEnded(unsure, .unsure)
        return ended
    }

    /// The list of waiting sends takes up what the last run left, then follows the transfers its items become.
    private func startWaitingSends() {
        recoverWaiting { [folders] in folders.isJournalled($0) }
        waitingSends.expire()
        waitingObserver = $fileTransfers.sink { [weak self] rows in self?.settleWaiting(rows) }
    }

    func settleWaiting(_ rows: [String: FileTransferRow]) {
        waitingSends.settle(rows) { [folders] in folders.isJournalled($0) }
    }

    /// Quitting: the files still being sent or queued. The ones that waited for their device go again by themselves.
    private func recordUnfinishedSends() {
        for row in fileTransfers.values where row.active && !waitingSends.follows(transferID: row.id) {
            if let phoneID = transferDevices[row.id] { recordUnfinishedSend(row.id, phoneID: phoneID) }
        }
    }

    /// Resume on a folder row: the same transfer, offered again with resume.
    func resumeFolderTransfer(id transferID: String) {
        folders.resume(transferID)
    }

    func clearTransferHistory() {
        // Interrupted folders that can still resume keep their rows.
        let keep: (FileTransferRow) -> Bool = { $0.active || $0.folder?.canResume == true }
        let inactiveIDs = fileTransfers.values.filter { !keep($0) }.map(\.id)
        inactiveIDs.forEach { outgoingFileSources.removeValue(forKey: $0) }
        folders.clearFinished()
        folderReceiver.clearFinished()
        fileTransfers = fileTransfers.filter { keep($0.value) }
        fileTransferActive = fileTransfers.values.contains(where: { $0.active })
    }

    /// The Transfers window; `history` scrolls to the history (the History entry points).
    func showFileTransferWindow(history: Bool = false) {
        if fileTransferWindow == nil {
            fileTransferWindow = FileTransferWindowController(pairing: self)
        }
        fileTransferWindow?.show(history: history)
    }

    /// The panel or the Transfers window shows what moves, so a failed send needs no notification.
    var transfersOnScreen: Bool {
        if MenuBarHost.isPanelOpen { return true }
        guard let window = fileTransferWindow?.window else { return false }
        return window.isVisible && !window.isMiniaturized && window.occlusionState.contains(.visible)
    }

    /// An interrupted file goes again when its device is back (Resume interrupted files automatically).
    func resendsByItself(_ transferID: String) -> Bool {
        settings.autoResumeFiles && autoResume.entries.contains { $0.id == transferID }
    }

    /// A send started on this Mac: the Transfers window comes forward once for a run of transfers (until none is left),
    /// not for every file, so a batch does not take focus file after file and a window closed meanwhile stays closed.
    /// Files that arrive never bring it forward: someone may be typing, and they have their own notification.
    private func beginFileTransferUI() {
        fileTransferActive = true
        if fileTransferWindow == nil {
            fileTransferWindow = FileTransferWindowController(pairing: self)
        }
        if fileTransferWindow?.transferStarted() == true, TestInstance.enabled { testTransfersWindowShown += 1 }
    }

    private func startListener() {
        diagnostics.record(category: "transport", event: "listener_started")
        do {
            let listener = try NWListener(using: .tcp, on: NWEndpoint.Port(rawValue: TestInstance.listeningPort) ?? 42_458)
            listener.newConnectionHandler = { [weak self] connection in
                DispatchQueue.main.async { self?.accept(connection) }
            }
            listener.stateUpdateHandler = { newState in
                if case let .failed(error) = newState {
                    BridgeyLog.transport.error("listener failed error=\(String(describing: error), privacy: .public)")
                }
            }
            listener.start(queue: .main)
            self.listener = listener
        } catch {
            failPairing(.couldNotConnect, detail: "Could not start pairing listener")
        }
    }

    /// Every incoming connection is its own pending session: a pairing in its verification step
    /// and reconnects from other trusted phones run side by side.
    private func accept(_ connection: NWConnection) {
        if testLanBlocked {
            connection.cancel()
            return
        }
        let current = Session(connection: connection, peerName: "Bridgey device")
        current.initiatedLocally = false
        // Where the phone connected from: once it authenticates, the next reconnect can dial it there.
        current.remoteHost = endpointHost(connection.endpoint)
        BridgeyLog.transport.notice("inbound connection address=\(current.remoteHost.map(addressTag) ?? "unknown", privacy: .public)")
        // Connections that have not authenticated yet are capped, in all and per address.
        // Tunnels have their own caps in the core (per source address and in all), so they never fill these.
        let pendingHosts = registry.pendingSessions.filter { !$0.initiatedLocally && $0.tunnel == nil }.map(\.remoteHost)
        guard admitsPendingConnection(pendingHosts: pendingHosts, host: current.remoteHost) else {
            BridgeyLog.transport.error("inbound connection refused: too many unauthenticated connections")
            diagnostics.record(category: "transport", event: "inbound_refused", outcome: "pending_limit")
            connection.cancel()
            return
        }
        current.tagSender = deviceID
        registry.addPending(current, initiatedLocally: false)
        scheduleConnectionTimeout(for: current)
        configure(current, onReady: {})
    }

    private func configure(_ current: Session, onReady: @escaping () -> Void) {
        current.onMessage = { [weak self, weak current] message in
            guard let self, let current, !current.ended, !current.closing else { return }
            if self.admitFrame(message, in: current) {
                self.receive(message, in: current)
            } else if current.droppedFrames >= 16 {
                current.dropReason = "unauthenticated_frames"
                current.close()
            }
        }
        current.onFast = { [weak self, weak current] payload in
            guard let self, let current, !current.ended, !current.closing else { return }
            self.receiveFast(payload, in: current)
        }
        current.onFastDropped = { [weak self, weak current] reason in
            guard let self, let current, !current.ended, !current.closing else { return }
            if current.droppedFrames == 0 {
                BridgeyLog.transport.error("binary frame dropped reason=\(reason, privacy: .public)")
                self.diagnostics.record(category: "protocol", event: "frame_dropped", outcome: reason)
            }
            current.droppedFrames += 1
            if current.droppedFrames >= 16 {
                current.dropReason = "unauthenticated_frames"
                current.close()
            }
        }
        current.onFailure = { [weak self, weak current] in
            guard let self, let current, !current.ended else { return }
            current.ended = true
            // A failed connection, or one whose peer went away, holds its socket until it is cancelled.
            current.close()
            current.connectionTimeout?.cancel()
            current.heartbeat?.cancel()
            self.dialFinished(current)
            let reason = current.dropReason ?? "closed"
            if let id = self.registry.remove(current) {
                self.deviceDisconnected(id, reason: reason, detail: disconnectDetail(
                    tunnel: current.tunnel != nil, initiatedLocally: current.initiatedLocally,
                    createdAt: current.createdAt, lastReceivedAt: current.lastReceivedAt))
            } else if self.pairingSession === current {
                if let parked = self.parkedPairing, parked.session == ObjectIdentifier(current), current.token == nil {
                    self.resumeParkedPairing(parked)
                } else if current.awaitingAllow {
                    self.waitForAllow(after: current)
                } else {
                    self.failPairing(current.failure ?? self.endedWithoutReason(current))
                }
            } else if let dialed = current.dialDeviceID, !current.authenticated, !current.lanUpgrade {
                // A reconnect that never authenticated: the schedule tries again.
                BridgeyLog.reconnect.notice("dial failed peer=\(shortDeviceID(dialed), privacy: .public) reason=\(reason, privacy: .public)")
                // Which address failed (v4.<last octet>, v6, name): a dial to an expired IPv6 temporary address shows here.
                self.diagnostics.record(category: "reconnect", event: "dial_failed", outcome: reason, device: dialed,
                                        detail: current.remoteHost.map(addressTag))
            }
        }
        current.connection.stateUpdateHandler = { [weak self, weak current] newState in
            DispatchQueue.main.async {
                guard let self, let current else { return }
                switch newState {
                case .ready:
                    BridgeyLog.transport.info("socket ready outbound=\(current.initiatedLocally, privacy: .public)")
                    current.socketReady = true
                    // Where the user's own pairing dial landed: a crossed offer from that device may come from there.
                    if current.initiatedLocally, current.dialDeviceID == nil, self.pairingSession === current,
                       let remote = current.connection.currentPath?.remoteEndpoint.flatMap(endpointHost) {
                        self.crossedTarget?.note(address: remote)
                    }
                    current.receive()
                    onReady()
                case let .failed(error):
                    if current.dropReason == nil { current.dropReason = connectionDropReason(error) }
                    if current.failure == nil, self.pairingSession === current {
                        current.failure = current.pairingKey == nil ? .couldNotConnect : .connectionLost
                    }
                    current.onFailure?()
                case .cancelled:
                    current.onFailure?()
                case let .waiting(error) where localNetworkPermissionDenied(error):
                    current.failure = .localNetworkDenied
                    current.dropReason = "local_network_denied"
                    current.close()
                    self.diagnostics.record(category: "transport", event: "local_network_denied", outcome: "permission_required")
                case let .waiting(error) where current.dialDeviceID != nil && !current.authenticated:
                    // Network.framework would wait for a better path; the reconnect schedule owns
                    // retries, so this dial ends here.
                    current.dropReason = connectionDropReason(error)
                    current.close()
                default:
                    break
                }
            }
        }
        current.connection.start(queue: .main)
    }

    private func receive(_ message: PairingMessage, in current: Session) {
        // A server paired with this Mac may only keep the session up; anything else it sends is dropped.
        // Joining or checking a list is the one thing more a held-back device that is no server may talk about.
        if settings.isAgent(current.remoteDeviceID), !AgentPeerRules.macAccepts(message.kind), !accountAdmits(message.kind, in: current) { return }
        // A guest link carries the kinds in GuestRules and nothing else, whatever either device's switches say. This runs
        // before anything is decrypted or handled.
        if current.authenticated, let phase = current.guest.phase {
            if phase == .over {
                current.dropReason = "guest_ended"
                current.close()
                return
            }
            guard GuestRules.allowed(message.kind, phase) else {
                if message.kind == "files.offer" {
                    current.send(PairingMessage(kind: "files.rejected", sessionId: current.id, transferId: message.transferId))
                }
                return
            }
        }
        do {
            switch message.kind {
            case GuestKind.state:
                receiveGuestState(message, in: current)
            case GuestKind.text:
                receiveGuestText(message, in: current)
            case GuestKind.textAck:
                guard let messageID = message.messageId, guestTexts.removeValue(forKey: messageID) == current.remoteDeviceID else { return }
                clipboardStatus = String(format: L10n.text("guest.text.sent", fallback: "Text sent to %@"), current.peerName)
            case GuestKind.wait:
                // The person there is being asked: the two minutes without progress start again, once.
                guard current.guest.isGuest, let transferID = message.transferId, transferOwned(transferID, by: current),
                      let transfer = outgoingFiles[transferID], !transfer.answered, !transfer.guestAsked else { return }
                transfer.guestAsked = true
                updateFileTransfer(id: transferID, name: transfer.displayName, status: fileTransfers[transferID]?.status ?? "Waiting for \(current.peerName)…", active: true)
            case "quick.request", "quick.result":
                receiveQuickPayload(message, current: current)
            case "media.state":
                receiveMediaState(message, in: current)
            case AccountKinds.invite, AccountKinds.join, AccountKinds.joined, AccountKinds.list, AccountKinds.key:
                try receiveAccountMessage(message, in: current)
            case "heartbeat.ping":
                guard message.sessionId == current.id, registry.isActive(current) else { return }
                current.heartbeatSupported = true
                current.send(PairingMessage(kind: "heartbeat.pong", sessionId: current.id, messageId: message.messageId))
            case "heartbeat.pong":
                guard message.sessionId == current.id, registry.isActive(current) else { return }
                current.heartbeatSupported = true
                replyReceipts.answered(ping: message.messageId)
                if healthRecords[current.remoteDeviceID]?.roundTrips.received(message.messageId, at: Date()) != nil {
                    publishHealth()
                }
            case "pairing.offer":
                guard PairingRules.acceptsOffer(current.position) else { return }
                if current.invite != nil { return answerInviteOffer(message, in: current) }
                // A reconnect meant for another device (it dialled an address that is now ours):
                // close without a pairing prompt.
                if let target = message.targetDeviceId, target.lowercased() != deviceID.lowercased() {
                    current.dropReason = "not_for_this_device"
                    current.close()
                    return
                }
                let remoteProtocol = message.protocolVersion ?? 1
                let revealed = message.publicKey
                guard revealed != nil || (message.commitment != nil && remoteProtocol >= SessionSecurity.protocolVersion) else {
                    throw PairingError.invalidMessage
                }
                current.id = message.sessionId
                current.peerName = sanitizedPeerName(message.deviceName, fallback: "Bridgey device")
                guard let remoteDeviceID = message.deviceId else { throw PairingError.invalidMessage }
                // Tunnels carry paired phones only, as a plain protocol 2 reconnect: pairing stays on the local
                // network, with no prompt here, and a tunnel never falls back to protocol 1.
                // The phone the core reached must be the one that speaks (signatures still decide who it is).
                let wrongPeer = current.tunnel?.peer.map { $0.lowercased() != remoteDeviceID.lowercased() } ?? false
                if current.tunnel != nil, wrongPeer || !TunnelRules.offerAllowed(trusted: trustedIdentityKey(remoteDeviceID) != nil,
                                                                     committed: revealed == nil, protocolVersion: remoteProtocol) {
                    current.dropReason = "untrusted_tunnel"
                    current.close()
                    return
                }
                current.remoteDeviceID = remoteDeviceID
                current.remoteProtocol = remoteProtocol
                if disconnectHold.refusesOffer(from: remoteDeviceID, committed: revealed == nil) {
                    current.dropReason = "held"
                    current.close()
                    return
                }
                // Both ends started pairing with each other: one deterministic dial goes on (docs/protocol.md).
                let ownPending = current.tunnel == nil && ownPairingPending
                let crossed = PairingRules.crossedPairing(localDeviceID: deviceID, remoteDeviceID: remoteDeviceID,
                                                          sourceAddress: current.remoteHost, target: crossedTarget,
                                                          ownPending: ownPending, committedOffer: revealed == nil)
                if crossed == .keepOwn { crossedTarget?.keepOwnDial() }
                if ownPending, revealed == nil,
                   let detail = crossedTarget?.unverifiedSourceDetail(remoteDeviceID: remoteDeviceID, sourceAddress: current.remoteHost) {
                    // Claims the tapped device's ID from an address this Mac never saw for it: no crossed pairing.
                    diagnostics.record(category: "pairing", event: "crossed", outcome: "unverified_source", device: remoteDeviceID,
                                       detail: detail)
                }
                if crossed != .none {
                    BridgeyLog.pairing.notice("crossed pairing peer=\(shortDeviceID(remoteDeviceID), privacy: .public) answer=\(crossed == .answer, privacy: .public)")
                    diagnostics.record(category: "pairing", event: "crossed", outcome: crossed == .answer ? "answered" : "kept_own",
                                       device: remoteDeviceID)
                }
                // Refusals come before the answer and cost nothing; every answered offer that can reach a code costs a
                // slot, even one that never reveals.
                let decision: InboundOfferDecision = crossed == .keepOwn ? .refuse(.notArmed)
                    : PairingRules.inboundOffer(trusted: trustedIdentityKey(remoteDeviceID) != nil, committed: revealed == nil,
                                                remoteProtocol: remoteProtocol, armed: arming.isArmed || crossed == .answer)
                switch decision {
                case let .refuse(reason):
                    refuseOffer(current, reason: reason, showRequest: crossed == .none)
                    return
                case let .answer(chargesLimiter):
                    if chargesLimiter, !inboundPairingLimiter.tryAcquire() {
                        refuseOffer(current, reason: .rateLimited)
                        return
                    }
                }
                // The device the user is pairing with, at one of its addresses: answering its offer (crossed, or after
                // Allow pairing here) sets the user's own pairing aside instead of refusing this one as busy.
                if PairingRules.yieldsOwnPairing(ownPending: ownPending, committedOffer: revealed == nil, target: crossedTarget,
                                                 remoteDeviceID: remoteDeviceID, sourceAddress: current.remoteHost) {
                    yieldOwnPairing(to: current)
                }
                let key = P256.KeyAgreement.PrivateKey()
                current.privateKey = key
                current.localEphemeralKey = key.publicKey.x963Representation.base64EncodedString()
                let answer = PairingMessage(
                    kind: "pairing.answer",
                    sessionId: current.id,
                    deviceId: deviceID,
                    deviceName: deviceName,
                    publicKey: current.localEphemeralKey,
                    protocolVersion: SessionSecurity.protocolVersion
                )
                guard let publicKey = revealed else {
                    // Protocol 2 first pairing: answer first; the key and the code come with pairing.reveal.
                    current.remoteCommitment = message.commitment
                    current.send(answer)
                    return
                }
                current.remoteEphemeralKey = publicKey
                applyPairingMaterial(try pairingMaterial(privateKey: key, remoteKey: publicKey, sessionID: current.id), to: current)
                current.send(answer)
                authenticateOrPrompt(current)
            case "pairing.reveal":
                guard PairingRules.acceptsReveal(current.position), let commitment = current.remoteCommitment else { return }
                guard message.sessionId == current.id, let key = current.privateKey else { return }
                guard let publicKey = message.publicKey,
                      SessionSecurity.commitmentMatches(commitment, sessionID: current.id, publicKey: publicKey) else {
                    current.failure = .codeRejected
                    throw PairingError.invalidMessage
                }
                current.remoteEphemeralKey = publicKey
                applyPairingMaterial(
                    try pairingMaterial(
                        privateKey: key,
                        remoteKey: publicKey,
                        sessionID: current.id,
                        sasKeys: (initiator: publicKey, responder: current.localEphemeralKey)
                    ),
                    to: current
                )
                authenticateOrPrompt(current)
            case "pairing.answer":
                guard PairingRules.acceptsAnswer(current.position) else {
                    // An answer to the phone-dialled side would stand in for the reveal with a key chosen afterwards.
                    if !current.initiatedLocally { throw PairingError.invalidMessage }
                    return
                }
                // A reconnect reached some other device at the old address: never prompt to pair it.
                if let expected = current.dialDeviceID ?? current.tunnel?.peer, expected.lowercased() != message.deviceId?.lowercased() {
                    current.dropReason = "wrong_device"
                    current.close()
                    return
                }
                if let invite = current.invite {
                    // Another kind of device than the link named, or one this Mac trusts already: no code at all.
                    guard let platform = MeshInvites.accepted(message.platform, expected: invite.platform),
                          let id = message.deviceId, id.lowercased() != deviceID.lowercased() else { throw PairingError.invalidMessage }
                    guard trustedIdentityKey(id) == nil else {
                        current.failure = .alreadyPaired
                        throw PairingError.invalidMessage
                    }
                    current.remotePlatform = platform
                } else if current.tunnel != nil, trustedIdentityKey(message.deviceId ?? "") == nil {
                    current.dropReason = "untrusted_tunnel"
                    current.close()
                    return
                }
                guard message.sessionId == current.id,
                      let key = current.privateKey,
                      let publicKey = message.publicKey,
                      let remoteDeviceID = message.deviceId else { throw PairingError.invalidMessage }
                current.peerName = sanitizedPeerName(message.deviceName, fallback: current.peerName)
                current.remoteDeviceID = remoteDeviceID
                current.remoteEphemeralKey = publicKey
                // Allow pairing was tapped there: this retry got its answer.
                if pairingSession === current { endAllowWait() }
                current.remoteProtocol = message.protocolVersion ?? 1
                if current.committed && current.remoteProtocol < SessionSecurity.protocolVersion {
                    throw PairingError.invalidMessage
                }
                let sasKeys = current.committed ? (initiator: current.localEphemeralKey, responder: publicKey) : nil
                applyPairingMaterial(
                    try pairingMaterial(privateKey: key, remoteKey: publicKey, sessionID: current.id, sasKeys: sasKeys),
                    to: current
                )
                if current.committed {
                    current.send(PairingMessage(kind: "pairing.reveal", sessionId: current.id, publicKey: current.localEphemeralKey))
                }
                authenticateOrPrompt(current)
            case "pairing.confirm":
                // The kind it signs is the kind it showed before the code; the signature below covers both.
                if current.invite != nil, message.platform == nil || message.platform != current.remotePlatform { throw PairingError.invalidMessage }
                try sessionTrust.takeConfirm(message, in: current, transcript: authTranscript(current))
                publishPrompt(current)
                completeIfConfirmed(current)
            case "pairing.cancel":
                // Only ever ends the session it arrived on: never another phone's.
                guard message.sessionId == current.id || current.id.isEmpty else { return }
                let reason = PairingCancelReason(wire: message.reason)
                BridgeyLog.pairing.notice("pairing cancelled by peer reason=\(reason.rawValue, privacy: .public)")
                if reason == .notArmed, pairingSession === current, current.initiatedLocally, current.pairingKey == nil {
                    current.awaitingAllow = true
                    // This Mac kept its own dial, yet that device is not armed for it either: it does not know this
                    // Mac's ID, so its offer gets the usual card and Allow pairing here (no two-minute stall).
                    if current.dialDeviceID == nil, crossedTarget?.ownDialNotArmed() == true {
                        BridgeyLog.pairing.notice("crossed pairing: the other device does not know this Mac, usual rules")
                        diagnostics.record(category: "pairing", event: "crossed", outcome: "fell_back", device: crossedTarget?.deviceID)
                    }
                } else {
                    current.failure = PairingRules.failure(
                        forCancel: reason, localConfirmed: current.localConfirmed, remoteConfirmed: current.remoteConfirmed
                    ) ?? .cancelledRemote
                }
                current.dropReason = "pairing_cancelled_\(reason.rawValue)"
                current.close()
            case "features.update":
                guard registry.isActive(current),
                      message.sessionId == current.id,
                      let messageID = message.messageId,
                      current.acceptMessageID(messageID),
                      let nonce = message.nonce,
                      let ciphertext = message.ciphertext,
                      let received = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: current.pairingKey!) else {
                    throw PairingError.invalidMessage
                }
                current.peerGuest = decodeFeatureFlag(received, guestFeatureKey)
                // On a guest link everything outside the guest list reads off, so nothing below starts for it.
                let plaintext = current.guest.isGuest ? GuestRules.maskFeatures(received) : received
                // Unknown keys are ignored; an unknown version keeps the previous state (docs/protocol-contract.md).
                let features: [BridgeyFeature: Bool]
                let draftKeys: [String: Bool]
                switch decodeFeatureState(plaintext) {
                case .invalid: throw PairingError.invalidMessage
                case .ignored: return
                case let .state(decoded, drafts):
                    features = decoded
                    draftKeys = drafts
                }
                let clipboardFiles = draftKeys[clipboardFilesFeatureKey] == true
                // Only Macs advertise it (outside knownDraftFeatureKeys): settings only Macs share go to this peer.
                let handoffTakeover = decodeFeatureFlag(plaintext, handoffTakeoverFeatureKey)
                let phoneID = current.remoteDeviceID
                current.fastTransfers = draftKeys[filesFastFeatureKey] == true
                current.peerResume = draftKeys[FileResume.featureKey] == true && !AgentPeerRules.isAgent(draftKeys)
                current.peerLarge = decodeFeatureFlag(plaintext, FileLimits.largeFeatureKey) && !AgentPeerRules.isAgent(draftKeys)
                current.peerParallel = decodeFeatureFlag(plaintext, ParallelFiles.featureKey) && !AgentPeerRules.isAgent(draftKeys)
                BridgeyLog.transport.notice("fast transfers=\(current.fastTransfers, privacy: .public) peerKey=\(draftKeys[filesFastFeatureKey] == true, privacy: .public) protocol2=\(current.envelopeKey != nil, privacy: .public)")
                // A server paired over the tailnet says what it is in its own authenticated map: it gets nothing here from now on.
                if AgentPeerRules.isAgent(draftKeys), !settings.isAgent(phoneID) {
                    settings.markAgent(phoneID)
                    sendFeatureState(to: current)
                }
                // Before anything else starts on this connection: who is on the list, and who is not any more.
                accountFeatures(plaintext, server: AgentPeerRules.isAgent(draftKeys), from: current)
                guard registry.isActive(current) else { return }
                if settings.isAgent(phoneID) {
                    // A restricted device (a server, or anything paired over the tailnet until trusted): nothing it claims
                    // (settings sync, Focus, updates, texts, the agents mirror) is set up; only Connect anywhere, which keeps
                    // the pair reachable. This Mac sends it no LAN first keys either, so neither end remembers the other.
                    lanFirstMemory.record(phoneID, advertised: false)
                    registry.update(phoneID) { link in
                        link.remoteFeatures = Dictionary(uniqueKeysWithValues: BridgeyFeature.allCases.map { ($0, false) })
                        link.featureStateReceived = true
                        link.smsFeaturesReceived = true
                        link.smsPlatform = nil
                        link.remoteSms = false
                        link.smsProviderConfirmed = false
                        link.remoteConnect = draftKeys[connectFeatureKey] == true
                    }
                    publish()
                    if draftKeys[connectFeatureKey] == true { sendConnectAddresses(to: current) }
                    return
                }
                let lanFirst = decodeFeatureFlag(plaintext, lanFirstFeatureKey)
                let screenControl = decodeFeatureFlag(plaintext, screenControlFeatureKey)
                let phoneControl = decodeFeatureFlag(plaintext, phoneControlFeatureKey)
                let notificationAppOff = decodeFeatureFlag(plaintext, notificationAppOffFeatureKey)
                let mediaPeers = decodeFeatureFlag(plaintext, mediaPeersFeatureKey)
                // Remembered only with both keys: a build that remembers this Mac too (docs/protocol.md "LAN first").
                lanFirstMemory.record(phoneID, advertised: LanFirstMemory.advertises(plaintext))
                registry.update(phoneID) { link in
                    link.remoteFeatures = features.merging(flagFeatures.map { ($0, decodeFeatureFlag(plaintext, $0.rawValue)) }) { $1 }
                    link.featureStateReceived = true
                    link.smsFeaturesReceived = true
                    link.remoteClipboardFiles = clipboardFiles
                    link.remoteFolders = draftKeys[foldersFeatureKey] == true
                    link.remotePlaces = draftKeys[placesFeatureKey] == true
                    link.remoteBrowse = draftKeys[filesBrowseFeatureKey] == true
                    link.remoteSmsCodes = draftKeys[smsCodesFeatureKey] == true
                    link.remoteEmailCodes = draftKeys[emailCodesFeatureKey] == true
                    link.remoteFocusSync = draftKeys[focusSyncFeatureKey] == true
                    link.remoteDevicePresence = draftKeys[devicePresenceFeatureKey] == true
                    link.remoteNotificationRouting = draftKeys[notificationRoutingFeatureKey] == true
                    link.remoteCamera = draftKeys[cameraFeatureKey] == true
                    link.remoteLinksOpen = draftKeys[linksOpenFeatureKey] == true
                    link.remoteUpdates = draftKeys[updatesFeatureKey] == true
                    link.remoteMesh = decodeFeatureFlag(plaintext, meshFeatureKey)
                    if !link.remoteUpdates { link.updateStatus = nil }
                    link.remoteScreen = draftKeys[screenFeatureKey] == true
                    link.remoteScreenControl = screenControl
                    link.remotePhoneControl = phoneControl
                    link.remoteNotificationAppOff = notificationAppOff
                    link.remoteMediaPeers = mediaPeers
                    link.remoteSms = draftKeys[smsFeatureKey] == true
                    link.remoteFastTransfers = draftKeys[filesFastFeatureKey] == true
                    link.remoteSettingsSync = draftKeys[settingsSyncFeatureKey] == true
                    link.remoteConnect = draftKeys[connectFeatureKey] == true
                    link.remoteHandoffTakeover = handoffTakeover
                    link.remoteLanFirst = lanFirst
                    link.remoteAgentsMirror = draftKeys[agentsMirrorFeatureKey] == true && !AgentPeerRules.isAgent(draftKeys)
                    if !link.remoteAgentsMirror { link.agentsStateReceived = false }
                    if features[.battery] == false { link.battery = nil }
                    if features[.findDevice] == false { link.ringing = false }
                }
                refreshCallMediaPeer(current)
                publishRemoteCall()
                macScreen.peerChanged(phoneID)
                phoneScreen.phoneControlChanged(phoneID, available: phoneControl && draftKeys[screenFeatureKey] == true)
                publish()
                // The phone turned Files off: files it has not been offered yet stay here, retryable.
                if features[.files] == false {
                    stopFileQueue(for: phoneID, status: "File transfer is turned off on \(current.peerName)")
                } else if current.parallelFiles, fileSendQueues[phoneID]?.pendingIDs.isEmpty == false {
                    // Parallel files now on: files waiting may start beside the one running.
                    startNextQueuedFile(for: phoneID)
                }
                if features[.files] == false { cancelFileTransfers(with: phoneID) }
                let isTarget = current === session
                if isTarget {
                    if !isFeatureAvailable(.links) { quickActions.reset() }
                    if features[.ping] == false { clearPingStatus() }
                    if features[.clipboard] == false { clearClipboardSendStatus() }
                    if features[.calls] == false { clearCallStatus() }
                }
                mediaDevicesChanged()
                mediaController.reset()
                mediaController.refresh()
                if features[.notifications] == false { clearRemoteCall(for: phoneID, reason: "notifications_off_phone") }
                if features[.findDevice] == false && macRingingFrom == phoneID { stopMacSound() }
                flushPendingCallIfPossible()
                publishLocalBattery(force: true)
                refreshAutoClipboard()
                // First what was cancelled here meanwhile, so nothing of it is kept there any longer.
                if isFeatureAvailable(.files, for: phoneID) { lateCancels.take(phoneID).forEach(sendCancel) }
                // Folders interrupted for this phone resume now (within 24 hours of their last progress).
                folders.phoneReady(phoneID)
                // Single files a disconnect interrupted go again, within 24 hours (files_resume_draft1).
                if current.fileResume { fileResumePhones.insert(phoneID) } else { fileResumePhones.remove(phoneID) }
                resumeInterruptedFiles(phoneID, in: current)
                // What was sent to it while it was away.
                sendWaiting(to: phoneID)
                refreshPhoneFreeSpace(phoneID)
                sendActionsCatalog(to: current)
                if draftKeys[focusSyncFeatureKey] == true, let active = focusSync.stateForNewPhone {
                    _ = sendQuickPayload(kind: "focus.state", payload: focusStatePayload(active), to: current)
                }
                // Update all: a phone that understands it hears this Mac's version and update state.
                if draftKeys[updatesFeatureKey] == true { updatesPeerReady(phoneID) }
                // Text messages: the phone's sms.status starts the sync. A phone that turned it off
                // takes its conversations with it: this Mac deletes what it kept.
                if SmsSourceRules.permitsProvider(registry.state(for: phoneID), restricted: settings.isAgent(phoneID)),
                   draftKeys[smsFeatureKey] == true {
                    if textMessagesAvailable(for: phoneID) { textMessages.phoneReady(phoneID) }
                } else {
                    textMessages.phoneTurnedOff(phoneID)
                }
                // Calls window: a phone that stops allowing this Mac takes its status and lists with it.
                if !callsAvailable(for: phoneID) { phoneCalls.forget(phoneID) }
                // Contacts and call history: turned off on the phone, this Mac deletes its copy. The phone's status starts a sync.
                phonebookPolicyChanged(phoneID)
                // Settings sync: a snapshot once both sides show the key, or the end of syncing when one stops.
                settingsSync.refresh(phoneID)
                if draftKeys[connectFeatureKey] == true { sendConnectAddresses(to: current) }
                scheduleLanUpgradeCheck()
            case "ping.request":
                try receivePing(message, in: current)
            case "ping.ack":
                guard message.sessionId == current.id,
                      message.messageId == pingRequestID else { return }
                pingRequestID = nil
                setTransientPingStatus("Ping delivered")
                recordActivity(.pingSent, in: current)
            case "clipboard.offer":
                receiveClipboardOffer(message, in: current)
            case "clipboard.fetch":
                receiveClipboardFetch(message, in: current)
            case "clipboard.error":
                receiveClipboardError(message, in: current)
            case "clipboard.update", "clipboard.rich", "clipboard.share":
                guard featureEnabled(.clipboard, current: current) else {
                    current.send(PairingMessage(
                        kind: "clipboard.rejected",
                        sessionId: current.id,
                        messageId: message.messageId
                    ))
                    sendFeatureState()
                    return
                }
                guard registry.isActive(current),
                      message.sessionId == current.id,
                      let messageID = message.messageId,
                      current.acceptMessageID(messageID),
                      let nonce = message.nonce,
                      let ciphertext = message.ciphertext,
                      let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: current.pairingKey!) else {
                    throw PairingError.invalidMessage
                }
                let text: String
                let html: String?
                if message.kind == "clipboard.rich" {
                    guard let content = decodeRichClipboard(plaintext) else { throw PairingError.invalidMessage }
                    text = content.text
                    html = content.html
                } else {
                    guard let decoded = String(data: plaintext, encoding: .utf8),
                          clipboardTextFits(decoded) else { throw PairingError.invalidMessage }
                    text = decoded
                    html = nil
                }
                // Clipboard text from the phone supersedes the clipboard offers in both directions.
                clipboardOutbox.supersede()
                clipboardInbox.supersede()
                // A paste waiting for the phone must not see the pasteboard change under it.
                clipboardInbox.performPasteboardWrite { [weak self] in
                    AppPasteboard.current.clearContents()
                    AppPasteboard.current.setString(text, forType: .string)
                    if let html { AppPasteboard.current.setData(Data(html.utf8), forType: .html) }
                    // Automatic clipboard must not send this clip back to the phone.
                    self?.autoClipboard.noteReceived(text: text, changeCount: AppPasteboard.current.changeCount)
                }
                if message.kind == "clipboard.share" {
                    let content = UNMutableNotificationContent()
                    content.title = L10n.text("share.text.copied", fallback: "Text copied")
                    content.body = String(format: L10n.text("share.text.from", fallback: "From %@"), current.peerName)
                    UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: "bridgey.share.text", content: content, trigger: nil))
                }
                diagnostics.record(category: "clipboard", event: html == nil ? "text_received" : "rich_received")
                clipboardHistory.record(.text(text), direction: .received, deviceID: current.remoteDeviceID, deviceName: current.peerName)
                recordClipArrival(hash: AutoClipboardFilter.hash(text), in: current) {
                    activity.record(.clipboardReceived, deviceID: current.remoteDeviceID, deviceName: current.peerName, preview: text,
                                    peers: [ActivityPeer(deviceID: current.remoteDeviceID, deviceName: current.peerName, state: .delivered)],
                                    previews: settings.showActivityPreviews)
                }
                BridgeyLog.line(BridgeyLog.clipboard, LogLines.clipboard(BridgeyLog.policy, event: "received", preview: text))
                current.send(PairingMessage(kind: "clipboard.ack", sessionId: current.id, messageId: messageID))
            case "clipboard.ack":
                guard let group = answerClipMessage(message.messageId, state: .delivered, from: current) else { return }
                if group.kind == .clipOfferSent {
                    clipboardOutbox.startEagerPushes(limit: settings.clipboardEagerLimit, for: current.remoteDeviceID)
                }
                BridgeyLog.line(BridgeyLog.clipboard, LogLines.clipboard(BridgeyLog.policy, event: "acknowledged"))
            case "clipboard.rejected":
                guard let group = answerClipMessage(message.messageId, state: .off, from: current) else { return }
                // No device still wants the offer: stop serving it.
                if group.kind == .clipOfferSent, !group.peers.contains(where: { $0.state == .delivered || $0.state == .pending }) {
                    clipboardOutbox.supersede()
                }
            case "find.start":
                try receiveFindCommand(message, in: current, start: true)
            case "find.stop":
                try receiveFindCommand(message, in: current, start: false)
            case "find.started":
                try receiveFindAcknowledgement(message, in: current, started: true)
            case "find.stopped":
                try receiveFindAcknowledgement(message, in: current, started: false)
            case "battery.update":
                guard featureEnabled(.battery, current: current) else { return }
                guard registry.isActive(current),
                      message.sessionId == current.id,
                      let messageID = message.messageId,
                      current.acceptMessageID(messageID),
                      let nonce = message.nonce,
                      let ciphertext = message.ciphertext,
                      let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: current.pairingKey!),
                      let payload = decodeBatteryStatus(plaintext) else {
                    throw PairingError.invalidMessage
                }
                registry.update(current.remoteDeviceID) { $0.battery = payload }
                publish()
                batteryAlerts.received(level: payload.level, charging: payload.isCharging, deviceID: current.remoteDeviceID, phone: current.peerName)
                BridgeyLog.plugin.debug("battery received level=\(payload.level, privacy: .public) charging=\(payload.isCharging, privacy: .public)")
            case "notifications.post":
                guard featureEnabled(.notifications, current: current) else { return }
                guard registry.isActive(current),
                      message.sessionId == current.id,
                      let messageID = message.messageId,
                      current.acceptMessageID(messageID),
                      let nonce = message.nonce,
                      let ciphertext = message.ciphertext,
                      let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: current.pairingKey!),
                      let presentation = NotificationPresentation.decode(plaintext, negotiated:
                        current.remoteProtocol >= 2 && current.envelopeKey != nil &&
                        registry.state(for: current.remoteDeviceID)?.remoteNotificationRouting == true),
                      let received = try? JSONDecoder().decode(RemoteNotificationPayload.self, from: plaintext),
                      !received.packageName.isEmpty,
                      !received.applicationName.isEmpty,
                      received.callType == nil || normalizedRemoteCallType(received.callType) != nil,
                      (!received.title.isEmpty || !received.text.isEmpty) else {
                    throw PairingError.invalidMessage
                }
                let payload = named(received, from: current.remoteDeviceID)
                // Mute <App> on this Mac: no banner, code card or stream row; the history keeps it, as for a quiet alert.
                let muted = !settings.mutedAlertApps.shows(packageName: payload.packageName, callType: payload.callType)
                let ticket = notificationPresentations.receive(deviceID: current.remoteDeviceID,
                    notificationID: payload.notificationId, sessionID: current.id, presentation: presentation)
                if presentation == .quiet || muted { retractNotificationPresentation(ticket.identifier) }
                if payload.callType == nil, presentation == .alert, !muted {
                    recordActivity(.notificationsShown, in: current, appName: payload.applicationName, packageName: payload.packageName)
                }
                updateRemoteCall(payload, deviceID: current.remoteDeviceID)
                if muted {
                    recordNotificationHistory(payload, deviceID: current.remoteDeviceID)
                    return
                }
                if shouldUseSystemNotification(callType: payload.callType) {
                    deliverNotification(payload, deviceID: current.remoteDeviceID, deviceName: current.peerName, ticket: ticket)
                } else {
                    recordNotificationHistory(payload, deviceID: current.remoteDeviceID)
                }
            case "calls.quiet_state", "calls.quiet_result":
                try receiveCallMedia(message, in: current)
            case "notifications.remove":
                guard featureEnabled(.notifications, current: current),
                      let reference = try receiveNotificationReference(message, in: current) else { return }
                removeRemoteNotification(
                    reference.notificationId,
                    deviceID: current.remoteDeviceID,
                    callEnded: reference.callEnded == true
                )
            case "calls.started", "calls.confirmation_required", "calls.rejected":
                guard message.messageId == callRequestID else { return }
                callTimeoutWorkItem?.cancel()
                callTimeoutWorkItem = nil
                callRequestID = nil
                switch message.kind {
                case "calls.started":
                    setTransientCallStatus("Call started on \(current.peerName)")
                    recordActivity(.callStarted, in: current)
                case "calls.confirmation_required": setTransientCallStatus("Confirm the call from the notification on \(current.peerName)")
                default: setTransientCallStatus("\(current.peerName) rejected the call request")
                }
            case "files.offer":
                if receiveClipboardTransferOffer(message, in: current) { return }
                guard featureEnabled(.files, current: current) else {
                    current.send(PairingMessage(
                        kind: "files.rejected",
                        sessionId: current.id,
                        transferId: message.transferId
                    ))
                    sendFeatureState()
                    return
                }
                guard registry.isActive(current),
                      message.sessionId == current.id,
                      let messageID = message.messageId,
                      current.acceptMessageID(messageID),
                      let nonce = message.nonce,
                      let ciphertext = message.ciphertext,
                      let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: current.pairingKey!),
                      let offer = try? JSONDecoder().decode(FileOfferPayload.self, from: plaintext),
                      UUID(uuidString: offer.transferId) != nil,
                      !offer.name.isEmpty,
                      // Over 10 GiB only between two peers that show files_large_draft1; folder entries are checked
                      // against their manifest below.
                      FileLimits.allows(size: offer.size, large: current.largeFiles),
                      Data(base64Encoded: offer.sha256)?.count == 32 else {
                    throw PairingError.invalidMessage
                }
                // A transfer ID already in use, or another phone's, is not taken over.
                guard incomingFiles[offer.transferId] == nil, outgoingFiles[offer.transferId] == nil,
                      transferDevices[offer.transferId].map({ $0 == current.remoteDeviceID }) ?? true else { throw PairingError.invalidMessage }
                // A file inside a folder coming to this Mac (4.6): the folder session checks it against the manifest.
                if (try? JSONDecoder().decode(FolderFileProbe.self, from: plaintext))?.folderTransferId != nil {
                    // A guest sends single files.
                    if current.guest.isGuest {
                        current.send(PairingMessage(kind: "files.rejected", sessionId: current.id, transferId: offer.transferId))
                        return
                    }
                    if !folderReceiver.fileOffer(plaintext, from: current.remoteDeviceID) {
                        current.send(PairingMessage(kind: "files.cancel", sessionId: current.id, transferId: offer.transferId))
                    }
                    return
                }
                if current.guest.isGuest {
                    admitGuestFile(offer, in: current)
                    return
                }
                takeOfferedFile(offer, in: current)
            case "files.chunk":
                if clipboardInbox.owns(message.transferId) {
                    guard clipboardInbox.isTransfer(message.transferId, from: current.remoteDeviceID),
                          registry.isActive(current), message.sessionId == current.id,
                          let messageID = message.messageId, current.acceptMessageID(messageID),
                          let transferID = message.transferId, let sequence = message.sequence,
                          let nonce = message.nonce, let ciphertext = message.ciphertext, let key = current.pairingKey,
                          let chunk = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { return }
                    clipboardInbox.handleChunk(transferID: transferID, sequence: sequence, data: chunk)
                    return
                }
                if folderReceiver.ownsFile(message.transferId) {
                    guard registry.isActive(current), message.sessionId == current.id,
                          let messageID = message.messageId, current.acceptMessageID(messageID),
                          let transferID = message.transferId, let sequence = message.sequence,
                          let nonce = message.nonce, let ciphertext = message.ciphertext, let key = current.pairingKey else { return }
                    guard let chunk = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { throw PairingError.invalidMessage }
                    _ = folderReceiver.chunk(transferID, sequence: sequence, data: chunk, from: current.remoteDeviceID)
                    return
                }
                if let transferID = message.transferId,
                   incomingFiles[transferID] == nil,
                   cancelledTransferIDs.contains(transferID) { return }
                if let transferID = message.transferId, incomingFiles[transferID] != nil, !transferOwned(transferID, by: current) { return }
                guard registry.isActive(current),
                      message.sessionId == current.id,
                      let messageID = message.messageId,
                      current.acceptMessageID(messageID),
                      let transferID = message.transferId,
                      let sequence = message.sequence,
                      let transfer = incomingFiles[transferID],
                      let nonce = message.nonce,
                      let ciphertext = message.ciphertext,
                      let chunk = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: current.pairingKey!) else {
                    throw PairingError.invalidMessage
                }
                do {
                    try transfer.append(chunk, sequence: sequence)
                } catch {
                    // An invalid chunk (or one before files.resume.ack) takes the partial with it before the session closes.
                    _ = dropIncoming(transferID)
                    throw error
                }
                if let record = transfer.checkpointIfDue() { resumePartials.save(record) }
                if let progress = transfer.progressStatus() {
                    fileTransferStatus = "Receiving \(transfer.displayName): \(progress)"
                    updateFileTransfer(id: transferID, name: transfer.displayName, status: fileTransferStatus!, active: true)
                }
            case "files.complete":
                if clipboardInbox.owns(message.transferId) {
                    guard clipboardInbox.isTransfer(message.transferId, from: current.remoteDeviceID),
                          registry.isActive(current), message.sessionId == current.id,
                          let messageID = message.messageId, current.acceptMessageID(messageID),
                          let nonce = message.nonce, let ciphertext = message.ciphertext, let key = current.pairingKey,
                          let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key),
                          let completion = try? JSONDecoder().decode(ClipboardTransferComplete.self, from: plaintext),
                          completion.transferId == message.transferId else { return }
                    clipboardInbox.handleComplete(transferID: completion.transferId, sha256: completion.sha256)
                    return
                }
                guard registry.isActive(current),
                      message.sessionId == current.id,
                      let messageID = message.messageId,
                      current.acceptMessageID(messageID),
                      let nonce = message.nonce,
                      let ciphertext = message.ciphertext,
                      let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: current.pairingKey!),
                      let completion = try? JSONDecoder().decode(FileCompletePayload.self, from: plaintext) else {
                    throw PairingError.invalidMessage
                }
                if folderReceiver.fileComplete(completion.transferId, sha256: completion.sha256, from: current.remoteDeviceID) { return }
                if incomingFiles[completion.transferId] != nil, !transferOwned(completion.transferId, by: current) { return }
                guard let transfer = incomingFiles.removeValue(forKey: completion.transferId) else {
                    if cancelledTransferIDs.contains(completion.transferId) { return }
                    throw PairingError.invalidMessage
                }
                resumeChecks.removeValue(forKey: completion.transferId)?.cancel()
                // Saved or failed, this partial is never resumed again (finish deletes it when it fails).
                resumePartials.finished(transfer)
                do {
                    let destination = try transfer.finish(expectedHash: completion.sha256)
                    let folder = destination.deletingLastPathComponent().path
                    FinderMetadata.finish([destination], phoneName: current.peerName, tag: settings.tagReceivedFiles)
                    fileTransferStatus = "Saved \(transfer.displayName) to \(folder)"
                    updateFileTransfer(id: completion.transferId, name: transfer.displayName, status: fileTransferStatus!, active: false, localURL: destination)
                    recordFileHistory(completion.transferId, direction: .received, outcome: .completed, name: destination.lastPathComponent,
                                      bytes: transfer.expectedSize, localURL: destination, phoneID: current.remoteDeviceID)
                    fileTransferActive = fileTransfers.values.contains(where: { $0.active })
                    current.send(PairingMessage(
                        kind: "files.complete.ack",
                        sessionId: current.id,
                        transferId: completion.transferId
                    ))
                    recordActivity(.fileReceived, in: current, fileName: transfer.displayName, transferID: completion.transferId)
                    if let requestID = cameraTransfers.removeValue(forKey: completion.transferId) {
                        camera.photoArrived(destination, requestID: requestID, from: current.remoteDeviceID, phoneName: current.peerName)
                    }
                    announceReceived([ReceivedItem(url: destination, isFolder: false)], phoneID: current.remoteDeviceID, revealIfSilent: true)
                    BridgeyLog.line(BridgeyLog.files, LogLines.file(BridgeyLog.policy, event: "received", transfer: completion.transferId, name: transfer.displayName))
                } catch {
                    transfer.cancel()
                    fileTransferStatus = "File verification failed"
                    markFileTransferFinished(id: completion.transferId, status: "File verification failed")
                    recordActivity(.fileFailed, in: current, fileName: transfer.displayName, transferID: completion.transferId)
                    recordFileHistory(completion.transferId, direction: .received, outcome: .failed, name: transfer.displayName,
                                      bytes: transfer.receivedSize, localURL: nil, phoneID: current.remoteDeviceID)
                    throw error
                }
            case "files.accept":
                if clipboardOutbox.owns(message.transferId), let transferID = message.transferId {
                    if clipboardOutbox.serves(transferID, to: current.remoteDeviceID) { clipboardOutbox.handleAccept(transferID) }
                    return
                }
                if folders.receiveFile(kind: message.kind, transferID: message.transferId, sequence: nil, from: current.remoteDeviceID) { return }
                if let transferID = message.transferId,
                   outgoingFiles[transferID] == nil,
                   cancelledTransferIDs.contains(transferID) { return }
                if let transferID = message.transferId, outgoingFiles[transferID] != nil, !transferOwned(transferID, by: current) { return }
                guard registry.isActive(current),
                      message.sessionId == current.id,
                      let transferID = message.transferId,
                      let transfer = outgoingFiles[transferID] else { throw PairingError.invalidMessage }
                guard !transfer.answered else { return }
                transfer.answered = true
                startSendingFile(transfer, transferID: transferID, in: current, from: 0)
            case "files.resume":
                // files_resume_draft1: the phone kept part of this file. Decrypted first: one that does not decrypt
                // closes the session, as any files.* message does.
                guard registry.isActive(current), message.sessionId == current.id,
                      let messageID = message.messageId, current.acceptMessageID(messageID),
                      let nonce = message.nonce, let ciphertext = message.ciphertext, let key = current.pairingKey,
                      let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { throw PairingError.invalidMessage }
                guard let transferID = message.transferId, transferOwned(transferID, by: current),
                      let transfer = outgoingFiles[transferID], !transfer.answered else { return }
                transfer.answered = true
                guard transfer.resumable else {
                    // Never offered resumable: the phone broke the rules, so the file ends here.
                    outgoingFiles.removeValue(forKey: transferID)
                    transfer.cancel()
                    markTransferCancelled(transferID)
                    sendFileCancel(transferID)
                    fileTransferStatus = "File transfer failed"
                    markFileTransferFinished(id: transferID, status: "File transfer failed")
                    finishQueuedFile(transferID)
                    return
                }
                // Its offset when the phone's prefix hash is this file's own, else from byte zero; files.resume.ack says which.
                let (offset, reason) = transfer.resumeAnswer(plaintext)
                sendEncryptedClipboardMessage(kind: "files.resume.ack", payload: FileResume.ackPayload(transferID: transferID, offset: offset, reason: reason),
                                              transferID: transferID, to: current)
                BridgeyLog.files.notice("file resume transfer=\(String(transferID.prefix(8)), privacy: .public) offset=\(offset, privacy: .public) reason=\(reason ?? "none", privacy: .public)")
                startSendingFile(transfer, transferID: transferID, in: current, from: offset)
            case "files.resume.wait":
                // A folder this Mac goes on with: the phone reads its cut-off file again.
                if registry.isActive(current), message.sessionId == current.id, let transferID = message.transferId,
                   folders.checkingPartial(transferID, from: current.remoteDeviceID) { return }
                // The phone is still reading what it kept of this file: the 120-second wait for its answer starts again.
                guard registry.isActive(current), message.sessionId == current.id, let transferID = message.transferId,
                      transferOwned(transferID, by: current), let transfer = outgoingFiles[transferID], transfer.resumable, !transfer.answered else { return }
                updateFileTransfer(id: transferID, name: transfer.displayName, status: fileTransfers[transferID]?.status ?? "Waiting for \(current.peerName)…", active: true)
            case "files.resume.ack":
                guard registry.isActive(current), message.sessionId == current.id,
                      let messageID = message.messageId, current.acceptMessageID(messageID),
                      let nonce = message.nonce, let ciphertext = message.ciphertext, let key = current.pairingKey,
                      let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { throw PairingError.invalidMessage }
                guard let transferID = message.transferId, transferOwned(transferID, by: current), let transfer = incomingFiles[transferID] else { return }
                switch transfer.applyAck(plaintext) {
                case .resume:
                    break
                case let .restart(record):
                    if let record { resumePartials.save(record) }
                    let status = "Receiving \(transfer.displayName): \(transfer.progressStatus(force: true)!)"
                    fileTransferStatus = status
                    updateFileTransfer(id: transferID, name: transfer.displayName, status: status, active: true)
                case .invalid, .failed:
                    failIncomingFile(transferID, in: current)
                }
            case "files.rejected":
                if clipboardOutbox.owns(message.transferId), let transferID = message.transferId {
                    if clipboardOutbox.serves(transferID, to: current.remoteDeviceID) { clipboardOutbox.handleCancel(transferID) }
                    return
                }
                if folders.receiveFile(kind: message.kind, transferID: message.transferId, sequence: nil, from: current.remoteDeviceID) { return }
                guard let transferID = message.transferId, transferOwned(transferID, by: current),
                      let transfer = outgoingFiles.removeValue(forKey: transferID) else { return }
                transfer.cancel()
                markTransferCancelled(transferID)
                waitAgain([transferID])
                markFileTransferFinished(id: transferID, status: "File transfer is turned off on \(current.peerName)")
                fileTransferStatus = "File transfer is turned off on \(current.peerName)"
                stopFileQueue(for: current.remoteDeviceID, status: "File transfer is turned off on \(current.peerName)")
                finishQueuedFile(transferID)
            case "files.complete.ack":
                if clipboardOutbox.owns(message.transferId), let transferID = message.transferId {
                    if clipboardOutbox.serves(transferID, to: current.remoteDeviceID) { clipboardOutbox.handleCompleteAck(transferID) }
                    return
                }
                if folders.receiveFile(kind: message.kind, transferID: message.transferId, sequence: nil, from: current.remoteDeviceID) { return }
                guard let transferID = message.transferId, transferOwned(transferID, by: current),
                      let transfer = outgoingFiles.removeValue(forKey: transferID) else { return }
                let source = outgoingFileSources.removeValue(forKey: transferID)
                recordFileHistory(transferID, direction: .sent, outcome: .completed, name: transfer.displayName, bytes: transfer.offer.size,
                                  localURL: source, phoneID: current.remoteDeviceID)
                refreshPhoneFreeSpace(current.remoteDeviceID)
                fileTransferStatus = "\(transfer.displayName) saved on \(current.peerName)"
                recordActivity(.fileSent, in: current, fileName: transfer.displayName, transferID: transferID)
                updateFileTransfer(id: transferID, name: transfer.displayName, status: fileTransferStatus!, active: false)
                fileTransferActive = fileTransfers.values.contains(where: { $0.active })
                BridgeyLog.files.notice("file sent transfer=\(String(transferID.prefix(8)), privacy: .public)")
                finishQueuedFile(transferID)
            case "files.cancel":
                guard let transferID = message.transferId else { return }
                if clipboardInbox.owns(transferID) || clipboardOutbox.owns(transferID) {
                    if clipboardInbox.isTransfer(transferID, from: current.remoteDeviceID) { clipboardInbox.handleCancel(transferID: transferID) }
                    if clipboardOutbox.serves(transferID, to: current.remoteDeviceID) { clipboardOutbox.handleCancel(transferID) }
                    current.send(PairingMessage(kind: "files.cancel.ack", sessionId: current.id, transferId: transferID))
                    return
                }
                if folders.receiveFile(kind: message.kind, transferID: transferID, sequence: nil, from: current.remoteDeviceID) { return }
                if folderReceiver.fileCancelled(transferID, from: current.remoteDeviceID) { return }
                guard !transferIsForeign(transferID, to: current) else { return }
                if guestOffers[transferID]?.session === current {
                    dropGuestOffer(transferID)
                    markTransferCancelled(transferID)
                    current.send(PairingMessage(kind: "files.cancel.ack", sessionId: current.id, transferId: transferID))
                    return
                }
                if let incoming = incomingFiles[transferID] {
                    recordFileHistory(transferID, direction: .received, outcome: .cancelled, name: incoming.displayName, bytes: incoming.receivedSize,
                                      localURL: nil, phoneID: current.remoteDeviceID)
                } else if let outgoing = outgoingFiles[transferID] {
                    recordFileHistory(transferID, direction: .sent, outcome: .cancelled, name: outgoing.displayName, bytes: 0,
                                      localURL: outgoingFileSources[transferID], phoneID: current.remoteDeviceID)
                }
                // A refusal may carry an encrypted {transferId, code}: busy (files_parallel_draft1) or no room. It ends
                // only this file, like any cancel; the code only words the row. One that does not decrypt is ignored.
                var cancelStatus = "Transfer cancelled by \(current.peerName)"
                if outgoingFiles[transferID] != nil, let nonce = message.nonce, let ciphertext = message.ciphertext,
                   let key = current.pairingKey, let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key),
                   let detail = try? JSONDecoder().decode(FileCancelDetail.self, from: plaintext), detail.transferId == transferID {
                    switch detail.code {
                    case FolderCode.busy: cancelStatus = "Transfer cancelled: \(current.peerName) was busy with other files"
                    case FolderCode.insufficientSpace: cancelStatus = "Not enough free space on \(current.peerName)"
                    case GuestRules.declined:
                        cancelStatus = String(format: L10n.text("guest.declined.there", fallback: "Declined on %@"), current.peerName)
                    case GuestRules.limit:
                        cancelStatus = String(format: L10n.text("guest.limit.there", fallback: "Over the guest limit on %@"), current.peerName)
                    default: break
                    }
                }
                markTransferCancelled(transferID)
                _ = dropIncoming(transferID)
                // Also one that waited for its device, which cancelled it there meanwhile.
                resumePartials.drop(peer: current.remoteDeviceID, transfer: transferID)
                outgoingFiles.removeValue(forKey: transferID)?.cancel()
                autoResume.remove(transferID)
                // Only a row still running: a late cancel must not rewrite a transfer that already ended.
                if fileTransfers[transferID]?.active == true { markFileTransferFinished(id: transferID, status: cancelStatus) }
                fileTransferStatus = cancelStatus
                current.send(PairingMessage(kind: "files.cancel.ack", sessionId: current.id, transferId: transferID))
                BridgeyLog.files.notice("file cancellation received transfer=\(String(transferID.prefix(8)), privacy: .public)")
                finishQueuedFile(transferID)
            case "files.cancel.ack":
                if clipboardInbox.owns(message.transferId) || clipboardOutbox.owns(message.transferId) { return }
                if let transferID = message.transferId, !transferIsForeign(transferID, to: current), fileTransfers[transferID]?.active == true {
                    markFileTransferFinished(id: transferID, status: "Transfer cancelled")
                }
            case "files.chunk.ack":
                if folders.receiveFile(kind: message.kind, transferID: message.transferId, sequence: message.sequence, from: current.remoteDeviceID) { return }
                if let transferID = message.transferId, let sequence = message.sequence {
                    if transferOwned(transferID, by: current) { outgoingFiles[transferID]?.acknowledge(sequence: sequence) }
                    if clipboardOutbox.serves(transferID, to: current.remoteDeviceID) { clipboardOutbox.handleChunkAck(transferID, sequence: sequence) }
                }
            case let kind where BrowseKind.answerKinds.contains(kind):
                try receiveBrowseMessage(message, in: current)
            case let kind where FolderKind.folderKinds.contains(kind) || FolderKind.placesKinds.contains(kind):
                try receiveFolderMessage(message, in: current)
            case let kind where kind.hasPrefix("input."):
                receiveRemoteInput(message, in: current)
            case "agents.state", "codes.read":
                receiveAgentsMirrorMessage(message, in: current)
            case let kind where kind.hasPrefix("codes."):
                receiveCodesMessage(message, in: current)
            case let kind where kind.hasPrefix("actions."):
                receiveActionsMessage(message, in: current)
            case "focus.state":
                receiveFocusState(message, in: current)
            case NotificationAppOffKinds.result:
                receiveNotificationAppOffResult(message, in: current)
            case "camera.status":
                receiveCameraStatus(message, in: current)
            case "updates.status", "updates.start", "updates.result":
                receiveUpdatesMessage(message, in: current)
            case "screen.status":
                receiveScreenStatus(message, in: current)
            case "screen.start":
                receiveScreenStart(message, in: current)
            case "screen.frame", "screen.stats", "screen.stop":
                receiveScreenStream(message, in: current)
            case PhoneControlKinds.geometry, PhoneControlKinds.control:
                // phone_control_draft1: in the phone's stream sequence, only from a phone that shows the key.
                if registry.state(for: current.remoteDeviceID)?.remotePhoneControl == true { receiveScreenStream(message, in: current) }
            case DisplayKinds.request:
                receiveDisplayRequest(message, in: current)
            case let kind where DisplayKinds.fromViewerStream.contains(kind):
                receiveDisplayStream(message, in: current)
            case DisplayKinds.input:
                receiveDisplayInput(message, in: current)
            case let kind where kind.hasPrefix("sms."):
                receiveTextMessage(message, in: current)
            case let kind where kind.hasPrefix("dialer."):
                receiveDialerMessage(message, in: current)
            case let kind where PhonebookKinds.fromPhone.contains(kind):
                receivePhonebookMessage(message, in: current)
            case let kind where kind.hasPrefix("speed."):
                receiveSpeedMessage(message, in: current)
            case "settings.snapshot", "settings.update", "settings.ack", "settings.error":
                try receiveSettingsMessage(message, in: current)
            case "connect.setup", "connect.setup.ack", "connect.addresses":
                receiveConnectMessage(message, in: current)
            default:
                break
            }
        } catch {
            // Only this session closes; a pairing shows why, other phones stay connected.
            if current.failure == nil { current.failure = .invalid }
            current.close()
            diagnostics.record(category: "protocol", event: "message_rejected", outcome: "session_closed")
        }
    }

    private var speedTest: SpeedTest { .shared }

    /// A checked offer: makes room for the file and answers `files.accept`, or refuses it.
    private func takeOfferedFile(_ offer: FileOfferPayload, in current: Session) {
        let phoneID = current.remoteDeviceID
        let access = settings.receiveDirectoryAccess()
        let admission = incomingFileAdmission(
            size: offer.size,
            phoneActive: incomingFiles.keys.filter { transferDevices[$0] == phoneID }.count,
            totalActive: incomingFiles.count,
            freeBytes: FolderReceiveSession.freeBytes(access.url) ?? FolderReceiveSession.freeBytes(access.url.deletingLastPathComponent()),
            reservedBytes: incomingFiles.values.reduce(0) { $0 + max(0, $1.expectedSize - $1.receivedSize) }
        )
        // files_resume_draft1: the phone marked it, both ends show the key on protocol 2, and it is over one block.
        let resumable = offer.resumable?.value == true && FileResume.isResumable(size: offer.size) && current.fileResume
        guard admission == .accept, let transfer = openIncomingFile(offer, from: phoneID, access: access, resumable: resumable) else {
            if admission == .noSpace { fileTransferStatus = "Not enough free space on this Mac" }
            if admission == .busy, let detail = try? JSONEncoder().encode(FileCancelDetail(transferId: offer.transferId, code: FolderCode.busy)) {
                // files_parallel_draft1: past 4 files from this phone (or 8 in all) only this file ends, never
                // the phone's queue as files.rejected would. The code travels encrypted, as Android sends it.
                _ = sendEncryptedClipboardMessage(kind: "files.cancel", payload: detail, transferID: offer.transferId, to: current)
            } else {
                current.send(PairingMessage(kind: "files.rejected", sessionId: current.id, transferId: offer.transferId))
            }
            BridgeyLog.files.notice("file refused transfer=\(String(offer.transferId.prefix(8)), privacy: .public) reason=\(String(describing: admission), privacy: .public)")
            return
        }
        if let requestID = offer.cameraRequestId, camera.matches(requestID, from: phoneID) {
            cameraTransfers[offer.transferId] = requestID
        }
        incomingFiles[offer.transferId] = transfer
        transferDevices[offer.transferId] = current.remoteDeviceID
        if case let .checking(length, _) = transfer.phase {
            // A partial kept from an earlier attempt: read it again before proposing to resume after it.
            let status = String(format: L10n.text("files.resume.checking", fallback: "Checking the part of %@ already received…"), transfer.displayName)
            fileTransferStatus = status
            updateFileTransfer(id: offer.transferId, name: transfer.displayName, status: status, active: true)
            checkKeptPartial(offer.transferId, transfer: transfer, length: length)
            BridgeyLog.line(BridgeyLog.files, LogLines.file(BridgeyLog.policy, event: "checking kept part", transfer: offer.transferId, name: transfer.displayName, extra: "size=\(offer.size) kept=\(length)"))
            return
        }
        fileTransferStatus = "Receiving \(transfer.displayName): \(transfer.progressStatus(force: true)!)"
        updateFileTransfer(id: offer.transferId, name: transfer.displayName, status: fileTransferStatus!, active: true)
        current.send(PairingMessage(
            kind: "files.accept",
            sessionId: current.id,
            transferId: offer.transferId
        ))
        BridgeyLog.line(BridgeyLog.files, LogLines.file(BridgeyLog.policy, event: "accepted", transfer: offer.transferId, name: transfer.displayName, extra: "size=\(offer.size)"))
    }

    /// speed.* (draft files_fast_draft1): checked like other encrypted messages; one that does not decrypt is dropped
    /// and the session stays, as for the other drafts. Outer-only kinds (pings, acknowledgements, cancel) carry the
    /// test ID as transferId.
    private func receiveSpeedMessage(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id, current.fastTransfers else { return }
        var plaintext: Data?
        if let ciphertext = message.ciphertext {
            guard let messageID = message.messageId, current.acceptMessageID(messageID), let nonce = message.nonce,
                  let key = current.pairingKey, let opened = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { return }
            plaintext = opened
        }
        speedTest.receive(kind: message.kind, plaintext: plaintext, testId: message.transferId, sequence: message.sequence,
                          from: current.remoteDeviceID)
    }

    /// A binary frame (draft files_fast_draft1) from an authenticated session. A file chunk goes where the same
    /// chunk as JSON would go, with the larger size limit, and is acknowledged so the phone's window moves; test bytes
    /// go to the speed test. A chunk for a transfer that is not this phone's closes the session, like JSON.
    private func receiveFast(_ payload: FastFramePayload, in current: Session) {
        guard registry.isActive(current) else { return }
        if let phase = current.guest.phase {
            if phase == .over {
                current.dropReason = "guest_ended"
                current.close()
                return
            }
            guard payload.kind != FastFrame.speedKind else { return }
        }
        if payload.kind == FastFrame.speedKind {
            speedTest.receiveData(payload, from: current.remoteDeviceID)
            return
        }
        let transferID = payload.id
        let sequence = payload.sequence
        func acknowledge() {
            current.send(PairingMessage(kind: "files.chunk.ack", sessionId: current.id, transferId: transferID, sequence: sequence))
        }
        if clipboardInbox.owns(transferID) {
            // Only the phone the clipboard transfer is with, as for JSON chunks.
            guard clipboardInbox.isTransfer(transferID, from: current.remoteDeviceID) else { return }
            if clipboardInbox.handleChunk(transferID: transferID, sequence: sequence, data: payload.plaintext,
                                          maximumChunk: FastFrame.maximumPlaintext) {
                acknowledge()
            }
            return
        }
        if folderReceiver.ownsFile(transferID) {
            _ = folderReceiver.chunk(transferID, sequence: sequence, data: payload.plaintext, from: current.remoteDeviceID)
            return
        }
        if incomingFiles[transferID] == nil, cancelledTransferIDs.contains(transferID) { return }
        // Another phone's transfer is ignored, never cancelled: same order as JSON chunks.
        if incomingFiles[transferID] != nil, !transferOwned(transferID, by: current) { return }
        guard let transfer = incomingFiles[transferID],
              (try? transfer.append(payload.plaintext, sequence: sequence, maximumChunk: FastFrame.maximumPlaintext)) != nil else {
            _ = dropIncoming(transferID)
            if current.failure == nil { current.failure = .invalid }
            current.close()
            diagnostics.record(category: "protocol", event: "message_rejected", outcome: "session_closed")
            return
        }
        acknowledge()
        if let record = transfer.checkpointIfDue() { resumePartials.save(record) }
        if let progress = transfer.progressStatus() {
            fileTransferStatus = "Receiving \(transfer.displayName): \(progress)"
            updateFileTransfer(id: transferID, name: transfer.displayName, status: fileTransferStatus!, active: true)
        }
    }

    private func completeIfConfirmed(_ current: Session) {
        guard current.localConfirmed, current.remoteConfirmed, !current.authenticated, !current.ended else { return }
        let id = current.remoteDeviceID
        guard sessionTrust.mayFinish(current) else {
            current.failure = current.showedCode ? .identityChanged : .invalid
            current.dropReason = "not_trusted"
            current.close()
            return
        }
        if disconnectHold.holds(id) {
            // A dial or a tunnel already under way when the person chose Disconnect. A code confirmed here lets it back.
            guard current.token != nil || pairingSession === current else {
                current.dropReason = "held"
                current.close()
                return
            }
            setDisconnectHold(id, false)
        }
        // A guest, new or known, connects on the same network only: never the tailnet, a tunnel or a public address.
        let prompted = current.token != nil
        let guestUntil = prompted ? current.guestLength.map { GuestRules.endsAt(now: trustRegistry.guestClock.now(), length: $0) } : nil
        let knownEnd = prompted ? nil : trustRegistry.guest(id)?.expiresAt
        if let end = guestUntil ?? knownEnd {
            let path = current.connection.currentPath
            guard current.tunnel == nil, GuestRules.sameNetwork(peer: endpointAddress(path?.remoteEndpoint), local: endpointAddress(path?.localEndpoint)) else {
                current.failure = .guestNetwork
                current.dropReason = "guest_other_network"
                current.close()
                return
            }
            current.guest.open(until: end, clock: trustRegistry.guestClock)
        }
        if let key = current.remoteIdentityKey {
            if current.accountProbe {
                // It has proved a waiting device's key, which is all it was for. Tailscale says whose device that is.
                if let path = accountPath(of: current) { account.probed(AccountPeer(id: id, key: key), path) }
                closeWaiting(current, reason: "account_probe")
                return
            }
            // Before the pairing is written down.
            if prompted { account.paired(AccountPeer(id: id, key: key)) }
        }
        let stale: (Session) -> Bool = { sessionLooksStale(supported: $0.heartbeatSupported, lastReceivedAt: $0.lastReceivedAt, tunnel: $0.tunnel != nil) }
        switch registry.authenticate(current, deviceID: id, peerName: current.peerName, isStale: stale,
                                     tier: { self.tier(of: $0) }, hasActiveTransfer: { self.hasActiveTransfer($0) },
                                     remembersLanFirst: { self.lanFirstMemory.remembers($0) }) {
        case .rejected:
            // A live session for this phone wins the duplicate rule; this socket closes quietly.
            BridgeyLog.transport.notice("duplicate session closed peer=\(shortDeviceID(id), privacy: .public) tier=\(self.tier(of: current).token, privacy: .public)")
            diagnostics.record(category: "transport", event: "duplicate_closed", device: id, detail: tier(of: current).token)
            if pairingSession === current {
                pairingSession = nil
                pairingFlow = .idle
            }
            current.ended = true
            current.connectionTimeout?.cancel()
            dialFinished(current)
            current.close()
            publish()
            return
        case let .accepted(replaced):
            // The core resets its back-off for this phone only once a session on the tunnel authenticated.
            if let tunnel = current.tunnel {
                ConnectTiming.mark("app.authenticated", peer: id, detail: tunnel.route)
                _ = connect.command(["c": "authenticated", "tunnel": tunnel.id])
            }
            if let replaced {
                BridgeyLog.transport.notice("duplicate session replaced peer=\(shortDeviceID(id), privacy: .public)")
                // "stale": the old session had gone silent, so the new one won whichever side dialled it; else the tiers.
                diagnostics.record(category: "transport", event: "duplicate_replaced", device: id,
                                   detail: stale(replaced) ? "stale" : "\(tier(of: replaced).token)_to_\(tier(of: current).token)")
                replaced.dropReason = "replaced"
                replaced.connectionTimeout?.cancel()
                replaced.heartbeat?.cancel()
                replaced.close()
                // The registry already gave this phone to the new session, so the old one's close finds nothing to
                // disconnect: its transfers end here, or they would stay active for good. With a LAN first peer the
                // rule never replaces a session with a transfer running, so this is only a safety net there.
                cancelTransfers(for: id)
                replyReceipts.lost(deviceID: id).forEach { BridgeyNotice.post($0) }
            }
        }
        current.authenticated = true
        current.knownBefore = !prompted && !settings.isAgent(id)
        // Fast transfers only on protocol 2: binary frames are bound to the sender's ID like envelope tags.
        if let key = current.pairingKey, current.envelopeKey != nil {
            current.allowBinaryFrames(key: SessionSecurity.fastFrameKey(sessionKey: key), localDeviceID: current.tagSender, remoteDeviceID: current.remoteDeviceID)
        }
        current.connectionTimeout?.cancel()
        dialFinished(current)
        saveTrust(current, guestUntil: guestUntil)
        if prompted {
            // A pairing with a code starts over: nothing a guest had, or had before it became one, carries on.
            guestUsage[id] = nil
            guestsEnding.remove(id)
            if guestUntil != nil {
                dropResumable(id)
                connect.store.forget(id)
                settings.removeDevice(id)
                recordActivity(.guestStarted, in: current)
            }
        }
        // The device's own name is stored; from here on this Mac uses the one given to it in Settings, if any.
        applyLocalName(to: current)
        let source: AddressSource = current.initiatedLocally ? .outbound : .inbound
        let port = current.initiatedLocally ? current.endpoint?.port ?? ReconnectPolicy.listeningPort : ReconnectPolicy.listeningPort
        let attempts = reconnect.schedule.entry(id)?.attempts ?? 0
        reconnect.connected(id, host: current.remoteHost, port: port, source: source)
        if disconnectedTrustedIDs.isEmpty { discoveryWindowStart = nil }
        BridgeyLog.reconnect.notice("connected peer=\(shortDeviceID(id), privacy: .public) via=\(source.rawValue, privacy: .public) address=\(current.remoteHost.map(addressTag) ?? "unknown", privacy: .public) attempts=\(attempts, privacy: .public)")
        diagnostics.record(category: "transport", event: "connected", outcome: source.rawValue, device: id, detail: "after_\(attempts)_attempts")
        var record = healthRecords[id] ?? DeviceHealthRecord()
        record.connectedSince = Date()
        record.route = current.tunnel.map { connectionRoute(forTunnel: $0.route) } ?? connectionRoute(forHost: current.remoteHost)
        record.tunnelRoute = current.tunnel?.route
        record.tunnelRelay = current.tunnel?.relay ?? current.tunnel?.vpn
        record.outbound = current.initiatedLocally
        record.roundTrips = HeartbeatRoundTrips()
        healthRecords[id] = record
        macActions.disconnected(deviceID: id)
        if current.invite != nil { endInvite() }
        if pairingSession === current {
            pairingSession = nil
            // A pairing the user confirmed says so; a reconnect the user started just connects.
            pairingFlow = current.token != nil ? .paired(deviceID: id, peerName: current.peerName) : .idle
        }
        publish()
        diagnostics.record(category: "pairing", event: "connected")
        // Before anything else, the switches included, so the other side never opens up first. Every released version ignores
        // a kind it does not know (docs/protocol-v1.md).
        sendGuestState(to: current)
        startGuestTicker()
        sendFeatureState(to: current)
        publishLocalBattery(force: true)
        scheduleHeartbeat(for: current)
        refreshAutoClipboard()
        BridgeyLog.pairing.notice("verified peer=\(shortDeviceID(id), privacy: .public) name=\(current.peerName, privacy: .private)")
        finishRediscoverIfEveryoneAnswered()
        connectSync()
    }

    /// A dial is over (it connected, lost the duplicate rule or failed): it no longer blocks the
    /// next attempt to its phone.
    private func dialFinished(_ current: Session) {
        guard let dialed = current.dialDeviceID, !current.dialFinished else { return }
        current.dialFinished = true
        if current.lanUpgrade {
            lanUpgradeDialEnded(current, deviceID: dialed)
            return
        }
        reconnect.dialEnded(dialed)
    }

    /// Feature state goes to every connected phone (each gets its own per-device settings).
    private func sendFeatureState() {
        for (_, current) in registry.broadcastTargets({ _, _ in true }) { sendFeatureState(to: current) }
        refreshDevicePresence()
    }

    private func sendFeatureState(to current: Session) {
        guard registry.isActive(current), let key = current.pairingKey else { return }
        if settings.isAgent(current.remoteDeviceID) {
            // A server paired with this Mac: nothing on, except the tunnels that keep the pair reachable.
            var features = Dictionary(uniqueKeysWithValues: BridgeyFeature.allCases.map { ($0.rawValue, false) })
            features[connectFeatureKey] = connectAdvertised
            if account.advertised != nil { features[accountFeatureKey] = accountShown(to: current) }
            if let payload = try? JSONEncoder().encode(FeatureStatePayload(version: 1, features: features)),
               let sealed = try? encrypt(payload, key: key) {
                current.send(PairingMessage(kind: "features.update", sessionId: current.id, messageId: UUID().uuidString.lowercased(),
                                            nonce: sealed.nonce, ciphertext: sealed.ciphertext))
            }
            return
        }
        if let phase = current.guest.phase {
            // The guest list, whole: files and links read off once the time is up.
            var features = Dictionary(uniqueKeysWithValues: BridgeyFeature.allCases.map { ($0.rawValue, false) })
            for key in GuestRules.shown { features[key] = phase == .open || key == guestFeatureKey }
            if let payload = try? JSONEncoder().encode(FeatureStatePayload(version: 1, features: features)) {
                sendEncryptedClipboardMessage(kind: "features.update", payload: payload, transferID: nil, to: current)
            }
            return
        }
        var features = Dictionary(uniqueKeysWithValues: BridgeyFeature.allCases.map {
            ($0.rawValue, settings.isEnabled($0, for: current.remoteDeviceID))
        })
        // Draft, edition only: this Mac understands guest.* messages (Guests.swift). A capability, on protocol 2 only.
        features[guestFeatureKey] = current.envelopeKey != nil
        features[clipboardFilesFeatureKey] = clipboardOffersEnabledLocally(current)
        // Draft, edition only: this Mac sends folders (receiving them comes with phone to Mac). It serves no
        // places, so places_draft1 is false.
        features[foldersFeatureKey] = settings.isEnabled(.files, for: current.remoteDeviceID)
        features[placesFeatureKey] = false
        // Files 2.0 browse (draft): this Mac receives folders from the phone; it browses but serves nothing.
        features[foldersReceiveFeatureKey] = settings.isEnabled(.files, for: current.remoteDeviceID)
        features[filesBrowseFeatureKey] = false
        // Draft, edition only: this Mac reads codes from SMS and can advertise for the phone's companion link.
        features[smsCodesFeatureKey] = settings.isEnabled(.notifications, for: current.remoteDeviceID)
        // Draft, edition only: this Mac reads codes in mail previews from this phone (always on this Mac).
        features[emailCodesFeatureKey] = settings.isEnabled(.notifications, for: current.remoteDeviceID)
            && settings.codesEnabled && settings.codesEmail
        // Draft, edition only: this Mac understands links "open" (Open on Mac from the phone).
        features[linksOpenFeatureKey] = settings.isEnabled(.links, for: current.remoteDeviceID)
        // Draft, edition only: focus.state, while either Focus direction is on.
        features[focusSyncFeatureKey] = focusSync.advertised
        features[devicePresenceFeatureKey] = settings.shareActivityStatus && current.remoteProtocol >= 2 && current.envelopeKey != nil
        features["share_receive_draft1"] = settings.isEnabled(.clipboard, for: current.remoteDeviceID)
        features[notificationRoutingFeatureKey] = true
        // Draft, edition only: this Mac can ask for photos; they arrive as files.
        features[cameraFeatureKey] = settings.isEnabled(.files, for: current.remoteDeviceID)
        // Draft, edition only: Update all. Always on; whether phones may start this Mac's update is in updates.status.
        features[updatesFeatureKey] = true
        // Draft, edition only: invites any device can join, and Update all passed on once. A capability, so always on.
        features[meshFeatureKey] = true
        // Draft, edition only: this Mac shows phone screens (Show phone screens, off by default).
        features[screenFeatureKey] = phoneScreen.enabled
        // Draft, edition only: this Mac can control a phone inside its screen stream, while it shows phone screens.
        features[phoneControlFeatureKey] = phoneScreen.enabled
        // Draft, edition only: this Mac's screen on that phone, only while the phone has a screen grant here.
        features[screenControlFeatureKey] = macScreen.advertised(to: current.remoteDeviceID)
        // Draft, edition only: the Copy and Paste keys of remote control, exactly while remote control is on for it.
        features[remoteEditFeatureKey] = settings.isEnabled(.remoteInput, for: current.remoteDeviceID)
        // Draft, edition only: media controls in every direction, while Media is on for it, protocol 2 only.
        features[mediaPeersFeatureKey] = settings.isEnabled(.media, for: current.remoteDeviceID) && current.envelopeKey != nil
        // Draft, edition only: Text messages, while its switch is on here (off by default).
        features[smsFeatureKey] = settings.smsEnabled
        // Draft, edition only: the Calls window, while it is on and allowed for this phone, protocol 2 only.
        features[dialerFeatureKey] = callsAdvertised(to: current)
        // Draft, edition only: contacts and call history kept here, each while it is on and allowed for this phone.
        for book in PhonebookBook.allCases { features[book.feature.rawValue] = phonebookAdvertised(to: current, book) }
        // Draft, edition only: settings sync, while the global and this phone's switches are on.
        features[settingsSyncFeatureKey] = settingsSync.advertised(for: current.remoteDeviceID) && !isGuest(current.remoteDeviceID)
        // Draft, edition only: Connect anywhere, while its switch is on and the core runs.
        features[connectFeatureKey] = connectAdvertised
        // Draft, edition only: binary chunk frames and a byte window (FastTransfer.swift). A capability, so always on.
        features[filesFastFeatureKey] = FastTransferSettings.enabled
        // Draft, edition only: resuming interrupted files (FileResume.swift). A capability, on protocol 2 sessions only.
        features[FileResume.featureKey] = current.envelopeKey != nil
        // Draft, edition only: single files up to 256 GiB (FileLimits.swift). A capability, on protocol 2 sessions only.
        features[FileLimits.largeFeatureKey] = current.envelopeKey != nil
        // Draft, edition only: up to 4 single files at once (FileSendQueue.swift). A capability, so on unless turned off for a test.
        features[ParallelFiles.featureKey] = ParallelFiles.enabled
        // Mac only: this device applies Let Bridgey handle copy and paste, so other Macs sync it here. Phones never send it.
        features[handoffTakeoverFeatureKey] = true
        // Draft, edition only: LAN first (LanFirst.swift). Capabilities, so always on; draft2 says this Mac remembers
        // the phones that advertise it, so the rule holds with them before their features.update arrives.
        features[lanFirstFeatureKey] = true
        features[lanFirstDraft2FeatureKey] = true
        // Draft, edition only: agent devices. A capability, so always on: this Mac finds codes and shows the phone's agents.
        features[agentsMirrorFeatureKey] = true
        // Draft, edition only: on a list, joining one or waiting for a check. Never to a server.
        if account.advertised != nil { features[accountFeatureKey] = accountShown(to: current) }
        guard let payload = try? JSONEncoder().encode(FeatureStatePayload(version: 1, features: features)),
              let encrypted = try? encrypt(payload, key: key) else { return }
        current.send(PairingMessage(
            kind: "features.update",
            sessionId: current.id,
            messageId: UUID().uuidString.lowercased(),
            nonce: encrypted.nonce,
            ciphertext: encrypted.ciphertext
        ))
    }

    /// One phone disconnected: only its file transfers stop, and its queue is interrupted (retryable).
    /// Its folders stop where they are and resume when it reconnects.
    private func cancelTransfers(for id: String) {
        // First, while their transfers still count as running.
        waitAgain(waitingSends.transfers(to: id))
        folders.phoneDisconnected(id)
        folderReceiver.phoneDisconnected(id)
        forgetPhoneFreeSpace(id)
        receivedNotifier.forget(id)
        phoneFilesController.phoneDisconnected(id)
        let ids = Set(transferDevices.filter { $0.value == id && !folders.owns($0.key) }.keys)
        let hadActiveTransfers = fileTransfers.values.contains(where: { $0.active && ids.contains($0.id) })
        // Single files to this phone that the disconnect interrupts, oldest first: sent again when it reconnects
        // with files_resume_draft1, unless Resume interrupted files automatically is off.
        var interrupted: [String] = []
        if var queue = fileSendQueues.removeValue(forKey: id) {
            queue.removeAll().filter { !folders.owns($0) }.forEach {
                filePreparationCancellations.removeValue(forKey: $0)?.cancel()
                markFileTransferFinished(id: $0, status: "Transfer interrupted; reconnect to retry")
                interrupted.append($0)
            }
        }
        for transferID in ids {
            // A resumable partial survives, synced and recorded; anything else goes as before.
            keepIncoming(transferID)
            if let outgoing = outgoingFiles.removeValue(forKey: transferID) {
                outgoing.cancel()
                interrupted.append(transferID)
            }
        }
        if fileResumePhones.remove(id) != nil {
            let files = interrupted.filter { outgoingFileSources[$0] != nil }.map { ($0, fileTransfers[$0]?.startedAt ?? Date()) }
            autoResume.interrupted(files.map { (id: $0.0, startedAt: $0.1) }, phone: id, at: Date())
        }
        interrupted.forEach { recordUnfinishedSend($0, phoneID: id) }
        let affected = fileTransfers.filter { ids.contains($0.key) }
        fileTransfers = fileTransfers.filter { !ids.contains($0.key) }.merging(recoverInterruptedTransfers(affected)) { $1 }
        pruneTransferHistory()
        fileTransferActive = fileTransfers.values.contains(where: { $0.active })
        if hadActiveTransfers {
            fileTransferStatus = "File transfer interrupted"
            diagnostics.record(category: "transfer", event: "interrupted", outcome: "retry_available")
        }
    }

    private func markTransferCancelled(_ transferID: String) {
        cancelledTransferIDs.insert(transferID)
        if cancelledTransferIDs.count > 64, let first = cancelledTransferIDs.first {
            cancelledTransferIDs.remove(first)
        }
    }

    private func updateFileTransfer(id: String, name: String, status: String, active: Bool, localURL: URL? = nil) {
        let previous = fileTransfers[id]
        let incoming = incomingFiles[id], outgoing = outgoingFiles[id]
        let bytesDone = incoming?.receivedSize ?? outgoing?.progressBytes ?? previous?.bytesDone
        var row = FileTransferRow(
            id: id,
            name: name,
            status: status,
            active: active,
            startedAt: previous?.startedAt ?? Date(),
            retryable: !active && outgoingFileSources[id] != nil,
            localURL: localURL ?? previous?.localURL ?? outgoingFileSources[id],
            deviceID: transferDevices[id] ?? previous?.deviceID,
            incoming: incoming != nil || previous?.incoming == true,
            bytesDone: bytesDone,
            bytesTotal: incoming?.expectedSize ?? (outgoing?.progressBytes != nil ? outgoing?.offer.size : nil) ?? previous?.bytesTotal
        )
        row.markMoving(previous: previous, bytes: bytesDone)
        fileTransfers[id] = row
        pruneTransferHistory()
        fileTransferActive = fileTransfers.values.contains(where: { $0.active })
        if active { armTransferStallTimer() }
    }

    private func armTransferStallTimer() {
        guard transferStallTimer == nil else { return }
        transferStallTimer = Timer.scheduledTimer(withTimeInterval: TransferStall.sweepInterval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.failStalledTransfers(now: Date())
                if !self.fileTransfers.values.contains(where: { $0.active && $0.folder == nil }) {
                    self.transferStallTimer?.invalidate()
                    self.transferStallTimer = nil
                }
            }
        }
    }

    /// Safety net: an accepted single-file transfer (either direction) with no progress for `TransferStall.timeout`
    /// is failed, the other end is told to stop, and the row says why with Retry where this Mac still has the file.
    func failStalledTransfers(now: Date) {
        let tracked = Set(incomingFiles.keys).union(outgoingFiles.keys)
        let candidates = fileTransfers.values.filter { tracked.contains($0.id) }
        let stalledIDs = TransferStall.stalledIDs(Array(candidates), now: now)
        for transferID in stalledIDs {
            let phoneID = transferDevices[transferID] ?? ""
            if let incoming = incomingFiles[transferID] {
                recordFileHistory(transferID, direction: .received, outcome: .failed, name: incoming.displayName, bytes: incoming.receivedSize,
                                  localURL: nil, phoneID: phoneID)
                // A timeout, not a cancel: a resumable partial stays for a later attempt (the phone is still told to stop).
                if incoming.resumable { keepIncoming(transferID) } else { _ = dropIncoming(transferID) }
            }
            if let outgoing = outgoingFiles.removeValue(forKey: transferID) {
                outgoing.cancel()
                recordFileHistory(transferID, direction: .sent, outcome: .failed, name: outgoing.displayName, bytes: 0,
                                  localURL: outgoingFileSources[transferID], phoneID: phoneID)
            }
            markTransferCancelled(transferID)
            sendFileCancel(transferID)
            cameraTransfers.removeValue(forKey: transferID)
            markFileTransferFinished(id: transferID, status: TransferStall.message)
            fileTransferStatus = TransferStall.message
            diagnostics.record(category: "transfer", event: "stalled", outcome: "failed")
            BridgeyLog.files.notice("file stalled transfer=\(String(transferID.prefix(8)), privacy: .public)")
            finishQueuedFile(transferID)
        }
    }

    /// The History window's record of one finished file (Files 2.0).
    private func recordFileHistory(_ id: String, direction: TransferHistoryEntry.Direction, outcome: TransferHistoryEntry.Outcome, name: String,
                                   bytes: Int64, localURL: URL?, phoneID: String) {
        transferHistory.record(withAverageSpeed(TransferHistoryEntry(
            id: id, date: Date(), direction: direction, deviceID: phoneID, deviceName: phoneName(phoneID), name: name,
            bytes: bytes, outcome: outcome, localPath: localURL?.path
        )))
    }

    /// A completed entry keeps its average speed, from when its row first moved bytes (the Transfers window's "fastest").
    private func withAverageSpeed(_ entry: TransferHistoryEntry) -> TransferHistoryEntry {
        guard entry.outcome == .completed, let row = fileTransfers[entry.id], let since = row.movingSince else { return entry }
        var timed = entry
        timed.bytesPerSecond = TransferSpeed.average(bytes: entry.bytes - row.movingSinceBytes, since: since, now: Date())
        return timed
    }

    /// The Transfers window's route chip for a connected device: its session's tier, and a tunnel's own route.
    func transferRouteChip(for deviceID: String) -> TransferRouteChip? {
        guard let current = registry.session(for: deviceID) else { return nil }
        let host = tierHost(current.connection)
        return makeTransferRouteChip(tier: tier(of: current), socketRoute: connectionRoute(forHost: host),
                                     tunnelRoute: current.tunnel?.route, relay: current.tunnel?.relay ?? current.tunnel?.vpn)
    }

    /// The device chips' route: how a connected device is reached now, relay and private network included.
    func deviceRoute(for deviceID: String) -> TransferRouteChip? { transferRouteChip(for: deviceID) }

    /// Remove from History on a row this session still holds (a failed file, a finished folder).
    func removeFinishedTransfer(id transferID: String) {
        guard let row = fileTransfers[transferID], !row.active else { return }
        fileTransfers.removeValue(forKey: transferID)
        if row.folder == nil {
            outgoingFileSources.removeValue(forKey: transferID)
            transferDevices.removeValue(forKey: transferID)
        }
    }

    private func markFileTransferFinished(id: String, status: String) {
        guard let transfer = fileTransfers[id] else { return }
        fileTransfers[id] = FileTransferRow(
            id: transfer.id,
            name: transfer.name,
            status: status,
            active: false,
            startedAt: transfer.startedAt,
            retryable: outgoingFileSources[id] != nil,
            localURL: transfer.localURL,
            deviceID: transfer.deviceID ?? transferDevices[id],
            incoming: transfer.incoming,
            bytesDone: transfer.bytesDone,
            bytesTotal: transfer.bytesTotal
        )
        pruneTransferHistory()
        fileTransferActive = fileTransfers.values.contains(where: { $0.active })
    }

    private func pruneTransferHistory() {
        let active = fileTransfers.values.filter { $0.active }
        let history = fileTransfers.values.filter { !$0.active }
            .sorted { $0.startedAt > $1.startedAt }
            .prefix(maximumTransferHistory)
        fileTransfers = Dictionary(uniqueKeysWithValues: (active + Array(history)).map { ($0.id, $0) })
    }

    /// Only pairing frames reach `receive` before authentication; after it, frames must belong to this session and, on
    /// protocol 2, carry a valid envelope tag from the phone. An authenticated session takes no pairing frame but a
    /// tagged pairing.cancel, and a tagged cancel before authentication must verify once this end has the key.
    private func admitFrame(_ message: PairingMessage, in current: Session) -> Bool {
        let authenticated = registry.isActive(current)
        let reason: String
        if SessionSecurity.allowedBeforeAuthentication(message.kind) {
            let tagValid = message.kind == "pairing.cancel" && current.envelopeKey.map {
                SessionSecurity.tagMatches(envelopeKey: $0, senderDeviceID: current.remoteDeviceID, message: message)
            } == true
            if PairingRules.admitsPairingFrame(kind: message.kind, authenticated: authenticated, hasEnvelopeKey: current.envelopeKey != nil,
                                               tagged: message.tag != nil, tagValid: tagValid) {
                return true
            }
            reason = authenticated ? "pairing_after_authentication" : "bad_tag"
        } else if !authenticated || message.sessionId != current.id {
            reason = "unauthenticated"
        } else if let key = current.envelopeKey,
                  !SessionSecurity.tagMatches(envelopeKey: key, senderDeviceID: current.remoteDeviceID, message: message) {
            reason = "bad_tag"
        } else {
            return true
        }
        if current.droppedFrames == 0 {
            BridgeyLog.transport.error("frame dropped kind=\(String(message.kind.prefix(32)), privacy: .public) reason=\(reason, privacy: .public)")
            diagnostics.record(category: "protocol", event: "frame_dropped", outcome: reason)
        }
        current.droppedFrames += 1
        return false
    }

    /// Session key in place: protocol 2 on both ends also turns on envelope tags.
    private func applyPairingMaterial(_ material: (code: String, key: Data), to current: Session) {
        current.code = material.code
        current.pairingKey = material.key
        if current.remoteProtocol >= SessionSecurity.protocolVersion {
            current.envelopeKey = SessionSecurity.envelopeKey(sessionKey: material.key)
        }
    }

    private func authenticateOrPrompt(_ current: Session) {
        if current.invite != nil {
            // The one first pairing an invite allows: committed on either side, protocol 2, a device not trusted yet.
            guard TunnelRules.inviteAllowed(trusted: trustedIdentityKey(current.remoteDeviceID) != nil,
                                            committed: current.committed || current.remoteCommitment != nil,
                                            protocolVersion: current.envelopeKey == nil ? 1 : current.remoteProtocol) else {
                current.failure = .invalid
                current.dropReason = "tunnel_refused"
                current.close()
                return
            }
        } else if current.tunnel != nil {
            // A tunnel never prompts and never runs without envelope tags: it is a reconnect of a paired phone.
            // Guests work on the same network only.
            let trusted = trustedIdentityKey(current.remoteDeviceID) != nil && !isGuest(current.remoteDeviceID)
            guard TunnelRules.sessionAllowed(trusted: trusted, autoConfirms: PairingRules.autoConfirms(trusted: trusted, current.position),
                                             tagged: current.envelopeKey != nil) else {
                BridgeyLog.transport.notice("connect tunnel session refused peer=\(shortDeviceID(current.remoteDeviceID), privacy: .public)")
                current.dropReason = "tunnel_refused"
                current.close()
                return
            }
        }
        // A phone that once spoke protocol 2 keeps it: a session without envelope tags is a downgrade.
        if current.envelopeKey == nil && protocolPins.pinned(current.remoteDeviceID) >= SessionSecurity.protocolVersion {
            BridgeyLog.pairing.error("protocol downgrade refused")
            current.failure = .invalid
            current.dropReason = "protocol_downgrade"
            current.close()
            return
        }
        // Only a plain reconnect skips the prompt. A committed pairing from a trusted ID (the other end forgot this Mac)
        // prompts on both ends; pairing.confirm still has to match the pinned identity key.
        if PairingRules.autoConfirms(trusted: trustedIdentityKey(current.remoteDeviceID) != nil, current.position) {
            confirm(current)
            return
        }
        // A first pairing needs the dialler's commitment (protocol 2 on both ends); without it the code proves nothing.
        guard PairingRules.mayPromptUntrusted(current.position) else {
            BridgeyLog.pairing.error("pairing without a key commitment refused")
            current.failure = .invalid
            current.dropReason = current.initiatedLocally ? "wrong_device" : "pairing_needs_protocol_2"
            current.sendThenClose(PairingMessage(kind: "pairing.cancel", sessionId: current.id, reason: PairingCancelReason.notTrusted.rawValue))
            return
        }
        // The busy check, taking the prompt and publishing it happen in this one main-actor step, so two pairings
        // can never both reach the screen. A pairing this Mac started keeps the prompt even before its code is ready,
        // and so does one waiting for Allow pairing on the other device. Other phones were rate limited at the offer.
        let ownPairing = pairingSession.map { $0 !== current && !$0.ended && ($0.code != nil || $0.initiatedLocally) } ?? false
        let waitingForAllow = allowWait != nil && pairingSession !== current
        if ownPairing || waitingForAllow {
            BridgeyLog.pairing.notice("rejected: another pairing is waiting for confirmation")
            current.sendThenClose(PairingMessage(kind: "pairing.cancel", sessionId: current.id, reason: PairingCancelReason.busy.rawValue))
            return
        }
        pairingSession = current
        if !current.initiatedLocally {
            lastPairingPeer = PairingPeer(dialled: false, host: nil, port: nil, peerName: current.peerName, deviceID: current.remoteDeviceID)
        }
        // The code shows: a parked pairing does not come back after this.
        parkedPairing = nil
        if current.accountLook { account.lookAnswered(current.remoteHost) }
        current.token = UUID().uuidString.lowercased()
        current.promptedAt = systemUptimeClock()
        publishPrompt(current)
    }

    /// The code prompt for the pairing on screen, with who has confirmed so far.
    private func publishPrompt(_ current: Session) {
        guard pairingSession === current, let token = current.token, let code = current.code, !current.authenticated else { return }
        let prompt = PairingPrompt(peerName: current.peerName, code: code, token: token,
                                   localConfirmed: current.localConfirmed, remoteConfirmed: current.remoteConfirmed,
                                   invitedPlatform: current.remotePlatform)
        guard pairingFlow != .verification(prompt) else { return }
        pairingFlow = .verification(prompt)
        publish()
    }

    /// Refuses an offer before answering it: the other device learns why, nothing is charged, and an unarmed refusal
    /// shows "<name> wants to pair" here.
    /// `showRequest` false: a crossed pairing this Mac's own dial wins, so no "wants to pair" card.
    private func refuseOffer(_ current: Session, reason: PairingCancelReason, showRequest: Bool = true) {
        BridgeyLog.pairing.notice("offer refused reason=\(reason.rawValue, privacy: .public)")
        diagnostics.record(category: "pairing", event: "inbound_refused", outcome: reason.rawValue)
        current.dropReason = "pairing_refused"
        current.sendThenClose(PairingMessage(kind: "pairing.cancel", sessionId: current.id, reason: reason.rawValue))
        let request = PairingRequest(deviceID: current.remoteDeviceID, peerName: current.peerName, oldVersion: reason == .needsProtocol2)
        switch reason {
        case .notArmed:
            if showRequest { showPairingRequest(request) }
        case .needsProtocol2:
            // Armed and free: the user is pairing from the phone right now, so say why it cannot work here.
            if arming.isArmed && pairingSession == nil && allowWait == nil {
                lastPairingPeer = PairingPeer(dialled: false, host: nil, port: nil, peerName: current.peerName, deviceID: current.remoteDeviceID)
                failPairing(.oldVersion, peerName: current.peerName)
            } else if !arming.isArmed {
                showPairingRequest(request)
            }
        default:
            break
        }
    }

    /// Why the user's pairing ended when nothing said why: a committed offer that got no answer at all (an older
    /// Bridgey closes on it), or a lost connection.
    private func endedWithoutReason(_ current: Session) -> PairingFailure {
        current.initiatedLocally && current.committed && current.socketReady && current.pairingKey == nil ? .noAnswer : .connectionLost
    }

    private func authTranscript(_ current: Session) -> Data {
        let fields = current.initiatedLocally
            ? [deviceID, current.remoteDeviceID, current.localEphemeralKey, current.remoteEphemeralKey]
            : [current.remoteDeviceID, deviceID, current.remoteEphemeralKey, current.localEphemeralKey]
        // A tunnel binds the signatures to its QUIC connection (bridgey-auth-v2, docs/protocol.md).
        if let exporter = current.tunnel?.exporter {
            let transcript = ConnectCrypto.transcriptV2(sessionID: current.id, initiator: fields[0], responder: fields[1],
                                                        initiatorKey: fields[2], responderKey: fields[3], exporter: exporter)
            guard let invite = current.invite else { return transcript }
            // An invite binds its link and both kinds of device too.
            let own = MeshInvites.ownPlatform, theirs = current.remotePlatform ?? ""
            return MeshInvites.transcript(tunnel: transcript, hash: invite.hash, initiator: current.initiatedLocally ? own : theirs,
                                          responder: current.initiatedLocally ? theirs : own)
        }
        return Data((["bridgey-auth-v1", current.id] + fields).joined(separator: "\0").utf8)
    }

    private func trustedIdentityKey(_ deviceID: String) -> String? {
        trustRegistry.identityKey(for: deviceID)
    }

    // MARK: - Reconnect

    /// Discovery changed: the engine remembers trusted phones' addresses and tries new arrivals.
    func connectTrustedPeerIfNeeded(_ peers: [DiscoveredPeer]) {
        lastPeers = peers
        publishHealth()
        reconnect.discoveryChanged(peers)
        scheduleLanUpgradeCheck()
    }

    /// At launch every trusted phone that is not connected is tried straight away at its last
    /// known addresses, and wake and network changes start being watched.
    // MARK: Pairing over the tailnet (TailnetDiscovery.swift)

    /// Reads the tailnet now and every minute while the app runs; quiet when Tailscale is not installed or not running.
    func startTailnetDiscovery() {
        guard tailnetRefresh == nil else { return }
        tailnetRefresh = Task { [weak self] in
            while !Task.isCancelled {
                await self?.refreshTailnet()
                try? await Task.sleep(nanoseconds: 60_000_000_000)
            }
        }
    }

    func refreshTailnet() async {
        let installation = TailscaleInstallation.detect()
        tailscaleSetup.hasApplication = installation.application != nil
        tailscaleSetup.hasCommandLine = installation.executable != nil
        tailscaleSetup.refreshing = true
        let snapshot = await tailscaleRefreshGate.read { await TailnetProbe.scan(installation: installation) }
        tailscaleSetup.state = snapshot.state
        tailscaleSetup.refreshing = false
        let known = Set(trustedDeviceIDs.flatMap { id in reconnect.addressBook.addresses(for: id).map(\.host) })
        tailnetPeers = TailnetStatus.discovered(snapshot.peers, answering: snapshot.answering, known: known,
                                               port: Int(BonjourDiscovery.defaultPort))
        account.tailnetSeen(snapshot.peers.filter { peer in
            peer.online && peer.address.map(snapshot.answering.contains) == true && peer.ips.allSatisfy { !known.contains($0) }
        })
    }

    /// A user action: the official app owns login/VPN consent; Bridgey never changes its preferences.
    func openTailscaleSetup() {
        let installation = TailscaleInstallation.detect()
        if let application = installation.application {
            waitingForTailscaleReturn = true
            NSWorkspace.shared.openApplication(at: application, configuration: NSWorkspace.OpenConfiguration()) { [weak self] _, error in
                guard error != nil else { return }
                Task { @MainActor [weak self] in
                    self?.waitingForTailscaleReturn = false
                    self?.tailscaleSetup.state = .unavailable
                }
            }
        } else {
            let link = installation.executable == nil ? "https://tailscale.com/download/mac" : "https://tailscale.com/kb/1080/cli"
            if let url = URL(string: link) { NSWorkspace.shared.open(url) }
        }
    }

    /// Settings > Devices > Trust as my device: a device paired over the tailnet gets this Mac's switches like any other.
    /// A device whose own map says it is a server is restricted again at its next features.update.
    /// Paired by an invite: Turn on the usual features, or with `chooseEach` every switch for it starts off. Never for a
    /// server.
    func trustAsMyDevice(_ deviceID: String, chooseEach: Bool = false) {
        guard settings.invitedDevices[deviceID] != "cli" else { return }
        if chooseEach {
            for feature in BridgeyFeature.allCases { settings.setForDevice(deviceID, feature: feature, enabled: false) }
        }
        settings.unmarkAgent(deviceID)
        objectWillChange.send()
        if let current = registry.session(for: deviceID) {
            current.dropReason = "trusted_as_device"
            current.close()
        }
    }

    /// Pair by a tailnet name or address typed in Settings: the name is looked up in the tailnet, then the address is
    /// dialled as a tap on the nearby list would (Allow pairing on the other side, the code on both).
    func pairTailnet(_ target: String) {
        let typed = target.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !typed.isEmpty else { return }
        Task { [weak self] in
            guard let self else { return }
            let installation = TailscaleInstallation.detect()
            guard let target = await TailnetPairing.resolve(typed, peers: {
                await Task.detached(priority: .userInitiated) { TailnetProbe.snapshot(installation: installation).peers }.value
            }) else {
                BridgeyLog.pairing.notice("tailnet pair refused: not a tailnet address")
                return
            }
            self.pair(host: target.host, port: target.port, peerName: String(target.name.prefix(64)))
        }
    }

    private func startReconnecting() {
        reconnect.isTrusted = { [weak self] in self?.trustedDeviceIDs.contains($0) == true && self?.disconnectHold.holds($0) == false }
        reconnect.isConnected = { [weak self] in self?.registry.session(for: $0) != nil }
        reconnect.dial = { [weak self] id, address in
            // TestInstance "drop-lan": the LAN is gone, so LAN dials end at once (Connect anywhere still runs).
            guard let self, !self.testLanBlocked, let port = NWEndpoint.Port(rawValue: UInt16(clamping: address.port)) else {
                self?.reconnect.dialEnded(id)
                return
            }
            self.dial(host: address.host, port: port, peerName: self.trustedName(id), deviceID: id)
        }
        reconnect.onEvent = { [weak self] event in self?.recordReconnect(event) }
        reconnect.onChange = { [weak self] in self?.publishReconnectStates() }
        reconnect.addressBook.retain(trustedDeviceIDs)
        let ids = disconnectedTrustedIDs
        for id in ids { reconnect.disconnected(id, seenNow: false) }
        reconnect.resetAll(ids)
        discoveryWindowStart = ids.isEmpty ? nil : clock.now
        // Discovery has only just started; the first periodic restart is five minutes away.
        lastDiscoveryRestart = clock.now
        linkMonitor.onEvent = { [weak self] reason in self?.linkEvent(reason) }
        linkMonitor.start()
        armDiscoveryRestartTimer()
    }

    private var disconnectedTrustedIDs: [String] {
        trustedDeviceIDs.filter { registry.session(for: $0) == nil && !disconnectHold.holds($0) }.sorted()
    }

    /// Disconnected trusted devices that are not away: the ones periodic discovery restarts are
    /// for. A device gone for hours (an old identity, a phone left at home) does not keep
    /// restarting discovery, which drops and re-finds every nearby device each time.
    private var recentlyDroppedTrustedIDs: [String] {
        disconnectedTrustedIDs.filter { !reconnect.isAway($0) }
    }

    /// Rename on this Mac only: nothing is sent, and an empty name goes back to the device's own.
    func renameDevice(_ id: String, to name: String) {
        settings.setLocalDeviceName(name, for: id)
        if let current = registry.session(for: id) {
            current.peerName = trustRegistry.devices.first { $0.id == id }?.name ?? current.peerName
            registry.rename(id, to: current.peerName)
            applyLocalName(to: current)
        }
        publish()
    }

    private func applyLocalName(to current: Session) {
        guard let name = settings.localDeviceNames[current.remoteDeviceID] else { return }
        current.peerName = name
        registry.rename(current.remoteDeviceID, to: name)
    }

    private func trustedName(_ id: String) -> String {
        settings.localDeviceNames[id]
            ?? lastPeers.first { $0.deviceIDHint == id }?.deviceNameHint
            ?? trustRegistry.devices.first { $0.id == id }?.name
            ?? "Bridgey device"
    }

    private func recordReconnect(_ event: ReconnectEvent) {
        switch event {
        case let .dial(id, address, attempt, reason):
            healthRecords[id, default: DeviceHealthRecord()].reconnects.increment(now: Date())
            publishHealth()
            let tag = addressTag(address.host)
            BridgeyLog.reconnect.notice("dial peer=\(shortDeviceID(id), privacy: .public) attempt=\(attempt, privacy: .public) reason=\(reason, privacy: .public) source=\(address.source.rawValue, privacy: .public) address=\(tag, privacy: .public)")
            // seen<minutes>: how long ago the address was last seen working or in discovery.
            diagnostics.record(category: "reconnect", event: "dial", outcome: reason, device: id,
                               detail: "n\(attempt)_\(address.source.rawValue)_\(tag)_seen\(max(0, Int(Date().timeIntervalSince(address.lastSeen) / 60)))m")
        case let .noAddress(id, attempt, reason):
            BridgeyLog.reconnect.notice("no dialable address peer=\(shortDeviceID(id), privacy: .public) attempt=\(attempt, privacy: .public) reason=\(reason, privacy: .public)")
            diagnostics.record(category: "reconnect", event: "no_address", outcome: reason, device: id, detail: "n\(attempt)")
        case let .foundByDiscovery(id, addresses):
            BridgeyLog.reconnect.notice("discovery found peer=\(shortDeviceID(id), privacy: .public) addresses=\(addresses, privacy: .public)")
            diagnostics.record(category: "discovery", event: "found_trusted", device: id, detail: "\(addresses)_addresses")
        }
    }

    /// "Look for devices again" is running.
    var isRediscovering: Bool { rediscoverRun != nil }

    /// "Retry now" on a disconnected phone, and Connect on one disconnected here: every known address at once.
    func retryNow(deviceID id: String) {
        setDisconnectHold(id, false)
        BridgeyLog.reconnect.notice("retry now peer=\(shortDeviceID(id), privacy: .public)")
        reconnect.dialEverywhere(id, reason: "retry_now")
    }

    private func publishReconnectStates() {
        var states: [String: ReconnectDisplay] = [:]
        for id in trustedDeviceIDs {
            if let display = reconnect.display(for: id) { states[id] = display }
        }
        if reconnectStates != states { reconnectStates = states }
    }

    // MARK: Wake, network and discovery restarts

    private func linkEvent(_ reason: String) {
        BridgeyLog.reconnect.notice("link event \(reason, privacy: .public)")
        diagnostics.record(category: "link", event: reason)
        if ["network_change", "network_lost", "wake"].contains(reason) { probeAfterNetworkChange(reason) }
        linkDebouncer.note(reason)
    }

    /// The Mac woke or its network changed: look again and try every dropped phone now.
    private func linkChanged(_ reasons: [String]) {
        let reason = reasons.joined(separator: "+")
        let now = clock.now
        mail.networkChanged()
        account.wake()
        let ids = disconnectedTrustedIDs
        BridgeyLog.reconnect.notice("recovering after \(reason, privacy: .public) disconnected=\(ids.count, privacy: .public)")
        if now.timeIntervalSince(lastDiscoveryRestart) >= ReconnectPolicy.eventRestartSpacing {
            restartDiscoveryNow(reason: reason)
        }
        reconnect.resetAll(ids)
        discoveryWindowStart = ids.isEmpty ? nil : now
        armDiscoveryRestartTimer()
        scheduleLanUpgradeCheck()
    }

    private func restartDiscoveryNow(reason: String) {
        lastDiscoveryRestart = clock.now
        diagnostics.record(category: "discovery", event: "restart", outcome: reason)
        restartDiscovery?(reason)
    }

    /// Every five minutes while a trusted phone that dropped within the last hour is missing, for
    /// the first hour.
    private func armDiscoveryRestartTimer() {
        discoveryRestartTimer?.cancel()
        discoveryRestartTimer = nil
        let now = clock.now
        guard !recentlyDroppedTrustedIDs.isEmpty, let start = discoveryWindowStart,
              now.timeIntervalSince(start) < ReconnectPolicy.discoveryRestartWindow else { return }
        // At most one restart per interval; after a drop, the first one waits 30 s so a quick
        // reconnect needs none.
        let next = max(lastDiscoveryRestart.addingTimeInterval(ReconnectPolicy.discoveryRestartInterval), now.addingTimeInterval(30))
        discoveryRestartTimer = clock.schedule(after: next.timeIntervalSince(now)) { [weak self] in
            guard let self else { return }
            self.discoveryRestartTimer = nil
            guard !self.recentlyDroppedTrustedIDs.isEmpty, let start = self.discoveryWindowStart,
                  self.clock.now.timeIntervalSince(start) < ReconnectPolicy.discoveryRestartWindow else { return }
            self.restartDiscoveryNow(reason: "periodic")
            self.armDiscoveryRestartTimer()
        }
    }

    // MARK: Look for devices again

    /// Restarts discovery, re-announces this Mac, resets every backoff and dials every known
    /// address of each disconnected trusted phone. One run at a time.
    func lookForDevices() {
        Task { [weak self] in await self?.refreshTailnet() }
        guard rediscoverRun == nil else { return }
        let missing = Dictionary(uniqueKeysWithValues: disconnectedTrustedIDs.map { ($0, trustedName($0)) })
        rediscoverStatusClear?.cancel()
        rediscoverStatus = L10n.text("rediscover.looking", fallback: "Looking for devices\u{2026}")
        BridgeyLog.reconnect.notice("look for devices again disconnected=\(missing.count, privacy: .public)")
        diagnostics.record(category: "discovery", event: "manual", detail: "\(missing.count)_disconnected")
        let nearbyBefore = Set(lastPeers.compactMap(\.deviceIDHint))
        restartDiscoveryNow(reason: "manual")
        discoveryWindowStart = missing.isEmpty ? nil : clock.now
        for id in missing.keys.sorted() { reconnect.dialEverywhere(id, reason: "manual") }
        armDiscoveryRestartTimer()
        let finish = clock.schedule(after: ReconnectPolicy.rediscoverWindow) { [weak self] in self?.finishRediscover() }
        rediscoverRun = (missing, nearbyBefore, finish)
    }

    private func finishRediscoverIfEveryoneAnswered() {
        guard let run = rediscoverRun, !run.missing.isEmpty,
              run.missing.keys.allSatisfy({ registry.session(for: $0) != nil }) else { return }
        finishRediscover()
    }

    private func finishRediscover() {
        guard let run = rediscoverRun else { return }
        run.finish.cancel()
        rediscoverRun = nil
        let found = run.missing.filter { registry.session(for: $0.key) != nil }.map(\.value).sorted()
        let stillMissing = run.missing.filter { registry.session(for: $0.key) == nil }.map(\.value).sorted()
        let newNearby = lastPeers.filter { peer in
            guard let id = peer.deviceIDHint else { return false }
            return !trustedDeviceIDs.contains(id) && !run.nearbyBefore.contains(id)
        }.map(\.deviceNameHint)
        rediscoverStatus = rediscoverSummary(found: found + newNearby, stillMissing: stillMissing)
        diagnostics.record(category: "discovery", event: "manual_done", detail: "\(found.count)_found_\(stillMissing.count)_missing")
        rediscoverStatusClear = clock.schedule(after: 6) { [weak self] in self?.rediscoverStatus = nil }
    }

    /// Per trusted phone, for the diagnostics report: no names and no addresses.
    private func diagnosticDevices() -> [[String: Any]] {
        let formatter = ISO8601DateFormatter()
        return trustedDeviceIDs.sorted().map { id in
            var entry: [String: Any] = [
                "device": shortDeviceID(id),
                "connected": registry.session(for: id) != nil,
                "knownAddresses": reconnect.addressBook.addresses(for: id).count,
                "addressSources": reconnect.addressBook.addresses(for: id).map(\.source.rawValue),
                "reconnectAttempts": reconnect.schedule.entry(id)?.attempts ?? 0,
            ]
            if let seen = reconnect.addressBook.lastConnected(id) { entry["lastConnectedAt"] = formatter.string(from: seen) }
            if let next = reconnect.schedule.entry(id)?.nextAt { entry["nextAttemptAt"] = formatter.string(from: next) }
            entry["health"] = healthSnapshot(for: id).diagnostics()
            return entry
        }
    }

    /// A pending session gets 20 s for the handshake, or two minutes while its code is on screen. When the code's two
    /// minutes run out, the other device learns it (`timeout`) and each end says who did not confirm.
    private func scheduleConnectionTimeout(for current: Session, after delay: TimeInterval = 20) {
        current.connectionTimeout?.cancel()
        let timeout = DispatchWorkItem { [weak self, weak current] in
            guard let self, let current, !current.ended, !self.registry.isActive(current) else { return }
            if let promptedAt = current.promptedAt {
                let left = PairingArming.duration - (systemUptimeClock() - promptedAt)
                if left > 0 {
                    self.scheduleConnectionTimeout(for: current, after: min(5, left))
                    return
                }
                BridgeyLog.pairing.notice("code not confirmed in time")
                current.failure = PairingRules.timeoutFailure(localConfirmed: current.localConfirmed, remoteConfirmed: current.remoteConfirmed)
                current.dropReason = "pairing_timeout"
                current.sendThenClose(PairingMessage(kind: "pairing.cancel", sessionId: current.id, reason: PairingCancelReason.timeout.rawValue))
                return
            }
            BridgeyLog.transport.notice("pending session timed out")
            if !current.socketReady {
                current.failure = .couldNotConnect
            } else {
                current.failure = current.initiatedLocally && current.committed && current.pairingKey == nil ? .noAnswer : .timeout
            }
            current.dropReason = "handshake_timeout"
            current.close()
        }
        current.connectionTimeout = timeout
        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: timeout)
    }

    // MARK: - Connect anywhere

    /// Advertised to phones (connect_draft1) while the switch is on and the core runs.
    private var connectAdvertised: Bool { settings.connectAway && connect.running }

    private func configureConnect() {
        connect.onTunnel = { [weak self] tunnel in self?.acceptTunnel(tunnel) }
        connect.onRoute = { [weak self] id, route, relay in self?.tunnelRouteChanged(id, route: route, relay: relay) }
        connect.onTunnelClosed = { [weak self] id in self?.tunnelClosed(id) }
        connectCancellable = settings.$connectAway.removeDuplicates().sink { [weak self] enabled in
            DispatchQueue.main.async {
                guard let self else { return }
                self.connect.apply(enabled: enabled && self.identity != nil)
                self.connectSync()
                self.sendFeatureState()
            }
        }
    }

    /// The core's list of paired phones: those with a pair secret, and whether a session is up.
    private func connectSync() {
        guard connect.available else { return }
        let peers = trustRegistry.devices.compactMap { device -> ConnectPeer? in
            guard !device.isGuest, !disconnectHold.holds(device.id), let secret = connect.store.pairSecret(device.id) else { return nil }
            return ConnectPeer(id: device.id, side: ConnectCrypto.side(local: deviceID, remote: device.id), pairSecret: secret,
                               addresses: connect.store.addresses(device.id), connected: registry.session(for: device.id) != nil)
        }
        // An invite made or opened here: the core looks for its one rendezvous ID. The end that joins is side 0.
        let invited = inviteRun.map { run in
            ConnectPeer(id: run.invite.label, side: run.invite.madeHere ? 1 : 0, pairSecret: run.invite.secret, addresses: [],
                        connected: run.used, invite: true)
        }
        connect.setPeers(peers + (invited.map { [$0] } ?? []))
    }

    // MARK: Invites `v: 2` (MeshInvites.swift)

    /// What the invite row and sheet show.
    @Published private(set) var inviteDisplay = MeshInviteDisplay()
    private var inviteRun: InviteRun?
    private struct InviteRun {
        let invite: MeshInvite
        /// Its one tunnel came: the invite is used, whatever the answer.
        var used = false
        var expiry: DispatchWorkItem?
    }

    /// Make an invite for one of the person's own devices: 10 minutes, used up by the first device that answers it. A new
    /// one replaces it.
    func makeInvite() {
        guard connectAdvertised, identity != nil, let url = ConnectAnywhere.controlURL,
              let invite = MeshInvites.make(controlURL: url, name: deviceName) else {
            inviteDisplay.problem = .needsConnect
            return
        }
        startInvite(invite, for: max(0, invite.expiresAt.timeIntervalSinceNow))
        inviteDisplay.made = invite
    }

    /// A link typed here or opened from another app: read it, then ask before anything connects.
    func openInvite(_ link: String) {
        guard connectAdvertised, identity != nil, let url = ConnectAnywhere.controlURL else {
            inviteDisplay = MeshInviteDisplay(made: inviteDisplay.made, problem: .needsConnect)
            return
        }
        switch MeshInvites.read(link, controlURL: url) {
        case let .failure(problem): inviteDisplay.problem = problem
        case let .success(invite):
            guard invite.label != inviteRun?.invite.label else {
                inviteDisplay.problem = .invalid
                return
            }
            inviteDisplay = MeshInviteDisplay(made: inviteDisplay.made, asking: invite)
        }
    }

    func answerInvite(_ pair: Bool) {
        guard let invite = inviteDisplay.asking else { return }
        inviteDisplay.asking = nil
        guard pair else { return }
        startInvite(invite, for: min(MeshInvites.reachWithin, max(0, invite.expiresAt.timeIntervalSinceNow)))
        pairingFlow = .connecting(invite.name)
        publish()
    }

    /// Cancel on the invite's sheet: the link stops working at once.
    func cancelInvite() {
        // Its sheet also closes when a device answers: that pairing goes on.
        guard let run = inviteRun, run.invite.madeHere, !run.used else { return }
        endInvite()
    }

    private func startInvite(_ invite: MeshInvite, for wait: TimeInterval) {
        cancel()
        crossedTarget = nil
        lastPairingPeer = nil
        let expiry = DispatchWorkItem { [weak self] in
            guard let self, self.inviteRun?.invite.label == invite.label, self.inviteRun?.used == false else { return }
            self.endInvite()
            if !invite.madeHere { self.failPairing(.inviteUnreached, peerName: invite.name) }
        }
        inviteRun = InviteRun(invite: invite, expiry: expiry)
        inviteDisplay = MeshInviteDisplay()
        DispatchQueue.main.asyncAfter(deadline: .now() + wait, execute: expiry)
        diagnostics.record(category: "pairing", event: invite.madeHere ? "invite_made" : "invite_started")
        connectSync()
    }

    private func endInvite() {
        guard let run = inviteRun else { return }
        run.expiry?.cancel()
        inviteRun = nil
        inviteDisplay.made = nil
        connectSync()
    }

    /// The invite's one tunnel. Anything else that carries an invite's label is closed.
    private func acceptInviteTunnel(_ tunnel: ConnectTunnel) {
        guard identity != nil, settings.connectAway, let run = inviteRun, tunnel.peer == run.invite.label, !run.used,
              tunnel.quicClient != run.invite.madeHere, Date() < run.invite.expiresAt,
              let port = NWEndpoint.Port(rawValue: tunnel.port) else {
            BridgeyLog.transport.notice("connect invite tunnel refused")
            connect.command(["c": "close", "tunnel": tunnel.id])
            return
        }
        let invite = run.invite
        inviteRun?.used = true
        run.expiry?.cancel()
        inviteDisplay.made = nil
        connectSync()
        let connection = NWConnection(host: NWEndpoint.Host("127.0.0.1"), port: port, using: .tcp)
        let current = Session(connection: connection, peerName: invite.madeHere ? "Bridgey device" : invite.name)
        // The label names no device: who is there is what the pairing finds out.
        current.tunnel = ConnectTunnel(id: tunnel.id, port: tunnel.port, token: tunnel.token, exporter: tunnel.exporter, route: tunnel.route,
                                       relay: tunnel.relay, vpn: tunnel.vpn, quicClient: tunnel.quicClient, peer: nil)
        current.invite = invite
        current.initiatedLocally = tunnel.quicClient
        current.tagSender = deviceID
        if tunnel.quicClient {
            current.id = UUID().uuidString.lowercased()
            current.privateKey = P256.KeyAgreement.PrivateKey()
            current.localEphemeralKey = current.privateKey!.publicKey.x963Representation.base64EncodedString()
            current.committed = true
        }
        registry.addPending(current, initiatedLocally: tunnel.quicClient)
        pairingSession = current
        scheduleConnectionTimeout(for: current)
        configure(current) { [weak self, weak current] in
            guard let self, let current else { return }
            current.connection.send(content: Data((tunnel.token + "\n").utf8), completion: .contentProcessed { _ in })
            guard tunnel.quicClient else { return }
            current.send(PairingMessage(
                kind: "pairing.offer",
                sessionId: current.id,
                deviceId: self.deviceID,
                deviceName: self.deviceName,
                commitment: SessionSecurity.commitment(sessionID: current.id, publicKey: current.localEphemeralKey),
                protocolVersion: SessionSecurity.protocolVersion,
                platform: current.ownInvitePlatform
            ))
        }
    }

    /// The one offer on the tunnel of an invite made here: a committed first pairing from a device this Mac does not trust
    /// yet, that says which kind of device it is. Anything else closes the tunnel, and the invite is used.
    private func answerInviteOffer(_ message: PairingMessage, in current: Session) {
        let id = message.deviceId ?? ""
        let trusted = trustedIdentityKey(id) != nil
        guard current.invite?.madeHere == true, !id.isEmpty, id.lowercased() != deviceID.lowercased(),
              let platform = MeshInvites.accepted(message.platform, expected: nil),
              TunnelRules.inviteAllowed(trusted: trusted, committed: message.publicKey == nil && message.commitment != nil,
                                        protocolVersion: message.protocolVersion ?? 1),
              inboundPairingLimiter.tryAcquire() else {
            current.failure = trusted ? .alreadyPaired : .invalid
            current.dropReason = "untrusted_tunnel"
            current.close()
            return
        }
        current.id = message.sessionId
        current.peerName = sanitizedPeerName(message.deviceName, fallback: "Bridgey device")
        current.remoteDeviceID = id
        current.remoteProtocol = message.protocolVersion ?? 1
        current.remotePlatform = platform
        let key = P256.KeyAgreement.PrivateKey()
        current.privateKey = key
        current.localEphemeralKey = key.publicKey.x963Representation.base64EncodedString()
        current.remoteCommitment = message.commitment
        current.send(PairingMessage(
            kind: "pairing.answer", sessionId: current.id, deviceId: deviceID, deviceName: deviceName,
            publicKey: current.localEphemeralKey, protocolVersion: SessionSecurity.protocolVersion, platform: current.ownInvitePlatform
        ))
    }

    /// A tunnel is up: run a session on its loopback bridge, exactly as on a LAN socket. The QUIC
    /// client sends pairing.offer; the signatures bind to the tunnel's exporter.
    /// The core's tunnel ended: the session on it ends now rather than when its loopback socket notices, so the
    /// reconnect starts at once.
    private func tunnelClosed(_ id: String) {
        for (_, current) in registry.broadcastTargets({ _, _ in true }) where current.tunnel?.id == id {
            current.dropReason = "tunnel_closed"
            current.close()
        }
    }

    private func acceptTunnel(_ tunnel: ConnectTunnel) {
        if tunnel.peer?.hasPrefix(MeshInvites.labelPrefix) == true { return acceptInviteTunnel(tunnel) }
        guard identity != nil, settings.connectAway, tunnel.peer.map({ disconnectHold.holds($0) }) != true,
              let port = NWEndpoint.Port(rawValue: tunnel.port) else {
            connect.command(["c": "close", "tunnel": tunnel.id])
            return
        }
        let connection = NWConnection(host: NWEndpoint.Host("127.0.0.1"), port: port, using: .tcp)
        let current = Session(connection: connection, peerName: tunnel.peer.map { trustedName($0) } ?? "Bridgey device")
        current.tunnel = tunnel
        current.initiatedLocally = tunnel.quicClient
        current.tagSender = deviceID
        if tunnel.quicClient {
            current.id = UUID().uuidString.lowercased()
            current.privateKey = P256.KeyAgreement.PrivateKey()
            current.localEphemeralKey = current.privateKey!.publicKey.x963Representation.base64EncodedString()
            // A tunnel dial is a background reconnect: it never commits, so it can never become a pairing prompt.
            current.committed = false
        }
        // Only a phone that is still trusted gets an offer over a tunnel.
        let offerAllowed = tunnel.peer.map { trustedIdentityKey($0) != nil } ?? false
        registry.addPending(current, initiatedLocally: tunnel.quicClient)
        scheduleConnectionTimeout(for: current)
        configure(current) { [weak self, weak current] in
            guard let self, let current else { return }
            // The bridge's one-time token comes first; then the session is stream 0 of the tunnel.
            current.connection.send(content: Data((tunnel.token + "\n").utf8), completion: .contentProcessed { _ in })
            guard tunnel.quicClient else { return }
            guard offerAllowed else {
                current.dropReason = "not_trusted"
                current.close()
                return
            }
            current.send(PairingMessage(
                kind: "pairing.offer",
                sessionId: current.id,
                deviceId: self.deviceID,
                deviceName: self.deviceName,
                publicKey: current.localEphemeralKey,
                targetDeviceId: tunnel.peer,
                protocolVersion: SessionSecurity.protocolVersion
            ))
        }
    }

    /// ICE moved a tunnel to another pair (a better route, or the relay after a failure).
    private func tunnelRouteChanged(_ id: String, route: String, relay: String?) {
        for (phoneID, current) in registry.broadcastTargets({ _, _ in true }) where current.tunnel?.id == id {
            current.tunnel?.route = route
            current.tunnel?.relay = relay
            var record = healthRecords[phoneID] ?? DeviceHealthRecord()
            record.route = connectionRoute(forTunnel: route)
            record.tunnelRoute = route
            record.tunnelRelay = relay
            healthRecords[phoneID] = record
            publishHealth()
        }
    }

    /// After features.update shows connect_draft1 on both sides: where this Mac can be dialled, and its pair check.
    private func sendConnectAddresses(to current: Session) {
        guard connectAdvertised, let local = connect.localAddresses() else { return }
        let check = connect.store.pairSecret(current.remoteDeviceID).map(ConnectCrypto.pairCheck)
        // LAN first: a virtual interface's address (a VM or container bridge, OrbStack) is not this Mac's LAN.
        let interfaces = localInterfaceNames()
        let addrs = local.addrs.filter { !isVirtualLanAddress($0, interface: interfaces[$0.a.lowercased()]) }
        _ = sendQuickPayload(kind: "connect.addresses", payload: ConnectAddresses(port: local.port, addrs: addrs, pairCheck: check).payload, to: current)
    }

    // MARK: LAN first (LanFirst.swift, docs/protocol.md "Draft: LAN first")

    /// The session's tier for the duplicate rule, the same on both ends.
    private func tier(of current: Session) -> SessionTier {
        sessionTier(tunnel: current.tunnel != nil, remoteHost: tierHost(current.connection))
    }

    /// LAN first rule 2: a transfer with this device runs, in any form.
    private func hasActiveTransfer(_ id: String) -> Bool { transferActivity(id).isActive }

    private func transferActivity(_ id: String) -> DeviceTransferActivity {
        let received = folderReceiver.activity(with: id)
        // Only transfers the peer already knows about count, as on Android: a file still waiting in the send queue goes
        // out on whichever session is current, and counting it would let the two ends decide differently.
        let files = transferDevices.contains { $0.value == id && (incomingFiles[$0.key] != nil || outgoingFiles[$0.key] != nil) }
        return DeviceTransferActivity(files: files, folders: folders.hasActiveTransfer(with: id) || received.folders,
                                      phoneFiles: received.phoneFiles,
                                      clipboard: clipboardInbox.hasTransfer(from: id) || clipboardOutbox.hasTransfer(for: id),
                                      speedTest: speedTest.isRunning(with: id))
    }

    /// Looks for LAN upgrades on the next main-queue turn (several events often come together).
    private func scheduleLanUpgradeCheck() {
        guard !lanUpgradeCheckQueued else { return }
        lanUpgradeCheckQueued = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.lanUpgradeCheckQueued = false
            self.runLanUpgradeCheck()
        }
    }

    /// A device connected over a tunnel or a VPN, whose peer has lan_first_draft1, with no transfer running and a LAN
    /// address to try, gets a TCP dial there like a reconnect; the new session wins the duplicate rule on both ends.
    private func runLanUpgradeCheck() {
        lanUpgradeTimer?.cancel()
        lanUpgradeTimer = nil
        guard !testLanBlocked, identity != nil else { return }
        let networks = localIPv4Networks()
        lanUpgrade.networkChanged(networks.map { "\($0.address)/\($0.netmask)" }.joined(separator: ","))
        let candidates = registry.connectedIDs.compactMap { id -> LanUpgradeCandidate? in
            guard let current = registry.session(for: id), current.authenticated, let link = registry.state(for: id) else { return nil }
            let tier = tier(of: current)
            guard tier < .lan, link.remoteLanFirst else {
                return LanUpgradeCandidate(deviceID: id, tier: tier, peerSupports: link.remoteLanFirst, activeTransfer: false, addresses: [])
            }
            return LanUpgradeCandidate(deviceID: id, tier: tier, peerSupports: true, activeTransfer: hasActiveTransfer(id),
                                       addresses: lanUpgradeAddresses(for: id, networks: networks))
        }
        let plan = lanUpgrade.evaluate(candidates, now: clock.now)
        for decision in plan.decisions {
            switch decision {
            case let .skippedTransfer(id):
                diagnostics.record(category: "transport", event: "lan_upgrade", outcome: "skipped_transfer", device: id)
            case let .dial(id, address):
                guard let port = NWEndpoint.Port(rawValue: UInt16(clamping: address.port)) else {
                    lanUpgrade.dialEnded(id, won: false, now: clock.now)
                    continue
                }
                let from = registry.session(for: id).map { tier(of: $0).token } ?? "none"
                BridgeyLog.transport.notice("lan upgrade dial peer=\(shortDeviceID(id), privacy: .public) from=\(from, privacy: .public) address=\(addressTag(address.host), privacy: .public) origin=\(address.origin, privacy: .public)")
                diagnostics.record(category: "transport", event: "lan_upgrade", outcome: "dial", device: id,
                                   detail: "\(from)_\(address.origin)_\(addressTag(address.host))")
                let session = dial(host: address.host, port: port, peerName: trustedName(id), deviceID: id)
                session.lanUpgrade = true
            }
        }
        if let wake = plan.wakeAt {
            lanUpgradeTimer = clock.schedule(after: max(0, wake.timeIntervalSince(clock.now))) { [weak self] in self?.runLanUpgradeCheck() }
        }
    }

    /// Where to dial `id` on the LAN: what Bonjour shows now, then a `lan` address from its connect.addresses on a
    /// network this Mac is on. Only private addresses (LanFirst.swift), so the new session is a LAN one on both ends.
    private func lanUpgradeAddresses(for id: String, networks: [LocalIPv4Network]) -> [LanUpgradeAddress] {
        guard !networks.isEmpty else { return [] }
        func onLink(_ host: String) -> Bool { isLanAddress(host) && isDialable(host, on: networks) }
        var seen = Set<String>()
        var list: [LanUpgradeAddress] = []
        for peer in reconnect.livePeers where peer.deviceIDHint == id && !peer.tailnet {
            for host in peer.addresses where onLink(host) && seen.insert(host).inserted {
                list.append(LanUpgradeAddress(host: host, port: peer.port ?? ReconnectPolicy.listeningPort, origin: "bonjour"))
            }
        }
        for learned in connect.store.addresses(id) where learned.kind == "lan" && parseIPv4(learned.a) != nil {
            guard onLink(learned.a), seen.insert(learned.a).inserted else { continue }
            // connect.addresses carries the tunnel's port; the session listens on Bridgey's own.
            list.append(LanUpgradeAddress(host: learned.a, port: ReconnectPolicy.listeningPort, origin: "learned"))
        }
        return list
    }

    /// An upgrade dial ended: it won when its session is now the device's session.
    private func lanUpgradeDialEnded(_ current: Session, deviceID id: String) {
        let won = current.authenticated && registry.isActive(current)
        lanUpgrade.dialEnded(id, won: won, now: clock.now)
        BridgeyLog.transport.notice("lan upgrade \(won ? "won" : "failed", privacy: .public) peer=\(shortDeviceID(id), privacy: .public)")
        diagnostics.record(category: "transport", event: "lan_upgrade", outcome: won ? "won" : "failed", device: id,
                           detail: won ? nil : (current.dropReason ?? (current.localConfirmed && current.remoteConfirmed ? "rejected" : "closed")))
        scheduleLanUpgradeCheck()
    }

    /// Opens a connect.setup exchange: this side's contribution to a new pair secret.
    private func beginConnectSetup(with current: Session, rotate: Bool) {
        let contribution = randomContribution()
        current.connectContribution = contribution
        _ = sendQuickPayload(kind: "connect.setup", payload: ConnectSetup(contribution: contribution, rotate: rotate).payload, to: current)
    }

    private func randomContribution() -> Data {
        SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }
    }

    /// connect.* in a session (draft connect_draft1). A malformed payload is dropped; the session stays.
    private func receiveConnectMessage(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id,
              let key = current.pairingKey, let id = message.messageId, current.acceptMessageID(id),
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { return }
        let phoneID = current.remoteDeviceID
        guard connectAdvertised, registry.state(for: phoneID)?.remoteConnect == true else { return }
        switch message.kind {
        case "connect.addresses":
            guard let addresses = ConnectAddresses.decode(data) else { return }
            connect.store.learn(phoneID, port: addresses.port, addresses: addresses.addrs)
            let mine = connect.store.pairSecret(phoneID).map(ConnectCrypto.pairCheck)
            // Different pair checks (or none yet): the lower device ID starts a new exchange.
            if (mine == nil || addresses.pairCheck == nil || mine != addresses.pairCheck) && deviceID < phoneID {
                beginConnectSetup(with: current, rotate: mine != nil)
            }
            connectSync()
        case "connect.setup":
            guard let setup = ConnectSetup.decode(data) else { return }
            let own: Data
            if let pending = current.connectContribution {
                own = pending
            } else {
                own = randomContribution()
                _ = sendQuickPayload(kind: "connect.setup", payload: ConnectSetup(contribution: own, rotate: setup.rotate).payload, to: current)
            }
            current.connectContribution = nil
            let secret = ConnectCrypto.pairSecret(local: own, remote: setup.contribution, localID: deviceID, remoteID: phoneID)
            connect.store.setPairSecret(secret, for: phoneID)
            _ = sendQuickPayload(kind: "connect.setup.ack", payload: ConnectSetup.ackPayload, to: current)
            BridgeyLog.transport.notice("connect pair secret set peer=\(shortDeviceID(phoneID), privacy: .public) rotate=\(setup.rotate, privacy: .public)")
            connectSync()
        default:
            break
        }
    }

    /// Settings: "Reset away-from-home identity": a new node key, then a new pair secret with every phone.
    func resetConnectIdentity() {
        connect.resetIdentity()
        for (_, current) in registry.broadcastTargets({ _, link in link.remoteConnect }) {
            beginConnectSetup(with: current, rotate: true)
        }
        connectSync()
    }

    /// The network changed while Connect anywhere runs: tell the core, and drop every session that
    /// does not answer a ping within 1.5 s, so a phone that left this network reconnects at once.
    private func probeAfterNetworkChange(_ reason: String) {
        guard connect.running else { return }
        connect.network(reason)
        let sent = Date()
        for (_, current) in registry.broadcastTargets({ _, _ in true }) {
            current.send(PairingMessage(kind: "heartbeat.ping", sessionId: current.id, messageId: UUID().uuidString.lowercased()))
            DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { [weak self, weak current] in
                guard let self, let current, self.registry.isActive(current), current.lastReceivedAt < sent else { return }
                BridgeyLog.transport.notice("no answer after \(reason, privacy: .public) peer=\(shortDeviceID(current.remoteDeviceID), privacy: .public)")
                current.dropReason = "network_changed"
                current.close()
            }
        }
    }

    /// Connect anywhere's state for Settings.
    var connectDisplay: ConnectDisplay {
        ConnectDisplay(available: connect.available, controlConfigured: ConnectAnywhere.controlURL != nil,
                       running: connect.running, presence: connect.presence.rawValue, relayOnly: ConnectAnywhere.relayOnly,
                       debug: ConnectAnywhere.debugEnabled, controlURL: ConnectAnywhere.controlURL ?? "")
    }

    private func scheduleHeartbeat(for current: Session) {
        current.heartbeat?.cancel()
        let work = DispatchWorkItem { [weak self, weak current] in
            guard let self, let current, self.registry.isActive(current) else { return }
            // Over a tunnel QUIC and ICE keep the path alive; the session heartbeat runs less often there (mobile data).
            if heartbeatExpired(supported: current.heartbeatSupported, lastReceivedAt: current.lastReceivedAt,
                                timeout: current.tunnel == nil ? ReconnectPolicy.heartbeatTimeout : 75) {
                BridgeyLog.transport.notice("heartbeat timed out peer=\(shortDeviceID(current.remoteDeviceID), privacy: .public)")
                current.dropReason = "heartbeat_timeout"
                current.close()
                return
            }
            let pingID = UUID().uuidString.lowercased()
            self.healthRecords[current.remoteDeviceID, default: DeviceHealthRecord()].roundTrips.sent(pingID, at: Date())
            current.send(PairingMessage(
                kind: "heartbeat.ping",
                sessionId: current.id,
                messageId: pingID
            ))
            self.reconnect.stillConnected(current.remoteDeviceID)
            self.publishLocalBattery()
            self.mediaController.refresh()
            self.callMedia.heartbeat()
            self.scheduleHeartbeat(for: current)
        }
        current.heartbeat = work
        DispatchQueue.main.asyncAfter(deadline: .now() + (current.tunnel == nil ? ReconnectPolicy.heartbeatInterval : 25), execute: work)
    }

    private func postNotification(_ payload: RemoteNotificationPayload, deviceID: String, ticket: NotificationPresentationTicket) {
        guard notificationAlertAllowed(ticket, deviceID: deviceID) else { return }
        let identifier = remoteNotificationRequestIdentifier(deviceID: deviceID, notificationID: payload.notificationId)
        let content = UNMutableNotificationContent()
        content.title = payload.callType == nil ? payload.applicationName : remoteCallStatusTitle(payload.callType)
        content.subtitle = payload.title
        content.body = payload.callType == nil ? payload.text : remoteCallDetail(payload.text, type: payload.callType)
        content.sound = alertedNotificationIdentifiers.insert(identifier, eventID: payload.eventId, deviceID: deviceID) ? .default : nil
        content.categoryIdentifier = notificationCategoryIdentifier(for: payload, deviceID: deviceID)
        if let attachment = notificationIconAttachment(for: payload) {
            content.attachments = [attachment]
        }
        content.userInfo = [
            "androidPackage": payload.packageName,
            "androidApplication": payload.applicationName,
            "androidNotificationId": payload.notificationId,
            "androidDeviceId": deviceID,
        ].merging(smsUserInfo(payload, deviceID: deviceID)) { $1 }
        let request = UNNotificationRequest(
            identifier: identifier,
            content: content,
            trigger: nil
        )
        // Text messages and mail can carry codes: their content never reaches the log, whatever Logging says.
        let privateContent = isSmsNotification(packageName: payload.packageName, smsDefaultApp: payload.smsDefaultApp) || isMailNotification(payload)
        UNUserNotificationCenter.current().add(request) { error in
            if let error {
                BridgeyLog.notifications.error("notification delivery failed error=\(String(describing: error), privacy: .private)")
            } else {
                BridgeyLog.line(BridgeyLog.notifications, LogLines.notification(
                    BridgeyLog.policy, event: "shown", appName: payload.applicationName,
                    title: privateContent ? nil : payload.title, text: privateContent ? nil : payload.text
                ))
            }
        }
    }

    // MARK: Codes from messages

    /// A forwarded notification: an SMS (or, with Also read codes in email, a mail preview) that may hold a code
    /// waits up to two seconds for the code reader; everything else (and every failure) posts the plain
    /// notification as before.
    private func deliverNotification(_ payload: RemoteNotificationPayload, deviceID: String, deviceName: String, ticket: NotificationPresentationTicket) {
        let identifier = remoteNotificationRequestIdentifier(deviceID: deviceID, notificationID: payload.notificationId)
        codeReads.removeValue(forKey: identifier)?.cancel()
        // A conversation muted in the Messages window shows no banner on this Mac; history still lists it.
        if let thread = payload.smsThreadId?.value, smsReplyAvailable(payload, deviceID: deviceID),
           textMessages.isMuted(deviceID, thread: thread) {
            recordNotificationHistory(payload, deviceID: deviceID)
            diagnostics.record(category: "notification", event: "sms_muted")
            return
        }
        if payload.redacted == true,
           isSmsNotification(packageName: payload.packageName, smsDefaultApp: payload.smsDefaultApp) || payload.emailApp?.value == true {
            // Android hid the text from Bridgey on the phone: Settings shows it until the phone reports otherwise.
            registry.update(deviceID) { $0.codeAccess = .hidden }
            publish()
        }
        guard settings.codesEnabled,
              let candidate = codeCandidate(packageName: payload.packageName, smsDefaultApp: payload.smsDefaultApp, redacted: payload.redacted,
                                            text: payload.text, emailApp: payload.emailApp?.value, preview: payload.preview?.value,
                                            emailCodes: settings.codesEmail) else {
            recordNotificationHistory(payload, deviceID: deviceID)
            postNotification(payload, deviceID: deviceID, ticket: ticket)
            return
        }
        let channel: CodeChannel = candidate.isEmail ? .email : .sms
        guard let readPermission = codeReadPermissions.ticket(for: channel) else {
            recordNotificationHistory(payload, deviceID: deviceID)
            postNotification(payload, deviceID: deviceID, ticket: ticket)
            return
        }
        // Email is always read by the model on this Mac, even when Cloud reads text messages; never the cloud.
        let reader = codeReader(engine: candidate.isEmail ? .local : settings.codesEngine, local: codeModel.engine,
                                relay: CodeRelay.baseURL, installID: settings.codesInstallID)
        let sender = candidate.isEmail ? codeSender(title: payload.codeTitle, applicationName: payload.applicationName) : payload.codeTitle
        codeReads[identifier] = Task { @MainActor [weak self] in
            let outcome = await reader.read(text: candidate.text, sender: sender, channel: candidate.isEmail ? .email : .sms)
            guard let self, !Task.isCancelled,
                  self.notificationSessionCurrent(ticket, deviceID: deviceID),
                  self.notificationPresentations.isCurrent(ticket) else { return }
            self.codeReads.removeValue(forKey: identifier)
            // A revoked read must not show/copy/report its result even if permission was re-enabled.
            // The ordinary notification still follows its own current permission and presentation.
            guard self.codeReadPermissions.permits(readPermission), self.settings.codesEnabled,
                  !candidate.isEmail || self.settings.codesEmail else {
                self.recordNotificationHistory(payload, deviceID: deviceID)
                self.postNotification(payload, deviceID: deviceID, ticket: ticket)
                return
            }
            self.diagnostics.record(category: "notification", event: candidate.isEmail ? "email_code_read" : "code_read",
                                    outcome: outcome.diagnosticName)
            if case let .code(code) = outcome {
                self.acceptCode(payload, code: code, channel: candidate.isEmail ? .email : .sms, deviceID: deviceID, deviceName: deviceName, ticket: ticket)
            } else {
                self.recordNotificationHistory(payload, deviceID: deviceID)
                self.postNotification(payload, deviceID: deviceID, ticket: ticket)
                if candidate.isEmail, outcome == .fallback(.modelMissing), self.notificationAlertAllowed(ticket, deviceID: deviceID) { self.promptForEmailCodeModel() }
            }
        }
    }

    private func isSmsNotification(packageName: String, smsDefaultApp: Bool?) -> Bool {
        smsDefaultApp ?? knownSmsPackages.contains(packageName)
    }

    /// One of the four mail apps, whatever the phone said: for logging, which treats mail like SMS.
    private func isMailNotification(_ payload: RemoteNotificationPayload) -> Bool {
        payload.emailApp?.value == true || knownMailPackages.contains(payload.packageName)
    }

    /// A code passed the guard. A duplicate (same code, same service, card still live; any channel, mail app or
    /// phone) goes to history only and its card lists the extra way it came. A new code gets its card and banner;
    /// only the newest of its service is copied automatically and floated.
    private func acceptCode(_ payload: RemoteNotificationPayload, code: String, channel: CodeChannel, deviceID: String, deviceName: String, ticket: NotificationPresentationTicket) {
        // Quiet recipients still read/report permitted codes and retain redacted local history.
        // A late model completion cannot resurrect a removed, replaced or newly quiet alert.
        guard notificationAlertAllowed(ticket, deviceID: deviceID) else {
            recordNotificationHistory(payload, deviceID: deviceID, codeShown: true)
            if notificationSessionCurrent(ticket, deviceID: deviceID) {
                sendCodesFound(payload, code: code, channel: channel,
                               sender: codeSender(title: payload.codeTitle, applicationName: payload.applicationName), to: deviceID)
            }
            return
        }
        let now = Date()
        pruneCodes(now: now)
        codeArrivals += 1
        let sender = codeSender(title: payload.codeTitle, applicationName: payload.applicationName)
        let posted = CodeCards.postedAt(phoneMillis: payload.timestamp, receivedAt: now)
        // Separate local-only opt-in. No new wire messages, history fields or agent grants.
        let localPosted = payload.timestamp > 0 ? Date(timeIntervalSince1970: Double(payload.timestamp) / 1000) : now
        localAgentCodes.store.retain(code: code, sender: sender,
                                    identities: [payload.title, payload.codeTitle, payload.applicationName, payload.packageName],
                                    posted: posted, age: max(0, now.timeIntervalSince(localPosted)))
        let source = CodeSource(channel: channel, app: payload.applicationName)
        switch CodeCards.arrival(code: code, serviceKey: codeServiceKey(sender), posted: posted, arrival: codeArrivals,
                                 live: Array(liveCodes.values), now: now) {
        case let .duplicate(cardID):
            liveCodes[cardID]?.add(source, serviceKey: codeServiceKey(sender))
            sendCodesFound(payload, code: code, channel: channel, sender: sender, to: deviceID)
            recordNotificationHistory(payload, deviceID: deviceID, codeShown: true)
            diagnostics.record(category: "notification", event: "code_duplicate")
            publishCodes()
        case let .fresh(late, replaces):
            let card = LiveCodeCard(id: UUID().uuidString.lowercased(), code: code, sender: sender, deviceName: deviceName,
                                    receivedAt: now, postedAt: posted, arrival: codeArrivals, sources: [source])
            recordNotificationHistory(payload, deviceID: deviceID, codeShown: true)
            rememberCode(card)
            sendCodesFound(payload, code: code, channel: channel, sender: sender, to: deviceID)
            if !late {
                floatedCode = card.id
                floatedNotificationIdentifier = ticket.identifier
                // The floating card always shows the newest code; it says which older one it replaces.
                if let seconds = settings.codesFloat.seconds {
                    codeFloat.show(card, seconds: seconds, replaces: replaces.flatMap { liveCodes[$0] }.map { codeReplacesLine($0, now: now) })
                }
            }
            postCodeNotification(payload, card: card, deviceID: deviceID, ticket: ticket)
            if late {
                diagnostics.record(category: "notification", event: "code_late")
            } else if shouldAutoCopyCode(enabled: settings.codesAutoCopy, screenLocked: macScreenIsLocked(), idleSeconds: macIdleSeconds()) {
                copyCode(reference: card.id, automatic: true)
            }
        }
    }

    /// "Code 482913 from HDFC Bank" in place of the plain notification (same identifier, so never two
    /// banners), with Copy code. The code itself stays in memory; the notification only carries a reference.
    private func postCodeNotification(_ payload: RemoteNotificationPayload, card: LiveCodeCard, deviceID: String, ticket: NotificationPresentationTicket) {
        guard notificationAlertAllowed(ticket, deviceID: deviceID) else { return }
        let identifier = remoteNotificationRequestIdentifier(deviceID: deviceID, notificationID: payload.notificationId)
        let content = UNMutableNotificationContent()
        content.title = codeNotificationTitle(code: card.code, sender: card.sender, applicationName: payload.applicationName)
        content.body = payload.text
        content.sound = alertedNotificationIdentifiers.insert(identifier, eventID: payload.eventId, deviceID: deviceID) ? .default : nil
        content.categoryIdentifier = notificationCategoryIdentifier(for: payload, deviceID: deviceID, copyCode: true)
        if let attachment = notificationIconAttachment(for: payload) {
            content.attachments = [attachment]
        }
        content.userInfo = [
            "androidPackage": payload.packageName,
            "androidNotificationId": payload.notificationId,
            "androidDeviceId": deviceID,
            "androidApplication": payload.applicationName,
            codeReferenceUserInfoKey: card.id,
        ].merging(smsUserInfo(payload, deviceID: deviceID)) { $1 }
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: identifier, content: content, trigger: nil)) { error in
            if let error {
                BridgeyLog.notifications.error("code notification delivery failed error=\(String(describing: error), privacy: .private)")
            } else {
                BridgeyLog.line(BridgeyLog.notifications, LogLines.notification(BridgeyLog.policy, event: "code_shown", appName: payload.applicationName))
            }
        }
    }

    // MARK: Codes from email accounts (MailWatcher.swift)

    /// Watches the accounts while Codes from messages and Also read codes in email are on.
    private func startMail() {
        // Banners a quit or a crash left behind: their cards are gone.
        let center = UNUserNotificationCenter.current()
        center.getDeliveredNotifications { delivered in
            let old = delivered.filter { $0.request.content.categoryIdentifier == mailCodeNotificationCategory }.map(\.request.identifier)
            if !old.isEmpty { UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: old) }
        }
        mail.onMail = { [weak self] found in self?.readMail(found) }
        mail.onState = { [weak self] word in self?.diagnostics.record(category: "notification", event: "mail_account", outcome: word) }
        settings.$codesEnabled.combineLatest(settings.$codesEmail)
            .map { $0 && $1 }
            .removeDuplicates()
            .sink { [weak self] on in self?.mail.apply(enabled: on) }
            .store(in: &settingsSyncCancellables)
    }

    private func clearMailCodeBanners() {
        let shown = liveCodes.values.filter(\.fromMailbox).map { mailCodeNotificationIdentifier($0.id) }
        if !shown.isEmpty { UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: shown) }
    }

    /// A new mail in a watched mailbox: the same pre-check, model and guard as a mail notification, always on this Mac.
    /// Without a code nothing is shown and nothing is kept.
    private func readMail(_ found: FoundMail) {
        guard settings.codesEnabled, settings.codesEmail, let permission = codeReadPermissions.ticket(for: .email),
              let candidate = mailCodeCandidate(found.text) else { return }
        let reader = codeReader(engine: .local, local: codeModel.engine, relay: nil, installID: settings.codesInstallID)
        let sender = codeSender(title: found.sender, applicationName: found.source)
        Task { @MainActor [weak self] in
            let outcome = await reader.read(text: candidate.text, sender: sender, channel: .email)
            // Turned off, paused or removed meanwhile: the result is dropped.
            guard let self, self.codeReadPermissions.permits(permission), self.mail.isActive(found.account.id) else { return }
            self.diagnostics.record(category: "notification", event: "mailbox_code_read", outcome: outcome.diagnosticName)
            if case let .code(code) = outcome {
                self.acceptMailCode(code, found: found, sender: sender)
            } else if outcome == .fallback(.modelMissing) {
                self.promptForEmailCodeModel()
            }
        }
    }

    /// The card, banner, floating button and automatic copy a code from the phone gets, and the same duplicates. It is
    /// not in the notification history, and it never goes to a phone: phones pass codes on to agent devices.
    private func acceptMailCode(_ code: String, found: FoundMail, sender: String) {
        let now = Date()
        pruneCodes(now: now)
        codeArrivals += 1
        let posted = CodeCards.postedAt(phoneMillis: found.at, receivedAt: now)
        // Let local agents read codes: off until chosen, with its blocked banks and payment senders. The address counts
        // too, since a bank's display name can be anything.
        localAgentCodes.store.retain(code: code, sender: sender, identities: [found.sender, found.address, found.source],
                                    posted: posted, age: max(0, now.timeIntervalSince(posted)))
        let source = CodeSource(channel: .email, app: found.source)
        switch CodeCards.arrival(code: code, serviceKey: codeServiceKey(sender), posted: posted, arrival: codeArrivals,
                                 live: Array(liveCodes.values), now: now) {
        case let .duplicate(cardID):
            liveCodes[cardID]?.add(source, serviceKey: codeServiceKey(sender))
            diagnostics.record(category: "notification", event: "code_duplicate")
            publishCodes()
        case let .fresh(late, replaces):
            var card = LiveCodeCard(id: UUID().uuidString.lowercased(), code: code, sender: sender, deviceName: found.account.user,
                                    receivedAt: now, postedAt: posted, arrival: codeArrivals, sources: [source])
            card.fromMailbox = true
            rememberCode(card)
            if !late {
                floatedCode = card.id
                floatedNotificationIdentifier = mailCodeNotificationIdentifier(card.id)
                if let seconds = settings.codesFloat.seconds {
                    codeFloat.show(card, seconds: seconds, replaces: replaces.flatMap { liveCodes[$0] }.map { codeReplacesLine($0, now: now) })
                }
            }
            let content = UNMutableNotificationContent()
            content.title = codeNotificationTitle(code: code, sender: sender, applicationName: found.source)
            content.body = codeSourceLine(card.sources)
            content.sound = .default
            content.categoryIdentifier = mailCodeNotificationCategory
            content.userInfo = [codeReferenceUserInfoKey: card.id]
            UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: mailCodeNotificationIdentifier(card.id), content: content, trigger: nil))
            if late {
                diagnostics.record(category: "notification", event: "code_late")
            } else if shouldAutoCopyCode(enabled: settings.codesAutoCopy, screenLocked: macScreenIsLocked(), idleSeconds: macIdleSeconds()) {
                copyCode(reference: card.id, automatic: true)
            }
        }
    }

    /// Email codes need the model on this Mac. Without it, once ever: a notification that opens Settings >
    /// Notifications, where Codes from messages offers the download.
    private func promptForEmailCodeModel() {
        guard !settings.codesEmailModelPrompted, codeModel.isAvailable else { return }
        settings.setCodesEmailModelPrompted()
        diagnostics.record(category: "notification", event: "email_model_prompt")
        let content = UNMutableNotificationContent()
        content.title = L10n.text("codes.email.modelPrompt.title", fallback: "Download the code model to read codes from email")
        content.body = L10n.text("codes.email.modelPrompt.body", fallback: "Email codes are read only on this Mac. Download it once in Settings.")
        content.userInfo = [openSettingsPaneUserInfoKey: SettingsPane.notifications.rawValue]
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: "bridgey.codes.email-model", content: content, trigger: nil))
    }

    /// Codes stay in memory for ten minutes (the panel card's life); the newest five can be copied.
    private func rememberCode(_ card: LiveCodeCard) {
        liveCodes[card.id] = card
        pruneCodes(now: Date())
        let expiry = DispatchWorkItem { [weak self] in self?.expireCode(card.id) }
        DispatchQueue.main.asyncAfter(deadline: .now() + CodeCards.lifetime, execute: expiry)
    }

    /// Drops expired cards and all but the newest five, then republishes the panel's list.
    private func pruneCodes(now: Date) {
        let kept = Set(CodeCards.kept(Array(liveCodes.values), now: now).map(\.id))
        for id in liveCodes.keys where !kept.contains(id) { forgetCode(id) }
        publishCodes()
    }

    private func expireCode(_ reference: String) {
        forgetCode(reference)
        publishCodes()
    }

    private func forgetCode(_ reference: String) {
        if liveCodes.removeValue(forKey: reference)?.fromMailbox == true {
            UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [mailCodeNotificationIdentifier(reference)])
        }
        dismissedCodes.remove(reference)
        if floatedCode == reference {
            floatedCode = nil
            floatedNotificationIdentifier = nil
            codeFloat.dismiss()
        }
    }

    private func publishCodes() {
        let shown = CodeCards.ordered(liveCodes.values.filter { !dismissedCodes.contains($0.id) })
        if shown != liveCodeCards { liveCodeCards = shown }
    }

    /// Latest or Older for the panel's cards, among every live card (dismissed ones too).
    var liveCodeMarks: [String: CodeCardMark] { CodeCards.marks(Array(liveCodes.values)) }

    /// Copy code (banner, button or panel card): concealed, this Mac only, cleared after 60 s if unchanged.
    func copyCode(reference: String, automatic: Bool = false) {
        guard let card = liveCodes[reference] else { return }
        codeClipboard.copy(card.code)
        var copied = card
        copied.copiedAt = Date()
        copied.copiedAutomatically = automatic
        liveCodes[reference] = copied
        publishCodes()
        codeFloat.markCopied(reference)
        diagnostics.record(category: "notification", event: automatic ? "code_copied_auto" : "code_copied")
    }

    /// A panel card's Dismiss: the card goes; the notification, the copy and the code's other uses stay.
    func dismissLiveCode(_ reference: String) {
        dismissedCodes.insert(reference)
        publishCodes()
    }

    /// Settings > Notifications > Link your phone to this Mac: asks the selected phone to start the
    /// companion link (it shows a notification to tap, then Android's own dialog).
    func requestCompanionLink() {
        guard let current = session, let link = registry.state(for: current.remoteDeviceID), link.remoteSmsCodes else {
            codeLinkStatus = L10n.text("codes.link.unsupported", fallback: "Update Bridgey on the phone to link it.")
            return
        }
        if sendQuickPayload(kind: "codes.link_request", payload: ["version": 1], to: current) {
            let line = L10n.text("codes.link.requested", fallback: "On the phone, tap the Bridgey notification, then Allow.")
            codeLinkStatus = line
            // The phone's notification times out after five minutes; so does this hint.
            DispatchQueue.main.asyncAfter(deadline: .now() + 5 * 60) { [weak self] in
                if self?.codeLinkStatus == line { self?.codeLinkStatus = nil }
            }
        }
    }

    // MARK: Mac actions (draft mac_actions_draft1)

    /// actions.catalog to one phone, when Mac actions is on and granted here and on there.
    private func sendActionsCatalog(to current: Session) {
        guard registry.isActive(current), isFeatureAvailable(.macActions, for: current.remoteDeviceID) else { return }
        _ = sendQuickPayload(kind: "actions.catalog", payload: macActions.catalogPayload(), to: current)
    }

    /// The list, a switch, a grant or Accessibility changed: every phone that may use it hears.
    func sendActionsCatalogs() {
        for (_, current) in registry.broadcastTargets({ id, _ in self.isFeatureAvailable(.macActions, for: id) }) {
            sendActionsCatalog(to: current)
        }
    }

    /// actions.run from a phone: decrypted and replay-checked here, everything else in the host.
    private func receiveActionsMessage(_ message: PairingMessage, in current: Session) {
        guard message.kind == "actions.run", registry.isActive(current), message.sessionId == current.id,
              let key = current.pairingKey, let id = message.messageId, current.acceptMessageID(id),
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key),
              // Strict JSON at most 1 KiB, as the phone writes it (docs/protocol-contract.md).
              let run = MacActionRun.decode(data) else { return }
        macActions.receive(run, deviceID: current.remoteDeviceID, deviceName: current.peerName)
    }

    /// Menu bar panel > Link > Send current browser tab: Safari or Chrome's front tab to the selected phone.
    func sendBrowserTab() {
        guard isFeatureAvailable(.links) else {
            quickActionsStatus(L10n.text("browser.unavailable", fallback: "Links are unavailable on one of your devices"))
            return
        }
        browserTab.currentTab { [weak self] result in
            guard let self else { return }
            switch result {
            case let .success(link): self.quickActions.sendLink(link)
            case .failure(.noBrowser):
                self.quickActionsStatus(L10n.text("browser.none", fallback: "Open Safari or Chrome first"))
            case .failure(.noTab):
                self.quickActionsStatus(L10n.text("browser.noTab", fallback: "The front browser tab has no web address"))
            case .failure(.automation):
                self.quickActionsStatus(L10n.text("browser.automation", fallback: "Allow Bridgey to control the browser in System Settings > Privacy & Security > Automation"))
            }
        }
    }

    private func quickActionsStatus(_ text: String) { quickActions.showStatus(text) }

    // MARK: Update all (draft updates_draft1)

    /// A phone's features.update showed `updates_draft1`: send it this Mac's status now.
    var updatesPeerReady: (_ deviceID: String) -> Void = { _ in }
    /// A phone's `updates.status` (also kept in its link state).
    var updatesStatusReceived: (_ deviceID: String, _ status: PeerUpdateStatus) -> Void = { _, _ in }
    /// A phone asks this Mac to update itself. Returns the answer this Mac sends.
    var updatesStartReceived: (_ deviceID: String, _ request: UpdateStartRequest) -> UpdateStartResult = { _, request in
        UpdateStartResult(requestID: request.requestID, refusal: .manual)
    }
    /// A phone answered this Mac's `updates.start`.
    var updatesResultReceived: (_ deviceID: String, _ result: UpdateStartResult) -> Void = { _, _ in }
    var updatesPhoneDisconnected: (_ deviceID: String) -> Void = { _ in }

    /// The phone advertised `updates_draft1` in its latest map (this Mac always does).
    func phoneSupportsUpdates(_ deviceID: String) -> Bool { registry.state(for: deviceID)?.remoteUpdates == true }

    /// `updates.status` to one phone, only while its latest map shows the key.
    @discardableResult
    func sendUpdatesStatus(_ status: PeerUpdateStatus, to deviceID: String) -> Bool {
        guard phoneSupportsUpdates(deviceID), let current = registry.session(for: deviceID) else { return false }
        return sendQuickPayload(kind: "updates.status", payload: status.payload, to: current)
    }

    /// `updates.start` to one phone (Update all, or Retry for that phone).
    @discardableResult
    func sendUpdatesStart(_ request: UpdateStartRequest, to deviceID: String) -> Bool {
        guard phoneSupportsUpdates(deviceID), let current = registry.session(for: deviceID) else { return false }
        // Only a device that shows mesh_draft1 hears which run this is.
        var request = request
        if registry.state(for: deviceID)?.remoteMesh != true {
            request.runID = nil
            request.forward = false
        }
        return sendQuickPayload(kind: "updates.start", payload: request.payload, to: current)
    }

    /// The Update all messages: decrypted, replay-checked and bounded; a malformed one is dropped and the
    /// session stays. A start from a phone whose map does not show the key is dropped without an answer.
    private func receiveUpdatesMessage(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id,
              let key = current.pairingKey, let id = message.messageId, current.acceptMessageID(id),
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { return }
        let phoneID = current.remoteDeviceID
        guard phoneSupportsUpdates(phoneID) else { return }
        switch message.kind {
        case "updates.status":
            guard let status = PeerUpdateStatus.decode(data) else { return }
            registry.update(phoneID) {
                $0.updateStatus = status
                $0.smsPlatform = status.platform
            }
            publish()
            updatesStatusReceived(phoneID, status)
        case "updates.start":
            guard let request = UpdateStartRequest.decode(data) else { return }
            let answer = updatesStartReceived(phoneID, request)
            diagnostics.record(category: "updates", event: "start_received", outcome: answer.refusal?.rawValue ?? "accepted", device: phoneID)
            _ = sendQuickPayload(kind: "updates.result", payload: answer.payload, to: current)
        default:
            guard let result = UpdateStartResult.decode(data) else { return }
            updatesResultReceived(phoneID, result)
        }
    }

    /// focus.state from a phone: its Do Not Disturb, applied only when Follow is on here.
    private func receiveFocusState(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id,
              let key = current.pairingKey, let id = message.messageId, current.acceptMessageID(id),
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key),
              let active = decodeFocusState(data),
              // Only a phone that advertised focus_sync_draft1 in its features.update is followed.
              registry.state(for: current.remoteDeviceID)?.remoteFocusSync == true else { return }
        focusSync.received(active: active, from: current.remoteDeviceID)
    }

    /// Settings sync's transport, names, permission checks, activity item and banner.
    private func wireSettingsSync() {
        settingsSync.send = { [weak self] id, kind, payload, messageID in
            guard let self, let current = self.registry.session(for: id), self.registry.isActive(current), let key = current.pairingKey,
                  let data = try? JSONSerialization.data(withJSONObject: payload), data.count <= SettingsSyncLimits.payloadBytes,
                  let encrypted = try? encrypt(data, key: key) else { return false }
            current.send(PairingMessage(kind: kind, sessionId: current.id, messageId: messageID, nonce: encrypted.nonce, ciphertext: encrypted.ciphertext))
            return true
        }
        settingsSync.remoteEnabled = { [weak self] id in self?.registry.state(for: id)?.remoteSettingsSync == true }
        settingsSync.peerIsMac = { [weak self] id in self?.registry.state(for: id)?.remoteHandoffTakeover == true }
        // Never a guest or a restricted device; and one paired by link takes no part in relays.
        settingsSync.connectedPhones = { [weak self] in
            guard let self else { return [] }
            let mesh = self.meshPeers
            return self.registry.connectedIDs.filter { mesh.syncs($0) }
        }
        settingsSync.relaysWith = { [weak self] id in self?.meshPeers.relays(id) ?? false }
        settingsSync.peerName = { [weak self] id in self?.settingsSyncPeerName(id) ?? "" }
        // Permissions are never granted remotely: a synced feature that is on here but lacks one waits.
        // Focus sharing needs no permission on the Mac (the Focus filter and the Shortcuts action report it).
        settingsSync.lacksPermission = { [weak self] key in
            guard let self else { return false }
            switch key {
            case .featureNotifications: return !self.notificationsAuthorized
            case .featureRemoteInput: return !self.remoteInput.accessibilityTrusted
            case .codesEnabled: return self.codesSyncGate.pending
            default: return false
            }
        }
        settingsSync.onSwitchChange = { [weak self] in self?.sendFeatureState() }
        codesSyncGate.onChange = { [weak self] in self?.settingsSync.permissionsChanged() }
        settingsSync.onQuestionsChange = { [weak self] in
            guard let self else { return }
            self.syncQuestionWindows.update(questions: self.settingsSync.questions, name: { [weak self] in $0 == SettingsSyncController.listQuestion ? nil : self?.settingsSyncPeerName($0) ?? "" },
                                            reduceMotion: self.settings.reduceMotion) { [weak self] id, use in self?.settingsSync.answer(id, use: use) }
        }
        settings.$codesEnabled
            .sink { [weak self] on in self?.codesSyncGate.codesChanged(on: on) }
            .store(in: &settingsSyncCancellables)
        settings.$codesEnabled.combineLatest(settings.$codesEmail)
            .sink { [weak self] enabled, emailEnabled in
                self?.codeReadPermissions.update(enabled: enabled, emailEnabled: emailEnabled)
            }
            .store(in: &settingsSyncCancellables)
        // email_codes_draft1 follows Codes from messages and Also read codes in email: phones learn at once.
        settings.$codesEnabled.combineLatest(settings.$codesEmail)
            .map { $0 && $1 }
            .removeDuplicates()
            .dropFirst()
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in self?.sendFeatureState() }
            .store(in: &settingsSyncCancellables)
        settingsSync.onApplied = { [weak self] id, content in
            guard let self else { return }
            self.recordActivity(.settingsSynced, deviceID: id, deviceName: self.settingsSyncPeerName(id), content: content)
        }
        settingsSync.onTurnedOn = { [weak self] id, key, waiting in
            guard let self else { return }
            let content = UNMutableNotificationContent()
            content.title = String(format: L10n.text("sync.banner.title", fallback: "%1$@ turned on from %2$@"), key.name, self.settingsSyncPeerName(id))
            content.body = waiting
                ? L10n.text("sync.banner.waiting", fallback: "Needs permission on this Mac: open Settings to allow it.")
                : L10n.text("sync.banner.body", fallback: "Turn it off in Settings if you did not expect it.")
            UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: "bridgey.settings-sync.\(key.rawValue)", content: content, trigger: nil))
        }
        settingsSync.onEvent = { [weak self] event, outcome, id in
            self?.diagnostics.record(category: "settings_sync", event: event, outcome: outcome ?? "ok", device: id)
        }
        Publishers.Merge($notificationsAuthorized.map { _ in () }, remoteInput.$accessibilityTrusted.map { _ in () })
            .dropFirst(2)
            .receive(on: DispatchQueue.main)
            .sink { [weak self] in self?.settingsSync.permissionsChanged() }
            .store(in: &settingsSyncCancellables)
        // Permissions change in System Settings: check again whenever Bridgey comes to the front.
        NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)
            .sink { [weak self] _ in
                guard let self else { return }
                self.refreshNotificationAuthorization()
                self.remoteInput.refreshAccessibility()
                self.settingsSync.permissionsChanged()
                self.account.becameActive()
                if self.waitingForTailscaleReturn {
                    self.waitingForTailscaleReturn = false
                    Task { [weak self] in await self?.refreshTailnet() }
                }
            }
            .store(in: &settingsSyncCancellables)
    }

    private func settingsSyncPeerName(_ id: String) -> String {
        registry.connections.first { $0.id == id }?.name ?? trustedDevices.first { $0.id == id }?.name ?? ""
    }

    /// settings.* from a phone: replay-checked and decrypted here (a payload that does not decrypt closes
    /// the session, docs/protocol-contract.md rule 8); the controller checks limits and the rules.
    private func receiveSettingsMessage(_ message: PairingMessage, in current: Session) throws {
        guard registry.isActive(current), message.sessionId == current.id, let key = current.pairingKey,
              let id = message.messageId, current.acceptMessageID(id) else { return }
        guard let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { throw PairingError.invalidMessage }
        let limit = message.kind == SettingsSyncKinds.snapshot || message.kind == SettingsSyncKinds.update
            ? SettingsSyncLimits.payloadBytes : SettingsSyncLimits.replyBytes
        // An oversized snapshot or update is answered invalid_message by the decoder; an oversized reply is dropped.
        guard data.count <= limit || limit == SettingsSyncLimits.payloadBytes else { return }
        settingsSync.receive(kind: message.kind, messageID: id, plaintext: data, from: current.remoteDeviceID)
    }

    /// camera.status from a phone, for this Mac's open request.
    private func receiveCameraStatus(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id,
              let key = current.pairingKey, let id = message.messageId, current.acceptMessageID(id),
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key),
              let decoded = decodeCameraStatus(data) else { return }
        camera.received(status: decoded.status.rawValue, requestID: decoded.requestID, from: current.remoteDeviceID, phoneName: current.peerName)
    }

    /// screen.status from a phone, for this Mac's open request (the shared message ID window).
    private func receiveScreenStatus(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id,
              let key = current.pairingKey, let id = message.messageId, current.acceptMessageID(id),
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key),
              let decoded = decodeScreenStatus(data) else { return }
        phoneScreen.received(status: decoded.status, requestID: decoded.requestID, from: current.remoteDeviceID, phoneName: current.peerName,
                             needs: decoded.needs)
    }

    /// screen.start: outside the message ID window (the stream's own sequence guards it). A payload that
    /// does not decrypt is dropped and the session stays.
    private func receiveScreenStart(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id, let key = current.pairingKey,
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { return }
        phoneScreen.receiveStart(data, from: current.remoteDeviceID, phoneName: current.peerName, key: key, sessionID: current.id)
    }

    /// Frames, stats and the phone's stop: handed to the stream's queue still encrypted.
    private func receiveScreenStream(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id,
              let nonce = message.nonce, let ciphertext = message.ciphertext else { return }
        phoneScreen.receiveStream(kind: message.kind, nonce: nonce, ciphertext: ciphertext, from: current.remoteDeviceID)
    }

    /// The phone shares its screen with Macs and Show phone screens is on here.
    func screenAvailable(for id: String) -> Bool {
        guard phoneScreen.enabled, let link = registry.state(for: id), link.remoteScreen else { return false }
        // Computers show the same key because they can watch a phone; they have no screen to give this way.
        return !["macos", "windows", "linux"].contains(browserPlatform(id, link: link))
    }

    /// Show Screen in a device's menu: the request ID, if one was sent.
    @discardableResult
    func showPhoneScreen(with id: String? = nil) -> String? {
        guard let target = id ?? registry.target(selected: selectedDeviceID), screenAvailable(for: target) else { return nil }
        return phoneScreen.request(from: target, phoneName: intentName(target))
    }

    /// The phone takes photos for this Mac and Files is on for it.
    func cameraAvailable(for id: String) -> Bool {
        registry.state(for: id)?.remoteCamera == true && isFeatureAvailable(.files, for: id)
    }

    /// Take a Photo in a device's menu, or the Shortcuts action: the request ID, if sent.
    @discardableResult
    func takePhoto(with id: String? = nil) -> String? {
        guard let target = id ?? registry.target(selected: selectedDeviceID), cameraAvailable(for: target) else { return nil }
        return camera.request(from: target, phoneName: intentName(target))
    }

    // MARK: Shortcuts and Siri (App Intents)

    /// Paired phones for the Shortcuts phone picker.
    func intentPhones() -> [PhoneEntity] {
        trustedDevices.map { PhoneEntity(id: $0.id, name: $0.name) }
    }

    /// The connected phone an intent aims at: the named one, else the panel's selection.
    func intentTarget(_ id: String?) -> String? {
        if let id { return registry.session(for: id) != nil ? id : nil }
        return registry.target(selected: selectedDeviceID)
    }

    func intentName(_ id: String) -> String {
        connectedPhones.first { $0.id == id }?.name ?? trustedName(id)
    }

    func intentBattery(for id: String) -> PhoneBatteryEntity? {
        guard isFeatureAvailable(.battery, for: id), let battery = registry.state(for: id)?.battery else { return nil }
        return PhoneBatteryEntity(id: id, phone: intentName(id), level: battery.level, charging: battery.isCharging)
    }

    /// Runs a single-phone action aimed at `id`, then puts the panel's selection back. The panel
    /// keeps its link card: a temporary target change does not reset quick actions.
    @discardableResult
    func withIntentTarget<T>(_ id: String, _ body: () -> T) -> T {
        let previous = selectedDeviceID
        let previousTarget = publishedTarget
        selectedDeviceID = id
        publishedTarget = registry.target(selected: id)
        publish()
        let result = body()
        selectedDeviceID = previous
        publishedTarget = previousTarget
        publish()
        return result
    }

    /// Send text to phone: the phone's clipboard, without touching this Mac's pasteboard.
    func sendText(_ text: String, to id: String) -> Bool {
        guard let current = registry.session(for: id), registry.isActive(current), isFeatureAvailable(.clipboard, for: id),
              !text.isEmpty, clipboardTextFits(text) else { return false }
        sendClipboardContent(text: text, html: nil, concealed: false, automatic: false, to: [current], copied: false)
        return true
    }

    // MARK: Connection health

    /// Reset > Activity and logs: round trips, the last disconnect and today's reconnects go; whether each
    /// phone is connected now, its route and who dialled stay.
    func clearConnectionHealth() {
        for id in healthRecords.keys {
            healthRecords[id]?.roundTrips = HeartbeatRoundTrips()
            healthRecords[id]?.lastDropReason = nil
            healthRecords[id]?.lastDropAt = nil
            healthRecords[id]?.reconnects = DailyCounter()
        }
        publishHealth()
    }

    func healthSnapshot(for id: String) -> ConnectionHealthSnapshot {
        ConnectionHealthSnapshot(
            deviceID: id, record: healthRecords[id], connected: registry.session(for: id) != nil,
            discoveryVisible: lastPeers.contains { $0.deviceIDHint == id }, discovery: discoveryHealth(), now: Date()
        )
    }

    private func publishHealth() {
        var snapshots: [String: ConnectionHealthSnapshot] = [:]
        for id in trustedDeviceIDs { snapshots[id] = healthSnapshot(for: id) }
        if snapshots != connectionHealth { connectionHealth = snapshots }
    }

    /// codes.* (sms_codes_draft1): code access reports and the companion link's advertising.
    // MARK: Agent devices (agents_mirror_draft1, AgentsMirror.swift)

    /// Connected phones whose session carries the agents mirror: their agents can be changed from here.
    var agentsMirrorPhones: Set<String> {
        Set(connectedPhones.filter(\.state.remoteAgentsMirror).map(\.id))
    }

    /// Permissions agents on connected phones are waiting for, for the panel. Settings > Devices answers them.
    var agentsWaiting: [AgentWaiting] { agentsMirror.waiting(on: agentsMirrorPhones) }

    /// agents.state and codes.read from a phone that advertised the mirror. A malformed payload is dropped; the
    /// session stays.
    private func receiveAgentsMirrorMessage(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id,
              let key = current.pairingKey, let id = message.messageId, current.acceptMessageID(id),
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { return }
        let phoneID = current.remoteDeviceID
        guard registry.state(for: phoneID)?.remoteAgentsMirror == true else { return }
        switch message.kind {
        case "agents.state":
            guard let agents = AgentsMirrorWire.agentsState(data) else {
                diagnostics.record(category: "agents", event: "state_rejected")
                return
            }
            let waiting = agentsWaiting
            agentsMirror.received(agents, from: phoneID)
            if agentsWaiting != waiting { objectWillChange.send() }
            registry.update(phoneID) { $0.agentsStateReceived = true }
            publish()
            BridgeyLog.pairing.notice("agents state peer=\(shortDeviceID(phoneID), privacy: .public) agents=\(agents.count, privacy: .public) codes=\(AgentsMirrorRules.sendsCodesFound(peerSupports: true, stateThisSession: true, agents: agents, now: Date()), privacy: .public)")
        case "codes.read":
            guard let read = AgentsMirrorWire.codesRead(data) else {
                diagnostics.record(category: "agents", event: "codes_read_rejected")
                return
            }
            agentsMirror.record(read, phoneID: phoneID)
            diagnostics.record(category: "agents", event: "codes_read", outcome: read.source.rawValue)
        default:
            break
        }
    }

    /// A code this Mac shows from `phoneID`'s text message or mail goes back to that phone for its agents, only while
    /// the phone's latest agents.state lists an agent with Codes on. Never logged.
    private func sendCodesFound(_ payload: RemoteNotificationPayload, code: String, channel: CodeChannel, sender: String, to phoneID: String) {
        let link = registry.state(for: phoneID)
        guard AgentsMirrorRules.sendsCodesFound(peerSupports: link?.remoteAgentsMirror == true, stateThisSession: link?.agentsStateReceived == true,
                                                agents: agentsMirror.agents(on: phoneID), now: Date()),
              let current = registry.session(for: phoneID),
              let app = AgentsMirrorWire.app(packageName: payload.packageName, channel: channel) else { return }
        let posted = payload.timestamp > 0 ? payload.timestamp : unixMillis(Date())
        guard let data = AgentsMirrorWire.codesFound(foundId: UUID().uuidString.lowercased(), code: code, service: sender,
                                                     serviceKey: codeServiceKey(sender), source: channel, app: app,
                                                     notificationId: payload.notificationId, postedAt: posted),
              let object = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else {
            diagnostics.record(category: "agents", event: "codes_found_skipped")
            return
        }
        let sent = sendQuickPayload(kind: "codes.found", payload: object, to: current)
        diagnostics.record(category: "agents", event: "codes_found", outcome: sent ? "sent" : "failed")
        if TestInstance.enabled, sent { testCodesFoundSent += 1 }
    }

    private func notificationSessionCurrent(_ ticket: NotificationPresentationTicket, deviceID: String) -> Bool {
        guard let current = registry.session(for: deviceID), current.id == ticket.sessionID else { return false }
        return registry.isActive(current) && featureEnabled(.notifications, current: current) &&
            registry.state(for: deviceID)?.remoteFeatures[.notifications] != false
    }

    private func notificationAlertAllowed(_ ticket: NotificationPresentationTicket, deviceID: String) -> Bool {
        notificationSessionCurrent(ticket, deviceID: deviceID) && notificationPresentations.allowsAlert(ticket)
    }

    private func retractNotificationPresentation(_ identifier: String) {
        let center = UNUserNotificationCenter.current()
        center.removeDeliveredNotifications(withIdentifiers: [identifier])
        center.removePendingNotificationRequests(withIdentifiers: [identifier])
        if floatedNotificationIdentifier == identifier {
            floatedNotificationIdentifier = nil
            floatedCode = nil
            codeFloat.dismiss()
        }
    }

    /// A switch in Servers paired with <phone>: the phone applies it and answers with agents.state. The switch shows the change
    /// until then, and goes back after five seconds without an answer.
    func setAgentGrant(phone phoneID: String, agent agentID: String, key: AgentGrantKey, on: Bool, window: AgentGrantWindow?) {
        guard registry.state(for: phoneID)?.remoteAgentsMirror == true, let current = registry.session(for: phoneID) else { return }
        let requestID = UUID().uuidString.lowercased()
        guard let payload = AgentsMirrorWire.grantSet(requestId: requestID, deviceId: agentID, key: key, on: on, window: window),
              sendQuickPayload(kind: "agents.grant_set", payload: payload, to: current) else { return }
        agentsMirror.setPending(phone: phoneID, agent: agentID, key: key, on: on, requestId: requestID)
        diagnostics.record(category: "agents", event: "grant_set", outcome: on ? "on" : "off", detail: key.rawValue)
    }

    private func receiveCodesMessage(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id,
              let key = current.pairingKey, let id = message.messageId, current.acceptMessageID(id),
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key),
              let payload = CodesWire.payload(data) else { return }
        let phoneID = current.remoteDeviceID
        switch message.kind {
        case "codes.status":
            guard let wire = payload["status"] as? String, let status = CodeAccessStatus(wire: wire) else { return }
            registry.update(phoneID) { $0.codeAccess = status }
            if status == .allowed { codeLinkStatus = nil }
            publish()
        case "codes.advertise":
            // Codes from messages must be on here, and the Bluetooth advertisement starts at most every 10 seconds.
            guard settings.isEnabled(.notifications, for: phoneID), settings.codesEnabled,
                  Date().timeIntervalSince(lastCodesAdvertiseAt) >= 10,
                  let raw = payload["serviceUuid"] as? String, let uuid = UUID(uuidString: raw) else { return }
            lastCodesAdvertiseAt = Date()
            let waiting = L10n.text("codes.link.advertising", fallback: "Waiting for the phone. Tap Allow there.")
            codeLinkStatus = waiting
            DispatchQueue.main.asyncAfter(deadline: .now() + CompanionLinkAdvertiser.duration + 30) { [weak self] in
                if self?.codeLinkStatus == waiting { self?.codeLinkStatus = nil }
            }
            companionAdvertiser.start(uuid: uuid, localName: "Bridgey") { [weak self, weak current] failure in
                guard let self, let current else { return }
                var reply: [String: Any] = ["version": 1, "serviceUuid": raw, "ok": failure == nil]
                if let failure {
                    reply["reason"] = failure.rawValue
                    self.codeLinkStatus = companionAdvertiseFailureText(failure)
                }
                _ = self.sendQuickPayload(kind: "codes.advertise_result", payload: reply, to: current)
            }
        case "codes.advertise_stop":
            guard let uuid = CodesWire.advertiseStop(payload) else { return }
            companionAdvertiser.stop(uuid: uuid)
            // Linked, cancelled or failed: the phone shows what happened; the row goes back to the status.
            codeLinkStatus = nil
        default:
            break
        }
    }

    /// Code access for Settings: the selected phone's report, or why there is none.
    var codeAccessForSelectedPhone: CodeAccessDisplay {
        guard let current = session, let link = registry.state(for: current.remoteDeviceID) else { return .noPhone }
        guard link.remoteSmsCodes else { return .phoneTooOld }
        return link.codeAccess.map(CodeAccessDisplay.status) ?? .waiting
    }

    func performRemoteCallAction(_ action: RemoteCallAction) {
        guard let call = remoteCall else { return }
        performRemoteCallAction(action, for: call)
    }

    private func performRemoteCallAction(_ action: RemoteCallAction, for call: RemoteCallStatus) {
        guard activeRemoteCalls.contains(notificationID: call.notificationID, deviceID: call.deviceID),
              call.actions.contains(where: { $0.id == action.id }) else { return }
        // Answering or declining from the Mac stops the ring right away; the phone confirms the rest.
        let identity = callOverlayIdentity(call.notificationID, deviceID: call.deviceID)
        let role = callActionRole(action.title)
        silencedCallIdentities.insert(identity)
        if role == .end, call.type == "incoming" { declinedCallIdentities.insert(identity) }
        logCall("action", call, reason: String(describing: role))
        refreshCallRinging()
        let reachable = registry.session(for: call.deviceID).map { registry.isActive($0) && featureEnabled(.notifications, current: $0) } ?? false
        performAndroidNotificationAction(
            call.notificationID,
            deviceID: call.deviceID,
            actionToken: action.id,
            replyText: nil,
            source: nil
        )
        // Other actions (speaker, mute) change nothing the phone reports, so there is nothing to wait for.
        if role != .other { followCallAction(CallCardProgress(call: call, actionID: action.id, role: role, state: reachable ? .waiting : .failed)) }
    }

    private func followCallAction(_ progress: CallCardProgress) {
        lostCall = nil
        callProgress = progress
        publishRemoteCall()
        guard progress.state == .waiting else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + CallCardProgress.patience) { [weak self] in
            guard let self, self.callProgress == progress else { return }
            self.declinedCallIdentities.remove(self.callOverlayIdentity(progress.notificationID, deviceID: progress.deviceID))
            self.callProgress = progress.failing
            self.publishRemoteCall()
        }
    }

    /// The phone went away before it did what was asked: the card says so for a moment instead of vanishing.
    private func keepLostCall(_ call: RemoteCallStatus, _ progress: CallCardProgress) {
        let lost = RemoteCallStatus(notificationID: call.notificationID, deviceID: call.deviceID, applicationName: call.applicationName,
                                    caller: call.caller, detail: call.detail, type: call.type, actions: [],
                                    presentation: call.presentation, deviceName: call.deviceName)
        lostCall = lost
        callProgress = progress.failing
        DispatchQueue.main.asyncAfter(deadline: .now() + CallCardProgress.lostCardTime) { [weak self] in
            guard let self, self.lostCall == lost else { return }
            self.dropLostCall()
            self.publishRemoteCall()
        }
    }

    private func dropLostCall() {
        guard lostCall != nil else { return }
        lostCall = nil
        callProgress = nil
    }

    /// Hide is the only way the call card leaves the screen before the call ends; the menu bar
    /// panel keeps the call. Hiding also stops the ring for that call.
    func hideCallOverlay() {
        if let call = activeRemoteCalls.mostRelevantPresented {
            let identity = callOverlayIdentity(call.notificationID, deviceID: call.deviceID)
            hiddenCallOverlayIdentities.insert(identity)
            silencedCallIdentities.insert(identity)
            logCall("overlay_hidden", call, reason: "user")
        }
        dropLostCall()
        callOverlayWindow.hide()
        refreshCallRinging()
    }

    /// Settings > Calls > Ring for incoming calls changed.
    func refreshCallRinging() {
        let ringing = ringingRemoteCallIdentities(
            activeRemoteCalls.all,
            enabled: settings.ringForIncomingCalls,
            silenced: silencedCallIdentities
        ) { self.callOverlayIdentity($0.notificationID, deviceID: $0.deviceID) }
        callRinger.update(ringing: !ringing.isEmpty)
    }

    private func updateRemoteCall(_ payload: RemoteNotificationPayload, deviceID: String) {
        guard let callType = normalizedRemoteCallType(payload.callType) else { return }
        let identity = callOverlayIdentity(payload.notificationId, deviceID: deviceID)
        clearCallStatus()
        let actions = (payload.actions ?? []).filter { !$0.allowsReply }.prefix(4).map {
            RemoteCallAction(id: $0.actionToken, title: $0.title)
        }
        var previous = activeRemoteCalls.all.first {
            $0.deviceID == deviceID && $0.notificationID == payload.notificationId
        }
        if let ending = previous,
           isNewCallOnSameNotification(
               previous: ending,
               pendingRemoval: activeRemoteCalls.isPendingRemoval(notificationID: ending.notificationID, deviceID: deviceID),
               caller: payload.title
           ) {
            // Dialers post every call under one notification, so the phone sends one id for all of
            // them: a different caller while the last call's card was going is a new call, and the
            // last call's hide, silence and history must not carry over.
            activeRemoteCalls.remove(notificationID: ending.notificationID, deviceID: deviceID)
            forgetCallIdentity(ending, ended: true)
            logCall("ended", ending, reason: "replaced")
            previous = nil
        }
        let previousType = previous?.type
        let resumed = activeRemoteCalls.update(RemoteCallStatus(
            notificationID: payload.notificationId,
            deviceID: deviceID,
            applicationName: payload.applicationName,
            caller: payload.title,
            detail: remoteCallDetail(payload.text, type: callType),
            type: callType,
            actions: actions,
            presentation: payload.presentation ?? .alert,
            deviceName: registry.session(for: deviceID)?.peerName ?? trustedName(deviceID)
        ))
        if resumed {
            logCall("removal_cancelled", notificationID: payload.notificationId, deviceID: deviceID, reason: "reposted")
        }
        if previousType != callType {
            logCall(
                previousType == nil ? "shown" : "state",
                notificationID: payload.notificationId, deviceID: deviceID, reason: callType, caller: payload.title
            )
        }
        publishRemoteCall()
        if !recordedCallIdentities.contains(identity) {
            recordedCallIdentities.insert(identity)
            let name = trustedDevices.first { $0.id == deviceID }?.name ?? session?.peerName ?? ""
            let caller = payload.title.trimmingCharacters(in: .whitespacesAndNewlines)
            recordActivity(.callShown, deviceID: deviceID, deviceName: name, preview: caller.isEmpty ? nil : caller)
            if callType == "incoming" { ringingCallItems[identity] = activity.items.first?.id }
        }
        // Answered, here or on the phone.
        if callType == "ongoing" { ringingCallItems.removeValue(forKey: identity) }
        // With ringing off, an incoming call still beeps once (the ring itself is in refreshCallRinging).
        if payload.presentation != .quiet, callType == "incoming", !settings.ringForIncomingCalls, !audibleCallIdentities.contains(identity) {
            NSSound.beep()
            audibleCallIdentities.insert(identity)
        }
    }

    /// Only call events reach this: an ordinary notification never shows, hides or moves the card.
    private func publishRemoteCall() {
        remoteCall = activeRemoteCalls.mostRelevant
        // New-protocol peers are handled by their minimal call state. Older/nonparticipating
        // peers retain the explicit selected-player/no-autoplay policy, without duplicate Pause.
        let legacySources = Set(activeRemoteCalls.all.filter {
            remoteCallPausesMedia($0.type) && !callMedia.handlesCalls(from: $0.deviceID)
        }.map(\.deviceID))
        mediaController.callChanged(active: !legacySources.isEmpty)
        callMedia.setLegacySources(mediaController.pauseForCalls ? legacySources : [])
        if lostCall == nil, let progress = callProgress, !activeRemoteCalls.all.contains(where: progress.isAbout) { callProgress = nil }
        if let call = activeRemoteCalls.mostRelevantPresented,
           !hiddenCallOverlayIdentities.contains(callOverlayIdentity(call.notificationID, deviceID: call.deviceID)) {
            dropLostCall()
            callOverlayWindow.show(call, progress: callProgress.flatMap { $0.isAbout(call) ? $0 : nil })
        } else if let lostCall {
            callOverlayWindow.show(lostCall, progress: callProgress)
        } else {
            callOverlayWindow.hide()
        }
        refreshCallRinging()
    }

    private func callMediaPermitted(_ current: Session) -> Bool {
        guard registry.isActive(current), current.remoteProtocol >= 2, current.envelopeKey != nil,
              !settings.isAgent(current.remoteDeviceID),
              let link = registry.state(for: current.remoteDeviceID), link.featureStateReceived else { return false }
        return isFeatureAvailable(.callQuiet, for: current.remoteDeviceID)
    }

    private func refreshCallMediaPeer(_ current: Session) {
        callMedia.peerReady(current.remoteDeviceID, sessionID: current.id, permitted: callMediaPermitted(current))
    }

    private func refreshCallMediaPeers() {
        for id in registry.connectedIDs {
            if let current = registry.session(for: id) { refreshCallMediaPeer(current) }
        }
    }

    /// admitFrame has already verified the protocol-2 sender's envelope tag. The draft is
    /// additionally current-session, replay, ACL, decryption, strict-key and byte-limit gated.
    private func receiveCallMedia(_ message: PairingMessage, in current: Session) throws {
        guard callMediaPermitted(current), message.sessionId == current.id,
              let messageID = message.messageId, current.acceptMessageID(messageID),
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let key = current.pairingKey else { return }
        guard let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else {
            throw PairingError.invalidMessage
        }
        if message.kind == "calls.quiet_state" {
            guard let state = CallMediaStatePacket.decode(plaintext) else { return }
            callMedia.receiveState(state, from: current.remoteDeviceID, sessionID: current.id)
            publishRemoteCall()
        } else {
            guard let result = CallMediaResultPacket.decode(plaintext) else { return }
            callMedia.receiveResult(result, from: current.remoteDeviceID, sessionID: current.id)
        }
    }

    /// Call lifecycle for the unified log and the exported diagnostics. Diagnostics get the event,
    /// reason and 8-character ids only; the local log adds the caller when Logging allows it
    /// (numbers masked unless "Include phone numbers" is on).
    private func logCall(_ event: String, notificationID: String, deviceID: String, reason: String, caller: String? = nil) {
        BridgeyLog.line(BridgeyLog.calls, LogLines.call(
            BridgeyLog.policy, event: event, id: notificationID, peer: deviceID, reason: reason, caller: caller
        ))
        diagnostics.record(category: "call", event: event, device: deviceID, detail: reason)
    }

    private func logCall(_ event: String, _ call: RemoteCallStatus, reason: String) {
        logCall(event, notificationID: call.notificationID, deviceID: call.deviceID, reason: reason)
    }

    // MARK: Activity stream

    func clearActivity() {
        activity.clear()
        clearClipboardCache()
    }

    private func pasteboardIsConcealed(_ pasteboard: NSPasteboard) -> Bool {
        clipboardTypesAreSecret((pasteboard.types ?? []).map(\.rawValue))
    }

    private func recordActivity(
        _ kind: ActivityKind,
        in current: Session,
        fileName: String? = nil,
        preview: String? = nil,
        appName: String? = nil,
        packageName: String? = nil,
        sensitive: Bool = false,
        automatic: Bool = false,
        transferID: String? = nil
    ) {
        recordActivity(
            kind, deviceID: current.remoteDeviceID, deviceName: current.peerName,
            fileName: fileName, preview: preview, appName: appName, packageName: packageName, sensitive: sensitive, automatic: automatic,
            transferID: transferID
        )
    }

    private func recordActivity(
        _ kind: ActivityKind,
        deviceID: String?,
        deviceName: String,
        fileName: String? = nil,
        preview: String? = nil,
        appName: String? = nil,
        packageName: String? = nil,
        sensitive: Bool = false,
        automatic: Bool = false,
        count: Int = 1,
        bytes: Int64? = nil,
        content: String? = nil,
        transferID: String? = nil
    ) {
        activity.record(
            kind,
            deviceID: deviceID?.isEmpty == false ? deviceID : nil,
            deviceName: deviceName,
            fileName: fileName,
            preview: preview,
            appName: appName,
            sensitive: sensitive,
            automatic: automatic,
            count: count,
            bytes: bytes,
            content: content,
            packageName: packageName,
            transferID: transferID,
            previews: settings.showActivityPreviews
        )
    }

    // MARK: Alert rows: dismiss, mute and stop forwarding (NotificationAppOff.swift)

    /// Dismiss on a stream row (the button, the menu or a swipe).
    func dismissActivity(_ id: Int64) {
        activity.remove(id: id)
    }

    /// Mute <App> on this Mac. Its alert rows leave the stream as well.
    func muteAlertApp(_ item: ActivityItem) {
        guard item.kind == .notificationsShown, let packageName = item.packageName else { return }
        settings.muteAlertApp(packageName, name: item.appName ?? packageName)
        activity.removeAlerts(packageName: packageName)
    }

    /// Stop forwarding is offered only while the phone's latest map shows notification_app_off_draft1.
    func notificationAppOffAvailable(for deviceID: String?) -> Bool {
        guard let deviceID, let current = registry.session(for: deviceID), registry.isActive(current), current.pairingKey != nil,
              featureEnabled(.notifications, current: current) else { return false }
        return registry.state(for: deviceID)?.remoteNotificationAppOff == true
    }

    /// Stop forwarding <App>: the phone turns the app off in its Notification apps list, so no device gets it.
    func stopForwardingAlertApp(_ item: ActivityItem) {
        guard item.kind == .notificationsShown, let packageName = item.packageName, let deviceID = item.deviceID else { return }
        let app = item.appName ?? packageName
        guard notificationAppOffAvailable(for: deviceID), let current = registry.session(for: deviceID), let key = current.pairingKey else {
            showNotificationAppStatus(String(format: L10n.text("stream.appOff.unavailable", fallback: "Connect %@ to stop forwarding"), item.deviceName))
            return
        }
        let requestID = UUID().uuidString.lowercased()
        guard let data = try? JSONEncoder().encode(NotificationAppOffRequest(requestId: requestID, packageName: packageName)),
              let sealed = try? encrypt(data, key: key) else { return }
        notificationAppOffRequests[requestID] = (deviceID, app, current.peerName)
        current.send(PairingMessage(kind: NotificationAppOffKinds.request, sessionId: current.id, messageId: UUID().uuidString.lowercased(),
                                    nonce: sealed.nonce, ciphertext: sealed.ciphertext))
        showNotificationAppStatus(String(format: L10n.text("stream.appOff.sending", fallback: "Asking %1$@ to stop forwarding %2$@\u{2026}"),
                                         current.peerName, app))
        DispatchQueue.main.asyncAfter(deadline: .now() + 10) { [weak self] in
            guard let self, let pending = self.notificationAppOffRequests.removeValue(forKey: requestID) else { return }
            self.showNotificationAppStatus(String(format: L10n.text("stream.appOff.noAnswer", fallback: "%@ didn\u{2019}t answer. Try again."), pending.phone))
        }
    }

    private func receiveNotificationAppOffResult(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id,
              let key = current.pairingKey, let id = message.messageId, current.acceptMessageID(id),
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key),
              let result = NotificationAppOffResult.decode(data),
              let pending = notificationAppOffRequests[result.requestId], pending.deviceID == current.remoteDeviceID else { return }
        notificationAppOffRequests.removeValue(forKey: result.requestId)
        if result.ok {
            showNotificationAppStatus(String(format: L10n.text("stream.appOff.done", fallback: "%1$@ stopped forwarding %2$@"), pending.phone, pending.app))
        } else if result.code == "notifications_off" {
            showNotificationAppStatus(String(format: L10n.text("stream.appOff.notificationsOff", fallback: "Notifications are off for this Mac on %@"), pending.phone))
        } else {
            showNotificationAppStatus(String(format: L10n.text("stream.appOff.failed", fallback: "%1$@ couldn\u{2019}t stop forwarding %2$@"), pending.phone, pending.app))
        }
    }

    /// A short line in the panel's status line, cleared after 6 s.
    func showNotificationAppStatus(_ status: String) {
        notificationAppStatusClearWorkItem?.cancel()
        notificationAppStatus = status
        let work = DispatchWorkItem { [weak self] in
            self?.notificationAppStatus = nil
            self?.notificationAppStatusClearWorkItem = nil
        }
        notificationAppStatusClearWorkItem = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 6, execute: work)
    }

    private func devicePresencePermitted(_ current: Session) -> Bool {
        registry.isActive(current) && current.remoteProtocol >= 2 && current.envelopeKey != nil &&
        settings.shareActivityStatus && trustedDeviceIDs.contains(current.remoteDeviceID) &&
        !settings.isAgent(current.remoteDeviceID) && registry.state(for: current.remoteDeviceID)?.remoteDevicePresence == true &&
        registry.state(for: current.remoteDeviceID)?.remoteHandoffTakeover == false
    }

    private func refreshDevicePresence() {
        let peers = registry.connectedIDs.compactMap { id -> DevicePresencePeer? in
            guard let current = registry.session(for: id), devicePresencePermitted(current) else { return nil }
            return DevicePresencePeer(deviceID: id, sessionID: current.id)
        }
        devicePresence.update(subscribers: Set(peers))
    }

    func clearNotificationHistory() {
        notificationHistoryStore.clear()
        notificationHistory = []
    }

    /// With [codeShown], history keeps "Sent a one-time code" instead of the message, never the code.
    private func recordNotificationHistory(_ payload: RemoteNotificationPayload, deviceID: String, codeShown: Bool = false) {
        guard settings.notificationHistoryEnabled else { return }
        let item = NotificationHistoryItem(
            id: remoteNotificationRequestIdentifier(deviceID: deviceID, notificationID: payload.notificationId),
            packageName: String(payload.packageName.prefix(256)),
            applicationName: String(payload.applicationName.prefix(128)),
            title: String(payload.title.prefix(1_024)),
            text: codeShown ? L10n.text("codes.history", fallback: "Sent a one-time code") : String(payload.text.prefix(8_192)),
            receivedAt: Date(),
            deviceID: deviceID,
            notificationID: payload.notificationId,
            smsThreadID: payload.smsThreadId?.value,
            smsReply: payload.smsReply?.value == true ? true : nil,
            code: codeShown ? true : nil
        )
        notificationHistory = notificationHistoryStore.record(item, in: notificationHistory)
    }

    private func notificationIconAttachment(for payload: RemoteNotificationPayload) -> UNNotificationAttachment? {
        guard let data = remoteNotificationIconData(payload.applicationIcon) else { return nil }
        let fileManager = FileManager.default
        guard let caches = fileManager.urls(for: .cachesDirectory, in: .userDomainMask).first else { return nil }
        let directory = caches.appendingPathComponent("\(Edition.supportFolderName)/NotificationIcons", isDirectory: true)
        let file = directory.appendingPathComponent(
            remoteNotificationIconFileName(packageName: payload.packageName, data: data)
        )
        do {
            try fileManager.createDirectory(at: directory, withIntermediateDirectories: true)
            if !fileManager.fileExists(atPath: file.path) { try data.write(to: file, options: .atomic) }
            return try UNNotificationAttachment(
                identifier: "android-app-icon",
                url: file,
                options: [UNNotificationAttachmentOptionsTypeHintKey: UTType.png.identifier]
            )
        } catch {
            BridgeyLog.notifications.error("notification icon attachment failed error=\(String(describing: error), privacy: .private)")
            return nil
        }
    }

    private func notificationCategoryIdentifier(for payload: RemoteNotificationPayload, deviceID: String, copyCode: Bool = false) -> String {
        // Text messages: one Reply that goes through the phone (sms.send), in place of the app's own.
        let smsReply = smsReplyAvailable(payload, deviceID: deviceID)
        var actions = (payload.actions ?? []).prefix(4).compactMap { action -> UNNotificationAction? in
            if smsReply && action.allowsReply { return nil }
            guard action.actionToken.range(of: "^[0-9a-f]{64}$", options: .regularExpression) != nil,
                  !action.title.isEmpty,
                  action.title.count <= 64 else { return nil }
            if action.allowsReply {
                return UNTextInputNotificationAction(
                    identifier: action.actionToken,
                    title: action.title,
                    options: [],
                    textInputButtonTitle: "Send",
                    textInputPlaceholder: "Reply"
                )
            }
            return UNNotificationAction(identifier: action.actionToken, title: action.title, options: [])
        }
        if smsReply { actions.insert(smsReplyAction(), at: 0) }
        if copyCode {
            actions.insert(UNNotificationAction(
                identifier: codeCopyActionIdentifier,
                title: L10n.text("codes.copy", fallback: "Copy code"),
                options: []
            ), at: 0)
        }
        guard !actions.isEmpty else { return "bridgey.android.notification" }
        let categoryID = remoteNotificationCategoryIdentifier(
            deviceID: deviceID,
            notificationID: payload.notificationId,
            actionTokens: actions.map(\.identifier)
        )
        remoteNotificationCategories[categoryID] = UNNotificationCategory(
            identifier: categoryID,
            actions: actions,
            intentIdentifiers: [],
            options: [.customDismissAction]
        )
        let permanent: Set<String> = ["bridgey.android.notification", receivedNotificationCategory, BridgeyNotice.replyCategory, mailCodeNotificationCategory]
        while remoteNotificationCategories.count > 130,
              let staleID = remoteNotificationCategories.keys.first(where: { !permanent.contains($0) && $0 != categoryID }) {
            remoteNotificationCategories.removeValue(forKey: staleID)
        }
        UNUserNotificationCenter.current().setNotificationCategories(Set(remoteNotificationCategories.values))
        return categoryID
    }

    private func dismissAndroidNotification(_ notificationID: String, deviceID: String) {
        // Back to the phone the notification came from, whichever phone is selected.
        guard let current = registry.session(for: deviceID),
              featureEnabled(.notifications, current: current),
              !notificationID.isEmpty,
              notificationID.count <= 512,
              let plaintext = try? JSONEncoder().encode(NotificationReferencePayload(notificationId: notificationID)),
              let encrypted = try? encrypt(plaintext, key: current.pairingKey!) else { return }
        current.send(PairingMessage(
            kind: "notifications.dismiss",
            sessionId: current.id,
            messageId: UUID().uuidString.lowercased(),
            nonce: encrypted.nonce,
            ciphertext: encrypted.ciphertext
        ))
        diagnostics.record(category: "notification", event: "dismiss_sent")
    }

    private func performAndroidNotificationAction(
        _ notificationID: String,
        deviceID: String,
        actionToken: String,
        replyText: String?,
        source: NotificationHistoryItem?
    ) {
        // The phone it came from may be gone: a reply that cannot go comes back with its text.
        let reply = replyText.flatMap { text -> UnsentReply? in
            guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            return UnsentReply(text: text, appName: source?.applicationName, packageName: source?.packageName, deviceID: deviceID,
                               deviceName: phoneName(deviceID),
                               reason: UnsentReply.reason(connected: registry.session(for: deviceID) != nil, length: text.count))
        }
        guard let current = registry.session(for: deviceID),
              featureEnabled(.notifications, current: current),
              !notificationID.isEmpty,
              notificationID.count <= 512,
              actionToken.range(of: "^[0-9a-f]{64}$", options: .regularExpression) != nil,
              (replyText?.count ?? 0) <= UnsentReply.maximumLength,
              let plaintext = try? JSONEncoder().encode(NotificationActionCommandPayload(
                notificationId: notificationID,
                actionToken: actionToken,
                replyText: replyText
              )),
              let encrypted = try? encrypt(plaintext, key: current.pairingKey!) else {
            if let reply {
                BridgeyNotice.post(reply)
                diagnostics.record(category: "notification", event: "reply_failed", outcome: reply.reason.rawValue)
            }
            return
        }
        current.send(PairingMessage(
            kind: "notifications.action",
            sessionId: current.id,
            messageId: UUID().uuidString.lowercased(),
            nonce: encrypted.nonce,
            ciphertext: encrypted.ciphertext
        ))
        diagnostics.record(category: "notification", event: replyText == nil ? "action_sent" : "reply_sent")
        if var reply, current.heartbeatSupported {
            let ping = UUID().uuidString.lowercased()
            reply.reason = .uncertain
            replyReceipts.sent(reply, ping: ping)
            current.send(PairingMessage(kind: "heartbeat.ping", sessionId: current.id, messageId: ping))
        }
    }

    private func receiveNotificationReference(_ message: PairingMessage, in current: Session) throws -> NotificationReferencePayload? {
        guard registry.isActive(current),
              message.sessionId == current.id,
              let messageID = message.messageId,
              current.acceptMessageID(messageID),
              let nonce = message.nonce,
              let ciphertext = message.ciphertext,
              let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: current.pairingKey!),
              let payload = try? JSONDecoder().decode(NotificationReferencePayload.self, from: plaintext),
              !payload.notificationId.isEmpty,
              payload.notificationId.count <= 512 else {
            throw PairingError.invalidMessage
        }
        return payload
    }

    /// A call card is persistent: a retraction the phone did not mark as the call's end keeps the
    /// card for `remoteCallRemovalGrace`, and a re-post of the call meanwhile keeps it for good.
    private func removeRemoteNotification(_ notificationID: String, deviceID: String, callEnded: Bool = false) {
        notificationPresentations.remove(deviceID: deviceID, notificationID: notificationID)
        if activeRemoteCalls.contains(notificationID: notificationID, deviceID: deviceID) {
            if !callEnded {
                if !activeRemoteCalls.isPendingRemoval(notificationID: notificationID, deviceID: deviceID) {
                    activeRemoteCalls.scheduleRemoval(
                        notificationID: notificationID,
                        deviceID: deviceID,
                        deadline: Date().addingTimeInterval(remoteCallRemovalGrace)
                    )
                    logCall("removal_deferred", notificationID: notificationID, deviceID: deviceID, reason: "no_end_flag")
                    DispatchQueue.main.asyncAfter(deadline: .now() + remoteCallRemovalGrace + 0.05) { [weak self] in
                        self?.finishExpiredCallRemovals()
                    }
                }
                return
            }
            if let call = activeRemoteCalls.remove(notificationID: notificationID, deviceID: deviceID) {
                forgetCallIdentity(call, ended: true)
                logCall("ended", call, reason: "phone_confirmed")
                publishRemoteCall()
            }
        }
        let identifier = remoteNotificationRequestIdentifier(deviceID: deviceID, notificationID: notificationID)
        codeReads.removeValue(forKey: identifier)?.cancel()
        alertedNotificationIdentifiers.remove(identifier)
        let center = UNUserNotificationCenter.current()
        center.removeDeliveredNotifications(withIdentifiers: [identifier])
        center.removePendingNotificationRequests(withIdentifiers: [identifier])
        diagnostics.record(category: "notification", event: "removed_remotely")
    }

    private func finishExpiredCallRemovals() {
        let calls = activeRemoteCalls.removeExpired(now: Date())
        guard !calls.isEmpty else { return }
        for call in calls {
            callMedia.legacySourceLost(call.deviceID)
            forgetCallIdentity(call, ended: true)
            logCall("ended", call, reason: "removal_grace")
        }
        let identifiers = calls.map {
            remoteNotificationRequestIdentifier(deviceID: $0.deviceID, notificationID: $0.notificationID)
        }
        let center = UNUserNotificationCenter.current()
        center.removeDeliveredNotifications(withIdentifiers: identifiers)
        center.removePendingNotificationRequests(withIdentifiers: identifiers)
        publishRemoteCall()
    }

    /// `ended`: the phone said the call is over. A phone that only went away leaves how it ended unknown.
    private func forgetCallIdentity(_ call: RemoteCallStatus, ended: Bool = false) {
        let identity = callOverlayIdentity(call.notificationID, deviceID: call.deviceID)
        // A dialler may post the answered call under another notification: the same caller still talking was answered.
        let answered = activeRemoteCalls.all.contains { $0.deviceID == call.deviceID && $0.type == "ongoing" && $0.caller == call.caller }
        if let item = ringingCallItems.removeValue(forKey: identity), ended, !answered {
            activity.setCallOutcome(id: item, declinedCallIdentities.contains(identity) ? .declined : .missed)
        }
        declinedCallIdentities.remove(identity)
        hiddenCallOverlayIdentities.remove(identity)
        audibleCallIdentities.remove(identity)
        recordedCallIdentities.remove(identity)
        silencedCallIdentities.remove(identity)
    }

    /// One phone's calls go when it disconnects or turns notifications off; the others stay.
    private func clearRemoteCall(for id: String, reason: String) {
        notificationPresentations.remove(deviceID: id)
        let calls = activeRemoteCalls.removeAll(deviceID: id)
        guard !calls.isEmpty else { return }
        callMedia.legacySourceLost(id)
        if reason == "disconnected", let progress = callProgress, progress.state == .waiting, let call = calls.first(where: progress.isAbout) {
            keepLostCall(call, progress)
        }
        for call in calls {
            forgetCallIdentity(call)
            logCall("cleared", call, reason: reason)
        }
        let identifiers = calls.map {
            remoteNotificationRequestIdentifier(deviceID: $0.deviceID, notificationID: $0.notificationID)
        }
        let center = UNUserNotificationCenter.current()
        center.removeDeliveredNotifications(withIdentifiers: identifiers)
        center.removePendingNotificationRequests(withIdentifiers: identifiers)
        publishRemoteCall()
    }

    private func clearRemoteCall() {
        callMedia.allLegacySourcesLost()
        callMedia.setLegacySources([])
        mediaController.callChanged(active: false)
        let calls = activeRemoteCalls.removeAll()
        remoteCall = nil
        hiddenCallOverlayIdentities.removeAll()
        audibleCallIdentities.removeAll()
        recordedCallIdentities.removeAll()
        silencedCallIdentities.removeAll()
        ringingCallItems.removeAll()
        declinedCallIdentities.removeAll()
        lostCall = nil
        callProgress = nil
        callRinger.update(ringing: false)
        callOverlayWindow.hide()
        guard !calls.isEmpty else { return }
        let identifiers = calls.map {
            remoteNotificationRequestIdentifier(deviceID: $0.deviceID, notificationID: $0.notificationID)
        }
        let center = UNUserNotificationCenter.current()
        center.removeDeliveredNotifications(withIdentifiers: identifiers)
        center.removePendingNotificationRequests(withIdentifiers: identifiers)
    }

    private func callOverlayIdentity(_ notificationID: String, deviceID: String) -> String {
        "\(deviceID)\u{0}\(notificationID)"
    }

    private func saveTrust(_ current: Session, guestUntil: Int64?) {
        guard let identityKey = current.remoteIdentityKey else { return }
        // Known for a check on the person's list and nothing else: never written down. A code compared here makes a record.
        if current.token == nil, trustRegistry.isAccountOnly(current.remoteDeviceID) { return }
        if current.envelopeKey != nil { protocolPins.pin(current.remoteDeviceID, version: SessionSecurity.protocolVersion) }
        let wasTrusted = trustedIdentityKey(current.remoteDeviceID) != nil && !trustRegistry.isAccountOnly(current.remoteDeviceID)
        if current.token != nil, !wasTrusted, guestUntil == nil { accountNew.insert(current.remoteDeviceID) }
        // A first pairing over the tailnet starts restricted, whatever the device says it is: everything off until the
        // person taps Trust as my device (Settings > Devices). Being on the tailnet grants nothing by itself.
        // A new identity key counts too, also under a device ID this Mac already trusts (the ID is the other device's choice).
        // Paired by an invite: the kind it signed is kept apart, and it starts the same way, whatever it is.
        if current.invite != nil, let platform = current.remotePlatform {
            settings.markInvited(current.remoteDeviceID, platform: platform)
            settings.markAgent(current.remoteDeviceID)
        }
        if trustedIdentityKey(current.remoteDeviceID) != identityKey, current.tunnel == nil, let host = current.remoteHost, TailnetStatus.isTailnet(host) {
            settings.markAgent(current.remoteDeviceID)
            sendFeatureState(to: current)
        }
        if sessionTrust.save(current, guestUntil: guestUntil) {
            trustedDeviceIDs.insert(current.remoteDeviceID)
            // Every authentication saves trust again; only a pairing is an activity. Reconnects stay out of the stream.
            if guestUntil == nil, ActivityRules.recordsPairing(confirmedCode: current.token != nil, wasTrusted: wasTrusted) {
                recordActivity(.paired, in: current)
            }
        }
    }

}

// MARK: - Guests (docs/protocol.md "Guests", Guests.swift)

private func endpointAddress(_ endpoint: NWEndpoint?) -> NWEndpoint.Host? {
    guard case let .hostPort(host, _)? = endpoint else { return nil }
    return host
}

extension PairingCoordinator {
    /// A guest never counts for Update all or settings sync, and never uses an invite.
    func isGuest(_ deviceID: String) -> Bool { meshPeers.isGuest(deviceID) }

    fileprivate var meshPeers: MeshPeers { MeshPeers(trust: trustRegistry, settings: settings) }

    /// A device as the panel and Settings list it, with its time left when it is a guest.
    func withGuest(_ ring: DeviceRing) -> DeviceRing {
        guard let id = ring.deviceID, let record = trustRegistry.guest(id) else { return ring }
        var ring = ring
        ring.guest = GuestView(left: GuestLeft(endsAt: record.expiresAt ?? 0, now: trustRegistry.guestClock.now()), own: record.ownEndsAt != nil,
                               acceptAll: guestUsage[id]?.acceptAll == true, takesText: registry.session(for: id)?.peerGuest == true)
        return ring
    }

    /// The device the panel sends to is a guest whose Bridgey takes text.
    var targetTakesGuestText: Bool {
        guard let id = registry.target(selected: selectedDeviceID), trustRegistry.guestPhase(id) == .open else { return false }
        return registry.session(for: id)?.peerGuest == true
    }

    /// How long is left, to the other device, when this Mac chose guest. Rounded up: 0 only ever means it ended.
    fileprivate func sendGuestState(to current: Session) {
        guard let end = trustRegistry.guest(current.remoteDeviceID)?.ownEndsAt else { return }
        let seconds = min(max((end - trustRegistry.guestClock.now() + 999) / 1_000, 1), GuestRules.maximum / 1_000)
        sendEncryptedClipboardMessage(kind: GuestKind.state, payload: GuestRules.statePayload(secondsLeft: seconds), transferID: nil, to: current)
    }

    /// The other device chose guest: this side becomes a guest link too, ends when that one does (or earlier, by this side's
    /// own choice) and cleans up. It can only take away what that device had here.
    fileprivate func receiveGuestState(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id, let messageID = message.messageId, current.acceptMessageID(messageID),
              let nonce = message.nonce, let ciphertext = message.ciphertext, let key = current.pairingKey,
              let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key),
              let seconds = GuestRules.decodeState(plaintext) else { return }
        let id = current.remoteDeviceID
        let known = trustRegistry.guest(id)
        guard seconds > 0 else {
            if known != nil { endGuest(id, byPeer: true) }
            return
        }
        trustRegistry.setGuest(id, own: known?.ownEndsAt, peer: GuestRules.endsAt(now: trustRegistry.guestClock.now(), length: seconds * 1_000))
        guard let end = trustRegistry.guest(id)?.expiresAt else { return }
        current.guest.open(until: end, clock: trustRegistry.guestClock)
        if known == nil {
            dropResumable(id)
            connect.store.forget(id)
            settings.removeDevice(id)
            connectSync()
            sendFeatureState(to: current)
            recordActivity(.guestStarted, in: current)
        }
        startGuestTicker()
        guestRevision += 1
    }

    fileprivate func receiveGuestText(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id, current.guest.isGuest,
              let messageID = message.messageId, current.acceptMessageID(messageID),
              guestUsage[current.remoteDeviceID, default: GuestUsage()].note(systemUptimeClock()),
              let nonce = message.nonce, let ciphertext = message.ciphertext, let key = current.pairingKey,
              let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key),
              let text = GuestRules.decodeText(plaintext) else { return }
        guestText = GuestText(id: messageID, deviceID: current.remoteDeviceID, deviceName: current.peerName, text: text)
        recordActivity(.guestText, in: current)
        BridgeyNotice.post(id: "bridgey.guest.text", kind: BridgeyNotice.panel, title: current.peerName, body: String(text.prefix(600)))
        current.send(PairingMessage(kind: GuestKind.textAck, sessionId: current.id, messageId: messageID))
    }

    /// The person copied the guest's text here, or dismissed it. Copied text is not sent on by Automatic clipboard.
    func guestTextDone(_ id: String, copy: Bool) {
        guard let text = guestText, text.id == id else { return }
        if copy {
            let pasteboard = AppPasteboard.current
            pasteboard.clearContents()
            pasteboard.setString(text.text, forType: .string)
            autoClipboard.noteReceived(text: text.text, changeCount: pasteboard.changeCount)
        }
        guestText = nil
        UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: ["bridgey.guest.text"])
    }

    /// Text over a guest link: to read there, never onto that device's clipboard.
    fileprivate func sendGuestText(_ text: String, to current: Session) -> Bool {
        guard !text.isEmpty else {
            clipboardStatus = "Clipboard is empty or unavailable"
            return false
        }
        guard clipboardTextFits(text) else {
            clipboardStatus = "Clipboard exceeds 32 KiB. Send large text or diagnostics as a file."
            return false
        }
        // An older Bridgey has no guest text: a file or a link still reaches it.
        guard current.peerGuest else {
            clipboardStatus = "Clipboard is turned off on one of your devices"
            return false
        }
        let messageID = UUID().uuidString.lowercased()
        guestTexts[messageID] = current.remoteDeviceID
        clipboardStatus = "Sending\u{2026}"
        sendEncryptedClipboardMessage(kind: GuestKind.text, payload: GuestRules.textPayload(text), transferID: nil, messageID: messageID, to: current)
        let name = current.peerName
        DispatchQueue.main.asyncAfter(deadline: .now() + 10) { [weak self] in
            guard let self, self.guestTexts.removeValue(forKey: messageID) != nil else { return }
            self.clipboardStatus = String(format: L10n.text("guest.text.failed", fallback: "%@ did not get the text"), name)
        }
        return true
    }

    /// A guest's file: inside its limits, and accepted by the person unless this side did not choose guest or Accept all is on.
    fileprivate func admitGuestFile(_ offer: FileOfferPayload, in current: Session) {
        let id = current.remoteDeviceID
        guard trustRegistry.guest(id)?.ownEndsAt != nil else {
            takeOfferedFile(offer, in: current)
            return
        }
        let usage = guestUsage[id] ?? GuestUsage()
        guard usage.fits(offer.size) else { return refuseForLimit(offer.transferId, in: current) }
        if usage.acceptAll { return takeGuestFile(offer, in: current) }
        guard guestOffers.values.filter({ $0.session.remoteDeviceID == id }).count < GuestRules.maximumAsks, guestOffers[offer.transferId] == nil else {
            return refuseGuestFile(offer.transferId, code: FolderCode.busy, in: current)
        }
        guestOffers[offer.transferId] = (current, offer)
        let ask = GuestAsk(id: offer.transferId, deviceID: id, deviceName: current.peerName, name: receivedFileName(offer.name), size: offer.size)
        guestAsks.append(ask)
        BridgeyNotice.post(id: "bridgey.guest.\(offer.transferId)", kind: BridgeyNotice.panel, title: ask.title, body: ask.detail)
        // A sender that knows guests waits for the answer; an older one gives up on its own and can send again.
        if current.peerGuest { current.send(PairingMessage(kind: GuestKind.wait, sessionId: current.id, transferId: offer.transferId)) }
        DispatchQueue.main.asyncAfter(deadline: .now() + GuestRules.askWindow) { [weak self, weak current] in
            guard let self, let current, self.guestOffers[offer.transferId]?.session === current else { return }
            self.answerGuestFile(offer.transferId, accept: false)
        }
    }

    private func takeGuestFile(_ offer: FileOfferPayload, in current: Session) {
        guard guestUsage[current.remoteDeviceID, default: GuestUsage()].take(offer.size) else { return refuseForLimit(offer.transferId, in: current) }
        takeOfferedFile(offer, in: current)
    }

    private func refuseForLimit(_ transferID: String, in current: Session) {
        if guestUsage[current.remoteDeviceID, default: GuestUsage()].tellLimit() {
            fileTransferStatus = String(format: L10n.text("guest.limit", fallback: "%@ reached the guest limit: 2 GB a file, 10 GB in all"), current.peerName)
        }
        refuseGuestFile(transferID, code: GuestRules.limit, in: current)
    }

    private func refuseGuestFile(_ transferID: String, code: String, in current: Session) {
        markTransferCancelled(transferID)
        guard let detail = try? JSONEncoder().encode(FileCancelDetail(transferId: transferID, code: code)) else { return }
        sendEncryptedClipboardMessage(kind: "files.cancel", payload: detail, transferID: transferID, to: current)
    }

    fileprivate func dropGuestOffer(_ transferID: String) {
        guestOffers[transferID] = nil
        guestAsks.removeAll { $0.id == transferID }
        UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: ["bridgey.guest.\(transferID)"])
    }

    fileprivate func dropGuestOffers(of deviceID: String) {
        guestAsks.filter { $0.deviceID == deviceID }.forEach { dropGuestOffer($0.id) }
    }

    /// Accept or Decline on a guest's file.
    func answerGuestFile(_ transferID: String, accept: Bool) {
        guard let (current, offer) = guestOffers[transferID] else { return }
        dropGuestOffer(transferID)
        guard registry.isActive(current) else { return }
        if accept, current.guest.phase == .open { takeGuestFile(offer, in: current) } else { refuseGuestFile(transferID, code: GuestRules.declined, in: current) }
    }

    /// Accept all from this guest, until its link ends: the files waiting now too. The limits still hold.
    func acceptAllFromGuest(_ deviceID: String, on: Bool) {
        guard trustRegistry.guest(deviceID)?.ownEndsAt != nil else { return }
        guestUsage[deviceID, default: GuestUsage()].acceptAll = on
        guestRevision += 1
        if on { guestAsks.filter { $0.deviceID == deviceID }.forEach { answerGuestFile($0.id, accept: true) } }
    }

    /// An hour more, at most 24 hours from now, for a guest chosen on this Mac.
    func extendGuest(_ deviceID: String) {
        guard let record = trustRegistry.guest(deviceID), let own = record.ownEndsAt else { return }
        trustRegistry.setGuest(deviceID, own: GuestRules.extended(now: trustRegistry.guestClock.now(), endsAt: own), peer: record.peerEndsAt)
        let wasEnding = guestsEnding.remove(deviceID) != nil
        if let current = registry.session(for: deviceID), let end = trustRegistry.guest(deviceID)?.expiresAt {
            current.guest.open(until: end, clock: trustRegistry.guestClock)
            sendGuestState(to: current)
            if wasEnding { sendFeatureState(to: current) }
        }
        startGuestTicker()
        guestRevision += 1
    }

    /// End now, or the end of its time: the other device hears it, then the record, the key and everything kept for it go.
    func endGuest(_ deviceID: String, byPeer: Bool = false) {
        guard isGuest(deviceID) else { return }
        let current = registry.session(for: deviceID)
        let name = current?.peerName ?? trustRegistry.guest(deviceID)?.name ?? ""
        dropGuestOffers(of: deviceID)
        // Its last word has to leave before the socket closes, so the session goes by sendThenClose.
        if !byPeer, let current, current.peerGuest, let key = current.pairingKey,
           let sealed = try? encrypt(GuestRules.statePayload(secondsLeft: 0), key: key) {
            current.sendThenClose(PairingMessage(kind: GuestKind.state, sessionId: current.id, messageId: UUID().uuidString.lowercased(),
                                                 nonce: sealed.nonce, ciphertext: sealed.ciphertext))
        }
        current?.guest.end()
        forgetNow(deviceID)
        guestUsage[deviceID] = nil
        guestsEnding.remove(deviceID)
        if let text = guestText, text.deviceID == deviceID { guestTextDone(text.id, copy: false) }
        guestRevision += 1
        recordActivity(.guestEnded, deviceID: deviceID, deviceName: name)
        diagnostics.record(category: "pairing", event: "guest_ended", outcome: byPeer ? "there" : "here", device: deviceID)
    }

    /// Runs while there are guests: remembers the time each minute, starts the grace period of a guest whose time is up, and
    /// ends it once nothing is moving or the grace period is over. The session refuses new things from the end time on by
    /// itself, also after sleep.
    fileprivate func startGuestTicker() {
        guard guestTicker == nil, !trustRegistry.guests.isEmpty else { return }
        guestTicker = Task { @MainActor [weak self] in
            while let self, !Task.isCancelled {
                let guests = self.trustRegistry.guests
                guard !guests.isEmpty else { break }
                let now = self.trustRegistry.guestClock.now()
                self.trustRegistry.guestsSeen(now)
                for guest in guests {
                    switch self.trustRegistry.guestPhase(guest.id) {
                    case .open: break
                    case .ending: self.guestEnding(guest.id)
                    default: self.endGuest(guest.id)
                    }
                }
                self.guestRevision += 1
                let next = (guests.compactMap(\.expiresAt).min() ?? 0) - now
                let wait = next <= 0 ? 2_000 : min(max(next, 1_000), 30_000)
                try? await Task.sleep(nanoseconds: UInt64(wait) * 1_000_000)
            }
            self?.guestTicker = nil
        }
    }

    private func guestEnding(_ deviceID: String) {
        guard let current = registry.session(for: deviceID) else { return endGuest(deviceID) }
        if guestsEnding.insert(deviceID).inserted {
            guestAsks.filter { $0.deviceID == deviceID }.forEach { answerGuestFile($0.id, accept: false) }
            let ended = L10n.text("guest.ended", fallback: "The guest link ended")
            stopFileQueue(for: deviceID, status: ended)
            // Offered and not accepted yet: it never started.
            for (id, transfer) in outgoingFiles where transferDevices[id] == deviceID && !transfer.answered {
                outgoingFiles[id] = nil
                transfer.cancel()
                markTransferCancelled(id)
                sendFileCancel(id)
                markFileTransferFinished(id: id, status: ended)
                finishQueuedFile(id)
            }
            sendFeatureState(to: current)
            return
        }
        if FileTransferRow.active(in: fileTransfers, with: deviceID).isEmpty { endGuest(deviceID) }
    }
}

// MARK: - Folders (Files 2.0)

extension PairingCoordinator: FolderSenderHost {
    /// folders.* and places.* (draft): checked like other encrypted messages, then handed to the folder
    /// sender. A payload that does not decrypt closes the session; one that decrypts but is invalid is ignored.
    fileprivate func receiveFolderMessage(_ message: PairingMessage, in current: Session) throws {
        guard registry.isActive(current), message.sessionId == current.id else { return }
        let phoneID = current.remoteDeviceID
        // This Mac advertises folders only while Files is on for the phone. A folder offered meanwhile gets the
        // outer-only folders.rejected (no decryption), then the features again; a running folder may finish.
        let running = message.transferId.map { folderReceiver.owns($0) || folders.owns($0) } ?? false
        guard settings.isEnabled(.files, for: phoneID) || (running && message.kind != FolderKind.offer) else {
            if message.kind == FolderKind.offer, let id = message.transferId, FolderJSON.isWireID(id) {
                current.send(PairingMessage(kind: FolderKind.rejected, sessionId: current.id, transferId: id))
                sendFeatureState(to: current)
            }
            return
        }
        guard let ciphertext = message.ciphertext else {
            if folderReceiver.receive(kind: message.kind, payload: nil, outerTransferID: message.transferId, from: phoneID) { return }
            // Files is off there: a folder that had waited waits again.
            if message.kind == FolderKind.rejected, let id = message.transferId, transferDevices[id] == phoneID, !waitAgain([id]).isEmpty {
                startNextQueuedFile(for: phoneID)
                return
            }
            folders.receive(kind: message.kind, payload: nil, outerTransferID: message.transferId, from: phoneID)
            return
        }
        guard let messageID = message.messageId, current.acceptMessageID(messageID),
              let nonce = message.nonce, let key = current.pairingKey else { return }
        guard let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { throw PairingError.invalidMessage }
        guard plaintext.count <= FolderKind.plaintextLimit(message.kind) else { return }
        // Browse answers (places.listed for browsing, places.error) go to the browse client first.
        if FolderKind.placesKinds.contains(message.kind), phoneFilesController.handle(kind: message.kind, payload: plaintext, from: phoneID) { return }
        // Folders coming to this Mac (phone to Mac, downloads).
        if FolderKind.folderKinds.contains(message.kind), folderReceiver.receive(kind: message.kind, payload: plaintext, outerTransferID: message.transferId, from: phoneID) { return }
        folders.receive(kind: message.kind, payload: plaintext, outerTransferID: message.transferId, from: phoneID)
    }

    /// Answers to this Mac's browse requests (draft): checked like other encrypted messages.
    fileprivate func receiveBrowseMessage(_ message: PairingMessage, in current: Session) throws {
        guard registry.isActive(current), message.sessionId == current.id, let ciphertext = message.ciphertext,
              let messageID = message.messageId, current.acceptMessageID(messageID),
              let nonce = message.nonce, let key = current.pairingKey else { return }
        guard let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { throw PairingError.invalidMessage }
        guard plaintext.count <= BrowseKind.plaintextLimit(message.kind) else { return }
        phoneFilesController.handle(kind: message.kind, payload: plaintext, from: current.remoteDeviceID)
    }

    func folderTransport(for phoneID: String) -> (transport: FolderTransport, session: ObjectIdentifier)? {
        guard let current = registry.session(for: phoneID), let key = current.pairingKey, !current.ended else { return nil }
        return (SessionFolderTransport(session: current, key: key), ObjectIdentifier(current))
    }

    func folderSupport(for phoneID: String) -> (folders: Bool, places: Bool)? {
        guard let link = registry.state(for: phoneID), link.featureStateReceived, isFeatureAvailable(.files, for: phoneID) else { return nil }
        return (link.remoteFolders, link.remoteFolders && link.remotePlaces)
    }

    func phoneName(_ phoneID: String) -> String {
        registry.connections.first { $0.id == phoneID }?.name ?? trustedName(phoneID)
    }

    func folderRowChanged(_ row: FileTransferRow) {
        var row = row
        if row.deviceID == nil { row.deviceID = transferDevices[row.id] }
        row.markMoving(previous: fileTransfers[row.id], bytes: row.folder?.progress.bytesDone)
        fileTransfers[row.id] = row
        pruneTransferHistory()
        fileTransferActive = fileTransfers.values.contains(where: { $0.active })
    }

    func folderRowRemoved(_ id: String) {
        fileTransfers.removeValue(forKey: id)
        transferDevices.removeValue(forKey: id)
        fileTransferActive = fileTransfers.values.contains(where: { $0.active })
    }

    func enqueueFolder(_ id: String, phoneID: String) {
        transferDevices[id] = phoneID
        var queue = fileSendQueues[phoneID] ?? FileSendQueue<OutgoingQueueItem>()
        queue.enqueue(id: id, item: .folder, alone: true)
        fileSendQueues[phoneID] = queue
        startNextQueuedFile(for: phoneID)
    }

    func folderEnded(_ id: String) {
        if let phoneID = transferDevices[id] { refreshPhoneFreeSpace(phoneID) }
        finishQueuedFile(id)
    }

    func folderStatus(_ text: String) {
        fileTransferStatus = text
    }

    func recordFolderActivity(_ kind: ActivityKind, phoneID: String, name: String, fileCount: Int, bytes: Int64, destination: String?, detail: FolderActivityDetail) {
        activity.record(
            kind, deviceID: phoneID, deviceName: phoneName(phoneID), fileName: name, bytes: bytes, content: detail.encoded,
            fileCount: fileCount, destination: destination, previews: settings.showActivityPreviews
        )
    }

    var folderReduceMotion: Bool { settings.reduceMotion }
    var folderScanDefaults: FolderScanOptions { settings.folderScanOptions }
}

// MARK: - Folders to this Mac (Files 2.0 browse)

extension PairingCoordinator: FolderReceiverHost {
    var folderReceiveMode: MacFolderReceiveMode { settings.folderReceiveMode }
    var folderConflictPolicy: MacFolderConflictPolicy { settings.folderConflictPolicy }
    var tagsReceivedFiles: Bool { settings.tagReceivedFiles }
    func receiveDirectoryAccess() -> ReceiveDirectoryAccess { settings.receiveDirectoryAccess() }
    func recordHistory(_ entry: TransferHistoryEntry) { transferHistory.record(withAverageSpeed(entry)) }

    func receivedItems(_ urls: [URL], phoneID: String, purpose: PhoneDownloadPurpose?) {
        // Previews are private; a Finder drop is already where the user put it.
        guard purpose != .preview, purpose != .dragOut, !urls.isEmpty else { return }
        // Pushed folders fall back to revealing in Finder; downloads from the Phone files window keep their row.
        announceReceived(urls.map { ReceivedItem(url: $0, isFolder: $0.hasDirectoryPath) }, phoneID: phoneID, revealIfSilent: purpose == nil)
    }

    /// A notification with Open and Show in Finder while macOS allows Bridgey's notifications; otherwise the
    /// old behaviour, revealing the item in Finder.
    func announceReceived(_ items: [ReceivedItem], phoneID: String, revealIfSilent: Bool) {
        if notificationsAuthorized {
            receivedNotifier.post(items, phoneID: phoneID, phoneName: phoneName(phoneID))
        } else if revealIfSilent {
            receivedReveals.add(items.map(\.url))
        }
    }

    /// A file or folder is still on its way to this Mac (and moving), so a reveal waits for it.
    func receivingFiles(now: Date) -> Bool {
        fileTransfers.values.contains { ($0.incoming || $0.folder?.incoming == true) && $0.isBusy(now: now) }
    }

    private func revealReceived(_ urls: [URL]) {
        // A test instance never has notification permission, and revealing would bring Finder to the front of the Mac
        // it runs on: it counts the reveal instead (status.json).
        if TestInstance.enabled {
            testReveals += 1
            testRevealedItems += urls.count
            return
        }
        let present = urls.filter { FileManager.default.fileExists(atPath: $0.path) }
        guard !present.isEmpty else { return }
        NSWorkspace.shared.activateFileViewerSelecting(present)
    }
}

private struct FolderFileProbe: Decodable {
    let folderTransferId: String?
}

// MARK: - Phone files (Files 2.0 browse)

extension PairingCoordinator: PhoneFilesHost {
    func browseTransport(for phoneID: String) -> FolderTransport? { folderTransport(for: phoneID)?.transport }

    func browsePhones() -> [BrowsablePhone] {
        registry.connections.map { phone in
            let link = registry.state(for: phone.id)
            let browsable = link?.featureStateReceived == true && link?.remoteBrowse == true && isFeatureAvailable(.files, for: phone.id)
            return BrowsablePhone(id: phone.id, name: phone.name, browsable: browsable,
                                  route: registry.session(for: phone.id)?.tunnel.map { $0.route == ConnectRouteKind.lan.rawValue ? .lan : .relay }
                                      ?? PhoneRouteClassifier.route(host: registry.session(for: phone.id)?.remoteHost),
                                  featuresKnown: link?.featureStateReceived == true)
        }
    }

    func expectDownload(_ download: ExpectedDownload) {
        folderReceiver.expect(download)
    }

    func cancelDownload(_ download: ExpectedDownload) {
        folderReceiver.cancelExpected(download)
    }

    func startUpload(_ upload: UploadRequest) -> String? {
        folders.upload(upload)
    }

    func cancelUpload(_ id: String) {
        folders.cancel(id)
    }

    /// As Send does: what Before sending changes (a photo's location goes) is changed here too.
    func sendToDefaultFolder(_ urls: [URL], phoneID: String) -> Bool { SendDispatcher.send(urls: urls, to: phoneID, pairing: self) != nil }

    func createsFolders(_ phoneID: String) -> Bool { folderSupport(for: phoneID)?.places == true }

    func phoneFilesCopied(phoneID: String, changeCount: Int) {
        autoClipboard.noteOwnWrite(changeCount: changeCount)
    }

    func phoneFilesSavedCopies(_ urls: [URL], phoneID: String) {
        guard !urls.isEmpty else { return }
        let name = phoneName(phoneID)
        FinderMetadata.finish(urls, phoneName: name, tag: settings.tagReceivedFiles)
        for url in urls {
            let isFolder = url.hasDirectoryPath
            let bytes = isFolder ? TrayStore.folderSize(url) : Int64((try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0)
            recordHistory(TransferHistoryEntry(id: UUID().uuidString.lowercased(), date: Date(), direction: .received, deviceID: phoneID,
                                               deviceName: name, name: url.lastPathComponent, isFolder: isFolder, bytes: bytes,
                                               outcome: .completed, localPath: url.path, download: true))
        }
        receivedItems(urls, phoneID: phoneID, purpose: .save)
    }
}

/// Folder messages to one phone over the session they started on. Safe from any queue: it only encrypts
/// and hands the frame to the connection.
private final class SessionFolderTransport: SequencedFolderTransport, FastFolderTransport {
    private let session: Session
    private let key: Data

    init(session: Session, key: Data) {
        self.session = session
        self.key = key
    }

    @discardableResult
    func send(kind: String, payload: Data, transferID: String?, sequence: Int64?) -> Bool {
        guard let sealed = try? encrypt(payload, key: key) else { return false }
        session.send(PairingMessage(
            kind: kind,
            sessionId: session.id,
            messageId: UUID().uuidString.lowercased(),
            nonce: sealed.nonce,
            ciphertext: sealed.ciphertext,
            transferId: transferID,
            sequence: sequence
        ))
        return true
    }

    func sendOuter(kind: String, transferID: String) {
        session.send(PairingMessage(kind: kind, sessionId: session.id, transferId: transferID))
    }

    func sendOuterSequenced(kind: String, transferID: String, sequence: Int64) {
        session.send(PairingMessage(kind: kind, sessionId: session.id, transferId: transferID, sequence: sequence))
    }

    var fastTransfers: Bool { session.fastTransfers }
    var resumesInsideFiles: Bool { session.fileResume }

    func sendFastChunk(transferID: String, sequence: Int64, data: Data) -> Bool {
        session.sendFast(kind: FastFrame.chunkKind, id: transferID, sequence: sequence, plaintext: data)
    }
}

/// Speed test messages to one phone over its session (SpeedTest.swift). Safe from any thread.
private final class SessionSpeedLink: SpeedTestLink {
    private let session: Session
    private let key: Data

    init(session: Session, key: Data) {
        self.session = session
        self.key = key
    }

    func sendEncrypted(kind: String, payload: Data) -> Bool {
        guard let sealed = try? encrypt(payload, key: key) else { return false }
        session.send(PairingMessage(kind: kind, sessionId: session.id, messageId: UUID().uuidString.lowercased(),
                                    nonce: sealed.nonce, ciphertext: sealed.ciphertext))
        return true
    }

    func sendOuter(kind: String, testId: String, sequence: Int64?) {
        session.send(PairingMessage(kind: kind, sessionId: session.id, transferId: testId, sequence: sequence))
    }

    func sendData(testId: String, sequence: Int64, plaintext: Data) -> Bool {
        session.sendFast(kind: FastFrame.speedKind, id: testId, sequence: sequence, plaintext: plaintext)
    }

    var path: NWPath? { session.connection.currentPath }
}

extension PairingCoordinator: SpeedTestHost {
    func speedTestAllowed(from phoneID: String) -> Bool { settings.isEnabled(.files, for: phoneID) }

    func speedLink(for phoneID: String) -> SpeedTestLink? {
        guard let current = registry.session(for: phoneID), let key = current.pairingKey, !current.ended, current.fastTransfers else { return nil }
        return SessionSpeedLink(session: current, key: key)
    }

    /// Settings > Developer and experimental: how files travel to each connected phone right now.
    var transferPaths: [TransferPathRow] {
        connectedPhones.map { phone in
            let session = registry.session(for: phone.id)
            return TransferPathRow(id: phone.id, name: phone.name, fast: session?.fastTransfers == true, tunnelRoute: session?.tunnel?.route)
        }
    }

    /// Connected phones that advertise files_fast_draft1, while this Mac has fast transfers on.
    var speedPhones: [(id: String, name: String)] {
        guard FastTransferSettings.enabled else { return [] }
        return connectedPhones.filter { $0.state.remoteFastTransfers }.map { ($0.id, $0.name) }
    }
}

final class Session {
    let connection: NWConnection
    var peerName: String
    var remoteDeviceID = ""
    var remoteIdentityKey: String?
    var initiatedLocally = false
    var localEphemeralKey = ""
    var remoteEphemeralKey = ""
    var id = ""
    var privateKey: P256.KeyAgreement.PrivateKey?
    var code: String?
    var pairingKey: Data?
    /// Protocol 2: this end sent a commitment instead of its key (a first pairing it started).
    var committed = false
    /// Protocol 2: the initiator's commitment, until pairing.reveal opens it.
    var remoteCommitment: String?
    var remoteProtocol: Int64 = 1
    /// Protocol 2 on both ends: the key for envelope tags, and this Mac's ID they are made with.
    var envelopeKey: Data?
    var tagSender = ""
    /// Frames dropped for arriving before authentication or with a bad tag; the session closes at 16.
    var droppedFrames = 0
    /// sendThenClose ran: the last word is going out and nothing more is read.
    var closing = false
    var position: PairingPosition {
        PairingPosition(
            initiatedLocally: initiatedLocally,
            committed: committed,
            holdsRemoteCommitment: remoteCommitment != nil,
            hasSessionKey: pairingKey != nil
        )
    }
    var localConfirmed = false
    var remoteConfirmed = false
    /// Set when the code prompt shows: the prompt's token (Codes match and Don't match name it) and when it showed
    /// (monotonic), for the two-minute timer.
    var token: String?
    var promptedAt: TimeInterval?
    /// The guest link this session is, if it is one, and whether Codes match was clicked as a guest (for how many ms).
    let guest = GuestLink()
    var guestLength: Int64?
    /// The peer's latest features.update shows guest_draft1.
    var peerGuest = false
    /// A pairing whose code the person checks here; without one the session is a reconnect.
    var showedCode: Bool { token != nil }
    /// The socket connected (a dial that never did "could not connect"; one that did and got no answer "did not answer").
    var socketReady = false
    /// The other device answered `not_armed`: dial it again instead of failing.
    var awaitingAllow = false
    /// Authenticated and registered as its phone's session.
    var authenticated = false
    /// onFailure ran (or the session was closed on purpose): ignore later callbacks.
    var ended = false
    /// Why the session ended, for the pairing flow.
    var failure: PairingFailure?
    /// A reconnect to this trusted phone (no prompt); nil for pairings and incoming sessions.
    var dialDeviceID: String?
    /// The dial no longer counts as in flight.
    var dialFinished = false
    var endpoint: (host: String, port: Int, name: String)?
    /// The phone's address: where this Mac dialled, or where the phone connected from.
    var remoteHost: String?
    /// Why the socket ended, for logs and diagnostics ("reset_by_peer", "heartbeat_timeout").
    var dropReason: String?
    let createdAt = Date()
    var connectionTimeout: DispatchWorkItem?
    var heartbeat: DispatchWorkItem?
    var lastReceivedAt = Date()
    var heartbeatSupported = false
    /// Connect anywhere: the QUIC tunnel this session runs on (nil for today's TCP).
    var tunnel: ConnectTunnel?
    /// The one tunnel of an invite `v: 2`, and the kind of device the other end says it is.
    var invite: MeshInvite?
    var remotePlatform: String?
    /// Dialled because this device may be waiting to join the person's list (AccountController.swift).
    var accountLook = false
    /// Dialled over Tailscale only to see who is there, beside a connection on the local network.
    var accountProbe = false
    /// Trusted before this session and not held back, so known not to be a server.
    var knownBefore = false
    /// The peer's features arrived in this session, they are a server's, and they have shown accounts.
    var featuresSeen = false
    var peerServer = false
    var accountGreeted = false
    /// This Mac's kind, on the pairing frames of an invite only.
    var ownInvitePlatform: String? { invite == nil ? nil : MeshInvites.ownPlatform }
    /// A LAN first upgrade dial (LanFirst.swift) to a device that is already connected over a tunnel or VPN.
    var lanUpgrade = false
    /// connect.setup: this side's contribution while an exchange is open.
    var connectContribution: Data?
    var onMessage: ((PairingMessage) -> Void)?
    /// A decrypted binary frame (draft files_fast_draft1): a file chunk or speed test bytes.
    var onFast: ((FastFramePayload) -> Void)?
    var onFailure: (() -> Void)?
    /// Confined to `receiveQueue`.
    private var frames = ProtocolFrameReader()
    /// Frames are split, decoded and decrypted here, off the main thread; the main thread only routes them.
    private let receiveQueue = DispatchQueue(label: "in.roundrobin.bridgey.session.receive", qos: .userInitiated)
    private let fastLock = NSLock()
    private var binary: (key: Data, local: String, remote: String)?
    private var peerFast = false
    /// Binary frames already taken, by kind and ID (confined to `receiveQueue`).
    private var fastReplay = FastReplayGuard()
    private var seenMessageIDs = ReplayWindow()
    var quickSequence = QuickRequestSequence()

    init(connection: NWConnection, peerName: String) {
        self.connection = connection
        self.peerName = peerName
    }

    /// This Mac's generation for this session in the screen/control contract (Binding.transport): one counter per
    /// process, never reused while it runs. A restart is told apart by the connection nonce.
    let screenTransport: UInt64 = Session.nextScreenTransport()
    private static let screenTransportLock = NSLock()
    private static var screenTransportCounter: UInt64 = 0
    private static func nextScreenTransport() -> UInt64 {
        screenTransportLock.withLock {
            screenTransportCounter += 1
            return screenTransportCounter
        }
    }

    /// The session is authenticated on protocol 2: binary frames are read from now on. They are sealed with the session
    /// key and bound to the sending device's ID, as envelope tags are (FastTransfer.swift).
    func allowBinaryFrames(key: Data, localDeviceID: String, remoteDeviceID: String) {
        fastLock.withLock { binary = (key, localDeviceID, remoteDeviceID) }
    }

    private var binaryContext: (key: Data, local: String, remote: String)? { fastLock.withLock { binary } }

    private var lastWindow: Int64?
    /// Where the byte window ended for the last single file sent to this phone; the next one starts there.
    var lastFastWindow: Int64? {
        get { fastLock.withLock { lastWindow } }
        set { fastLock.withLock { lastWindow = newValue } }
    }

    /// Fast transfers with this peer: the session is on protocol 2, its latest features.update shows `files_fast_draft1`
    /// and this Mac has not turned them off (FastTransferSettings). Read by senders on any thread when a transfer starts.
    var fastTransfers: Bool {
        get { fastLock.withLock { peerFast && binary != nil } && FastTransferSettings.enabled }
        set { fastLock.withLock { peerFast = newValue } }
    }

    /// The peer's latest features.update shows files_resume_draft1 (main thread).
    var peerResume = false
    /// Resuming files with this peer (files_resume_draft1): it shows the key and the session is on protocol 2.
    var fileResume: Bool { peerResume && envelopeKey != nil }

    /// The peer's latest features.update shows files_large_draft1 (main thread).
    var peerLarge = false
    /// Single files up to 256 GiB with this peer (FileLimits.swift): it shows the key and the session is on protocol 2.
    var largeFiles: Bool { peerLarge && envelopeKey != nil }

    /// The peer's latest features.update shows files_parallel_draft1 (main thread).
    var peerParallel = false
    /// Parallel files with this peer (FileSendQueue.swift): it shows the key and this Mac advertises it too.
    var parallelFiles: Bool { peerParallel && ParallelFiles.enabled }

    private var parallelPacer: TransferPacer?
    /// The byte window this peer's single files in progress share under files_fast_draft1 with parallel files on
    /// (main thread). It lives as long as the session and starts where the last file's window ended.
    func sharedFilePacer() -> TransferPacer {
        if let parallelPacer { return parallelPacer }
        let pacer = TransferPacer(fast: true, initialWindow: lastFastWindow)
        parallelPacer = pacer
        return pacer
    }

    /// Protocol 2: every frame but pairing ones carries the envelope tag; pairing.cancel does too once there is a key.
    private func framed(_ message: PairingMessage) -> PairingMessage {
        guard let envelopeKey,
              !SessionSecurity.allowedBeforeAuthentication(message.kind) || message.kind == "pairing.cancel" else { return message }
        var tagged = message
        tagged.tag = SessionSecurity.tag(envelopeKey: envelopeKey, senderDeviceID: tagSender, message: message)
        return tagged
    }

    func send(_ message: PairingMessage) {
        guard guest.mayLeave(message.kind) else { return }
        guard let encoded = try? JSONEncoder().encode(framed(message)) else { return }
        connection.send(content: encoded + Data([0x0A]), completion: .contentProcessed { error in
            if let error { BridgeyLog.transport.error("send failed kind=\(message.kind, privacy: .public) error=\(String(describing: error), privacy: .public)") }
        })
    }

    /// A message with a callback once it has gone to the socket (true) or failed (false). Any thread.
    func send(_ message: PairingMessage, completion: @escaping (Bool) -> Void) {
        guard guest.mayLeave(message.kind) else {
            completion(false)
            return
        }
        guard let encoded = try? JSONEncoder().encode(framed(message)) else {
            completion(false)
            return
        }
        connection.send(content: encoded + Data([0x0A]), completion: .contentProcessed { error in
            if let error { BridgeyLog.transport.error("send failed kind=\(message.kind, privacy: .public) error=\(String(describing: error), privacy: .public)") }
            completion(error == nil)
        })
    }

    func sendAndWait(_ message: PairingMessage) -> Bool {
        guard guest.mayLeave(message.kind), let encoded = try? JSONEncoder().encode(framed(message)) else { return false }
        let semaphore = DispatchSemaphore(value: 0)
        var succeeded = false
        connection.send(content: encoded + Data([0x0A]), completion: .contentProcessed { error in
            succeeded = error == nil
            if let error { BridgeyLog.transport.error("send failed kind=\(message.kind, privacy: .public) error=\(String(describing: error), privacy: .public)") }
            semaphore.signal()
        })
        return semaphore.wait(timeout: .now() + 15) == .success && succeeded
    }

    /// A binary frame (draft files_fast_draft1), encrypted on the calling thread. False before authentication or
    /// for an invalid frame. Callers pace themselves with a TransferPacer.
    @discardableResult
    func sendFast(kind: UInt8, id: String, sequence: Int64, plaintext: Data) -> Bool {
        // Binary frames on a guest link are file chunks, never a speed test.
        guard !guest.isGuest || kind == FastFrame.chunkKind && guest.mayLeave("files.chunk") else { return false }
        guard let context = binaryContext,
              let frame = try? sealFastFrame(kind: kind, id: id, sequence: sequence, plaintext: plaintext, key: context.key,
                                             sender: context.local) else { return false }
        connection.send(content: frame, completion: .contentProcessed { error in
            if let error { BridgeyLog.transport.error("send failed kind=binary error=\(String(describing: error), privacy: .public)") }
        })
        return true
    }

    private enum Event {
        case message(PairingMessage)
        case fast(FastFramePayload)
        /// A binary frame that failed its tag, was malformed inside or was replayed: dropped and counted.
        case dropped(String)
    }

    /// A binary frame was dropped (FastTransfer.swift); the coordinator counts it with the frames dropped for bad tags.
    var onFastDropped: ((String) -> Void)?

    /// Until the session is authenticated, reads are 64 KiB and the next one starts only after the main thread has
    /// handled the last batch, as before fast transfers, so an unauthenticated peer cannot queue work faster than the
    /// main thread drops it. Once authenticated (binary frames allowed), reads are 1 MiB and start at once.
    func receive() {
        let authenticated = binaryContext != nil
        connection.receive(minimumIncompleteLength: 1, maximumLength: authenticated ? 1 << 20 : 1 << 16) { [weak self] data, _, complete, error in
            guard let self else { return }
            self.receiveQueue.async { self.parse(data, ended: complete || error != nil, error: error) }
        }
    }

    /// Set by `close()`: events already parsed are no longer delivered.
    private var closed = false

    /// On `receiveQueue`: frames are decoded (and binary ones decrypted) in arrival order and the main thread gets the
    /// batch in the same order. A bad frame ends the batch and the session.
    private func parse(_ data: Data?, ended: Bool, error: NWError?) {
        if let data { frames.append(data) }
        let context = binaryContext
        frames.binaryAllowed = context != nil
        var events: [Event] = []
        var failure: String?
        while true {
            do {
                guard let frame = try frames.nextFrame() else { break }
                switch frame {
                case let .message(message):
                    events.append(.message(message))
                case let .binary(kind, body):
                    guard let context else { continue }
                    // Like a frame with a bad envelope tag: a forged, damaged or reflected frame is dropped and counted,
                    // whatever its kind (the kind is in the associated data).
                    guard let payload = try? openFastFrameBody(kind: kind, body: body, key: context.key, sender: context.remote) else {
                        events.append(.dropped("bad_binary_tag"))
                        continue
                    }
                    // A genuine frame of a kind this version does not know is skipped, like an unknown message kind.
                    guard kind == FastFrame.chunkKind || kind == FastFrame.speedKind else { continue }
                    guard fastReplay.accept(payload) else {
                        events.append(.dropped("binary_replay"))
                        continue
                    }
                    events.append(.fast(payload))
                }
            } catch {
                BridgeyLog.transport.error("invalid message error=\(String(describing: error), privacy: .public)")
                failure = frames.overLimit ? "frame_too_large" : "protocol_error"
                break
            }
        }
        if failure == nil, frames.overLimit {
            BridgeyLog.transport.error("protocol frame exceeded size limit")
            failure = "frame_too_large"
        }
        let readAhead = context != nil
        if failure == nil, !ended, readAhead { receive() }
        DispatchQueue.main.async {
            for event in events {
                if self.closed { break }
                // Dropped frames do not count as signs of life.
                if case .dropped = event {} else { self.lastReceivedAt = Date() }
                switch event {
                case let .message(message): self.onMessage?(message)
                case let .fast(payload): self.onFast?(payload)
                case let .dropped(reason): self.onFastDropped?(reason)
                }
            }
            if let failure {
                self.dropReason = failure
                self.close()
                self.onFailure?()
            } else if ended {
                if self.dropReason == nil {
                    self.dropReason = error.map(connectionDropReason) ?? "closed_by_peer"
                }
                // The peer closed or the read failed. Network.framework keeps the socket (lsof shows it CLOSED) until
                // the connection is cancelled, so it is released here rather than never.
                self.close()
                self.onFailure?()
            } else if !readAhead, !self.closed {
                self.receive()
            }
        }
    }

    func close() {
        closed = true
        connection.cancel()
    }

    /// A pairing.cancel (or any last word) that must reach the phone: a plain close drops a send still queued, so
    /// the connection closes once this has gone out. Nothing more is read from the session meanwhile.
    func sendThenClose(_ message: PairingMessage) {
        closing = true
        guard let encoded = try? JSONEncoder().encode(framed(message)) else { return close() }
        sendFinalAndCancel(connection, encoded + Data([0x0A]))
    }

    func acceptMessageID(_ id: String) -> Bool { seenMessageIDs.accept(id) }
}

/// The device of the last pairing, for Try again: where this Mac dialled it, or its ID when it dialled this Mac.
struct PairingPeer: Equatable {
    /// This Mac dialled (true) or was dialled (false).
    var dialled: Bool
    var host: String?
    var port: Int?
    var peerName: String
    var deviceID: String?
}

/// The user's own pairing set aside for a crossed offer: what to dial again, the start of its wait for Allow pairing
/// (nil: it was dialling), and the crossed session it waits on.
struct ParkedPairing {
    let peer: PairingPeer
    let allowStartedAt: TimeInterval?
    let session: ObjectIdentifier
}

final class FileCancellationToken: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    var isCancelled: Bool { lock.withLock { value } }
    func cancel() { lock.withLock { value = true } }
}

final class OutgoingFileTransfer {
    private static let chunkSize = 24 * 1024
    private static let acknowledgementWindow: Int64 = 64
    let transferID: String
    let displayName: String
    let offer: FileOfferPayload
    /// The SHA-256 at every 1 MiB, from the pass that hashed the file for the offer (files_resume_draft1 checks a
    /// receiver's prefix against them without reading the file again).
    let blocks: [Data]
    /// Offered `resumable` (files_resume_draft1 at both ends): the receiver may answer files.resume.
    var resumable = false
    /// files.accept or files.resume came: sending started (or ended), so a second answer changes nothing.
    var answered = false
    /// The other device said it is asking its person (`guest.wait`), which lengthens the wait once.
    var guestAsked = false
    private let url: URL
    private let lock = NSLock()
    private var cancelled = false
    private let acknowledgement = NSCondition()
    private var acknowledgedSequence: Int64 = -1
    private var sentBytes: Int64?
    var isCancelled: Bool { lock.withLock { cancelled } }
    /// Bytes the phone has taken so far, once sending started (nil before), for the Transfers window.
    var progressBytes: Int64? { lock.withLock { sentBytes } }
    private func setProgressBytes(_ value: Int64) { lock.withLock { sentBytes = value } }

    func cancel() {
        lock.withLock { cancelled = true }
        acknowledgement.lock()
        acknowledgement.broadcast()
        acknowledgement.unlock()
        // A window shared with the peer's other files (files_parallel_draft1) stays theirs: only this file leaves it.
        if sharedPacer { pacer.forget(transferID) } else { pacer.cancel() }
    }

    func acknowledge(sequence: Int64) {
        acknowledgement.lock()
        acknowledgedSequence = max(acknowledgedSequence, sequence)
        acknowledgement.broadcast()
        acknowledgement.unlock()
        pacer.acknowledged(transferID, through: sequence)
    }

    /// Flow control for the fast path; the JSON path keeps its own 64-chunk window above.
    private var pacer = TransferPacer(fast: false)
    /// `pacer` is the session's, shared by the peer's single files in progress (files_parallel_draft1).
    private var sharedPacer = false

    private func waitForAcknowledgement(sequence: Int64) throws {
        acknowledgement.lock()
        defer { acknowledgement.unlock() }
        let deadline = Date().addingTimeInterval(10)
        while acknowledgedSequence < sequence && !isCancelled {
            if !acknowledgement.wait(until: deadline) { throw PairingError.invalidMessage }
        }
        if isCancelled { throw PairingError.cancelled }
    }

    /// Hashes the file for its offer. `limit` is the device's (FileLimits: 10 GiB, or 256 GiB with files_large_draft1);
    /// a file over it fails with `FileSendError.tooLarge` before it is read, and one whose length changes while it is
    /// hashed with `FileSendError.changed`.
    init(url: URL, transferID: String, cancellation: FileCancellationToken, limit: Int64 = FileLimits.standard) throws {
        self.url = url
        self.transferID = transferID
        displayName = url.lastPathComponent
        let values = try url.resourceValues(forKeys: [.fileSizeKey, .contentTypeKey])
        let size = Int64(values.fileSize ?? -1)
        guard size >= 0 else { throw PairingError.invalidMessage }
        try Self.checkSize(size, limit: limit)
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        let hasher = try Self.hash(expecting: size, cancellation: cancellation) { try handle.read(upToCount: 256 * 1024) }
        blocks = hasher.blocks ?? []
        offer = FileOfferPayload(
            transferId: transferID,
            name: displayName,
            mimeType: values.contentType?.preferredMIMEType ?? "application/octet-stream",
            size: size,
            sha256: hasher.finalize().base64EncodedString()
        )
    }

    /// A file of `size` bytes against the device's limit, before anything reads it.
    static func checkSize(_ size: Int64, limit: Int64) throws {
        guard size <= limit else { throw FileSendError.tooLarge(limit: limit) }
    }

    /// The SHA-256 and block hashes of what `read` gives (256 KiB at a time, nil or empty at the end). The hash must
    /// describe a file of `size` bytes: one whose length changed since its size was read (a download still running) is
    /// not sent.
    static func hash(expecting size: Int64, cancellation: FileCancellationToken, read: () throws -> Data?) throws -> ResumeHasher {
        var hasher = ResumeHasher(keepBlocks: true)
        while let data = try read(), !data.isEmpty {
            guard !cancellation.isCancelled else { throw PairingError.cancelled }
            hasher.update(data)
            guard hasher.length <= size else { throw FileSendError.changed }
        }
        guard hasher.length == size else { throw FileSendError.changed }
        return hasher
    }

    /// The files.offer plaintext, marked resumable when `resumable`.
    func offerPayload() throws -> Data {
        var payload = offer
        payload.resumable = resumable ? LenientFlag(true) : nil
        return try JSONEncoder().encode(payload)
    }

    /// The answer to the receiver's files.resume (files_resume_draft1): its offset when its prefix hash is this file's
    /// own over the same length, else 0 and why; `unreadable` when the file cannot be read from there.
    func resumeAnswer(_ plaintext: Data) -> (offset: Int64, reason: String?) {
        let sha256 = Data(base64Encoded: offer.sha256) ?? Data()
        var answer = FileResume.senderAnswer(plaintext, transferID: transferID, size: offer.size, sha256: sha256, blocks: blocks)
        if answer.offset > 0 {
            let readable = (try? FileHandle(forReadingFrom: url)).map { handle -> Bool in
                defer { try? handle.close() }
                return (try? handle.seek(toOffset: UInt64(answer.offset))) != nil
            } ?? false
            if !readable { answer = (0, "unreadable") }
        }
        return answer
    }

    /// Sends the file from `offset` (files_resume_draft1: the offset both ends agreed; 0 otherwise), chunks numbered
    /// from 0 either way.
    func send(
        through session: Session,
        key: Data,
        from offset: Int64 = 0,
        status: @escaping @MainActor (String) -> Void,
        completion: @escaping @MainActor (Result<PairingMessage, Error>) -> Void
    ) {
        let fast = session.fastTransfers
        if fast {
            // With parallel files the peer's byte window is shared by its files in progress (docs/protocol.md "Parallel files").
            sharedPacer = session.parallelFiles
            pacer = sharedPacer ? session.sharedFilePacer() : TransferPacer(fast: true, initialWindow: session.lastFastWindow)
        }
        let shared = sharedPacer
        let peerName = session.peerName
        DispatchQueue.global(qos: .userInitiated).async {
            do {
                let handle = try FileHandle(forReadingFrom: self.url)
                defer { try? handle.close() }
                if offset > 0 { try handle.seek(toOffset: UInt64(offset)) }
                var sent: Int64 = offset
                var sequence: Int64 = 0
                let progress = MacTransferProgress(totalBytes: self.offer.size, startingAt: offset)
                self.setProgressBytes(offset)
                if fast {
                    // Binary frames of 256 KiB in a byte window that follows the link (FastTransfer.swift).
                    let pacer = self.pacer
                    while let chunk = try handle.read(upToCount: pacer.chunkSize), !chunk.isEmpty {
                        guard !self.isCancelled else { throw PairingError.cancelled }
                        try pacer.waitForRoom(chunk.count, id: shared ? self.transferID : nil) { self.isCancelled }
                        pacer.didSend(self.transferID, sequence: sequence, bytes: chunk.count)
                        guard session.sendFast(kind: FastFrame.chunkKind, id: self.transferID, sequence: sequence, plaintext: chunk) else {
                            throw PairingError.invalidMessage
                        }
                        sequence += 1
                        sent += Int64(chunk.count)
                        // This file's own unacknowledged bytes: a shared window also holds the other files'.
                        let taken = max(0, sent - pacer.unacknowledgedBytes(of: self.transferID))
                        self.setProgressBytes(taken)
                        if let detail = progress.status(transferred: taken) {
                            DispatchQueue.main.async { status("Sending \(self.displayName): \(detail)") }
                        }
                    }
                    try pacer.waitForAll(id: shared ? self.transferID : nil) { self.isCancelled }
                    session.lastFastWindow = pacer.windowBytes
                }
                while !fast, let chunk = try handle.read(upToCount: Self.chunkSize), !chunk.isEmpty {
                    guard !self.isCancelled else { throw PairingError.cancelled }
                    let sealed = try Self.encrypt(chunk, key: key)
                    guard session.sendAndWait(PairingMessage(
                        kind: "files.chunk",
                        sessionId: session.id,
                        messageId: UUID().uuidString.lowercased(),
                        nonce: sealed.nonce,
                        ciphertext: sealed.ciphertext,
                        transferId: self.transferID,
                        sequence: sequence
                    )) else { throw PairingError.invalidMessage }
                    if sequence >= Self.acknowledgementWindow - 1 {
                        try self.waitForAcknowledgement(sequence: sequence - (Self.acknowledgementWindow - 1))
                    }
                    sequence += 1
                    sent += Int64(chunk.count)
                    self.setProgressBytes(sent)
                    if let detail = progress.status(transferred: sent) {
                        DispatchQueue.main.async { status("Sending \(self.displayName): \(detail)") }
                    }
                }
                if !fast, sequence > 0 { try self.waitForAcknowledgement(sequence: sequence - 1) }
                guard !self.isCancelled else { throw PairingError.cancelled }
                let completionData = try JSONEncoder().encode(FileCompletePayload(
                    transferId: self.transferID,
                    sha256: self.offer.sha256
                ))
                let sealed = try Self.encrypt(completionData, key: key)
                let message = PairingMessage(
                    kind: "files.complete",
                    sessionId: session.id,
                    messageId: UUID().uuidString.lowercased(),
                    nonce: sealed.nonce,
                    ciphertext: sealed.ciphertext
                )
                guard !self.isCancelled else { throw PairingError.cancelled }
                DispatchQueue.main.async { status("Verifying \(self.displayName) on \(peerName)…") }
                DispatchQueue.main.async { completion(.success(message)) }
            } catch {
                // What this file left unacknowledged must not hold the shared window for the others.
                if shared { self.pacer.forget(self.transferID) }
                DispatchQueue.main.async { completion(.failure(error)) }
            }
        }
    }

    private static func encrypt(_ plaintext: Data, key: Data) throws -> (nonce: String, ciphertext: String) {
        let sealed = try AES.GCM.seal(plaintext, using: SymmetricKey(data: key))
        return (Data(sealed.nonce).base64EncodedString(), (sealed.ciphertext + sealed.tag).base64EncodedString())
    }
}

private final class MacTransferProgress {
    private let totalBytes: Int64
    private var lastAt = ProcessInfo.processInfo.systemUptime
    private var lastBytes: Int64 = 0
    private var smoothed = 0.0

    /// `startingAt`: a resumed file's offset, which did not travel now.
    init(totalBytes: Int64, startingAt: Int64 = 0) {
        self.totalBytes = totalBytes
        lastBytes = startingAt
    }

    func status(transferred: Int64, force: Bool = false) -> String? {
        let now = ProcessInfo.processInfo.systemUptime
        let elapsed = now - lastAt
        if !force && elapsed < 0.25 && transferred < totalBytes { return nil }
        if elapsed > 0 {
            smoothed = smoothedRate(smoothed, sample: Double(max(0, transferred - lastBytes)) / elapsed, elapsed: elapsed)
        }
        lastAt = now
        lastBytes = transferred
        return TransfersText.progressDetail(transferred: transferred, total: totalBytes, bytesPerSecond: smoothed)
    }
}

/// The longest name a received file gets, in UTF-8 bytes: 255 (APFS) less room for " 10000" and ".bridgey-part".
let maximumReceivedNameBytes = 255 - " 10000".utf8.count - ".bridgey-part".utf8.count

/// NUL and other control characters, and the marks and overrides that reorder text (a name that
/// shows as "photo.exe.jpg" but ends in ".exe" in fact).
private func isDroppedFromReceivedName(_ scalar: Unicode.Scalar) -> Bool {
    if scalar.properties.generalCategory == .control { return true }
    switch scalar.value {
    case 0x061C, 0x200E, 0x200F, 0x202A...0x202E, 0x2066...0x2069: return true
    default: return false
    }
}

/// A name from the phone made safe to create in the receive folder: the last path component only,
/// without the characters above, ":" as "_", never empty, "." or "..", and at most
/// `maximumReceivedNameBytes` long with its extension kept.
func receivedFileName(_ name: String) -> String {
    let leaf = name.split(separator: "/", omittingEmptySubsequences: true).last.map(String.init) ?? ""
    var scalars = String.UnicodeScalarView()
    for scalar in leaf.unicodeScalars where !isDroppedFromReceivedName(scalar) {
        scalars.append(scalar == ":" ? "_" : scalar)
    }
    let value = String(scalars).trimmingCharacters(in: .whitespaces)
    guard !value.isEmpty, value != ".", value != ".." else { return "file" }
    guard value.utf8.count > maximumReceivedNameBytes else { return value }
    let pathExtension = (value as NSString).pathExtension
    let suffix = pathExtension.isEmpty || pathExtension.utf8.count > 16 ? "" : "." + pathExtension
    var stem = ""
    for character in value.dropLast(suffix.isEmpty ? 0 : pathExtension.count + 1) {
        guard stem.utf8.count + String(character).utf8.count + suffix.utf8.count <= maximumReceivedNameBytes else { break }
        stem.append(character)
    }
    let trimmed = stem.trimmingCharacters(in: .whitespaces)
    return (trimmed.isEmpty ? "file" : trimmed) + suffix
}

/// The file lands directly in `directory`, never beside or above it.
func receivedFileIsContained(_ url: URL, in directory: URL) -> Bool {
    url.standardizedFileURL.deletingLastPathComponent().path == directory.standardizedFileURL.path
}

/// A transfer's control and data frames are taken only from the phone it belongs to.
func transferBelongs(owner: String?, to deviceID: String) -> Bool {
    owner != nil && owner == deviceID
}

enum IncomingFileAdmission: Equatable {
    case accept, busy, noSpace
}

enum IncomingFileLimits {
    static let perPhone = ParallelFiles.limit
    static let total = 8
    /// Left free on the disk, as for folders.
    static let spaceMargin: Int64 = 64 * 1024 * 1024
}

/// Whether a single file from a phone can start: at most 4 at once per phone and 8 in all, and room
/// for it, for what the running ones still have to write and for the margin. Unknown free space
/// does not block.
func incomingFileAdmission(size: Int64, phoneActive: Int, totalActive: Int, freeBytes: Int64?, reservedBytes: Int64) -> IncomingFileAdmission {
    guard phoneActive < IncomingFileLimits.perPhone, totalActive < IncomingFileLimits.total else { return .busy }
    if let freeBytes, freeBytes - reservedBytes < size + IncomingFileLimits.spaceMargin { return .noSpace }
    return .accept
}

/// Finder-style collision handling: "name.ext", then "name 2.ext", "name 3.ext", and so on.
/// A name whose partial file is still being received counts as taken, except `ownPart`: a file being saved does
/// not lose its own name to its own partial.
func uniqueReceivedFileURL(_ requested: URL, ownPart: URL? = nil) -> URL {
    let own = ownPart?.standardizedFileURL.path
    // lstat: a link counts as taken even when it points nowhere (security review 1.0).
    func exists(_ url: URL) -> Bool {
        var info = stat()
        return lstat(url.path, &info) == 0
    }
    func isTaken(_ url: URL) -> Bool {
        let part = url.appendingPathExtension("bridgey-part")
        return exists(url) || (part.standardizedFileURL.path != own && exists(part))
    }
    guard isTaken(requested) else { return requested }
    let extensionPart = requested.pathExtension
    let stem = requested.deletingPathExtension().lastPathComponent
    for number in 2...10_000 {
        let name = extensionPart.isEmpty ? "\(stem) \(number)" : "\(stem) \(number).\(extensionPart)"
        let candidate = requested.deletingLastPathComponent().appendingPathComponent(name)
        if !isTaken(candidate) { return candidate }
    }
    return requested.deletingLastPathComponent().appendingPathComponent(UUID().uuidString)
}

/// A single file coming to this Mac, written to `name.bridgey-part` beside the name it reserves. With
/// files_resume_draft1 (`resumable`) an interruption keeps the part for a later attempt, with a private record
/// (FileResume.swift); a kept part is reopened for update, read again and cut to its record before it is resumed.
final class IncomingFileTransfer {
    enum Phase: Equatable {
        /// Reading a kept partial again; its record says `length` verified bytes with this SHA-256.
        case checking(length: Int64, prefix: Data)
        /// files.resume sent for this offset; waiting for files.resume.ack.
        case proposed(Int64)
        case receiving
    }

    /// After the kept partial was read again.
    enum CheckOutcome: Equatable {
        /// Send files.resume with this plaintext.
        case propose(offset: Int64, payload: Data)
        /// The partial no longer matches its record: from byte zero (files.accept), with this record to save.
        case restart(ResumeRecord?)
        /// The partial could not be cut back: the file fails (storage).
        case failed
    }

    enum AckOutcome: Equatable {
        case resume
        case restart(ResumeRecord?)
        /// Not an answer to what this Mac proposed: cancel the file and delete the partial.
        case invalid
        case failed
    }

    /// What an interruption leaves: the record as it was, a new record to save, or nothing (the partial goes).
    enum KeptOutcome: Equatable {
        case unchanged
        case record(ResumeRecord)
        case discard
    }

    let transferID: String
    let displayName: String
    let expectedSize: Int64
    private let expectedHash: String
    let partialURL: URL
    private let directory: URL
    /// The name the part reserves (its own name less `.bridgey-part`), and the offered name it was reserved for.
    private let reservedURL: URL
    private let reservedFor: String
    private let handle: FileHandle
    private let directoryAccess: ReceiveDirectoryAccess
    private var hasher: ResumeHasher
    private(set) var receivedSize: Int64 = 0
    private var nextSequence: Int64 = 0
    /// files_resume_draft1: kept on an interruption, with a record in private storage.
    let resumable: Bool
    /// The authenticated device it comes from.
    let peer: String
    private(set) var phase: Phase = .receiving
    /// `receivedSize` when the record was last written.
    private var checkpointAt: Int64 = 0
    private var closed = false
    private var lastProgressAt = ProcessInfo.processInfo.systemUptime
    private var lastProgressBytes: Int64 = 0
    private var smoothedBytesPerSecond = 0.0

    init(offer: FileOfferPayload, directoryAccess: ReceiveDirectoryAccess, resumable: Bool = false, peer: String = "") throws {
        transferID = offer.transferId
        expectedSize = offer.size
        expectedHash = offer.sha256
        self.directoryAccess = directoryAccess
        self.resumable = resumable
        self.peer = peer.lowercased()
        let sanitized = receivedFileName(offer.name)
        displayName = sanitized
        directory = directoryAccess.url
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let finalURL = uniqueReceivedFileURL(directory.appendingPathComponent(sanitized))
        guard receivedFileIsContained(finalURL, in: directory) else { throw PairingError.invalidMessage }
        reservedURL = finalURL
        reservedFor = sanitized
        partialURL = finalURL.appendingPathExtension("bridgey-part")
        // A new file only: a name that exists in any form (a dangling link included) refuses the transfer.
        guard let opened = try? ReceivedPartial.open(partialURL, create: true) else { throw PairingError.invalidMessage }
        handle = opened
        hasher = ResumeHasher(keepBlocks: false)
    }

    /// A kept partial for this offer: reopened for update (never truncated here), to be read again first.
    init(resuming record: ResumeRecord, offer: FileOfferPayload, directoryAccess: ReceiveDirectoryAccess) throws {
        transferID = offer.transferId
        expectedSize = offer.size
        expectedHash = offer.sha256
        self.directoryAccess = directoryAccess
        resumable = true
        peer = record.peer
        displayName = receivedFileName(offer.name)
        directory = directoryAccess.url
        partialURL = record.partURL
        reservedURL = URL(fileURLWithPath: String(record.partURL.path.dropLast(FileResume.partSuffix.count)))
        reservedFor = record.name
        guard ResumeRecord.validPart(record.part), receivedFileIsContained(record.partURL, in: directoryAccess.url),
              let prefix = Data(base64Encoded: record.prefix), prefix.count == 32, record.length > 0, record.length <= offer.size else {
            throw PairingError.invalidMessage
        }
        // Not through a link, and only a plain file of this user with no other name (security review 1.0).
        handle = try ReceivedPartial.open(record.partURL, create: false)
        hasher = ResumeHasher(keepBlocks: false)
        phase = .checking(length: record.length, prefix: prefix)
        checkpointAt = record.length
    }

    /// The record of `verified` bytes of this partial, for private storage.
    func record(verified: (length: Int64, digest: Data)) -> ResumeRecord {
        ResumeRecord(peer: peer, size: expectedSize, sha256: expectedHash, length: verified.length, prefix: verified.digest.base64EncodedString(),
                     dir: directory.standardizedFileURL.path, part: partialURL.lastPathComponent, name: displayName, updated: 0, transfer: transferID)
    }

    /// Written as a resumable file starts, with nothing verified, so a crash before the first checkpoint leaves
    /// nothing behind: the next start sweeps records with nothing verified, and their parts.
    func initialRecord() -> ResumeRecord? {
        resumable ? record(verified: hasher.checkpoint(size: expectedSize)) : nil
    }

    /// `maximumChunk` is 24 KiB for JSON chunks and 1 MiB for binary ones (draft files_fast_draft1). A chunk before
    /// files.resume.ack is invalid.
    func append(_ data: Data, sequence: Int64, maximumChunk: Int = 24 * 1024) throws {
        guard phase == .receiving,
              sequence == nextSequence,
              data.count <= maximumChunk,
              receivedSize + Int64(data.count) <= expectedSize else { throw PairingError.invalidMessage }
        try handle.write(contentsOf: data)
        hasher.update(data)
        receivedSize += Int64(data.count)
        nextSequence += 1
    }

    /// Every 64 MiB of a resumable file: its bytes go to stable storage, then the record that names them.
    func checkpointIfDue() -> ResumeRecord? {
        guard resumable, receivedSize - checkpointAt >= FileResume.checkpointEvery, (try? handle.synchronize()) != nil else { return nil }
        checkpointAt = receivedSize
        return record(verified: hasher.checkpoint(size: expectedSize))
    }

    /// The kept partial was read again (`result`, nil when it could not be read). Its bytes match the record: cut
    /// it to that length and propose resuming. They do not: empty it and start from zero.
    func applyCheck(_ result: (hasher: SHA256, digest: Data)?) -> CheckOutcome {
        guard case let .checking(length, prefix) = phase else { return .failed }
        if let result, FileResume.equalInConstantTime(result.digest, prefix),
           (try? handle.truncate(atOffset: UInt64(length))) != nil, (try? handle.seekToEnd()) != nil {
            hasher = ResumeHasher(resumed: result.hasher, length: length, digest: result.digest)
            receivedSize = length
            checkpointAt = length
            phase = .proposed(length)
            // Progress counts from the offset, not as bytes that arrived in an instant.
            lastProgressAt = ProcessInfo.processInfo.systemUptime
            lastProgressBytes = length
            return .propose(offset: length, payload: FileResume.resumePayload(transferID: transferID, offset: length, prefix: result.digest))
        }
        return restart() ? .restart(initialRecord()) : .failed
    }

    /// files.resume.ack for what this Mac proposed: go on from there, or from byte zero; anything else is invalid.
    func applyAck(_ plaintext: Data) -> AckOutcome {
        guard case let .proposed(proposed) = phase,
              let offset = FileResume.parseAck(plaintext, transferID: transferID, proposed: proposed) else { return .invalid }
        if offset == proposed {
            phase = .receiving
            return .resume
        }
        return restart() ? .restart(initialRecord()) : .failed
    }

    private func restart() -> Bool {
        guard (try? handle.truncate(atOffset: 0)) != nil, (try? handle.seek(toOffset: 0)) != nil else { return false }
        hasher = ResumeHasher(keepBlocks: false)
        receivedSize = 0
        checkpointAt = 0
        nextSequence = 0
        phase = .receiving
        return true
    }

    /// The transfer was interrupted (disconnect, timeout, quit): a resumable file's verified bytes go to stable
    /// storage and stay for a later attempt. Closes the file either way; the caller deletes it on `.discard`.
    func keepForLater() -> KeptOutcome {
        defer { close() }
        guard resumable, !closed else { return .discard }
        switch phase {
        case .checking, .proposed:
            // Untouched since its record, or cut back to the offset proposed.
            return .unchanged
        case .receiving:
            let verified = hasher.checkpoint(size: expectedSize)
            guard verified.length > 0, (try? handle.synchronize()) != nil else { return .discard }
            return .record(record(verified: verified))
        }
    }

    /// A copy of the open partial's descriptor, for reading it again off the main thread; -1 once closed.
    func duplicateDescriptor() -> Int32 {
        closed ? -1 : dup(handle.fileDescriptor)
    }

    func finish(expectedHash completionHash: String) throws -> URL {
        let synced = (try? handle.synchronize()) != nil
        // The part must still be the file written here, not a link put at its name meanwhile.
        let samePart = ReceivedPartial.stillAt(partialURL, handle: handle)
        close()
        let actual = hasher.finalize().base64EncodedString()
        guard synced, samePart,
              phase == .receiving,
              receivedSize == expectedSize,
              completionHash == expectedHash,
              actual == expectedHash else {
            try? FileManager.default.removeItem(at: partialURL)
            throw PairingError.invalidMessage
        }
        // The name is chosen now: the one the part reserved while it is free, else the next free one. Never
        // overwriting: moveItem fails when the destination exists.
        let destination = reservedFor == displayName && !FileManager.default.fileExists(atPath: reservedURL.path)
            ? reservedURL
            : uniqueReceivedFileURL(directory.appendingPathComponent(displayName), ownPart: partialURL)
        guard receivedFileIsContained(destination, in: directory) else {
            try? FileManager.default.removeItem(at: partialURL)
            throw PairingError.invalidMessage
        }
        FinderMetadata.quarantine(partialURL)
        try FileManager.default.moveItem(at: partialURL, to: destination)
        return destination
    }

    func progressStatus(force: Bool = false) -> String? {
        let now = ProcessInfo.processInfo.systemUptime
        let elapsed = now - lastProgressAt
        if !force && elapsed < 0.25 && receivedSize < expectedSize { return nil }
        if elapsed > 0 {
            smoothedBytesPerSecond = smoothedRate(smoothedBytesPerSecond, sample: Double(max(0, receivedSize - lastProgressBytes)) / elapsed,
                                                  elapsed: elapsed)
        }
        lastProgressAt = now
        lastProgressBytes = receivedSize
        return TransfersText.progressDetail(transferred: receivedSize, total: expectedSize, bytesPerSecond: smoothedBytesPerSecond)
    }

    private func close() {
        guard !closed else { return }
        closed = true
        try? handle.close()
    }

    /// Cancelled, failed or invalid: the partial goes.
    func cancel() {
        close()
        try? FileManager.default.removeItem(at: partialURL)
    }
}

private final class MacIdentity {
    private let key: P256.Signing.PrivateKey

    /// The key always comes from the pairing file. It is created only by `MacPairingStore`, and
    /// never because a read failed.
    init?(rawKey: Data) {
        guard let key = try? P256.Signing.PrivateKey(rawRepresentation: rawKey) else { return nil }
        self.key = key
    }

    var publicKey: String { key.publicKey.x963Representation.base64EncodedString() }

    func sign(_ data: Data) -> String {
        (try? key.signature(for: data).derRepresentation.base64EncodedString()) ?? ""
    }
}


// MARK: - Calls window (draft dialer_draft1)

extension PairingCoordinator {
    /// A phone, by this session's own evidence: never a Mac or a restricted device.
    private func callsSource(_ id: String) -> Bool {
        guard !settings.isAgent(id), let link = registry.state(for: id), link.featureStateReceived else { return false }
        return !link.remoteHandoffTakeover && link.smsPlatform != .macos
    }

    /// What this Mac advertises to `current`: on and allowed for it, on a protocol 2 session.
    fileprivate func callsAdvertised(to current: Session) -> Bool {
        settings.isEnabled(.dialer, for: current.remoteDeviceID) && current.remoteProtocol >= 2 && current.envelopeKey != nil
            && !settings.isAgent(current.remoteDeviceID)
    }

    /// The Calls window can use `id` now: on and allowed at both ends, connected, protocol 2.
    func callsAvailable(for id: String) -> Bool {
        guard callsSource(id), let current = registry.session(for: id), callsAdvertised(to: current) else { return false }
        return registry.state(for: id)?.remoteFeatures[.dialer] == true
    }

    /// Connected phones the window can pick from (allowed or not yet).
    var callsPhones: [PhoneConnection] { connectedPhones.filter { callsSource($0.id) } }

    /// The Calls window's phones: the connected ones, then those that are away with contacts or calls kept here.
    var callsWindowPhones: [CallsPhoneItem] {
        let connected = callsPhones.map { CallsPhoneItem(id: $0.id, name: $0.name) }
        let away = trustedDevices.filter { device in
            !connectedPhones.contains { $0.id == device.id } && settings.isEnabled(.dialer, for: device.id) && callsKept(device.id)
        }
        return connected + away.map { CallsPhoneItem(id: $0.id, name: $0.name) }
    }

    private func callsKept(_ id: String) -> Bool { PhonebookBook.allCases.contains { phonebook.keeps(id, $0) } }

    /// Recent calls to show: the phone's own answer, else the history kept here; with contact names where a call has none.
    func knownRecents(_ id: String) -> [RecentCall] {
        let data = phoneCalls.data(id)
        return data.recentsLoaded ? phonebook.named(data.recents, phoneID: id) : phonebook.recents(id)
    }

    /// What the window shows for `id`.
    func callsAvailability(for id: String) -> CallsAvailability {
        guard let phone = connectedPhones.first(where: { $0.id == id }) else { return callsKept(id) ? .ready : .noPhone }
        if !settings.isEnabled(.dialer, for: id) { return .macOff(phone.name) }
        if let current = registry.session(for: id), current.remoteProtocol < 2 || current.envelopeKey == nil { return .phoneTooOld(phone.name) }
        if phone.state.remoteFeatures[.dialer] != true { return .phoneOff(phone.name) }
        // What is kept here shows at once; calling waits for the phone's status.
        return phoneCalls.data(id).status == nil && !callsKept(id) ? .loading(phone.name) : .ready
    }

    /// The window's Turn On (and Settings): the switch here, and this phone's permission. Off forgets what was kept.
    func setCallsWindow(enabled: Bool, for id: String) {
        if enabled && settings.globalFeatures[.dialer] != true { settings.setGlobal(.dialer, enabled: true) }
        settings.setForDevice(id, feature: .dialer, enabled: enabled)
        if !enabled { phoneCalls.forget(id) }
    }

    fileprivate func receiveDialerMessage(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id,
              let key = current.pairingKey, let id = message.messageId, current.acceptMessageID(id),
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { return }
        let phoneID = current.remoteDeviceID
        guard callsAvailable(for: phoneID) else { return }
        phoneCalls.receive(kind: message.kind, data: data, from: phoneID)
    }
}

// MARK: - Contacts and call history (drafts contacts_sync_draft1, call_history_sync_draft1)

extension PairingCoordinator {
    /// What this Mac advertises to `current`: on and allowed for it, on a protocol 2 session, never to a Mac or a server.
    fileprivate func phonebookAdvertised(to current: Session, _ book: PhonebookBook) -> Bool {
        settings.isEnabled(book.feature, for: current.remoteDeviceID) && current.remoteProtocol >= 2 && current.envelopeKey != nil
            && !settings.isAgent(current.remoteDeviceID) && registry.state(for: current.remoteDeviceID)?.remoteHandoffTakeover != true
    }

    /// On and allowed at both ends, connected, and the other end is a phone.
    func phonebookAvailable(for id: String, _ book: PhonebookBook) -> Bool {
        guard callsSource(id), let current = registry.session(for: id), phonebookAdvertised(to: current, book) else { return false }
        return registry.state(for: id)?.remoteFeatures[book.feature] == true
    }

    /// A switch here or the phone's map changed: a copy that is not allowed any more goes.
    fileprivate func phonebookPolicyChanged(_ id: String) {
        let link = registry.session(for: id) == nil ? nil : registry.state(for: id).flatMap { $0.featureStateReceived ? $0 : nil }
        guard let link else {
            phonebook.policyChanged(id, phoneAllows: nil)
            return
        }
        phonebook.policyChanged(id) { link.remoteFeatures[$0.feature] == true }
    }

    fileprivate func receivePhonebookMessage(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id,
              let key = current.pairingKey, let id = message.messageId, current.acceptMessageID(id),
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { return }
        phonebook.receive(kind: message.kind, data: data, from: current.remoteDeviceID)
    }

    /// A text or call from a number the phone showed no name for: the contact kept here.
    fileprivate func named(_ payload: RemoteNotificationPayload, from deviceID: String) -> RemoteNotificationPayload {
        var copy = payload
        copy.sentTitle = LenientText(payload.title)
        if let name = phonebook.name(for: payload.title, phoneID: deviceID) { copy.title = name }
        return copy
    }
}

// MARK: - Text messages (draft sms_draft1)

let smsReplyActionIdentifier = "bridgey.sms.reply"
let smsConversationUserInfoKey = "bridgeySmsConversation"
let smsThreadUserInfoKey = "bridgeySmsThread"

/// A JSON boolean read leniently: anything else is false, never a decoding error.
struct LenientFlag: Codable, Equatable {
    let value: Bool
    init(_ value: Bool) { self.value = value }
    init(from decoder: Decoder) throws {
        value = (try? decoder.singleValueContainer().decode(Bool.self)) ?? false
    }
    func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(value)
    }
}

/// A JSON string read leniently: anything else is nil, never a decoding error.
struct LenientText: Codable, Equatable {
    let value: String?
    init(_ value: String?) { self.value = value }
    init(from decoder: Decoder) throws {
        value = try? decoder.singleValueContainer().decode(String.self)
    }
    func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(value)
    }
}

/// A positive JSON integer read leniently: anything else is nil, never a decoding error.
struct LenientInteger: Codable, Equatable {
    let value: Int?
    init(_ value: Int?) { self.value = value }
    init(from decoder: Decoder) throws {
        let container = try? decoder.singleValueContainer()
        if let number = try? container?.decode(Double.self), number.isFinite, number.rounded() == number, number >= 1, number <= 9_007_199_254_740_991 {
            value = Int(number)
        } else {
            value = nil
        }
    }
    func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(value)
    }
}

/// The Reply field on a text message notification.
func smsReplyAction() -> UNTextInputNotificationAction {
    UNTextInputNotificationAction(
        identifier: smsReplyActionIdentifier,
        title: L10n.text("sms.reply", fallback: "Reply"),
        options: [],
        textInputButtonTitle: L10n.text("sms.send", fallback: "Send"),
        textInputPlaceholder: L10n.text("sms.reply.placeholder", fallback: "Text message")
    )
}

/// No answer came, so it may have gone out after all.
func smsUnconfirmedText(_ phone: String) -> String {
    String(format: L10n.text("sms.reason.unconfirmed", fallback: "%@ didn\u{2019}t confirm it."), phone)
}

/// Why a send did not go, in plain words.
func smsFailureText(_ reason: SmsSendReason?, phone: String) -> String {
    switch reason {
    case .disabled: String(format: L10n.text("sms.reason.disabled", fallback: "Text messages is off on %@."), phone)
    case .permission: String(format: L10n.text("sms.reason.permission", fallback: "Allow SMS for Bridgey on %@."), phone)
    case .invalid: L10n.text("sms.reason.invalid", fallback: "That number can\u{2019}t get texts from Bridgey.")
    case .group: String(format: L10n.text("sms.reason.group", fallback: "Reply to group messages on %@."), phone)
    case .noSim: String(format: L10n.text("sms.reason.noSim", fallback: "%@ has no SIM ready to send."), phone)
    case .rateLimited: L10n.text("sms.reason.rateLimited", fallback: "Too many texts at once. Wait a moment and try again.")
    case .notFound: String(format: L10n.text("sms.reason.notFound", fallback: "%@ couldn\u{2019}t find that conversation."), phone)
    case .radioOff: String(format: L10n.text("sms.reason.radioOff", fallback: "The mobile network is off on %@."), phone)
    case .noService: String(format: L10n.text("sms.reason.noService", fallback: "%@ has no mobile signal."), phone)
    case .failed, nil: String(format: L10n.text("sms.reason.failed", fallback: "%@ couldn\u{2019}t send it."), phone)
    }
}

extension PairingCoordinator {
    /// Text messages is on here and on the phone, and the phone is connected.
    func textMessagesAvailable(for id: String) -> Bool {
        settings.smsEnabled && registry.session(for: id) != nil &&
            SmsSourceRules.canRequest(registry.state(for: id), restricted: settings.isAgent(id))
    }

    /// Settings > Text messages is on.
    var textMessagesSettingOn: Bool { settings.smsEnabled }
    /// The settings the Messages window observes (its switch and Codes from messages).
    var observedSettings: BridgeySettings { settings }
    /// Copy code shows on messages only while Codes from messages is on.
    var codesEnabledForMessages: Bool { settings.codesEnabled }

    /// Authenticated phone sources; a Mac's Text messages switch only enables its client.
    var textMessageSourceCandidates: [PhoneConnection] {
        connectedPhones.filter { SmsSourceRules.isPhone($0.state, restricted: settings.isAgent($0.id)) }
    }

    /// Connected SMS providers with Text messages on, in connection order.
    var textMessagePhones: [PhoneConnection] { textMessageSourceCandidates.filter { $0.state.remoteSms } }

    /// The Messages window's phones: the connected ones, then the ones that are away with conversations kept here. A
    /// phone that turned Text messages off, or was forgotten, has none.
    var messagesPhones: [MessagesPhone] {
        guard settings.smsEnabled else { return [] }
        let connected = textMessagePhones.map { MessagesPhone(id: $0.id, name: $0.name) }
        let away = trustedDevices.filter { device in
            !connected.contains { $0.id == device.id } && !settings.isAgent(device.id) && textMessages.hasConversations(device.id)
        }
        return connected + away.map { MessagesPhone(id: $0.id, name: $0.name, away: true) }
    }

    /// The Messages window opens: conversations kept for phones that are away load from disk.
    func loadKeptMessages() {
        guard settings.smsEnabled else { return }
        for device in trustedDevices where !settings.isAgent(device.id) { textMessages.loadKept(device.id) }
    }

    /// Settings > Text messages. Off deletes every conversation this Mac kept.
    func setTextMessagesEnabled(_ enabled: Bool) {
        settings.setSmsEnabled(enabled)
        if !enabled { textMessages.deleteAll() }
        sendFeatureState()
        if enabled {
            for phone in textMessagePhones { textMessages.phoneReady(phone.id) }
        }
    }

    func setTextMessagesKeepOnMac(_ keep: Bool) {
        settings.setSmsKeepOnMac(keep)
        textMessages.keepOnDiskChanged(keep)
    }

    /// Delete messages on this Mac: the cache goes; phones send their status again and the newest
    /// conversations load from them.
    func deleteTextMessagesOnMac() {
        textMessages.deleteAll()
        sendFeatureState()
    }

    /// Settings card: the selected phone's Text messages state.
    var textMessagesDisplay: SmsPhoneDisplay {
        let phones = textMessageSourceCandidates
        // Keep a selected phone, otherwise prefer an enabled provider over a connected Mac or disabled phone.
        guard let phone = phones.first(where: { $0.id == session?.remoteDeviceID && $0.state.remoteSms }) ??
                textMessagePhones.first ?? phones.first else { return .noPhone }
        guard phone.state.remoteSms else { return .phoneOff(phone.name) }
        guard let status = textMessages.data(phone.id).status else { return .waiting(phone.name) }
        return .ready(phone.name, status)
    }

    fileprivate func receiveTextMessage(_ message: PairingMessage, in current: Session) {
        guard settings.smsEnabled, registry.isActive(current), message.sessionId == current.id,
              let key = current.pairingKey, let id = message.messageId, current.acceptMessageID(id),
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { return }
        let phoneID = current.remoteDeviceID
        let link = registry.state(for: phoneID)
        if message.kind == SmsKinds.status {
            guard SmsSourceRules.acceptsStatus(data, link: link, restricted: settings.isAgent(phoneID)) else { return }
            registry.update(phoneID) { $0.smsProviderConfirmed = true }
            publish()
        } else {
            guard textMessagesAvailable(for: phoneID) else { return }
        }
        textMessages.receive(kind: message.kind, data: data, from: phoneID)
    }

    fileprivate func smsReplyAvailable(_ payload: RemoteNotificationPayload, deviceID: String) -> Bool {
        payload.callType == nil && payload.smsReply?.value == true && textMessagesAvailable(for: deviceID)
    }

    fileprivate func smsUserInfo(_ payload: RemoteNotificationPayload, deviceID: String) -> [String: Any] {
        guard smsReplyAvailable(payload, deviceID: deviceID) else { return [:] }
        var info: [String: Any] = [smsConversationUserInfoKey: true]
        if let thread = payload.smsThreadId?.value { info[smsThreadUserInfoKey] = thread }
        return info
    }

    /// Reply on a text message notification: through the phone, which picks the messaging app's own
    /// reply or SMS (docs/protocol.md). A reply that cannot go says so in a notification.
    func sendSmsReply(_ notificationID: String, deviceID: String, text: String, source: NotificationHistoryItem? = nil) {
        let body = String(text.utf16.prefix(SmsLimits.body)) ?? text
        guard SmsRequests.isSendableBody(body) else { return }
        if smsReplySources.count >= 50 { smsReplySources.removeAll() }
        smsReplySources["\(deviceID)|\(notificationID)"] = source
        if textMessages.send(body, to: .notification(notificationID), phoneID: deviceID) == nil {
            postReplyFailed(SmsOutgoing(id: UUID().uuidString.lowercased(), phoneID: deviceID, target: .notification(notificationID),
                                        body: body, subId: nil, createdAt: Date(), state: .failed,
                                        reason: textMessagesAvailable(for: deviceID) ? .failed : .disabled))
        }
        diagnostics.record(category: "notification", event: "sms_reply_sent")
    }

    /// The typed text comes back with the reason. Unconfirmed: the phone went, or stayed silent, before it said how it went.
    fileprivate func postReplyFailed(_ item: SmsOutgoing) {
        var source: NotificationHistoryItem?
        if case let .notification(notificationID) = item.target {
            source = smsReplySources["\(item.phoneID)|\(notificationID)"]
        }
        let connected = registry.session(for: item.phoneID) != nil
        BridgeyNotice.post(UnsentReply(
            text: item.body, appName: source?.applicationName, packageName: source?.packageName, deviceID: item.phoneID,
            deviceName: phoneName(item.phoneID), reason: item.unconfirmed ? .uncertain : connected ? .failed : .away, sms: true,
            threadID: source?.smsThreadID, detail: !connected ? nil : item.unconfirmed ? smsUnconfirmedText(phoneName(item.phoneID)) : smsFailureText(item.reason, phone: phoneName(item.phoneID))
        ), id: item.id)
        diagnostics.record(category: "notification", event: "sms_reply_failed", outcome: item.reason?.rawValue ?? "failed")
    }

    /// Copy code on a message in the conversation view: the same engine and guard as the
    /// notifications (Codes from messages must be on). The code goes to the clipboard concealed.
    func copyCodeFromMessage(_ text: String, sender: String) async -> Bool {
        guard settings.codesEnabled, looksLikeOtpTraffic(text), text.utf16.count <= CodeRelay.maximumTextLength else { return false }
        let reader = codeReader(engine: settings.codesEngine, local: codeModel.engine, relay: CodeRelay.baseURL, installID: settings.codesInstallID)
        guard case let .code(code) = await reader.read(text: text, sender: sender) else { return false }
        codeClipboard.copy(code)
        diagnostics.record(category: "notification", event: "code_copied_message")
        return true
    }
}

/// Settings > Text messages: the selected phone.
enum SmsPhoneDisplay: Equatable {
    case noPhone
    case phoneOff(String)
    case waiting(String)
    case ready(String, SmsPhoneStatus)
}

// MARK: - Browser support (BrowserSupport.swift, docs/browser-extensions.md)

extension PairingCoordinator: BrowserSupportHost {
    /// Paired devices for the extension's list: name, platform hint and state only. Agent servers are left out.
    func browserDevices() -> [BrowserDevice] {
        trustedDevices.filter { !settings.isAgent($0.id) }.map { device in
            let link = registry.state(for: device.id)
            let connected = link != nil && registry.session(for: device.id).map(registry.isActive) == true
            let platform = browserPlatform(device.id, link: link)
            return BrowserDevice(
                id: device.id, name: device.name, platform: platform, connected: connected,
                links: connected && isFeatureAvailable(.links, for: device.id),
                calls: connected && platform != "macos" && platform != "windows" && isFeatureAvailable(.calls, for: device.id)
            )
        }
    }

    /// Discovery's platform hint, else what the session showed: a Mac sends handoff_takeover_draft1, a phone its SMS
    /// platform. Empty when unknown.
    func browserPlatform(_ id: String, link: PhoneLinkState?) -> String {
        let hint = (lastPeers + tailnetPeers).first { $0.deviceIDHint?.lowercased() == id.lowercased() }?.platformHint ?? ""
        if ["android", "macos", "windows", "ios", "linux"].contains(hint) { return hint }
        if link?.remoteHandoffTakeover == true { return "macos" }
        if let platform = link?.smsPlatform { return platform.rawValue }
        return ""
    }

    /// Sends one checked address from the extension to one device with the paths Bridgey already has: links as
    /// quick.request (open or offer), tel: as a call request from that phone under Settings > Calls > When another
    /// app asks to call, and an email address as clipboard text.
    func browserSend(_ address: BrowserAddress, to id: String, completion: @escaping (BrowserSendOutcome) -> Void) {
        guard trustedDevices.contains(where: { $0.id == id }), !settings.isAgent(id) else { completion(.failed("unknown_device")); return }
        guard let current = registry.session(for: id), registry.isActive(current) else { completion(.failed("not_connected")); return }
        switch address {
        case let .web(link):
            guard isFeatureAvailable(.links, for: id) else { completion(.failed("links_off")); return }
            let open = registry.state(for: id)?.remoteLinksOpen == true
            quickActions.sendBrowserLink(link, to: id, open: open, send: { [weak self, weak current] payload in
                guard let self, let current else { return false }
                return self.sendQuickPayload(kind: "quick.request", payload: payload, to: current)
            }, completion: completion)
        case let .mailto(addresses):
            guard isFeatureAvailable(.clipboard, for: id) else { completion(.failed("unsupported")); return }
            completion(sendText(addresses, to: id) ? .copied : .failed("failed"))
        case let .tel(number):
            let platform = browserPlatform(id, link: registry.state(for: id))
            guard platform != "macos", platform != "windows", isFeatureAvailable(.calls, for: id) else { completion(.failed("calls_off")); return }
            switch otherAppCallDecision(source: .link, policy: settings.otherAppCallPolicy) {
            case .refuse:
                completion(.failed("calls_off"))
            case .callNow:
                completion(sendCall(number, to: current) ? .calling : .failed("not_connected"))
            case .ask:
                // Answer the browser first: the question is a modal alert on this Mac.
                completion(.asking)
                let name = current.peerName
                DispatchQueue.main.async { [weak self] in
                    guard let self, self.confirmCall(number, phoneName: name), let target = self.registry.session(for: id) else { return }
                    self.sendCall(number, to: target)
                }
            }
        }
    }
}

// MARK: - Test instance control (debug builds with BridgeyTestInstance only)

/// Commands for live tests, as files in `/tmp/<bundle id>-control/` (each is deleted once read):
/// `pair` ("host:port", dials that phone like a pairing the user started), `drop-lan` (closes every LAN
/// session, refuses new ones and turns on relay only: the phone left home), `restore-lan` ("host:port": ends
/// relay only and tunnel sessions, listens again and dials the trusted phone there over the LAN; the phone came
/// home, so the next `drop-lan` can be timed again), `clipboard` (sends this Mac's
/// clipboard, which is the instance's own pasteboard: AppPasteboard), `clipboard-text` (puts that text on it and sends it),
/// `send-file` (a path), `codes` (`local` or `cloud`: turns Codes from messages on with that engine, as
/// the switch in Settings > Notifications does; `off` turns it off), `read-code` (a message's text, read with the
/// engine Codes from messages uses for text messages, through the same guard; status.json gets the outcome and the
/// time, never the code), `cancel-files` (Cancel on every transfer, as Cancel all), and `autoconfirm` (kept: "Codes
/// match" is pressed for any prompt). `send-file` takes one path per line, sent in that order. Every second the
/// instance writes `status.json` with its sessions, its transfer rows, the codes settings, each phone's agents (name
/// and whether Codes is on) and how many codes.found it sent, so a test can time connects and failovers, follow a
/// transfer and follow a code to the phone.
extension PairingCoordinator {
    fileprivate var testControlDirectory: URL { URL(fileURLWithPath: "/tmp/\(Edition.identifier)-control", isDirectory: true) }

    fileprivate func startTestControl() {
        guard TestInstance.enabled, testControlTimer == nil else { return }
        try? FileManager.default.createDirectory(at: testControlDirectory, withIntermediateDirectories: true)
        // Five times a second, so a timed step (drop-lan) starts within 200 ms of the file appearing; its
        // events.jsonl line has the exact moment.
        testControlTimer = Timer.scheduledTimer(withTimeInterval: 0.2, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.testControlTick() }
        }
    }

    private func takeTestCommand(_ name: String) -> String? {
        let url = testControlDirectory.appendingPathComponent(name)
        guard let text = try? String(contentsOf: url, encoding: .utf8) else { return nil }
        try? FileManager.default.removeItem(at: url)
        return text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// The instance's own pasteboard (AppPasteboard) for status.json: its text, change count and the last clipboard status.
    private func testClipboardStatus() -> [String: Any] {
        let pasteboard = AppPasteboard.current
        let text: Any = pasteboard.string(forType: .string) ?? NSNull()
        let status: Any = clipboardStatus ?? NSNull()
        return ["text": text, "changeCount": pasteboard.changeCount, "status": status]
    }

    private func testControlTick() {
        if let target = takeTestCommand("pair") {
            let parts = target.split(separator: ":")
            if parts.count == 2, let port = Int(parts[1]) {
                // As a tap on the nearby list: the discovered device at that host and port, with its ID and addresses.
                let host = String(parts[0])
                let found = lastPeers.first { $0.port == port && ($0.host == host || $0.addresses.contains(host)) }
                pair(host: host, port: port, peerName: "Test phone", deviceIDHint: found?.deviceIDHint, addresses: found?.addresses ?? [])
            }
        }
        if takeTestCommand("drop-lan") != nil {
            ConnectTiming.mark("test.drop_lan")
            testLanBlocked = true
            connect.setRelayOnly(true)
            listener?.cancel()
            listener = nil
            // LAN sessions on TCP, and tunnels on a LAN or private-network address (a race can carry the LAN too).
            for (_, current) in registry.broadcastTargets({ _, _ in true }) where current.tunnel == nil || current.tunnel?.route == "lan" || current.tunnel?.route == "vpn" {
                current.dropReason = "test_drop_lan"
                current.close()
            }
            BridgeyLog.transport.notice("test: LAN dropped, relay only")
        }
        if let target = takeTestCommand("restore-lan") {
            ConnectTiming.mark("test.restore_lan")
            testLanBlocked = false
            connect.setRelayOnly(false)
            if listener == nil { startListener() }
            for (_, current) in registry.broadcastTargets({ _, _ in true }) where current.tunnel != nil {
                current.dropReason = "test_restore_lan"
                current.close()
            }
            let parts = target.split(separator: ":")
            if parts.count == 2, let port = UInt16(parts[1]).flatMap(NWEndpoint.Port.init(rawValue:)), let phone = trustedDeviceIDs.first {
                dial(host: String(parts[0]), port: port, peerName: trustedName(phone), deviceID: phone)
            }
        }
        if takeTestCommand("allow") != nil { armPairing() }
        if let target = takeTestCommand("pair-address") { pairTailnet(target) }
        // Throwaway-only share acceptance controls. They never change OS activity or real-app settings.
        if let presence = takeTestCommand("share-presence") {
            switch presence {
            case "active": devicePresence.sample = { .available(idleSeconds: 0) }
            case "idle": devicePresence.sample = { .available(idleSeconds: 300) }
            case "locked": devicePresence.sample = { .locked }
            default: devicePresence.sample = DevicePresenceMonitor.systemSample
            }
            devicePresence.tick(force: true)
        }
        if let value = takeTestCommand("share-links-now") { settings.setOpenLinksRightAway(value == "on") }
        if let path = takeTestCommand("share-browser"), path.hasPrefix("/"), FileManager.default.isExecutableFile(atPath: path) {
            // Let live tests open an owned agent-browser tab instead of the person's everyday browser.
            quickActions.openURL = { [weak self] url in
                let process = Process()
                process.executableURL = URL(fileURLWithPath: path)
                process.arguments = [url.absoluteString]
                process.standardOutput = FileHandle.nullDevice
                process.standardError = FileHandle.nullDevice
                do { try process.run(); process.waitUntilExit() } catch { return false }
                let opened = process.terminationStatus == 0
                if opened, let self {
                    try? url.absoluteString.write(to: self.testControlDirectory.appendingPathComponent("share-opened-url"), atomically: true, encoding: .utf8)
                }
                return opened
            }
        }
        screenTestCommands { takeTestCommand($0) }
        if takeTestCommand("clipboard") != nil { sendClipboard() }
        if let text = takeTestCommand("clipboard-text"), !text.isEmpty {
            // The instance's own pasteboard (AppPasteboard), then Send clipboard.
            AppPasteboard.current.clearContents()
            AppPasteboard.current.setString(text, forType: .string)
            sendClipboard()
        }
        if let engine = takeTestCommand("codes") {
            if let chosen = CodeEngine(rawValue: engine) {
                settings.setCodesEngine(chosen)
                settings.setCodesEnabled(true)
            } else if engine == "off" {
                settings.setCodesEnabled(false)
            }
            sendFeatureState()
        }
        if let text = takeTestCommand("read-code"), !text.isEmpty {
            let reader = codeReader(engine: settings.codesEngine, local: codeModel.engine, relay: CodeRelay.baseURL, installID: settings.codesInstallID)
            let started = Date()
            testLastRead = ["outcome": "reading"]
            Task { @MainActor [weak self] in
                let outcome = await reader.read(text: text, sender: "TEST", channel: .sms)
                self?.testLastRead = ["outcome": outcome.diagnosticName, "seconds": Date().timeIntervalSince(started),
                                      "engine": self?.settings.codesEngine.rawValue ?? ""]
            }
        }
        if let paths = takeTestCommand("send-file") {
            let urls = paths.split(whereSeparator: \.isNewline).map { URL(fileURLWithPath: String($0)) }
            if !urls.isEmpty { _ = sendDroppedFiles(urls, to: nil) }
        }
        if takeTestCommand("cancel-files") != nil { cancelFileTransfer() }
        if FileManager.default.fileExists(atPath: testControlDirectory.appendingPathComponent("autoconfirm").path),
           let current = pairingSession, let token = current.token, current.code != nil, !current.localConfirmed {
            confirm(token: token)
        }
        let sessions: [[String: Any]] = registry.broadcastTargets({ _, _ in true }).map { id, current in
            ["peer": shortDeviceID(id), "tunnel": current.tunnel != nil, "route": current.tunnel?.route ?? "lan_tcp",
             "relay": current.tunnel?.relay ?? NSNull(), "vpn": current.tunnel?.vpn ?? NSNull()]
        }
        let now = Date()
        let agents: [String: Any] = agentsMirror.phones.reduce(into: [:]) { result, phone in
            result[shortDeviceID(phone.key)] = phone.value.agents.map { ["name": $0.name, "online": $0.online, "codes": $0.grant(.codes)?.isOn(at: now) == true] }
        }
        let sendsCodes = registry.broadcastTargets({ _, _ in true }).map { id, _ in
            [shortDeviceID(id): AgentsMirrorRules.sendsCodesFound(peerSupports: registry.state(for: id)?.remoteAgentsMirror == true,
                                                                  stateThisSession: registry.state(for: id)?.agentsStateReceived == true,
                                                                  agents: agentsMirror.agents(on: id), now: now)]
        }
        let transfers: [[String: Any]] = fileTransfers.values.sorted { $0.startedAt < $1.startedAt }.map { row in
            ["id": String(row.id.prefix(8)), "name": row.name, "status": row.status, "active": row.active, "incoming": row.incoming,
             "queued": row.queued, "bytes": row.bytesDone ?? -1, "total": row.bytesTotal ?? -1]
        }
        let status: [String: Any] = ["at": now.timeIntervalSince1970, "lanBlocked": testLanBlocked, "sessions": sessions, "transfers": transfers,
                                     "presence": connect.presence.rawValue, "trusted": trustRegistry.devices.count,
                                     "codes": ["enabled": settings.codesEnabled, "engine": settings.codesEngine.rawValue,
                                               "modelReady": codeModel.isReady],
                                     "agents": agents, "sendsCodesFound": sendsCodes, "codesFoundSent": testCodesFoundSent,
                                     "lastRead": testLastRead ?? NSNull(),
                                     "reveals": ["count": testReveals, "items": testRevealedItems, "waiting": receivedReveals.isWaiting],
                                     "transfersWindowShown": testTransfersWindowShown,
                                     "clipboard": testClipboardStatus(),
                                     "screen": macScreen.testStatus(injector: macScreenTestInjector),
                                     "phoneScreen": phoneScreenTestStatus()]
        if let data = try? JSONSerialization.data(withJSONObject: status) {
            try? data.write(to: testControlDirectory.appendingPathComponent("status.json"), options: .atomic)
        }
    }
}

// MARK: - Media of every device (draft media_peers_draft1, MediaDevices.swift)

extension PairingCoordinator {
    fileprivate func wireMediaDevices() {
        mediaDevices.refreshThisMac = { [weak self] in self?.mediaController.refresh() }
        mediaDevices.transmit = { [weak self] id, request, action, sequence in
            guard let self else { return false }
            if id == MediaDevices.thisMac {
                // Never answered inside this call: the card records the request first.
                DispatchQueue.main.async { [weak self] in
                    self?.mediaController.commandWhenReady(action: action.name, value: action.value) { accepted in
                        self?.mediaDevices.result(request, accepted: accepted, from: id)
                    }
                }
                return true
            }
            guard self.mediaPeerAvailable(id), let current = self.registry.session(for: id) else { return false }
            return self.sendQuickPayload(kind: "quick.request", payload: [
                "version": 1, "requestId": request, "feature": "media", "action": action.name, "value": action.value, "sequence": sequence
            ], to: current)
        }
    }

    /// `id` shows and answers for its player here: Media and the draft key on at both ends, protocol 2, never a restricted device.
    private func mediaPeerAvailable(_ id: String) -> Bool {
        guard let current = registry.session(for: id), let link = registry.state(for: id), link.featureStateReceived else { return false }
        return mediaPeersAllowed(mediaBoth: isFeatureAvailable(.media, for: id), peersThere: link.remoteMediaPeers,
                                 protocol2: current.remoteProtocol >= 2 && current.envelopeKey != nil, restricted: settings.isAgent(id))
    }

    /// A switch, a device's map or its trust changed: whoever may not take part any more leaves the card.
    fileprivate func mediaDevicesChanged() {
        mediaDevices.keep({ [weak self] id in self?.mediaPeerAvailable(id) == true }, thisMacOn: settings.globalFeatures[.media] == true)
    }

    /// `media.state` about the sender's own player. Dropped when it is not allowed, too large or malformed; never logged.
    fileprivate func receiveMediaState(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id, mediaPeerAvailable(current.remoteDeviceID),
              let key = current.pairingKey, let id = message.messageId, current.acceptMessageID(id),
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key), data.count <= 32_768,
              let payload = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { return }
        mediaDevices.receive(payload, from: current.remoteDeviceID)
    }
}

// MARK: - Mac screen to phone (draft screen_control_draft1, MacScreenShare.swift)

extension PairingCoordinator {
    fileprivate func wireMacScreen() {
        macScreen.send = { [weak self] id, kind, payload in
            guard let self, let current = self.registry.session(for: id) else { return false }
            return self.sendQuickPayload(kind: kind, payload: payload, to: current)
        }
        macScreen.link = { [weak self] id in
            guard let self, let current = self.registry.session(for: id), self.registry.isActive(current) else { return nil }
            return SessionDisplayLink(session: current)
        }
        macScreen.peer = { [weak self] id in
            guard let self, let current = self.registry.session(for: id) else { return nil }
            return self.screenPeer(current)
        }
        macScreen.identityKey = { [weak self] id in self?.trustRegistry.identityKey(for: id) }
        // Servers, agents and devices paired over the tailnet until trusted: never any screen access (unattended access too).
        macScreen.isRestricted = { [weak self] id in self?.settings.isAgent(id) == true }
        // Marked a server (its own map, or a first pairing over the tailnet) or trusted again: a stream or a prompt for it
        // ends at once rather than running on.
        settings.onAgentsChange = { [weak self] _ in
            self?.macScreen.policyChanged()
            self?.mediaDevicesChanged()
        }
        macScreen.peerAdvertises = { [weak self] id in self?.registry.state(for: id)?.remoteScreenControl == true }
        macScreen.controlGrant = { [weak self] id in self?.settings.isEnabled(.remoteInput, for: id) == true }
        macScreen.touchpadController = { [weak self] in self?.remoteInput.active?.deviceID }
        settings.raisingBlocked = { [weak self] in self?.macScreen.allowPossible == false }
        macScreen.onGrantsChange = { [weak self] in
            self?.sendFeatureState()
            self?.publish()
        }
        macScreen.audit = remoteInput.audit
    }

    /// The contract's view of a phone's session: its pinned key, this Mac's generation for the session and the nonce
    /// from the session key.
    fileprivate func screenPeer(_ current: Session) -> MacScreenPeer? {
        guard let key = current.pairingKey, let identity = trustRegistry.identityKey(for: current.remoteDeviceID) else { return nil }
        return MacScreenPeer(name: current.peerName, identityKey: identity, transport: current.screenTransport,
                             connection: ScreenControl.connectionNonce(sessionKey: key, sessionID: current.id))
    }

    /// This Mac's screen on the phone works both ways: the phone shows the key and it has a grant here.
    func screenControlAvailable(for id: String) -> Bool {
        registry.state(for: id)?.remoteScreenControl == true && macScreen.advertised(to: id)
    }

    /// display.request: through the shared message ID window, like screen.request. A phone without a grant here gets
    /// `disabled` from the host; a phone that does not show the key is ignored.
    fileprivate func receiveDisplayRequest(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id, let key = current.pairingKey,
              let id = message.messageId, current.acceptMessageID(id), let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key),
              registry.state(for: current.remoteDeviceID)?.remoteScreenControl == true else { return }
        macScreen.receiveRequest(data, from: current.remoteDeviceID, deviceName: current.peerName)
    }

    /// The viewer's stream messages: outside the message ID window (the stream's sequence guards them). A payload
    /// that does not decrypt is dropped and the session stays.
    fileprivate func receiveDisplayStream(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id, let key = current.pairingKey,
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key),
              screenControlAvailable(for: current.remoteDeviceID) else { return }
        macScreen.receiveStream(kind: message.kind, data: data, from: current.remoteDeviceID)
    }

    /// display.input: the contract packet, with the binding of the session it arrived on (the packet cannot name its
    /// own sender).
    fileprivate func receiveDisplayInput(_ message: PairingMessage, in current: Session) {
        guard registry.isActive(current), message.sessionId == current.id, let key = current.pairingKey,
              let nonce = message.nonce, let ciphertext = message.ciphertext,
              let data = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key),
              screenControlAvailable(for: current.remoteDeviceID), let peer = screenPeer(current) else { return }
        macScreen.receiveInput(data, from: current.remoteDeviceID, via: peer)
    }

    /// Test instance control files for the screen (TestControl above).
    fileprivate func screenTestCommands(_ take: (String) -> String?) {
        if let value = take("screen-grant") {
            // "<id prefix or all> off|ask|always|default"; default: the device follows Unattended access again.
            let parts = value.split(separator: " ").map(String.init)
            if parts.count == 2, parts[1] == "default" || MacScreenGrantMode(rawValue: parts[1]) != nil {
                for device in trustRegistry.devices where parts[0] == "all" || device.id.hasPrefix(parts[0]) {
                    macScreen.setGrant(MacScreenGrantMode(rawValue: parts[1]), for: device.id)
                }
            }
        }
        if let value = take("screen-unattended"), value == "on" || value == "off" {
            macScreen.setUnattended(value == "on")
        }
        if let value = take("remote-grant") {
            let parts = value.split(separator: " ").map(String.init)
            if parts.count == 2, parts[1] == "on" || parts[1] == "off" {
                let on = parts[1] == "on"
                // Settings without the Accessibility prompt: the test instance never asks macOS for anything.
                if on { settings.setGlobal(.remoteInput, enabled: true) }
                for device in trustRegistry.devices where parts[0] == "all" || device.id.hasPrefix(parts[0]) {
                    settings.setForDevice(device.id, feature: .remoteInput, enabled: on)
                }
                remoteInput.policyChanged()
                macScreen.policyChanged()
                sendFeatureState()
            }
        }
        if let value = take("screen-geometry") {
            let parts = value.lowercased().split(separator: "x").compactMap { Double($0) }
            if parts.count == 2, parts[0] >= 16, parts[1] >= 16 { macScreenTestDisplays?.resize(width: parts[0], height: parts[1]) }
        }
        phoneControlTestCommands(take)
        if take("screen-allow") != nil { macScreen.answerPendingPrompt(true) }
        if take("screen-deny") != nil { macScreen.answerPendingPrompt(false) }
        if take("screen-stop") != nil { macScreen.stopLocally() }
    }
}

// MARK: Phone control (draft phone_control_draft1), test instance control files

extension PairingCoordinator {
    /// Test instance control files for controlling a phone's screen (TestControl above). Positions are fractions of the
    /// phone's stream; they go through the same coordinator calls the window makes.
    fileprivate func phoneControlTestCommands(_ take: (String) -> String?) {
        if let value = take("phone-screen-show") { phoneScreen.setEnabled(value == "on") }
        if take("phone-screen-request") != nil { showPhoneScreen() }
        guard let id = phoneScreen.streaming.first else { return }
        if let value = take("phone-control") { value == "off" ? phoneScreen.endControl(id) : phoneScreen.beginControl(id) }
        func numbers(_ text: String) -> [Double] { text.split(separator: " ").compactMap { Double($0) } }
        if let value = take("phone-tap"), case let at = numbers(value), at.count == 2 {
            phoneScreen.controlInput(id, .touch(contact: 0, phase: .down, x: at[0], y: at[1]))
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.06) { [weak self] in
                self?.phoneScreen.controlInput(id, .touch(contact: 0, phase: .up, x: at[0], y: at[1]))
            }
        }
        if let value = take("phone-drag"), case let at = numbers(value), at.count == 4 {
            // A 300 ms drag in 10 steps, as a mouse would move.
            phoneScreen.controlInput(id, .touch(contact: 0, phase: .down, x: at[0], y: at[1]))
            for step in 1...10 {
                let f = Double(step) / 10
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.03 * Double(step)) { [weak self] in
                    let x = at[0] + (at[2] - at[0]) * f, y = at[1] + (at[3] - at[1]) * f
                    self?.phoneScreen.controlInput(id, .touch(contact: 0, phase: step == 10 ? .up : .move, x: x, y: y))
                }
            }
        }
        if let value = take("phone-scroll"), case let at = numbers(value), at.count == 4 {
            phoneScreen.controlInput(id, .scroll(dx: Int(at[0]), dy: Int(at[1]), x: at[2], y: at[3]))
        }
        if let text = take("phone-type"), !text.isEmpty { phoneScreen.controlInput(id, .text(text)) }
        if let name = take("phone-key"), let key = ScreenControl.Key.allCases.first(where: { $0.wire == name }) { phoneScreen.pressKey(id, key) }
        if let name = take("phone-nav"), let action = ScreenControl.Navigation(rawValue: name) { phoneScreen.controlInput(id, .navigate(action)) }
        if let path = take("phone-snapshot"), path.hasPrefix("/tmp/") {
            phoneScreenWindows.controller(for: id)?.snapshot(to: URL(fileURLWithPath: path), frame: phoneScreen.streams[id]?.receiver.snapshotImage())
        }
    }

    /// The phone screen part of the test instance's status.
    fileprivate func phoneScreenTestStatus() -> [String: Any] {
        guard let id = phoneScreen.streaming.first, let control = phoneScreen.controlState(id) else { return ["streaming": false] }
        let phase: String = switch control.phase {
        case .off: "off"
        case .starting: "starting"
        case .waiting: "waiting"
        case .active: "active"
        }
        return ["streaming": true, "capable": control.capable, "allowed": control.allowed, "phase": phase, "note": control.note?.rawValue ?? NSNull(),
                "geometry": [control.width, control.height], "sent": phoneScreen.controlSent(id)]
    }
}

/// A stream's way to its phone: the session it started on. Once that session has ended, sends fail. Any thread.
final class SessionDisplayLink: MacScreenLink, @unchecked Sendable {
    private weak var session: Session?
    private let sessionID: String
    private let key: Data

    init?(session: Session) {
        guard let key = session.pairingKey else { return nil }
        self.session = session
        sessionID = session.id
        self.key = key
    }

    private var open: Session? {
        guard let session, !session.ended, !session.closing else { return nil }
        return session
    }

    func sendJSON(kind: String, payload: [String: Any]) -> Bool {
        guard let session = open, let data = try? JSONSerialization.data(withJSONObject: payload), data.count <= DisplayLimits.startBytes,
              let encrypted = try? encrypt(data, key: key) else { return false }
        session.send(PairingMessage(kind: kind, sessionId: sessionID, messageId: UUID().uuidString.lowercased(),
                                    nonce: encrypted.nonce, ciphertext: encrypted.ciphertext))
        return true
    }

    func sendFrame(_ plaintext: Data, written: @escaping (Bool) -> Void) -> Bool {
        guard let session = open, let encrypted = try? encrypt(plaintext, key: key) else { return false }
        session.send(PairingMessage(kind: DisplayKinds.frame, sessionId: sessionID, nonce: encrypted.nonce, ciphertext: encrypted.ciphertext),
                     completion: written)
        return true
    }
}

// MARK: Resuming files (draft files_resume_draft1, FileResume.swift)

extension PairingCoordinator {
    /// At start: the kept partials, less those that can no longer be resumed.
    fileprivate func loadResumePartials() {
        let access = settings.receiveDirectoryAccess()
        resumePartials.load()
        withExtendedLifetime(access) {}
    }

    fileprivate func openIncomingFile(_ offer: FileOfferPayload, from phoneID: String, access: ReceiveDirectoryAccess, resumable: Bool) -> IncomingFileTransfer? {
        resumePartials.openIncoming(offer, from: phoneID, access: access, resumable: resumable)
    }

    /// Reads a kept partial again off the main thread, with files.resume.wait every 30 seconds meanwhile.
    fileprivate func checkKeptPartial(_ transferID: String, transfer: IncomingFileTransfer, length: Int64) {
        resumeChecks[transferID]?.cancel()
        resumeChecks[transferID] = ResumeCheck(descriptor: transfer.duplicateDescriptor(), length: length, waiting: { [weak self] in
            MainActor.assumeIsolated { self?.keptPartialStillChecking(transferID, transfer: transfer) }
        }, done: { [weak self] result in
            MainActor.assumeIsolated { self?.keptPartialChecked(transferID, transfer: transfer, result: result) }
        })
    }

    private func keptPartialStillChecking(_ transferID: String, transfer: IncomingFileTransfer) {
        guard incomingFiles[transferID] === transfer, case .checking = transfer.phase else { return }
        // The phone's wait for the answer starts again, and the row stays alive for the stall sweep.
        sendTransferControl(kind: "files.resume.wait", transferID: transferID, to: transferDevices[transferID].flatMap { registry.session(for: $0) })
        updateFileTransfer(id: transferID, name: transfer.displayName, status: fileTransfers[transferID]?.status ?? transfer.displayName, active: true)
    }

    /// The kept partial was read again: propose resuming after it (files.resume), or take the file from byte zero.
    private func keptPartialChecked(_ transferID: String, transfer: IncomingFileTransfer, result: (hasher: SHA256, digest: Data)?) {
        resumeChecks.removeValue(forKey: transferID)
        guard incomingFiles[transferID] === transfer, let current = transferDevices[transferID].flatMap({ registry.session(for: $0) }) else { return }
        switch transfer.applyCheck(result) {
        case let .propose(offset, payload):
            sendEncryptedClipboardMessage(kind: "files.resume", payload: payload, transferID: transferID, to: current)
            BridgeyLog.files.notice("file resume proposed transfer=\(String(transferID.prefix(8)), privacy: .public) offset=\(offset, privacy: .public)")
        case let .restart(record):
            if let record { resumePartials.save(record) }
            sendTransferControl(kind: "files.accept", transferID: transferID, to: current)
            BridgeyLog.files.notice("file kept part did not check out transfer=\(String(transferID.prefix(8)), privacy: .public)")
        case .failed:
            failIncomingFile(transferID, in: current)
            return
        }
        let status = "Receiving \(transfer.displayName): \(transfer.progressStatus(force: true)!)"
        fileTransferStatus = status
        updateFileTransfer(id: transferID, name: transfer.displayName, status: status, active: true)
    }

    /// An invalid answer or a storage error: the file ends, the phone is told and the partial goes.
    fileprivate func failIncomingFile(_ transferID: String, in current: Session) {
        guard let transfer = dropIncoming(transferID) else { return }
        markTransferCancelled(transferID)
        sendTransferControl(kind: "files.cancel", transferID: transferID, to: current)
        recordFileHistory(transferID, direction: .received, outcome: .failed, name: transfer.displayName, bytes: transfer.receivedSize,
                          localURL: nil, phoneID: current.remoteDeviceID)
        fileTransferStatus = "File transfer failed"
        markFileTransferFinished(id: transferID, status: "File transfer failed")
    }

    /// An incoming single file ends for good (cancelled, invalid, failed): the partial and its record go.
    fileprivate func dropIncoming(_ transferID: String) -> IncomingFileTransfer? {
        resumeChecks.removeValue(forKey: transferID)?.cancel()
        guard let transfer = incomingFiles.removeValue(forKey: transferID) else { return nil }
        resumePartials.drop(transfer)
        return transfer
    }

    /// An incoming single file was interrupted (disconnect, timeout, quit): a resumable one keeps its verified bytes,
    /// synced and recorded, for a later attempt; anything else goes as before.
    @discardableResult
    fileprivate func keepIncoming(_ transferID: String) -> IncomingFileTransfer? {
        resumeChecks.removeValue(forKey: transferID)?.cancel()
        guard let transfer = incomingFiles.removeValue(forKey: transferID) else { return nil }
        resumePartials.keep(transfer)
        return transfer
    }

    /// Quitting: every resumable partial is kept.
    fileprivate func keepResumableIncoming() {
        for transferID in Array(incomingFiles.keys) where incomingFiles[transferID]?.resumable == true {
            keepIncoming(transferID)
        }
    }

    /// The phone is back with Files and the key: the single files a disconnect interrupted go again, oldest first,
    /// while Resume interrupted files automatically is on (Settings > Files).
    fileprivate func resumeInterruptedFiles(_ phoneID: String, in current: Session) {
        guard current.fileResume, isFeatureAvailable(.files, for: phoneID) else { return }
        for transferID in autoResume.due(phone: phoneID, now: Date(), enabled: settings.autoResumeFiles)
            where outgoingFileSources[transferID] != nil && fileTransfers[transferID]?.active != true {
            BridgeyLog.files.notice("file sent again after an interruption transfer=\(String(transferID.prefix(8)), privacy: .public)")
            retryFileTransfer(id: transferID, quietly: true)
        }
    }
}

/// A server (the bridgey command) paired with this Mac directly: what marks it, and what it may send.
enum AgentPeerRules {
    /// An agent's own map: agent_draft1 with notify_draft1 and ask_draft1 (a phone never sends these to a Mac).
    static func isAgent(_ draftKeys: [String: Bool]) -> Bool {
        draftKeys[agentFeatureKey] == true && draftKeys[agentNotifyFeatureKey] == true && draftKeys[agentAskFeatureKey] == true
    }

    /// The session itself and Connect anywhere's pair secret and addresses; nothing that reaches this Mac's things.
    static func macAccepts(_ kind: String) -> Bool {
        kind.hasPrefix("pairing.") || ["heartbeat.ping", "heartbeat.pong", "features.update", "connect.setup", "connect.setup.ack", "connect.addresses"].contains(kind)
    }
}

// MARK: - Optional account and Continue with Tailscale (docs/protocol.md "Accounts", AccountController.swift)

extension PairingCoordinator: AccountHost {
    var accountMe: [String: Any]? {
        identity.map { ["deviceId": deviceID.lowercased(), "key": $0.publicKey, "platform": MeshInvites.ownPlatform, "name": deviceName] }
    }

    func accountSign(_ data: Data) -> String? { identity?.sign(data) }
    var accountControlled: Bool { settings.raisingBlocked() }
    var accountConnectReady: Bool { connectAdvertised }
    func accountTurnOnConnect() { settings.setConnectAway(true) }

    /// A server, by its own word in this session or the kind it signed when it was paired.
    private func accountServer(_ current: Session) -> Bool { current.peerServer || settings.invitedDevices[current.remoteDeviceID] == "cli" }

    func accountPeer(_ id: String) -> AccountPeer? {
        guard let current = registry.session(for: id), registry.isActive(current), !current.guest.isGuest, !isGuest(id), !accountServer(current),
              let key = current.remoteIdentityKey else { return nil }
        return AccountPeer(id: id, key: key)
    }

    func accountPath(_ id: String) -> AccountTailscale.Path? { registry.session(for: id).flatMap { accountPath(of: $0) } }

    fileprivate func accountPath(of current: Session) -> AccountTailscale.Path? {
        guard current.tunnel == nil, let path = current.connection.currentPath,
              let remote = path.remoteEndpoint, case let .hostPort(_, port) = remote, let host = endpointHost(remote),
              let local = path.localEndpoint.flatMap(endpointHost) else { return nil }
        return AccountTailscale.Path(remote: host, port: Int(port.rawValue), local: local)
    }

    func accountName(_ id: String) -> String {
        trustedDevices.first { $0.id == id }?.name ?? account.trust.members.first { $0.id == id }?.name
            ?? registry.session(for: id)?.peerName ?? "Bridgey device"
    }

    func accountSend(_ message: AccountMessage) {
        let data = Data(message.plaintext.utf8)
        guard data.count <= AccountKinds.maximumBytes, accountPeer(message.to) != nil, let current = registry.session(for: message.to),
              let key = current.pairingKey, let sealed = try? encrypt(data, key: key) else { return }
        current.send(PairingMessage(kind: message.kind, sessionId: current.id, messageId: UUID().uuidString.lowercased(),
                                    nonce: sealed.nonce, ciphertext: sealed.ciphertext))
    }

    func accountPaired() -> [AccountPaired] {
        let platforms = devicePlatforms(self)
        return trustedDevices.filter { !isGuest($0.id) && !settings.isAgent($0.id) }.map { device in
            // The device says what it is when it answers. Until then an unknown kind only has to be one that may join.
            AccountPaired(id: device.id, name: device.name, platform: platforms[device.id].flatMap { $0.isEmpty ? nil : $0 } ?? "android",
                          connected: accountPeer(device.id) != nil)
        }
    }

    func accountTrustRecords() -> [MacTrustedDevice] { trustRegistry.devices }

    func accountNeedsSecret(_ id: String) -> Bool {
        connect.store.pairSecret(id) == nil && trustRegistry.identityKey(for: id) != nil && !isGuest(id) && !trustRegistry.isAccountOnly(id)
    }

    func accountSetSecret(_ secret: Data, for id: String) {
        connect.store.setPairSecret(secret, for: id)
        connectSync()
    }

    func accountApply(_ plan: AccountTrustPlan, waiting: [AccountPeer]) -> Bool {
        trustRegistry.setAccountOnly(waiting)
        for id in plan.forget { forgetNow(id) }
        for member in plan.add where trustRegistry.rememberListed(member.peer, name: member.name) {
            // Every device with accounts speaks protocol 2: anything less in its name is not that device.
            protocolPins.pin(member.id, version: SessionSecurity.protocolVersion)
            trustedDeviceIDs.insert(member.id)
            accountHold(member.id)
            if registry.session(for: member.id) == nil { reconnect.disconnected(member.id, seenNow: false) } else { accountResend(member.id) }
        }
        plan.mark.forEach { trustRegistry.setAccount($0, true) }
        plan.unmark.forEach { trustRegistry.setAccount($0, false) }
        // Nobody stays connected whose key is not known here any more.
        for id in registry.connectedIDs where !isGuest(id) && trustedIdentityKey(id) == nil { disconnect(deviceID: id) }
        if !plan.forget.isEmpty || !plan.add.isEmpty {
            connectSync()
            publish()
            diagnostics.record(category: "account", event: "trust_changed", detail: "added_\(plan.add.count)_removed_\(plan.forget.count)")
        }
        return plan.forget.allSatisfy { pairingStore.contents?.devices[$0] == nil }
    }

    /// What a new device of the list never starts with: seeing or controlling this Mac. Turned on here by hand, for each device.
    private func accountHold(_ id: String) {
        settings.setForDevice(id, feature: .remoteInput, enabled: false)
        settings.setForDevice(id, feature: .macActions, enabled: false)
        _ = macScreen.setGrant(.off, for: id)
    }

    /// After what is being sent now, so that the other device already knows this one when it reads them.
    private func accountResend(_ id: String) {
        DispatchQueue.main.async { [weak self] in
            guard let self, let current = self.registry.session(for: id) else { return }
            self.sendFeatureState(to: current)
            self.publish()
        }
    }

    func accountWelcome(_ id: String) {
        guard settings.invitedDevices[id] != "cli", registry.session(for: id)?.peerServer != true else { return }
        settings.unmarkAgent(id)
        settings.clearInvited(id)
        if accountNew.remove(id) != nil { accountHold(id) }
        accountResend(id)
    }

    func accountShownChanged() { sendFeatureState() }

    func accountRefreshTailscale() async -> TailscaleSetupDisplay {
        await refreshTailnet()
        return tailscaleSetup
    }

    func accountOpenTailscale() { openTailscaleSetup() }

    func accountStart(_ invite: MeshInvite) {
        startInvite(invite, for: invite.madeHere ? max(0, invite.expiresAt.timeIntervalSinceNow)
            : min(MeshInvites.reachWithin, max(0, invite.expiresAt.timeIntervalSinceNow)))
    }

    func accountConfirm(_ token: String) { confirm(token: token) }
    func accountReject(_ token: String) { reject(token: token) }
    func accountEndPairing() { cancel() }
    func accountHoldPairing(_ on: Bool) { holdPairingArmed(on) }
    func accountForget(_ id: String) { if accountNew.remove(id) != nil { forgetNow(id) } }

    /// A quiet dial: a device that is not joining says no, and nothing shows here.
    func accountLook(host: String, name: String) {
        let paired = trustedDevices.contains { [$0.name, $0.announcedName].contains { $0?.caseInsensitiveCompare(name) == .orderedSame } }
        guard identity != nil, !paired, pairingSession == nil, allowWait == nil,
              let port = NWEndpoint.Port(rawValue: UInt16(clamping: BonjourDiscovery.defaultPort)) else { return }
        dial(host: host, port: port, peerName: name, deviceID: nil).accountLook = true
    }

    /// Only a device with that ID answers, and only its pinned key gets past the handshake.
    func accountDial(_ id: String, host: String) {
        guard trustedIdentityKey(id) != nil, registry.session(for: id) == nil, !disconnectHold.holds(id),
              trustRegistry.isAccountOnly(id) || reconnect.addressBook.addresses(for: id).isEmpty,
              let port = NWEndpoint.Port(rawValue: UInt16(clamping: BonjourDiscovery.defaultPort)) else { return }
        dial(host: host, port: port, peerName: accountName(id), deviceID: id)
    }

    func accountProbe(_ id: String, host: String) {
        guard trustRegistry.isAccountOnly(id), registry.session(for: id) != nil, !disconnectHold.holds(id),
              let port = NWEndpoint.Port(rawValue: UInt16(clamping: BonjourDiscovery.defaultPort)) else { return }
        let current = dial(host: host, port: port, peerName: accountName(id), deviceID: id)
        current.accountProbe = true
        // Not a reconnect: the device is connected already.
        current.dialFinished = true
    }

    /// `account_draft1` in this Mac's features for that device: never to a server or a guest, so not before it said what it is.
    fileprivate func accountShown(to current: Session) -> Bool {
        let id = current.remoteDeviceID
        guard account.shown, !current.guest.isGuest, !accountServer(current), current.featuresSeen || current.knownBefore else { return false }
        return !settings.isAgent(id) || accountHears(current)
    }

    /// A held-back device: only one that was paired with a code in this session, or that the list is waiting for.
    private func accountHears(_ current: Session) -> Bool { current.token != nil || account.hears(current.remoteDeviceID) }

    fileprivate func accountAdmits(_ kind: String, in current: Session) -> Bool {
        AccountKinds.all.contains(kind) && current.authenticated && !accountServer(current) && accountHears(current)
    }

    fileprivate func accountFeatures(_ plaintext: Data, server: Bool, from current: Session) {
        let first = !current.featuresSeen
        let before = accountShown(to: current)
        current.peerServer = server
        current.featuresSeen = true
        guard !server, let peer = accountPeer(current.remoteDeviceID) else { return }
        if accountShown(to: current) != before { sendFeatureState(to: current) }
        let greet = !current.accountGreeted && accountShown(to: current) && decodeFeatureFlag(plaintext, accountFeatureKey)
        if greet { current.accountGreeted = true }
        account.peerReady(peer, greet: greet, first: first)
    }

    fileprivate func receiveAccountMessage(_ message: PairingMessage, in current: Session) throws {
        guard registry.isActive(current), message.sessionId == current.id, let key = current.pairingKey,
              let messageID = message.messageId, current.acceptMessageID(messageID) else { return }
        guard let nonce = message.nonce, let ciphertext = message.ciphertext,
              let plaintext = try? decrypt(nonce: nonce, ciphertext: ciphertext, key: key) else { throw PairingError.invalidMessage }
        guard let peer = accountPeer(current.remoteDeviceID) else { return }
        account.receive(message.kind, plaintext, from: peer)
    }
}
