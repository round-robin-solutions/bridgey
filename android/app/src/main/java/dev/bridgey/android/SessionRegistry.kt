package dev.bridgey.android

/**
 * What this phone knows about one connected device. Every device has its own copy, so one Mac's
 * features, battery or Find state never leak into another's.
 */
data class DeviceLinkState(
    val remoteFeatures: Map<BridgeyFeature, Boolean> = BridgeyFeature.entries.associateWith(::featureEnabledByLegacyPeer),
    /** The device advertised clipboard_files_draft1. */
    val remoteClipboardFiles: Boolean = false,
    /** The device advertised folders_draft1 and places_draft1 (draft folders protocol). */
    val remoteFolders: Boolean = false,
    val remotePlaces: Boolean = false,
    /** The device advertised folders_receive_draft1: it accepts folders from this phone (Files 2.0). */
    val remoteFoldersReceive: Boolean = false,
    /** The device advertised sms_codes_draft1: it reads codes and advertises for the companion link. */
    val remoteSmsCodes: Boolean = false,
    /** The device advertised email_codes_draft1: it reads codes in mail previews (emailApp, preview). */
    val remoteEmailCodes: Boolean = false,
    /** The device advertised links_open_draft1: Web links understands `action: "open"`. */
    val remoteLinksOpen: Boolean = false,
    /** The device advertised focus_sync_draft1: it understands focus.state. */
    val remoteFocusSync: Boolean = false,
    val remoteDevicePresence: Boolean = false,
    val remoteShareReceive: Boolean = false,
    val remoteNotificationRouting: Boolean = false,
    /** The device advertised updates_draft1: it sends updates.status and understands updates.start. */
    val remoteUpdates: Boolean = false,
    /** The device showed mesh_draft1: it reads runId and forward in updates.start. */
    val remoteMesh: Boolean = false,
    /** The device advertised files_fast_draft1: binary chunk frames and the byte window (FastTransfer.kt). */
    val remoteFastTransfers: Boolean = false,
    /** Its latest updates.status (version, channel, where its update stands), or null before the first. */
    val updateStatus: dev.bridgey.android.updates.UpdateStatus? = null,
    /** The device advertised settings_sync_draft1: it syncs settings with this phone (both its switches on). */
    val remoteSettingsSync: Boolean = false,
    /** The device advertised connect_draft1: it runs Connect anywhere and understands connect.*. */
    val remoteConnect: Boolean = false,
    /** The device advertised agents_mirror_draft1 (a Mac): it hears agents.state and may set grants. */
    val remoteAgentsMirror: Boolean = false,
    /** An agent advertised codes_detect_draft1: it has the code model and reads codes.candidate. */
    val remoteCodesDetect: Boolean = false,
    /** An agent whose command saves files sent to it (AgentFiles.kt): the person may send it files. */
    val remoteInbox: Boolean = false,
    /** The device advertised lan_first_draft1: the duplicate rule ranks sessions by tier (LanFirst.kt). */
    val remoteLanFirst: Boolean = false,
    /** The Mac advertised phone_control_draft1: it may control this phone inside a screen share it sees. */
    val remotePhoneControl: Boolean = false,
    /** The Mac advertised remote_edit_draft1: it takes the Copy and Paste keys of remote control. */
    val remoteEdit: Boolean = false,
    /** The device advertised media_peers_draft1: media controls go in every direction between it and this phone. */
    val remoteMediaPeers: Boolean = false,
    /** The device shows other devices' players; today that is a Mac. */
    val remoteShowsPlayers: Boolean = false,
    /** The device advertised account_draft1: it is on a list of its person's devices, or joining one. */
    val remoteAccount: Boolean = false,
    /** The device advertised notification_app_off_draft1, which only phones do. */
    val remotePhone: Boolean = false,
    /** The session's tunnel route (Connect anywhere); null for a plain LAN session. */
    val connectRoute: dev.bridgey.android.connect.ConnectRoute? = null,
    val battery: RemoteBatteryStatus? = null,
    /** The device reported that it is ringing (Find device). */
    val ringing: Boolean = false,
)

/** A connected, authenticated device as the UI sees it. */
data class DeviceConnection(
    val deviceId: String,
    val peerName: String,
    val state: DeviceLinkState,
)

/**
 * Why a pairing did not finish. The words are in strings_pairing.xml (pairing_failed_*), with the other device's
 * name; the Mac shows the same ones.
 */
enum class PairingFailure {
    COULD_NOT_CONNECT,

    /** An invite pairing: the inviter's tunnel did not come within two minutes. */
    INVITE_UNREACHED,

    /** An invite answered by a device that is paired already: nothing to do. */
    ALREADY_PAIRED,

    /** The handshake (before the code) took longer than 20 s. */
    TIMEOUT,

    /** The other end tapped Don't match. */
    MISMATCH_REMOTE,

    /** This end tapped Don't match. */
    MISMATCH_LOCAL,

    /** The code timer ran out: this end confirmed, the other did not. */
    TIMEOUT_REMOTE,

    /** The code timer ran out: the other end confirmed, this one did not. */
    TIMEOUT_LOCAL,
    TIMEOUT_NEITHER,
    CANCELLED_REMOTE,

    /** The other end runs a Bridgey without protocol 2 (0.9 or older). */
    OLD_VERSION,

    /** A committed offer got no answer: the other end closed or said nothing for 20 s (likely an older Bridgey). */
    NO_ANSWER,

    /** The other end did not tap Allow pairing within two minutes. */
    NOT_ALLOWED,
    CODE_REJECTED,
    IDENTITY_CHANGED,
    CONNECTION_LOST,
    BUSY,
    RATE_LIMITED,
    INVALID,

    /** A guest over the tailnet or from another network: guests need the same network. */
    GUEST_NETWORK,
}

/**
 * Sessions keyed the way multi-device needs them: unauthenticated or pairing sessions on their
 * own, and one authenticated session per remote device id. Pure and thread-safe so it can be unit
 * tested; the coordinator owns sockets and threads.
 *
 * Duplicates: when two sockets authenticate as the same device (both sides dialled at once, or a
 * reconnect raced a stale socket), both ends must keep the same one or both die. The rule, applied
 * identically on the phone and the Mac: keep the socket dialled by the side with the lower device
 * id; if both were dialled by the same side, keep the newer one. With a peer that advertised
 * lan_first_draft1 (or is remembered for lan_first_draft2), a live transfer keeps the live session and otherwise the
 * higher tier wins first ([duplicateVerdict]).
 */
internal class SessionRegistry<S : Any>(private val localDeviceId: String) {
    private class Entry<S>(val session: S, val initiatedLocally: Boolean) {
        var deviceId: String? = null
        var peerName: String = ""
        var state = DeviceLinkState()
    }

    sealed interface Admission<out S> {
        /** [session] is now the device's session; [replaced] (if any) must be closed. */
        data class Accepted<S>(val replaced: S?) : Admission<S>

        /** Another live session for the device wins; [session] must be closed. */
        data object Rejected : Admission<Nothing>
    }

    private val lock = Any()
    private val pending = LinkedHashMap<S, Entry<S>>()
    private val active = LinkedHashMap<String, Entry<S>>()

    fun addPending(session: S, initiatedLocally: Boolean) = synchronized(lock) {
        pending[session] = Entry(session, initiatedLocally)
    }

    /** Adds [session] as pending only when [admit], given the pending sessions, agrees; check and add are one step. */
    fun addPendingIf(session: S, initiatedLocally: Boolean, admit: (List<S>) -> Boolean): Boolean = synchronized(lock) {
        if (!admit(pending.keys.toList())) return@synchronized false
        pending[session] = Entry(session, initiatedLocally)
        true
    }

    fun pendingSessions(): List<S> = synchronized(lock) { pending.keys.toList() }

    fun isPending(session: S): Boolean = synchronized(lock) { session in pending }

    /**
     * Moves an authenticated [session] to the device map, resolving duplicates ([duplicateVerdict]).
     *
     * [isStale]: the session has heard nothing for longer than a healthy heartbeat allows ([sessionLooksStale]). A stale
     * live session loses to [session] whichever side dialled it. [tierOf] and [activeTransfer] (worked out before the
     * call, never under this lock) count only when the live session's peer advertised lan_first_draft1, or when
     * [rememberedLanFirst]: this phone remembers the device advertising lan_first_draft2, which holds before the live
     * session's features.update arrives. [onVerdict] hears how a duplicate was settled, for diagnostics. [isStale] stays
     * last, so a trailing lambda still means it.
     */
    fun authenticate(
        session: S,
        deviceId: String,
        peerName: String,
        tierOf: (S) -> SessionTier = { SessionTier.TUNNEL },
        activeTransfer: Boolean = false,
        rememberedLanFirst: Boolean = false,
        onVerdict: (DuplicateVerdict) -> Unit = {},
        isStale: (S) -> Boolean = { false },
    ): Admission<S> = synchronized(lock) {
        val entry = pending.remove(session) ?: active.values.firstOrNull { it.session === session }
            ?: return Admission.Rejected
        entry.deviceId = deviceId
        entry.peerName = peerName
        val existing = active[deviceId]
        if (existing == null || existing.session === session) {
            active[deviceId] = entry
            return Admission.Accepted(null)
        }
        val verdict = duplicateVerdict(
            existingStale = isStale(existing.session),
            peerLanFirst = existing.state.remoteLanFirst,
            peerRemembered = rememberedLanFirst,
            activeTransfer = activeTransfer,
            candidateTier = tierOf(entry.session),
            existingTier = tierOf(existing.session),
            candidateDialledByLower = dialledByLowerId(entry),
            existingDialledByLower = dialledByLowerId(existing),
        )
        onVerdict(verdict)
        if (!verdict.newWins) return Admission.Rejected
        // The survivor keeps what the device already reported (features, battery) until it updates.
        entry.state = existing.state
        active.remove(deviceId)
        active[deviceId] = entry
        Admission.Accepted(existing.session)
    }

    private fun dialledByLowerId(entry: Entry<S>): Boolean {
        val remote = entry.deviceId ?: return false
        return if (entry.initiatedLocally) localDeviceId < remote else remote < localDeviceId
    }

    /**
     * Forgets [session]. Returns the device id when it was that device's live session (so the
     * device is now disconnected), or null when it was pending or already replaced.
     */
    fun remove(session: S): String? = synchronized(lock) {
        if (pending.remove(session) != null) return null
        val deviceId = active.entries.firstOrNull { it.value.session === session }?.key ?: return null
        active.remove(deviceId)
        deviceId
    }

    fun session(deviceId: String): S? = synchronized(lock) { active[deviceId]?.session }

    /** Identity check and bounded enqueue to the captured session; block must never write a socket or call a Hub. */
    fun <T> withSession(deviceId: String, block: (S?) -> T): T = synchronized(lock) {
        block(active[deviceId]?.session)
    }


    fun deviceIdOf(session: S): String? = synchronized(lock) {
        active.entries.firstOrNull { it.value.session === session }?.key
    }

    fun isActive(session: S): Boolean = synchronized(lock) { active.values.any { it.session === session } }

    fun connectedIds(): List<String> = synchronized(lock) { active.keys.toList() }

    fun connections(): List<DeviceConnection> = synchronized(lock) {
        active.values.map { DeviceConnection(it.deviceId!!, it.peerName, it.state) }
    }

    fun state(deviceId: String): DeviceLinkState? = synchronized(lock) { active[deviceId]?.state }

    fun update(deviceId: String, transform: (DeviceLinkState) -> DeviceLinkState): Boolean = synchronized(lock) {
        val entry = active[deviceId] ?: return false
        entry.state = transform(entry.state)
        true
    }

    /** The device outgoing actions aim at: [selected] while connected, else the latest connection. */
    fun target(selected: String?): String? = synchronized(lock) {
        selected?.takeIf(active::containsKey) ?: active.keys.lastOrNull()
    }

    /** Connected devices for a broadcast, in connection order, filtered by [include]. */
    fun broadcastTargets(include: (String, DeviceLinkState) -> Boolean): List<Pair<String, S>> = synchronized(lock) {
        active.values.filter { include(it.deviceId!!, it.state) }.map { it.deviceId!! to it.session }
    }

    fun clear(): List<S> = synchronized(lock) {
        val all = pending.keys.toList() + active.values.map { it.session }
        pending.clear()
        active.clear()
        all
    }
}

/**
 * The foreground notification's status line: how many devices are connected, or the pairing step. [text] is
 * Context.getString (a string resource and its arguments), so the line is in the phone's language.
 */
internal fun connectionStatus(connections: List<DeviceConnection>, pairing: PairingState, text: (Int, List<Any>) -> String): String = when {
    pairing is PairingState.Verification -> if (connections.isEmpty()) {
        text(R.string.service_status_confirm, emptyList())
    } else {
        text(R.string.service_status_confirm_with, listOf(connectedSummary(connections, text)))
    }
    connections.isNotEmpty() -> connectedSummary(connections, text)
    pairing is PairingState.Connecting -> text(R.string.settings_status_connecting, listOf(pairing.peerName))
    pairing is PairingState.WaitingForAllow -> text(R.string.service_status_waiting_allow, listOf(pairing.peerName))
    pairing is PairingState.Failed -> text(R.string.settings_status_not_connected, emptyList())
    else -> text(R.string.service_status_waiting, emptyList())
}

private fun connectedSummary(connections: List<DeviceConnection>, text: (Int, List<Any>) -> String): String =
    if (connections.size == 1) text(R.string.settings_status_connected, listOf(connections.single().peerName))
    else text(R.string.settings_status_connected_many, listOf(connections.size))
