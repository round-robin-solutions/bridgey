import Foundation

/// What this Mac knows about one connected phone. Every phone has its own copy, so one phone's
/// features, battery or Find state never leak into another's.
struct PhoneLinkState: Equatable {
    var remoteFeatures: [BridgeyFeature: Bool] = Dictionary(uniqueKeysWithValues: BridgeyFeature.allCases.map {
        ($0, featureEnabledByLegacyPeer($0))
    })
    var featureStateReceived = false
    /// The phone advertised `clipboard_files_draft1`.
    var remoteClipboardFiles = false
    /// The phone advertised `folders_draft1` (it receives folders) and `places_draft1` (it serves places).
    var remoteFolders = false
    var remotePlaces = false
    /// The phone advertised `files_browse_draft1`: it serves browsing, thumbnails and downloads.
    var remoteBrowse = false
    /// The phone advertised `sms_codes_draft1`: it marks SMS notifications and can make a companion link.
    var remoteSmsCodes = false
    /// The phone advertised `email_codes_draft1`: it may send mail previews (emailApp, preview) to this Mac.
    var remoteEmailCodes = false
    /// The phone advertised `focus_sync_draft1`: it understands focus.state.
    var remoteFocusSync = false
    /// The peer accepts this session's coarse presence.state snapshots.
    var remoteDevicePresence = false
    /// The peer supplies strict per-notification alert/quiet presentation.
    var remoteNotificationRouting = false
    /// The phone advertised `camera_draft1`: it takes photos for this Mac.
    var remoteCamera = false
    /// The peer advertised `links_open_draft1`: it understands `open` links (opened at once when it allows it).
    var remoteLinksOpen = false
    /// The phone advertised `updates_draft1` (Update all), and its latest `updates.status`.
    var remoteUpdates = false
    /// The device showed mesh_draft1: it reads runId and forward in updates.start.
    var remoteMesh = false
    var updateStatus: PeerUpdateStatus?
    /// The phone advertised `screen_draft1`: it shares its screen with this Mac.
    var remoteScreen = false
    /// The phone advertised `screen_control_draft1`: it shows this Mac's screen (Mac screen to phone).
    var remoteScreenControl = false
    /// The phone advertised `phone_control_draft1`: this Mac may control it inside its screen stream.
    var remotePhoneControl = false
    /// The phone advertised `notification_app_off_draft1`: it turns an app off for forwarding when this Mac asks.
    var remoteNotificationAppOff = false
    /// The peer advertised `media_peers_draft1`: media controls go in every direction between it and this Mac.
    var remoteMediaPeers = false
    /// The phone advertised `sms_draft1`: Text messages is on there for this Mac.
    var remoteSms = false
    /// This session supplied a validated sms.status, including older Android peers without platform metadata.
    var smsProviderConfirmed = false
    /// SMS eligibility uses evidence from this session, unlike carried UI/link state.
    var smsFeaturesReceived = false
    var smsPlatform: UpdatePlatform?
    /// The phone advertised `files_fast_draft1`: binary chunk frames and the byte window (FastTransfer.swift).
    var remoteFastTransfers = false
    /// The phone advertised `settings_sync_draft1`: it syncs settings with this Mac.
    var remoteSettingsSync = false
    /// The phone advertised `connect_draft1`: it understands connect.* (Connect anywhere).
    var remoteConnect = false
    /// The peer advertised `handoff_takeover_draft1`: it is a Mac, so the settings only Macs share sync with it.
    var remoteHandoffTakeover = false
    /// The peer advertised `lan_first_draft1` (LanFirst.swift): the duplicate rule weighs routes and transfers with it.
    var remoteLanFirst = false
    /// The phone advertised `agents_mirror_draft1` (AgentsMirror.swift), and sent agents.state in this session.
    var remoteAgentsMirror = false
    var agentsStateReceived = false
    /// The phone's last `codes.status`: whether Android shows Bridgey the text of code messages.
    var codeAccess: CodeAccessStatus?
    var battery: RemoteBatteryStatus?
    /// The phone reported that it is ringing (Find device).
    var ringing = false
}

/// A connected, authenticated phone as the UI sees it.
struct PhoneConnection: Identifiable, Equatable {
    let id: String
    let name: String
    let state: PhoneLinkState
}

/// Why a pairing attempt ended; the panel shows `message(peerName:)`. Android has the same reasons in
/// PairingCoordinator.kt, with the same words.
enum PairingFailure: String, Equatable, CaseIterable {
    case couldNotConnect, timeout, cancelledRemote, codeRejected, identityChanged, connectionLost, busy, invalid, localNetworkDenied
    /// The other device tapped Don't match / this Mac did.
    case mismatchRemote, mismatchLocal
    /// The code timer ran out: this end confirmed and the other did not, the other did and this did not, or neither.
    case timeoutRemote, timeoutLocal, timeoutNeither
    /// The other device runs a Bridgey without committed pairing (before 0.10), or never answered a committed offer.
    case oldVersion, noAnswer
    /// The other device was not accepting pairings and Allow pairing was not tapped there within two minutes.
    case notAllowed
    case rateLimited
    /// An invite: the other device could not be found, or it is paired with this Mac already.
    case inviteUnreached, alreadyPaired
    /// A guest over the tailnet or from another network: guests need the same network.
    case guestNetwork

    func message(peerName name: String) -> String {
        switch self {
        case .couldNotConnect:
            L10n.text("pairing.failure.connect", fallback: "Could not reach the device. Check that both are on the same Wi-Fi and Bridgey is open.")
        case .timeout:
            L10n.text("pairing.failure.timeout", fallback: "Pairing timed out. Start again and confirm the code on both devices within two minutes.")
        case .cancelledRemote:
            String(format: L10n.text("pairing.failure.cancelledOn", fallback: "Pairing was cancelled on %@."), name)
        case .codeRejected:
            L10n.text("pairing.failure.rejected", fallback: "The devices could not verify each other. Check that the codes match and try again.")
        case .identityChanged:
            String(format: L10n.text("pairing.failure.identity", fallback: "%@\u{2019}s identity changed. Forget it on both devices, then pair again."), name)
        case .connectionLost:
            String(format: L10n.text("pairing.failure.lostWith", fallback: "The connection to %@ was lost. Check both are on the same Wi-Fi, then try again."), name)
        case .busy:
            String(format: L10n.text("pairing.failure.busyWith", fallback: "%@ is pairing with another device. Finish or cancel that first, then try again."), name)
        case .invalid:
            L10n.text("pairing.failure.invalid", fallback: "The other device sent something unexpected. Update Bridgey on both devices and try again.")
        case .localNetworkDenied:
            "Local Network access is off. Enable Bridgey in System Settings \u{2192} Privacy & Security \u{2192} Local Network."
        case .mismatchRemote:
            String(format: L10n.text("pairing.failure.mismatchRemote", fallback: "%@ said the codes don\u{2019}t match. Nothing was paired. Try again and check both screens show the same code."), name)
        case .mismatchLocal:
            String(format: L10n.text("pairing.failure.mismatchLocal", fallback: "Nothing was paired. If the codes really differed, another device may be pretending to be %@. Try again."), name)
        case .timeoutRemote:
            String(format: L10n.text("pairing.failure.timeoutRemote", fallback: "%@ did not tap Codes match in time."), name)
        case .timeoutLocal:
            L10n.text("pairing.failure.timeoutLocal", fallback: "Codes match was not tapped here in time.")
        case .timeoutNeither:
            L10n.text("pairing.failure.timeoutNeither", fallback: "Neither device confirmed the code in time.")
        case .oldVersion:
            pairingOldVersionText(name)
        case .noAnswer:
            String(format: L10n.text("pairing.failure.noAnswer", fallback: "%@ did not answer. If it runs an older Bridgey, update it to 0.10 or newer, then pair again."), name)
        case .notAllowed:
            String(format: L10n.text("pairing.failure.notAllowed", fallback: "%@ did not allow pairing in time. Open Bridgey there and tap Allow pairing, then try again."), name)
        case .inviteUnreached:
            String(format: L10n.text("invite.unreached", fallback: "Could not reach %@. Make a new invite there."), name)
        case .alreadyPaired:
            String(format: L10n.text("invite.alreadyPaired", fallback: "%@ is paired already."), name)
        case .rateLimited:
            String(format: L10n.text("pairing.failure.rateLimited", fallback: "%@ is refusing pairing for a minute after several attempts. Try again soon."), name)
        case .guestNetwork:
            String(format: L10n.text("pairing.failure.guestNetwork", fallback: "Guests need the same Wi-Fi. Join the one %@ is on, then pair again."), name)
        }
    }
}

/// OLD_VERSION, on the failure card and on the request card of an unarmed refusal.
func pairingOldVersionText(_ name: String) -> String {
    String(format: L10n.text("pairing.failure.oldVersion", fallback: "%@ runs an older Bridgey. Update it to 0.10 or newer, then pair again."), name)
}

/// Sessions keyed the way multi-device needs them: unauthenticated or pairing sessions on their
/// own, and one authenticated session per phone. Mirrors android/.../SessionRegistry.kt, with the
/// same duplicate rule so both ends keep the same socket: keep the one dialled by the side with
/// the lower device id; if both were dialled by the same side, keep the newer one. A live session that looks stale
/// (silent past `ReconnectPolicy.staleSessionAfter`) loses to the new one whoever dialled it.
///
/// With a peer that advertised `lan_first_draft1` on the live session, or that this Mac remembers advertising
/// `lan_first_draft2` (docs/protocol.md "LAN first"), in this order: a stale session loses; while a transfer with the
/// device runs, a new session is rejected (no switch cancels a transfer); then the higher tier wins (LAN socket, other
/// socket, tunnel); equal tiers keep the dialled-by-lower-ID rule.
final class SessionRegistry<S: AnyObject> {
    enum Admission: Equatable {
        /// The session is now the device's session; `replaced` (if any) must be closed.
        case accepted(replaced: S?)
        /// Another live session for the device wins; this one must be closed.
        case rejected

        static func == (lhs: Admission, rhs: Admission) -> Bool {
            switch (lhs, rhs) {
            case let (.accepted(a), .accepted(b)): a === b
            case (.rejected, .rejected): true
            default: false
            }
        }
    }

    private final class Entry {
        let session: S
        let initiatedLocally: Bool
        var deviceID: String?
        var peerName = ""
        var state = PhoneLinkState()

        init(session: S, initiatedLocally: Bool) {
            self.session = session
            self.initiatedLocally = initiatedLocally
        }
    }

    private let localDeviceID: String
    private var pending: [Entry] = []
    /// Connection order.
    private var active: [Entry] = []

    init(localDeviceID: String) {
        self.localDeviceID = localDeviceID
    }

    func addPending(_ session: S, initiatedLocally: Bool) {
        pending.append(Entry(session: session, initiatedLocally: initiatedLocally))
    }

    var pendingSessions: [S] { pending.map(\.session) }

    func isPending(_ session: S) -> Bool { pending.contains { $0.session === session } }

    func isActive(_ session: S) -> Bool { active.contains { $0.session === session } }

    /// `isStale`: the session has heard nothing for longer than a healthy heartbeat allows (`sessionLooksStale`).
    /// `tier` and `hasActiveTransfer` count only with a peer that advertised `lan_first_draft1` on the live session or
    /// that `remembersLanFirst` (it advertised `lan_first_draft2` before, LanFirstMemory), which also covers a live
    /// session whose features.update has not arrived yet.
    func authenticate(_ session: S, deviceID: String, peerName: String, isStale: (S) -> Bool = { _ in false },
                      tier: (S) -> SessionTier = { _ in .socket },
                      hasActiveTransfer: (String) -> Bool = { _ in false },
                      remembersLanFirst: (String) -> Bool = { _ in false }) -> Admission {
        let entry: Entry
        if let index = pending.firstIndex(where: { $0.session === session }) {
            entry = pending.remove(at: index)
        } else if let existing = active.first(where: { $0.session === session }) {
            entry = existing
        } else {
            return .rejected
        }
        entry.deviceID = deviceID
        entry.peerName = peerName
        guard let index = active.firstIndex(where: { $0.deviceID == deviceID && $0.session !== session }) else {
            if !active.contains(where: { $0 === entry }) { active.append(entry) }
            return .accepted(replaced: nil)
        }
        let existing = active[index]
        guard admits(entry, over: existing, deviceID: deviceID, isStale: isStale, tier: tier, hasActiveTransfer: hasActiveTransfer,
                     remembersLanFirst: remembersLanFirst) else {
            return .rejected
        }
        entry.state = existing.state
        entry.state.smsProviderConfirmed = false
        entry.state.smsFeaturesReceived = false
        entry.state.smsPlatform = nil
        active.remove(at: index)
        active.append(entry)
        return .accepted(replaced: existing.session)
    }

    /// The duplicate rule (see the type's note). Without the peer's `lan_first_draft1` on the live session and without
    /// a remembered `lan_first_draft2`, exactly the rule before it.
    private func admits(_ candidate: Entry, over existing: Entry, deviceID: String, isStale: (S) -> Bool,
                        tier: (S) -> SessionTier, hasActiveTransfer: (String) -> Bool,
                        remembersLanFirst: (String) -> Bool) -> Bool {
        if isStale(existing.session) { return true }
        guard existing.state.remoteLanFirst || remembersLanFirst(deviceID) else { return prefers(candidate, over: existing) }
        if hasActiveTransfer(deviceID) { return false }
        let new = tier(candidate.session)
        let old = tier(existing.session)
        return new != old ? new > old : prefers(candidate, over: existing)
    }

    private func prefers(_ candidate: Entry, over existing: Entry) -> Bool {
        let candidateLower = dialledByLowerID(candidate)
        let existingLower = dialledByLowerID(existing)
        return candidateLower != existingLower ? candidateLower : true
    }

    private func dialledByLowerID(_ entry: Entry) -> Bool {
        guard let remote = entry.deviceID else { return false }
        return entry.initiatedLocally ? localDeviceID < remote : remote < localDeviceID
    }

    /// Forgets the session. Returns the device id when it was that device's live session.
    @discardableResult
    func remove(_ session: S) -> String? {
        if let index = pending.firstIndex(where: { $0.session === session }) {
            pending.remove(at: index)
            return nil
        }
        guard let index = active.firstIndex(where: { $0.session === session }) else { return nil }
        return active.remove(at: index).deviceID
    }

    func session(for deviceID: String) -> S? { active.first { $0.deviceID == deviceID }?.session }

    func deviceID(of session: S) -> String? { active.first { $0.session === session }?.deviceID }

    var connectedIDs: [String] { active.compactMap(\.deviceID) }

    var connections: [PhoneConnection] {
        active.map { PhoneConnection(id: $0.deviceID ?? "", name: $0.peerName, state: $0.state) }
    }

    /// This Mac's own name for a connected device.
    func rename(_ deviceID: String, to name: String) { active.first { $0.deviceID == deviceID }?.peerName = name }

    func state(for deviceID: String) -> PhoneLinkState? { active.first { $0.deviceID == deviceID }?.state }

    @discardableResult
    func update(_ deviceID: String, _ transform: (inout PhoneLinkState) -> Void) -> Bool {
        guard let entry = active.first(where: { $0.deviceID == deviceID }) else { return false }
        transform(&entry.state)
        return true
    }

    /// The phone outgoing actions aim at: `selected` while connected, else the latest connection.
    func target(selected: String?) -> String? {
        if let selected, active.contains(where: { $0.deviceID == selected }) { return selected }
        return active.last?.deviceID
    }

    /// Connected phones for a broadcast, in connection order.
    func broadcastTargets(_ include: (String, PhoneLinkState) -> Bool) -> [(String, S)] {
        active.compactMap { entry in
            guard let id = entry.deviceID, include(id, entry.state) else { return nil }
            return (id, entry.session)
        }
    }

    @discardableResult
    func removeAll() -> [S] {
        let all = pending.map(\.session) + active.map(\.session)
        pending.removeAll()
        active.removeAll()
        return all
    }
}

/// The menu bar's status line: how many phones are connected, or the pairing step.
func connectionSummary(_ connections: [PhoneConnection], pairing: PairingState) -> String {
    switch connections.count {
    case 0:
        switch pairing {
        case let .connecting(name), let .waitingForAllow(name):
            return String(format: L10n.text("panel.connecting", fallback: "Connecting to %@"), name)
        case let .verification(prompt):
            return String(format: L10n.text("panel.connecting", fallback: "Connecting to %@"), prompt.peerName)
        case .failed: return L10n.text("thisMac.failed", fallback: "Couldn\u{2019}t connect")
        default: return L10n.text("thisMac.idle", fallback: "Not connected")
        }
    case 1:
        return String(format: L10n.text("thisMac.connected", fallback: "Connected to %@"), connections[0].name)
    default:
        return String(format: L10n.text("thisMac.connectedMany", fallback: "Connected to %d devices"), connections.count)
    }
}
