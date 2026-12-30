import AppKit
import Foundation
import ServiceManagement

enum BridgeyFeature: String, CaseIterable, Identifiable {
    case clipboard
    case files
    case notifications
    case battery
    case findDevice = "find_device"
    case ping
    case links
    case media
    case calls
    /// Explicit call-state/media consent, independent of notification contents and media UI.
    case callQuiet = "call_quiet_draft1"
    /// Draft, edition only until accepted upstream: this Mac accepts remote input from the phone.
    case remoteInput = "remote_input_draft1"
    /// Draft, edition only: a phone you allow may lock, sleep, change the volume, open listed apps
    /// and run listed Shortcuts (docs/protocol.md, "Mac actions"). Off by default, granted per device.
    case macActions = "mac_actions_draft1"
    /// Draft, edition only: the Calls window (keypad, contacts, recent calls) through a phone you allow.
    /// Off by default, granted per phone (docs/protocol.md, "Draft: Calls window").
    case dialer = "dialer_draft1"
    /// Draft, edition only: a phone's contacts, and its call history, kept on this Mac (Phonebook.swift). Each is a switch
    /// of its own, off by default and granted per phone.
    case contactsSync = "contacts_sync_draft1"
    case callHistorySync = "call_history_sync_draft1"

    var id: String { rawValue }
    var title: String {
        switch self {
        // As their cards in Settings.
        case .clipboard: L10n.text("settings.clipboard", fallback: "Clipboard")
        case .files: L10n.text("settings.files", fallback: "Files")
        case .notifications: L10n.text("settings.notifications", fallback: "Notifications")
        case .battery: L10n.text("settings.card.battery", fallback: "Battery")
        case .findDevice: L10n.text("settings.card.find", fallback: "Find device")
        case .ping: L10n.text("settings.card.ping", fallback: "Ping")
        case .links: L10n.text("settings.card.links", fallback: "Links")
        case .media: L10n.text("sync.name.media", fallback: "Media controls")
        case .calls: L10n.text("settings.calls", fallback: "Calls")
        case .callQuiet: L10n.text("callMedia.title", fallback: "Quiet media during calls")
        case .remoteInput: L10n.text("settings.remoteControl", fallback: "Remote control")
        case .macActions: L10n.text("settings.macActions", fallback: "Mac actions")
        case .dialer: L10n.text("calls.window.title", fallback: "Calls window")
        case .contactsSync: L10n.text("phonebook.contacts.title", fallback: "Contacts")
        case .callHistorySync: L10n.text("phonebook.history.title", fallback: "Call history")
        }
    }

    /// Off by default and granted per device: the global switch alone allows nothing.
    var needsDeviceGrant: Bool {
        [.remoteInput, .macActions, .callQuiet, .dialer, .contactsSync, .callHistorySync].contains(self)
    }
}

func featureEnabledByLegacyPeer(_ feature: BridgeyFeature) -> Bool {
    ![.calls, .ping, .links, .media, .remoteInput, .macActions, .callQuiet, .dialer, .contactsSync, .callHistorySync].contains(feature)
}

/// Remote control: on for this Mac and explicitly granted to the device; a missing grant is off.
func effectiveGrantEnabled(globalEnabled: Bool, deviceGranted: Bool?) -> Bool {
    globalEnabled && deviceGranted == true
}

func effectiveFeatureEnabled(globalEnabled: Bool, deviceEnabled: Bool?) -> Bool {
    globalEnabled && deviceEnabled != false
}

func effectiveFeatureAvailable(localEnabled: Bool, remoteEnabled: Bool) -> Bool {
    localEnabled && remoteEnabled
}

final class ReceiveDirectoryAccess {
    let url: URL
    private let scoped: Bool

    init(url: URL, scoped: Bool) {
        self.url = url
        self.scoped = scoped
    }

    deinit {
        if scoped { url.stopAccessingSecurityScopedResource() }
    }
}

@MainActor
final class BridgeySettings: ObservableObject {
    @Published private(set) var deviceName: String
    @Published private(set) var globalFeatures: [BridgeyFeature: Bool]
    @Published private(set) var deviceFeatures: [String: [BridgeyFeature: Bool]]
    @Published private(set) var receiveFolderPath: String
    @Published private(set) var launchAtLogin = false
    @Published private(set) var loginItemMessage: String?
    @Published private(set) var hasCompletedOnboarding: Bool
    @Published private(set) var shareActivityStatus: Bool
    @Published private(set) var notificationHistoryEnabled: Bool
    /// Mute <App> on this Mac (NotificationAppOff.swift): apps whose alerts show nothing here.
    @Published private(set) var mutedAlertApps: MutedAlertApps
    /// Settings > Devices > Rename: what this Mac calls a paired device, by device ID. Never sent or synced.
    @Published private(set) var localDeviceNames: [String: String]
    nonisolated static let localDeviceNamesKey = "settings.deviceNames"
    /// Settings > Privacy > Show previews in activity. On by default.
    @Published private(set) var showActivityPreviews: Bool
    /// Settings > Privacy > Logging: what reaches the unified log and exported diagnostics. Per Mac.
    @Published private(set) var logging: LoggingPolicy
    /// Settings > Calls > Ring for incoming calls: a soft ring repeats until the call is answered,
    /// declined, hidden or ends. On by default.
    @Published private(set) var ringForIncomingCalls: Bool
    /// Settings > Calls > When another app asks to call (tel: links, the Call with Bridgey Service).
    /// Ask every time by default; calls started inside Bridgey are not affected.
    @Published private(set) var otherAppCallPolicy: MacOtherAppCallPolicy
    @Published private(set) var callMediaMode: CallMediaMode
    @Published private(set) var callMediaRestoration: CallMediaRestoration
    /// Settings > General > Reduce motion: cross-fades only, like the system setting.
    @Published private(set) var reduceMotion: Bool
    /// Settings > General > Animate the menu bar panel: movement and fade (default) or fade only.
    @Published private(set) var panelMotion: MenuBarPanelMotion
    /// Settings > App > Panel layout: Standard (default) or Wide. This Mac only, not synced.
    @Published private(set) var panelLayout: PanelLayout
    /// Automatic clipboard for every device. On by default, like Universal Clipboard.
    @Published private(set) var autoClipboardEnabled: Bool
    /// Per-device Automatic clipboard; a missing entry follows the global switch.
    @Published private(set) var autoClipboardDevices: [String: Bool]
    /// Clipboard > Copy images and files (clipboard offers). On by default.
    @Published private(set) var clipboardFilesEnabled: Bool
    /// Clipboard > Send right away up to: bytes pushed right after a copy; 0 = always ask when pasting.
    @Published private(set) var clipboardEagerLimit: Int64
    /// How long a paste may hold the app it pastes into while a copy is still coming (ClipboardPasteWait). No UI yet.
    @Published private(set) var clipboardPasteWait: TimeInterval
    /// Files > Include hidden files when sending folders (dotfiles that are not system files). Off by default.
    @Published private(set) var folderIncludeHidden: Bool
    /// Files > Include system files when sending folders (.DS_Store, ._*, Thumbs.db, ...). Off by default.
    @Published private(set) var folderIncludeSystem: Bool
    /// Files > Folders sent to this Mac (phone to Mac): Received files (default) or ask each time.
    @Published private(set) var folderReceiveMode: MacFolderReceiveMode
    /// Files > When a folder already exists (folders sent to this Mac). Ask by default.
    @Published private(set) var folderConflictPolicy: MacFolderConflictPolicy
    /// Files > Tag received files in Finder with "Bridgey". Off by default; "Where from" is always set.
    @Published private(set) var tagReceivedFiles: Bool
    /// Files > Resume interrupted files automatically: single files a disconnect interrupted go again when the phone
    /// reconnects within 24 hours (files_resume_draft1). On by default.
    @Published private(set) var autoResumeFiles: Bool
    /// Notifications > Codes from messages: read SMS text that looks like it has a code and show the
    /// code with a Copy button. Off by default.
    @Published private(set) var codesEnabled: Bool
    /// Notifications > Codes from messages > Read codes: on this Mac (default) or the cloud relay.
    @Published private(set) var codesEngine: CodeEngine
    /// Every acceptance of the on-device model's terms, oldest first, with its date and model version.
    @Published private(set) var codeModelAcceptances: [CodeModelAcceptance]
    /// Notifications > Codes from messages > Copy automatically. Off by default.
    @Published private(set) var codesAutoCopy: Bool
    /// Notifications > Codes from messages > Also read codes in email (draft email_codes_draft1): the choice, or on
    /// while there is none. It does something only while Codes from messages is on.
    @Published private(set) var codesEmail: Bool
    /// The person's choice for Also read codes in email (or a synced one); nil when nobody chose.
    @Published private(set) var codesEmailChoice: Bool?
    /// Also read codes in email while nobody chose.
    nonisolated static let codesEmailDefault = true
    /// Notifications > Codes from messages > Keep the copy button on screen for. This Mac only, not synced.
    @Published private(set) var codesFloat: CodeFloatSetting
    /// Media and actions > Open links from phones right away. Unset is on; an explicit off stays off.
    @Published private(set) var openLinksRightAway: Bool
    /// Settings > Text messages (draft sms_draft1): the phone's conversations in the Messages window,
    /// and Reply on its text message notifications. Off by default.
    @Published private(set) var smsEnabled: Bool
    /// Settings > Text messages > Keep conversations on this Mac: the cache is written (0600) so
    /// conversations open instantly. On by default; off keeps them in memory only.
    @Published private(set) var smsKeepOnMac: Bool
    /// Settings > Calls > Calls window > Call from: Ask each time (default), SIM 1 or SIM 2.
    @Published private(set) var callsSim: CallsSimPreference
    /// Settings > Calls > Calls window > Show WhatsApp calls. On by default.
    @Published private(set) var callsShowWhatsApp: Bool
    /// Settings > Calls > Calls window > Recent calls: how many the window lists (10, 20 or 50; 20 by default).
    @Published private(set) var callsRecentCount: Int
    nonisolated static let callsRecentChoices = [10, 20, 50]
    /// Devices > Connect away from home (draft connect_draft1): what it does now, the choice or on while there
    /// is none (an exception to off until chosen, Rahul 2026-10-30). An explicit off stays off.
    @Published private(set) var connectAway: Bool
    /// The person's choice for Connect away from home (or a synced one); nil when nobody chose.
    @Published private(set) var connectAwayChoice: Bool?
    /// Connect away from home while nobody chose.
    nonisolated static let connectAwayDefault = true

    private let defaults: UserDefaults

    /// Servers (the bridgey command) paired with this Mac directly, over the tailnet. They get nothing here: every feature
    /// reads off for them, whatever the switches say (docs/mesh-and-codes.md, phase 2). Known from their own map
    /// (agent_draft1 with notify_draft1 and ask_draft1) and kept, so a later session is restricted from its first frame.
    private(set) var agentDevices: Set<String>
    nonisolated static let agentDevicesKey = "agents.directDevices"

    /// Devices paired by an invite `v: 2`, with the kind each one signed: a fact of its own, kept until the device is
    /// forgotten, whatever was turned on since. They start in `agentDevices`, with everything off.
    @Published private(set) var invitedDevices: [String: String] = [:]
    nonisolated static let invitedDevicesKey = "agents.invitedDevices"

    func markInvited(_ deviceID: String, platform: String) {
        invitedDevices[deviceID] = platform
        defaults.set(invitedDevices, forKey: Self.invitedDevicesKey)
    }

    /// The person took it on as their own, with a code: how it was first paired says nothing more about it.
    func clearInvited(_ deviceID: String) {
        guard invitedDevices.removeValue(forKey: deviceID) != nil else { return }
        defaults.set(invitedDevices, forKey: Self.invitedDevicesKey)
    }

    /// May start updates for this Mac's other devices: off until turned on, per device.
    @Published private(set) var updateForwarders: Set<String> = []
    nonisolated static let updateForwardersKey = "updates.mayForward"

    /// Never a server, a restricted device, a guest or one paired by link.
    func canForwardUpdates(_ deviceID: String) -> Bool { !isAgent(deviceID) && invitedDevices[deviceID] == nil && guestOpen(deviceID) == nil }

    func setForwardsUpdates(_ deviceID: String, _ on: Bool) {
        if on {
            guard canForwardUpdates(deviceID) else { return }
            updateForwarders.insert(deviceID)
        } else {
            updateForwarders.remove(deviceID)
        }
        defaults.set(updateForwarders.sorted(), forKey: Self.updateForwardersKey)
    }
    /// Set by the coordinator: nil for a permanent device, else whether that guest's link is open.
    var guestOpen: (_ deviceID: String) -> Bool? = { _ in nil }

    /// Set by the coordinator: a device known only for a check on the person's list. It gets nothing, like a server.
    var accountOnly: (_ deviceID: String) -> Bool = { _ in false }

    func isAgent(_ deviceID: String?) -> Bool { deviceID.map { agentDevices.contains($0) || accountOnly($0) } ?? false }

    /// A device became restricted or stopped being restricted: whatever depends on it re-checks at once (a stream of
    /// this Mac's screen to a device just marked as a server ends).
    var onAgentsChange: (_ deviceID: String) -> Void = { _ in }

    func markAgent(_ deviceID: String) {
        guard !agentDevices.contains(deviceID) else { return }
        agentDevices.insert(deviceID)
        defaults.set(Array(agentDevices).sorted(), forKey: Self.agentDevicesKey)
        onAgentsChange(deviceID)
    }

    func unmarkAgent(_ deviceID: String) {
        guard agentDevices.remove(deviceID) != nil else { return }
        defaults.set(Array(agentDevices).sorted(), forKey: Self.agentDevicesKey)
        onAgentsChange(deviceID)
    }

    init(defaults storedDefaults: UserDefaults = .standard) {
        defaults = storedDefaults
        agentDevices = Set(storedDefaults.stringArray(forKey: Self.agentDevicesKey) ?? [])
        invitedDevices = storedDefaults.dictionary(forKey: Self.invitedDevicesKey) as? [String: String] ?? [:]
        updateForwarders = Set(storedDefaults.stringArray(forKey: Self.updateForwardersKey) ?? [])
        let systemName = Host.current().localizedName ?? "Mac"
        deviceName = storedDefaults.string(forKey: "settings.deviceName") ?? systemName
        hasCompletedOnboarding = storedDefaults.bool(forKey: "settings.onboarding.completed")
        notificationHistoryEnabled = storedDefaults.bool(forKey: "settings.notificationHistory.enabled")
        mutedAlertApps = MutedAlertApps(storedDefaults.dictionary(forKey: MutedAlertApps.defaultsKey) as? [String: String] ?? [:])
        localDeviceNames = storedDefaults.dictionary(forKey: Self.localDeviceNamesKey) as? [String: String] ?? [:]
        shareActivityStatus = storedDefaults.object(forKey: "settings.presence.share") as? Bool ?? true
        showActivityPreviews = storedDefaults.object(forKey: "settings.activity.previews") as? Bool ?? true
        reduceMotion = storedDefaults.bool(forKey: "settings.reduceMotion")
        panelMotion = MenuBarPanelMotion(rawValue: storedDefaults.string(forKey: MenuBarPanelMotion.defaultsKey) ?? "") ?? .move
        panelLayout = PanelLayout.stored(storedDefaults.string(forKey: PanelLayout.defaultsKey))
        ringForIncomingCalls = storedDefaults.object(forKey: "settings.calls.ring") as? Bool ?? true
        otherAppCallPolicy = MacOtherAppCallPolicy(rawValue: storedDefaults.string(forKey: "settings.calls.otherApps") ?? "") ?? .ask
        callMediaMode = CallMediaMode(rawValue: storedDefaults.string(forKey: "settings.calls.quiet.mode") ?? "") ?? .pauseThenMute
        callMediaRestoration = CallMediaRestoration(rawValue: storedDefaults.string(forKey: "settings.calls.quiet.restore") ?? "") ?? .restoreAndResume
        let logging = loggingPolicy { key, fallback in storedDefaults.object(forKey: key) as? Bool ?? fallback }
        self.logging = logging
        BridgeyLog.policy = logging
        autoClipboardEnabled = storedDefaults.object(forKey: "settings.autoClipboard.enabled") as? Bool ?? true
        var autoDevices: [String: Bool] = [:]
        for (key, value) in storedDefaults.dictionaryRepresentation() where key.hasPrefix(Self.autoClipboardDevicePrefix) {
            let id = String(key.dropFirst(Self.autoClipboardDevicePrefix.count))
            if !id.isEmpty, let enabled = value as? Bool { autoDevices[id] = enabled }
        }
        autoClipboardDevices = autoDevices
        clipboardFilesEnabled = storedDefaults.object(forKey: "settings.clipboardFiles.enabled") as? Bool ?? true
        clipboardEagerLimit = ClipboardEagerLimit(
            bytes: (storedDefaults.object(forKey: "settings.clipboardFiles.eagerLimit") as? NSNumber)?.int64Value ?? ClipboardEagerLimit.default.bytes
        ).bytes
        clipboardPasteWait = ClipboardPasteWait.clamped((storedDefaults.object(forKey: "settings.clipboardFiles.pasteWait") as? NSNumber)?.doubleValue)
        folderIncludeHidden = storedDefaults.bool(forKey: "settings.folders.includeHidden")
        folderIncludeSystem = storedDefaults.bool(forKey: "settings.folders.includeSystem")
        folderReceiveMode = MacFolderReceiveMode(rawValue: storedDefaults.string(forKey: "settings.folders.receiveMode") ?? "") ?? .fixed
        folderConflictPolicy = MacFolderConflictPolicy(rawValue: storedDefaults.string(forKey: "settings.folders.conflict") ?? "") ?? .ask
        tagReceivedFiles = storedDefaults.bool(forKey: "settings.files.tagReceived")
        autoResumeFiles = storedDefaults.object(forKey: "settings.files.autoResume") as? Bool ?? true
        let codesOn = storedDefaults.bool(forKey: "settings.codes.enabled")
        codesEnabled = codesOn
        codesAutoCopy = storedDefaults.bool(forKey: "settings.codes.autoCopy")
        let emailChoice = storedDefaults.object(forKey: "settings.codes.email") as? Bool
        codesEmailChoice = emailChoice
        codesEmail = emailChoice ?? Self.codesEmailDefault
        codesFloat = CodeFloatSetting.stored(storedDefaults.string(forKey: CodeFloatSetting.defaultsKey))
        openLinksRightAway = storedDefaults.object(forKey: "settings.links.openRightAway") as? Bool ?? true
        smsEnabled = storedDefaults.bool(forKey: "settings.sms.enabled")
        smsKeepOnMac = storedDefaults.object(forKey: "settings.sms.keepOnMac") as? Bool ?? true
        callsSim = CallsSimPreference(rawValue: storedDefaults.string(forKey: "settings.calls.window.sim") ?? "") ?? .ask
        callsShowWhatsApp = storedDefaults.object(forKey: "settings.calls.window.whatsapp") as? Bool ?? true
        callsRecentCount = (storedDefaults.object(forKey: "settings.calls.window.recents") as? Int).flatMap { Self.callsRecentChoices.contains($0) ? $0 : nil } ?? 20
        let awayChoice = storedDefaults.object(forKey: "settings.connect.away") as? Bool
        connectAwayChoice = awayChoice
        connectAway = awayChoice ?? Self.connectAwayDefault
        let engine = CodeEngine.stored(storedDefaults.string(forKey: "settings.codes.engine"), codesWereEnabled: codesOn)
        // Settle the choice once, so turning codes on later never reads as an old cloud opt-in.
        storedDefaults.set(engine.rawValue, forKey: "settings.codes.engine")
        codesEngine = engine
        codeModelAcceptances = CodeModelAcceptance.decode(storedDefaults.data(forKey: "settings.codes.model.acceptance"))
        // A switch never set takes this install's defaults (off until chosen on fresh installs).
        globalFeatures = DefaultsGeneration.globalFeatures(storedDefaults)
        var perDevice: [String: [BridgeyFeature: Bool]] = [:]
        for (key, value) in storedDefaults.dictionaryRepresentation() where key.hasPrefix("settings.device.") {
            guard let enabled = value as? Bool else { continue }
            for feature in BridgeyFeature.allCases where key.hasSuffix(".\(feature.rawValue)") {
                let id = key
                    .replacingOccurrences(of: "settings.device.", with: "")
                    .replacingOccurrences(of: ".\(feature.rawValue)", with: "")
                if !id.isEmpty { perDevice[id, default: [:]][feature] = enabled }
            }
        }
        deviceFeatures = perDevice
        receiveFolderPath = storedDefaults.string(forKey: "settings.receiveFolderPath")
            ?? FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask).first!
                .appendingPathComponent("Bridgey", isDirectory: true).path
        refreshLoginItemStatus()
    }

    func setDeviceName(_ value: String) {
        let name = String(value.trimmingCharacters(in: .whitespacesAndNewlines).prefix(64))
        guard !name.isEmpty else { return }
        defaults.set(name, forKey: "settings.deviceName")
        deviceName = name
    }

    func completeOnboarding() {
        defaults.set(true, forKey: "settings.onboarding.completed")
        hasCompletedOnboarding = true
    }

    /// True while a phone controls this Mac (the touchpad or screen control). Grants that let a device control or act
    /// on this Mac cannot be turned on meanwhile, globally or for a device: the controlling phone could otherwise open
    /// Settings and allow itself (security review 1.0). Turning them off always works.
    var raisingBlocked: () -> Bool = { false }

    func setGlobal(_ feature: BridgeyFeature, enabled: Bool) {
        if enabled, feature.needsDeviceGrant, globalFeatures[feature] != true, raisingBlocked() { return }
        defaults.set(enabled, forKey: "settings.global.\(feature.rawValue)")
        globalFeatures[feature] = enabled
    }

    func setNotificationHistoryEnabled(_ enabled: Bool) {
        defaults.set(enabled, forKey: "settings.notificationHistory.enabled")
        notificationHistoryEnabled = enabled
    }

    /// An empty name goes back to the device's own.
    func setLocalDeviceName(_ value: String, for deviceID: String) {
        let name = String(value.trimmingCharacters(in: .whitespacesAndNewlines).prefix(64))
        localDeviceNames[deviceID] = name.isEmpty ? nil : name
        defaults.set(localDeviceNames, forKey: Self.localDeviceNamesKey)
    }

    func muteAlertApp(_ packageName: String, name: String) {
        var apps = mutedAlertApps
        apps.mute(packageName, name: name)
        guard apps != mutedAlertApps else { return }
        defaults.set(apps.apps, forKey: MutedAlertApps.defaultsKey)
        mutedAlertApps = apps
    }

    func unmuteAlertApp(_ packageName: String) {
        var apps = mutedAlertApps
        apps.unmute(packageName)
        guard apps != mutedAlertApps else { return }
        defaults.set(apps.apps, forKey: MutedAlertApps.defaultsKey)
        mutedAlertApps = apps
    }

    func setCodesEnabled(_ enabled: Bool) {
        defaults.set(enabled, forKey: "settings.codes.enabled")
        codesEnabled = enabled
    }

    func setCodesFloat(_ setting: CodeFloatSetting) {
        defaults.set(setting.rawValue, forKey: CodeFloatSetting.defaultsKey)
        codesFloat = setting
    }

    func setSmsEnabled(_ enabled: Bool) {
        defaults.set(enabled, forKey: "settings.sms.enabled")
        smsEnabled = enabled
    }

    func setCallsSim(_ preference: CallsSimPreference) {
        defaults.set(preference.rawValue, forKey: "settings.calls.window.sim")
        callsSim = preference
    }

    func setCallsShowWhatsApp(_ show: Bool) {
        defaults.set(show, forKey: "settings.calls.window.whatsapp")
        callsShowWhatsApp = show
    }

    func setCallsRecentCount(_ count: Int) {
        guard Self.callsRecentChoices.contains(count) else { return }
        defaults.set(count, forKey: "settings.calls.window.recents")
        callsRecentCount = count
    }

    func setSmsKeepOnMac(_ keep: Bool) {
        defaults.set(keep, forKey: "settings.sms.keepOnMac")
        smsKeepOnMac = keep
    }

    func setCodesAutoCopy(_ enabled: Bool) {
        defaults.set(enabled, forKey: "settings.codes.autoCopy")
        codesAutoCopy = enabled
    }

    /// The person's own choice (or a synced one): from now on it no longer follows the default.
    func setCodesEmail(_ enabled: Bool) {
        defaults.set(enabled, forKey: "settings.codes.email")
        codesEmailChoice = enabled
        codesEmail = enabled
    }

    /// The one-time "Download the code model to read codes from email" notification was shown.
    var codesEmailModelPrompted: Bool { defaults.bool(forKey: "settings.codes.emailModelPrompted") }

    func setCodesEmailModelPrompted() {
        defaults.set(true, forKey: "settings.codes.emailModelPrompted")
    }

    func setOpenLinksRightAway(_ enabled: Bool) {
        defaults.set(enabled, forKey: "settings.links.openRightAway")
        openLinksRightAway = enabled
    }

    /// The person's own choice (or a synced one): from now on it no longer follows the default.
    func setConnectAway(_ enabled: Bool) {
        defaults.set(enabled, forKey: "settings.connect.away")
        connectAwayChoice = enabled
        connectAway = enabled
    }

    func setCodesEngine(_ engine: CodeEngine) {
        defaults.set(engine.rawValue, forKey: "settings.codes.engine")
        codesEngine = engine
    }

    /// The newest acceptance, if it covers `manifest`'s terms.
    func codeModelAcceptance(for manifest: CodeModelManifest) -> CodeModelAcceptance? {
        codeModelAcceptances.last.flatMap { $0.covers(manifest) ? $0 : nil }
    }

    /// Records that the user accepted the Gemma Terms of Use, the Prohibited Use Policy and Bridgey's
    /// model terms for `manifest`, on `date`.
    func recordCodeModelAcceptance(_ manifest: CodeModelManifest, at date: Date = Date()) {
        // Whole seconds, as the ISO 8601 record keeps them.
        let record = CodeModelAcceptance(acceptedAt: Date(timeIntervalSince1970: date.timeIntervalSince1970.rounded(.down)), modelVersion: manifest.version, termsVersion: manifest.termsVersion)
        codeModelAcceptances.append(record)
        if let data = CodeModelAcceptance.encode(codeModelAcceptances) { defaults.set(data, forKey: "settings.codes.model.acceptance") }
    }

    /// The relay's rate-limit key for this Mac: random, made on first use, never tied to the user.
    var codesInstallID: String {
        if let stored = defaults.string(forKey: "settings.codes.installId"), CodeRelay.isInstallID(stored) { return stored }
        let created = CodeRelay.newInstallID()
        defaults.set(created, forKey: "settings.codes.installId")
        return created
    }

    func setShareActivityStatus(_ enabled: Bool) {
        defaults.set(enabled, forKey: "settings.presence.share")
        shareActivityStatus = enabled
    }

    func setShowActivityPreviews(_ enabled: Bool) {
        defaults.set(enabled, forKey: "settings.activity.previews")
        showActivityPreviews = enabled
    }

    func setLogging(_ policy: LoggingPolicy) {
        for (key, value) in loggingPreferenceValues(policy) { defaults.set(value, forKey: key) }
        BridgeyLog.policy = policy
        logging = policy
    }

    func setRingForIncomingCalls(_ enabled: Bool) {
        defaults.set(enabled, forKey: "settings.calls.ring")
        ringForIncomingCalls = enabled
    }

    func setOtherAppCallPolicy(_ policy: MacOtherAppCallPolicy) {
        defaults.set(policy.rawValue, forKey: "settings.calls.otherApps")
        otherAppCallPolicy = policy
    }

    func setCallMediaMode(_ mode: CallMediaMode) {
        defaults.set(mode.rawValue, forKey: "settings.calls.quiet.mode")
        callMediaMode = mode
    }

    func setCallMediaRestoration(_ restoration: CallMediaRestoration) {
        defaults.set(restoration.rawValue, forKey: "settings.calls.quiet.restore")
        callMediaRestoration = restoration
    }

    var callMediaPolicy: CallMediaPolicy { CallMediaPolicy(mode: callMediaMode, restoration: callMediaRestoration) }

    func setReduceMotion(_ enabled: Bool) {
        defaults.set(enabled, forKey: "settings.reduceMotion")
        reduceMotion = enabled
    }

    func setPanelMotion(_ motion: MenuBarPanelMotion) {
        defaults.set(motion.rawValue, forKey: MenuBarPanelMotion.defaultsKey)
        panelMotion = motion
    }

    func setPanelLayout(_ layout: PanelLayout) {
        defaults.set(layout.rawValue, forKey: PanelLayout.defaultsKey)
        panelLayout = layout
    }

    func setAutoClipboard(_ enabled: Bool) {
        defaults.set(enabled, forKey: "settings.autoClipboard.enabled")
        autoClipboardEnabled = enabled
    }

    func setAutoClipboard(_ enabled: Bool, for deviceID: String) {
        defaults.set(enabled, forKey: Self.autoClipboardDevicePrefix + deviceID)
        autoClipboardDevices[deviceID] = enabled
    }

    /// The global switch and the device's own switch; the device follows the global one until changed.
    func isAutoClipboardEnabled(for deviceID: String?) -> Bool {
        effectiveFeatureEnabled(
            globalEnabled: autoClipboardEnabled,
            deviceEnabled: deviceID.flatMap { autoClipboardDevices[$0] }
        )
    }

    private static let autoClipboardDevicePrefix = "settings.autoClipboard.device."

    func setClipboardFilesEnabled(_ enabled: Bool) {
        defaults.set(enabled, forKey: "settings.clipboardFiles.enabled")
        clipboardFilesEnabled = enabled
    }

    func setClipboardEagerLimit(_ limit: ClipboardEagerLimit) {
        defaults.set(NSNumber(value: limit.bytes), forKey: "settings.clipboardFiles.eagerLimit")
        clipboardEagerLimit = limit.bytes
    }

    func setClipboardPasteWait(_ seconds: TimeInterval) {
        let value = ClipboardPasteWait.clamped(seconds)
        defaults.set(NSNumber(value: value), forKey: "settings.clipboardFiles.pasteWait")
        clipboardPasteWait = value
    }

    func setFolderIncludeHidden(_ enabled: Bool) {
        defaults.set(enabled, forKey: "settings.folders.includeHidden")
        folderIncludeHidden = enabled
    }

    func setFolderIncludeSystem(_ enabled: Bool) {
        defaults.set(enabled, forKey: "settings.folders.includeSystem")
        folderIncludeSystem = enabled
    }

    func setFolderReceiveMode(_ mode: MacFolderReceiveMode) {
        defaults.set(mode.rawValue, forKey: "settings.folders.receiveMode")
        folderReceiveMode = mode
    }

    func setFolderConflictPolicy(_ policy: MacFolderConflictPolicy) {
        defaults.set(policy.rawValue, forKey: "settings.folders.conflict")
        folderConflictPolicy = policy
    }

    func setTagReceivedFiles(_ enabled: Bool) {
        defaults.set(enabled, forKey: "settings.files.tagReceived")
        tagReceivedFiles = enabled
    }

    func setAutoResumeFiles(_ enabled: Bool) {
        defaults.set(enabled, forKey: "settings.files.autoResume")
        autoResumeFiles = enabled
    }

    /// The defaults for the next folder send.
    var folderScanOptions: FolderScanOptions {
        FolderScanOptions(includeHidden: folderIncludeHidden, includeSystem: folderIncludeSystem)
    }

    func setForDevice(_ deviceID: String, feature: BridgeyFeature, enabled: Bool) {
        if enabled, feature.needsDeviceGrant, deviceFeatures[deviceID]?[feature] != true, raisingBlocked() { return }
        defaults.set(enabled, forKey: "settings.device.\(deviceID).\(feature.rawValue)")
        deviceFeatures[deviceID, default: [:]][feature] = enabled
    }

    func isEnabled(_ feature: BridgeyFeature, for deviceID: String?) -> Bool {
        // A server paired with this Mac gets nothing (an agent device: everything off).
        if isAgent(deviceID) { return false }
        // A guest has files and links, whatever the switches say, and nothing else (Guests.swift).
        if let open = deviceID.flatMap(guestOpen) { return open && (feature == .files || feature == .links) }
        if feature.needsDeviceGrant {
            return effectiveGrantEnabled(
                globalEnabled: globalFeatures[feature] == true,
                deviceGranted: deviceID.flatMap { deviceFeatures[$0]?[feature] }
            )
        }
        return effectiveFeatureEnabled(
            globalEnabled: globalFeatures[feature] != false,
            deviceEnabled: deviceID.flatMap { deviceFeatures[$0]?[feature] }
        )
    }

    func removeDevice(_ deviceID: String) {
        for feature in BridgeyFeature.allCases {
            defaults.removeObject(forKey: "settings.device.\(deviceID).\(feature.rawValue)")
        }
        deviceFeatures.removeValue(forKey: deviceID)
        if localDeviceNames[deviceID] != nil { setLocalDeviceName("", for: deviceID) }
        if invitedDevices.removeValue(forKey: deviceID) != nil { defaults.set(invitedDevices, forKey: Self.invitedDevicesKey) }
        if updateForwarders.contains(deviceID) { setForwardsUpdates(deviceID, false) }
        if agentDevices.remove(deviceID) != nil { defaults.set(Array(agentDevices).sorted(), forKey: Self.agentDevicesKey) }
        defaults.removeObject(forKey: Self.autoClipboardDevicePrefix + deviceID)
        autoClipboardDevices.removeValue(forKey: deviceID)
    }

    func chooseReceiveFolder() {
        let panel = NSOpenPanel()
        panel.title = L10n.text("settings.receiveFolder.choose", fallback: "Choose where Bridgey saves received files")
        panel.prompt = L10n.text("settings.receiveFolder.prompt", fallback: "Choose")
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = false
        panel.directoryURL = URL(fileURLWithPath: receiveFolderPath, isDirectory: true)
        guard panel.runModal() == .OK, let url = panel.url else { return }
        defaults.set(url.path, forKey: "settings.receiveFolderPath")
        if let bookmark = try? url.bookmarkData(options: .withSecurityScope) {
            defaults.set(bookmark, forKey: "settings.receiveFolderBookmark")
        }
        receiveFolderPath = url.path
    }

    func receiveDirectoryAccess() -> ReceiveDirectoryAccess {
        if let data = defaults.data(forKey: "settings.receiveFolderBookmark") {
            var stale = false
            if let url = try? URL(
                resolvingBookmarkData: data,
                options: .withSecurityScope,
                relativeTo: nil,
                bookmarkDataIsStale: &stale
            ) {
                let scoped = url.startAccessingSecurityScopedResource()
                if stale, let refreshed = try? url.bookmarkData(options: .withSecurityScope) {
                    defaults.set(refreshed, forKey: "settings.receiveFolderBookmark")
                }
                return ReceiveDirectoryAccess(url: url, scoped: scoped)
            }
        }
        return ReceiveDirectoryAccess(url: URL(fileURLWithPath: receiveFolderPath, isDirectory: true), scoped: false)
    }

    func setLaunchAtLogin(_ enabled: Bool) {
        do {
            if enabled { try SMAppService.mainApp.register() }
            else { try SMAppService.mainApp.unregister() }
            loginItemMessage = nil
        } catch {
            loginItemMessage = error.localizedDescription
        }
        refreshLoginItemStatus()
    }

    func refreshLoginItemStatus() {
        launchAtLogin = SMAppService.mainApp.status == .enabled
    }
}

/// UserDefaults keys of `LoggingPolicy`, with their values.
func loggingPreferenceValues(_ policy: LoggingPolicy) -> [String: Bool] {
    [
        "settings.logging.connection": policy.connection,
        "settings.logging.calls": policy.calls,
        "settings.logging.calls.numbers": policy.callNumbers,
        "settings.logging.notifications": policy.notifications,
        "settings.logging.notifications.content": policy.notificationContent,
        "settings.logging.clipboard": policy.clipboard,
        "settings.logging.clipboard.previews": policy.clipboardPreviews,
        "settings.logging.files.names": policy.fileNames,
        "settings.logging.remoteControl": policy.remoteControl,
    ]
}

func loggingPolicy(read: (String, Bool) -> Bool) -> LoggingPolicy {
    let defaults = loggingPreferenceValues(LoggingPolicy())
    func value(_ key: String) -> Bool { read(key, defaults[key]!) }
    return LoggingPolicy(
        connection: value("settings.logging.connection"),
        calls: value("settings.logging.calls"),
        callNumbers: value("settings.logging.calls.numbers"),
        notifications: value("settings.logging.notifications"),
        notificationContent: value("settings.logging.notifications.content"),
        clipboard: value("settings.logging.clipboard"),
        clipboardPreviews: value("settings.logging.clipboard.previews"),
        fileNames: value("settings.logging.files.names"),
        remoteControl: value("settings.logging.remoteControl")
    )
}


/// Files > Folders sent to this Mac. A Mac serves no places, so "Choose on the phone" is not offered.
enum MacFolderReceiveMode: String, CaseIterable {
    /// Always save to the Received files folder (protocol `fixed`).
    case fixed
    /// Ask on this Mac each time, with a Save panel (protocol `receiver_asks`).
    case ask
}

/// Files > When a folder already exists, for folders sent to this Mac (protocol 3.3).
enum MacFolderConflictPolicy: String, CaseIterable {
    case ask, merge, replace
    case newFolder = "new_folder"
}
