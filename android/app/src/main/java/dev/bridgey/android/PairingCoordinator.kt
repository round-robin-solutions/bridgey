package dev.bridgey.android

import dev.bridgey.android.clipboard.ClipContent
import dev.bridgey.android.clipboard.ClipDirection
import dev.bridgey.android.clipboard.ClipEntry
import dev.bridgey.android.clipboard.ClipHistorySends
import dev.bridgey.android.clipboard.ClipHistoryStore
import dev.bridgey.android.clipboard.ClipKind
import dev.bridgey.android.clipboard.ClipProblemNotifier
import dev.bridgey.android.clipboard.historyContents
import dev.bridgey.android.clipboard.keepReceived
import dev.bridgey.android.ui.FolderText
import dev.bridgey.android.routing.*

import android.content.Context
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.ContentValues
import android.os.PersistableBundle
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.provider.OpenableColumns
import android.provider.MediaStore
import android.os.SystemClock
import android.media.AudioAttributes
import android.media.Ringtone
import android.media.RingtoneManager
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import dev.bridgey.core.discovery.DiscoveredPeer
import java.io.OutputStream
import java.math.BigInteger
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.SocketTimeoutException
import java.security.AlgorithmParameters
import java.security.KeyFactory
import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.MessageDigest
import java.security.SecureRandom
import java.security.Signature
import java.security.spec.ECGenParameterSpec
import java.security.spec.ECParameterSpec
import java.security.spec.ECPoint
import java.security.spec.ECPublicKeySpec
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import javax.crypto.KeyAgreement
import javax.crypto.Mac
import javax.crypto.Cipher
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.ensureActive
import dev.bridgey.android.guest.GUEST_FEATURE_KEY
import dev.bridgey.android.guest.GuestAsk
import dev.bridgey.android.guest.GuestClock
import dev.bridgey.android.guest.GuestKinds
import dev.bridgey.android.guest.GuestPhase
import dev.bridgey.android.guest.GuestRecord
import dev.bridgey.android.guest.GuestRules
import dev.bridgey.android.guest.GuestText
import dev.bridgey.android.guest.GuestUsage
import dev.bridgey.android.guest.GuestView
import kotlin.coroutines.coroutineContext
import org.json.JSONObject
import org.json.JSONArray

/** What the pairing UI shows; the Mac has the same states and words. */
sealed interface PairingState {
    data object Idle : PairingState
    data class Connecting(val peerName: String) : PairingState

    /** The other end is not accepting pairings yet: this end retries every 3 s for up to two minutes. */
    data class WaitingForAllow(val peerName: String) : PairingState

    /**
     * The code to compare. [token] identifies this prompt: confirm and reject act only on it. The flags say who has
     * tapped Codes match: neither, this end (waiting for the other), or the other end (this end still has to).
     */
    data class Verification(
        val peerName: String,
        val code: String,
        val token: String = "",
        val localConfirmed: Boolean = false,
        val remoteConfirmed: Boolean = false,
        /** With an invite: the kind of device the other end says it is, which its confirm must sign. */
        val invitedPlatform: String? = null,
    ) : PairingState

    /** A prompted pairing finished; cleared by dismiss or the next pairing. */
    data class Paired(val deviceId: String, val peerName: String, val guest: Boolean = false) : PairingState

    /** The aggregate [PairingCoordinator.state] only: the selected device is connected. */
    data class Connected(val deviceId: String, val peerName: String) : PairingState
    data class Failed(val reason: PairingFailure, val peerName: String) : PairingState
}

/** A device asked to pair while this end was not accepting pairings: show "<name> wants to pair" and Allow pairing. */
data class PairingRequest(val deviceId: String, val peerName: String, val oldVersion: Boolean)

/** Where a pairing goes, so Try again can start it again: dial [host] (this end dialled), or find [deviceId] nearby. */
internal data class PairingTarget(
    val peerName: String,
    val host: String? = null,
    val port: Int = 42_458,
    val deviceId: String? = null,
    /** Pair with a code even if [deviceId] is trusted here (Try again, or the other end no longer trusts this one). */
    val forceCommit: Boolean = false,
    /** Where discovery saw [deviceId]: a crossed offer from that device comes from one of these (or from [host]). */
    val addresses: List<String> = emptyList(),
)

/** The user's own pairing set aside for a crossed offer ([session]); it resumes if that offer ends before its code. */
private class ParkedPairing(val target: PairingTarget, val allowStartedAt: Long?, val session: Any)

enum class ClipboardSendResult {
    DELIVERED,
    EMPTY,
    DISABLED,
    NOT_CONNECTED,
    CONNECTION_LOST,
    NO_ACKNOWLEDGEMENT,
    TOO_LARGE,
}

data class FileTransferState(
    val id: String,
    val name: String,
    val status: String,
    val active: Boolean,
    val progressPercent: Int?,
    val startedAtMillis: Long = System.currentTimeMillis(),
    val retryable: Boolean = false,
    /** The device on the other end of the transfer. */
    val deviceId: String? = null,
    val deviceName: String = "",
    /** Waiting in the send queue; not offered to the device yet. */
    val queued: Boolean = false,
    /** This phone sends it; false: it arrives here; null: not known. */
    val outgoing: Boolean? = null,
    /** The files it moves with, on one card (TransferBatches.kt). */
    val batch: TransferBatch? = null,
    /** Also [queued]: its computer is away, and it goes when that reconnects (sharing/WaitingFiles.kt). */
    val waiting: Boolean = false,
    /** A file, or a whole folder in one row (6.5). */
    val kind: TransferKind = TransferKind.FILE,
    /** Folders: files and bytes, destination, waiting state, current file, failures and the last names. */
    val folder: dev.bridgey.android.folders.FolderSnapshot? = null,
    /** How it ended, set where it ends; the activity stream reads this instead of the status text. */
    val outcome: TransferEnd? = null,
    /** When this row last showed progress; a transfer silent for [TransferStall.TIMEOUT_MILLIS] is failed. */
    val lastProgressAtMillis: Long = System.currentTimeMillis(),
    /** Received files and folders: where this one was saved, once it is. */
    val savedUri: Uri? = null,
)

enum class TransferKind { FILE, FOLDER }

/** How a transfer ended. Folders keep the details in [FileTransferState.folder]. */
enum class TransferEnd { SENT, RECEIVED, FAILED, CANCELLED, INTERRUPTED }

/** A paired device; [platform] is `cli` for an agent device (paired by invite), otherwise null. */
data class TrustedDevice(
    val id: String,
    val name: String,
    val platform: String? = null,
    /** Paired by an invite `v: 2`: a fact of its own, kept for good, never folded into [platform]. */
    val byInvite: Boolean = false,
    /** Paired by an invite, and the person has not turned anything on yet: treated as an agent with nothing granted. */
    val restricted: Boolean = false,
    /** When a guest ends (Unix ms); null for a permanent device. */
    val guestEndsAt: Long? = null,
) {
    val isGuest: Boolean get() = guestEndsAt != null
    val isAgent: Boolean get() = restricted || platform == dev.bridgey.android.agents.AGENT_PLATFORM
}

/** "Look for devices again": running, or done with who answered and who did not. */
sealed interface RediscoverState {
    data object Running : RediscoverState
    data class Done(val found: List<String>, val stillMissing: List<String>) : RediscoverState
}

/** Events reported to the activity stream. Clips are not its business: they are in the clipboard history. */
enum class PeerActivity {
    /** Text arrived. The stream leaves it out; the acceptance commands (stress builds) count it. */
    CLIPBOARD_RECEIVED,
    PING_RECEIVED, CALL_STARTED,
    /** Calls window: a WhatsApp call started, or a call waiting for a tap here. */
    WHATSAPP_CALL_STARTED, CALL_WAITING,
    PING_SENT, FIND_REMOTE_STARTED, FIND_PHONE_STARTED,
    GUEST_STARTED, GUEST_TEXT, GUEST_ENDED,
}

data class PeerEvent(
    val activity: PeerActivity,
    val deviceId: String,
    val deviceName: String,
    /** The text of [PeerActivity.CLIPBOARD_RECEIVED]. */
    val clipboardText: String? = null,
)

data class RemoteBatteryStatus(val level: Int, val isCharging: Boolean)

/**
 * Multi-device sessions: one authenticated session per trusted device (several Macs at once), plus
 * pending sessions that are still handshaking or pairing. Pairing a new device never touches the
 * others. Explicit outgoing actions stay pinned to their device. Smart notification routing chooses
 * one alert presenter; compatible other Macs receive quiet history. Call/media state, battery and
 * automatic clipboard keep their independent all-device policies.
 */
class PairingCoordinator(
    context: Context,
    private val localDeviceId: String,
    localDeviceName: String,
    private val port: Int = 42_458,
    private val settings: BridgeySettings,
) : dev.bridgey.android.account.AccountHost {
    private val appContext = context.applicationContext
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    val quickActions = QuickActions(
        appContext, scope, { isFeatureAvailable(it) }, ::sendQuickPayload, ::linksOpenSupported,
        availableFor = { feature, deviceId -> isFeatureAvailable(feature, deviceId) },
        sendTo = { id, kind, payload -> sendQuickPayloadTo(sessionFor(id), kind, payload) },
        linksOpenFor = { id -> linksOpenSupported(id) },
        sessionIdFor = { id -> shareSessionId(id) },
        allowedHere = { feature, id -> settings.isEnabled(feature, id) },
        nameFor = { id -> knownName(id) },
        selectedDevice = { sessionFor(null)?.remoteDeviceId },
    )
    private val registry = SessionRegistry<Session>(localDeviceId)
    private val devicePresence = DevicePresenceStore()
    private val notificationDispatchLock = Any()
    @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
    private val notificationLane = Dispatchers.IO.limitedParallelism(1)
    private val presenceExpiry = ConcurrentHashMap<String, Job>()
    private val mutablePresenceRevision = MutableStateFlow(0L)
    val presenceRevision = mutablePresenceRevision.asStateFlow()
    private fun presenceChanged() { mutablePresenceRevision.update { it + 1 } }

    fun sharePresence(deviceId: String): ObservedPresence? {
        val current = registry.session(deviceId) ?: return null
        if (registry.state(deviceId)?.remoteDevicePresence != true) return null
        return devicePresence.get(deviceId, current.id)
    }

    fun shareSessionId(deviceId: String): String? = registry.session(deviceId)?.id

    /** What [deviceId] is called: its name in this session, else the one it was paired with. */
    private fun knownName(deviceId: String): String? =
        registry.session(deviceId)?.peerName ?: trust.trustedDevices.value.firstOrNull { it.id == deviceId }?.name
    private val notificationAlertRoutes = NotificationAlertRoutes()

    /** One recommendation for notifications and the in-app sending surfaces, built on the share presence state. */
    fun suggestedDevice(feature: BridgeyFeature): RoutingDecision {
        val candidates = registry.connectedIds().mapNotNull { id ->
            if (isAgent(id) || id !in trust.trustedDeviceIds.value || !isFeatureAvailable(feature, id)) return@mapNotNull null
            RoutingCandidate(id, sharePresence(id))
        }
        return chooseRoutingTarget(candidates, settings.state.value.preferredNotificationDeviceId, SystemClock.elapsedRealtime())
    }

    /**
     * Where Send copied item goes: [deviceId] when the tap names one, else the computer in use, else the device picked
     * in Bridgey, else the latest one connected. Never a server. Null when nothing can take the clipboard. The device
     * picked in Bridgey alone would be whichever one the app last showed, hours ago.
     */
    fun copiedItemTarget(deviceId: String? = null): String? = deviceId ?: dev.bridgey.android.routing.copiedItemTarget(
        suggestedDevice(BridgeyFeature.CLIPBOARD).deviceId, selectedDeviceId,
        registry.connectedIds().filter { !isAgent(it) && it in trust.trustedDeviceIds.value && isFeatureAvailable(BridgeyFeature.CLIPBOARD, it) },
    )

    /** A capture window that Android never gave focus: says why Send copied item did nothing on a phone. */
    fun diagnosticsNoClipboardFocus() = diagnostics.record("clipboard", "capture_no_focus")

    fun deviceActivityLabel(deviceId: String): String? = deviceActivityRes(deviceId)?.let { appContext.getString(it) }

    /** The same for Home's send bar; null when there is nothing worth the room. */
    fun deviceActivityShort(deviceId: String): String? =
        deviceActivityRes(deviceId)?.takeIf { it != R.string.destination_activity_unavailable }?.let { appContext.getString(it) }

    private fun deviceActivityRes(deviceId: String): Int? {
        if (registry.session(deviceId) == null) return null
        val presence = sharePresence(deviceId) ?: return R.string.destination_activity_unavailable
        val now = SystemClock.elapsedRealtime()
        if (!presence.fresh(now)) return R.string.destination_activity_unavailable
        return when (presence.packet.state) {
            PresenceState.ACTIVE -> if (presence.activeAge(now) != null) R.string.destination_active else R.string.destination_idle
            PresenceState.IDLE -> R.string.destination_idle
            PresenceState.LOCKED -> R.string.destination_locked
            PresenceState.UNKNOWN -> R.string.destination_activity_unavailable
        }
    }

    private fun notificationTargets(owner: String? = suggestedDevice(BridgeyFeature.NOTIFICATIONS).deviceId): List<Session> =
        broadcastTargets(BridgeyFeature.NOTIFICATIONS).filter { it.remoteDeviceId == owner ||
            it.envelopeKey != null && registry.state(it.remoteDeviceId)?.remoteNotificationRouting == true }

    /** Actual successful recipients, revalidated at candidate processing time, never an earlier snapshot. */
    private fun notificationReaderLinks(delivered: List<Session>): List<dev.bridgey.android.agents.ReaderLink> =
        delivered.filter { registry.isActive(it) && isFeatureAvailable(BridgeyFeature.NOTIFICATIONS, it.remoteDeviceId) }
            .map { current ->
                val state = registry.state(current.remoteDeviceId)
                dev.bridgey.android.agents.ReaderLink(agent = false, smsCodes = state?.remoteSmsCodes == true,
                    notifiedHere = true, mirror = state?.remoteAgentsMirror == true)
            }

    private fun receivePresence(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id || current.agent || current.envelopeKey == null ||
            current.remoteDeviceId !in trust.trustedDeviceIds.value || registry.state(current.remoteDeviceId)?.remoteDevicePresence != true) return
        val key = current.pairingKey ?: return
        val id = message.messageId ?: return
        if (!current.acceptMessageId(id)) return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        val sample = decodeDevicePresence(data) ?: return
        if (!registry.isActive(current) || !devicePresence.receive(current.remoteDeviceId, current.id, sample, SystemClock.elapsedRealtime())) return
        presenceChanged()
        presenceExpiry.remove(current.remoteDeviceId)?.cancel()
        presenceExpiry[current.remoteDeviceId] = scope.launch { delay(PRESENCE_FRESH_MILLIS); presenceChanged() }
    }

    /** Mac actions (draft `mac_actions_draft1`): each Mac's list, runs and results. */
    val macActions = dev.bridgey.android.actions.MacActionsClient(
        store = dev.bridgey.android.actions.SharedPreferencesCatalogStore(appContext),
        timer = { delayMillis, block -> scope.launch { delay(delayMillis); block() }.let { job -> { job.cancel() } } },
        available = { id -> registry.session(id) != null && isFeatureAvailable(BridgeyFeature.MAC_ACTIONS, id) },
        send = ::sendActionsPayload,
    )

    /**
     * Focus and Do Not Disturb sync (draft `focus_sync_draft1`): this phone's Do Not Disturb to the
     * Macs, and the Macs' Focus to Do Not Disturb, each direction its own opt-in.
     */
    val focusSync = dev.bridgey.android.focus.FocusSync(
        quiet = dev.bridgey.android.focus.AndroidQuietMode(appContext),
        clock = System::currentTimeMillis,
        shareOn = { settings.state.value.focusShare },
        followOn = { settings.state.value.focusFollow },
        peers = { registry.connectedIds().filter { registry.state(it)?.remoteFocusSync == true } },
        send = ::sendFocusState,
    )
    /** Phone camera to Mac (draft `camera_draft1`): each Mac's open photo request. */
    val camera = dev.bridgey.android.camera.CameraRequests(System::currentTimeMillis)

    /** Text messages (draft `sms_draft1`): the Macs' conversation, sync and send requests. */
    val sms = dev.bridgey.android.sms.SmsServer(
        provider = dev.bridgey.android.sms.SmsProvider(appContext),
        sender = dev.bridgey.android.sms.SmsSender(appContext),
        scope = scope,
        localEnabled = { id -> settings.isEnabled(BridgeyFeature.SMS, id) },
        peers = { registry.connectedIds().filter { isFeatureAvailable(BridgeyFeature.SMS, it) } },
        send = ::sendSmsPayload,
        replyAsSms = { settings.state.value.smsReplyAsSms },
        performAppReply = { notificationId, token, text -> BridgeyNotificationListenerService.perform(notificationId, token, text) },
        performMarkRead = { notificationId, token -> BridgeyNotificationListenerService.perform(notificationId, token, null) },
        refreshNotificationTargets = { BridgeyNotificationListenerService.refreshSmsTargets() },
        openBlockedNumbers = { address -> openBlockedNumbers(address) },
    )

    /** Set by the application: an activity of Bridgey is started (WhatsApp calls may open at once). */
    @Volatile var dialerInFront: () -> Boolean = { false }

    /**
     * Calls window (draft `dialer_draft1`): contact search, recent calls and calls from each allowed Mac.
     * Protocol 2 only, never for agents; every call is an entry in the activity stream.
     */
    val dialer = dev.bridgey.android.dialer.DialerServer(
        phone = dev.bridgey.android.dialer.AndroidDialerPhone(appContext, inFront = { dialerInFront() }),
        scope = scope,
        localEnabled = { id -> dialerAllowed(id) },
        peers = { registry.connectedIds().filter(::dialerAvailable) },
        send = ::sendDialerPayload,
        askFirst = { settings.state.value.dialerAskFirst },
        macName = { id -> registry.session(id)?.peerName ?: trust.trustedDevices.value.firstOrNull { it.id == id }?.name ?: "Mac" },
        record = { id, activity ->
            val kind = when (activity) {
                dev.bridgey.android.dialer.DialerActivity.PHONE_STARTED -> PeerActivity.CALL_STARTED
                dev.bridgey.android.dialer.DialerActivity.WHATSAPP_STARTED -> PeerActivity.WHATSAPP_CALL_STARTED
                dev.bridgey.android.dialer.DialerActivity.WAITING -> PeerActivity.CALL_WAITING
            }
            activityListener?.invoke(PeerEvent(kind, id, registry.session(id)?.peerName ?: trust.trustedDevices.value.firstOrNull { it.id == id }?.name ?: "Mac"))
        },
        diagnose = { outcome -> diagnostics.record("dialer", "call", outcome = outcome) },
    )

    /**
     * Contacts and call history kept on computers (drafts `contacts_sync_draft1`, `call_history_sync_draft1`): each its own
     * switch and permission per computer. Protocol 2 only, never for servers or other phones.
     */
    val phonebook = dev.bridgey.android.phonebook.PhonebookServer(
        source = dev.bridgey.android.phonebook.PhonebookProvider(appContext),
        scope = scope,
        localEnabled = ::phonebookAllowed,
        peers = { book -> registry.connectedIds().filter { phonebookAvailable(it, book) } },
        send = ::sendPhonebookPayload,
    )

    /** Computers that last heard whether each may be read (on at both ends). */
    private val phonebookPeers = java.util.Collections.newSetFromMap(ConcurrentHashMap<Pair<String, dev.bridgey.android.phonebook.Book>, Boolean>())

    /** Macs that last heard this phone's Calls window status (the feature on at both ends). */
    private val dialerPeers = java.util.Collections.newSetFromMap(ConcurrentHashMap<String, Boolean>())

    /** Set by the application: opens Android's Blocked numbers screen, or a notification that opens it. */
    @Volatile var openBlockedNumbers: (address: String?) -> dev.bridgey.android.sms.BlockedNumbersResult = { dev.bridgey.android.sms.BlockedNumbersResult.UNAVAILABLE }

    /** Macs that last heard this phone's Text messages status (the feature on at both ends). */
    private val smsPeers = java.util.Collections.newSetFromMap(ConcurrentHashMap<String, Boolean>())
    /**
     * Settings sync (draft `settings_sync_draft1`): settings and feature switches shared with each Mac whose
     * switches allow it. The application attaches this phone's settings; [receiveSettingsMessage] feeds it.
     */
    val settingsSync = dev.bridgey.android.sync.SettingsSyncController(
        appContext.getSharedPreferences(dev.bridgey.android.sync.SettingsSyncController.PREFERENCES, Context.MODE_PRIVATE),
        appContext.getSharedPreferences(dev.bridgey.android.sync.SettingsSyncController.ANSWER_PREFERENCES, Context.MODE_PRIVATE),
        localDeviceId,
        scope,
    )

    /** One lane, in order, off the main thread: features.update before a snapshot, a snapshot before its updates. */
    @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
    private val settingsLane = Dispatchers.IO.limitedParallelism(1)

    // Call quieting is independent of notification mirroring and selected-device media controls.
    @Volatile private var callQuietRunning = false
    private val callQuietScheduler = dev.bridgey.android.media.AndroidCallMediaScheduler()
    private val callMediaPlatform = dev.bridgey.android.media.AndroidCallMediaPlatform(appContext)
    private val callMediaController: dev.bridgey.android.media.CallMediaController = dev.bridgey.android.media.CallMediaController(
        callMediaPlatform, callQuietScheduler,
        onResult = { result -> callQuietHub.effectsChanged(result) },
    )
    private val callQuietHub: dev.bridgey.android.media.CallQuietHub = dev.bridgey.android.media.CallQuietHub(
        effects = callMediaController,
        scheduler = callQuietScheduler,
        now = SystemClock::elapsedRealtime,
        enabled = ::callQuietEnabled,
        // Pause what plays (mute what cannot pause), then restore and resume it: the policy's defaults, for everyone.
        policy = { dev.bridgey.android.media.CallMediaPolicy() },
        peers = ::callQuietPeers,
        send = ::sendCallQuiet,
        connectedSession = { registry.session(it)?.id },
    )
    private val callQuietSources = dev.bridgey.android.media.CallQuietSources(appContext, callQuietHub::localCallsChanged)

    /** What plays on this phone, for the devices that show it (draft media_peers_draft1). Main thread only. */
    private val phoneMedia = dev.bridgey.android.media.PhoneMediaSource(appContext, scope, peers = ::phoneMediaPeers, send = ::sendPhoneMedia, allowed = ::mediaMayLeave)

    /** Set by the application: a Mac's photo request was accepted; show the camera or its notification. */
    @Volatile var cameraRequested: (dev.bridgey.android.camera.CameraRequest) -> Unit = {}

    /** Update all (draft updates_draft1): set by the application, which owns the updater and the runs. */
    @Volatile var updates: dev.bridgey.android.updates.UpdatesPeerHost? = null

    /** Set by the application: a request ended without a photo (expired, Mac gone, feature off). */
    @Volatile var cameraEnded: (dev.bridgey.android.camera.CameraRequest) -> Unit = {}

    /** Phone screen to Mac (draft `screen_draft1`): each Mac's open "Phone screen" request. */
    val screenRequests = dev.bridgey.android.screen.ScreenRequests(System::currentTimeMillis)

    /**
     * Set by the application (the screen share hub): a Mac's request was accepted and answered `waiting`;
     * ask the person. Also told when a request ends unanswered, about stream messages, and when screen
     * sharing becomes unavailable with a Mac.
     */
    @Volatile var screenListener: ScreenListener? = null

    /**
     * Set by the application (the viewer hub, display/DisplayViewerHub.kt): Mac screen to phone (draft
     * screen_control_draft1). Told about the Macs' answers, stream messages and frames, disconnects and policy changes.
     */
    @Volatile var displayListener: DisplayListener? = null

    /**
     * The Mac controls the phone (phone_control_draft1, control/PhoneControlHub.kt): whether this phone advertises the key
     * to a Mac, what happens when a Mac is forgotten, and when control must re-check its authority.
     */
    @Volatile var phoneControlAdvertised: (String) -> Boolean = { false }
    @Volatile var phoneControlForget: (String) -> Unit = {}
    @Volatile var phoneControlPolicy: () -> Unit = {}

    /** Camera photos being sent: transfer ID to request ID, and what to do when the transfer ends. */
    private val cameraTransfers = ConcurrentHashMap<String, String>()
    private val cameraTransferDone = ConcurrentHashMap<String, (Boolean) -> Unit>()
    private val cameraTransferSent = ConcurrentHashMap.newKeySet<String>()
    private var lastFocusShare = settings.state.value.focusShare
    private var lastFocusFollow = settings.state.value.focusFollow

    /** Connection health per device: route class, round trip, drops, reconnects. Never addresses. */
    val health = dev.bridgey.android.health.ConnectionHealthBook()

    /** Connect anywhere: pair secrets and learned addresses per paired device. */
    private val connectStore: dev.bridgey.android.connect.ConnectStore by lazy { dev.bridgey.android.connect.AndroidConnectStore(appContext) }

    @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
    private val connectLane = Dispatchers.IO.limitedParallelism(1)

    /** Connect anywhere's core, while the setting is on (set by the application). */
    @Volatile private var connect: dev.bridgey.android.connect.ConnectAnywhere? = null

    /**
     * Reconnects. Both sides keep trying a dropped trusted device at its known addresses, whoever
     * dialled before; the session registry keeps one socket when both dial at once.
     */
    private val reconnectClock = AndroidReconnectClock()
    private val held = HeldDevices()
    internal val reconnect = ReconnectEngine(KnownAddressBook(SharedPreferencesAddressBookStore(context.applicationContext)), reconnectClock)
    private val linkDebouncer = EventDebouncer(reconnectClock) { reasons -> linkChanged(reasons) }

    /** LAN first (LanFirst.kt): moves devices connected by a tunnel or VPN onto the LAN when it can. */
    private val lanUpgrade = LanUpgradeEngine(reconnectClock)

    /** LAN first: what counts as a transfer a session switch would cut (read lazily, after construction). */
    private val transferActivity = TransferActivity(
        rows = { mutableFileTransfers.value.values },
        rowDevice = { transferDevices[it] },
        folders = { id -> folders.activeFor(id) != null || folderSender.activeFor(id) },
        clipboard = { id -> clipboardInbox.hasTransfers(id) || clipboardOutbox.hasTransfers(id) },
        speedTest = { id -> speedTest.state.value.let { it.running && it.deviceId == id } },
    )

    /** Set by the application: restarts NSD (re-register and browse) with a reason. */
    @Volatile var restartDiscovery: (String) -> Unit = {}

    /** Set by the application: the Wi-Fi and Ethernet networks this phone is on. */
    @Volatile var localNetworks: () -> List<LocalIPv4Network> = { emptyList() }
    @Volatile private var reconnecting = false
    @Volatile private var lastPeers: List<DiscoveredPeer> = emptyList()
    private val discoveryLock = Any()
    private var discoveryRestartTask: ScheduledTask? = null
    private var lastDiscoveryRestart = 0L
    private var discoveryWindowStart: Long? = null
    private val mutableReconnectStates = MutableStateFlow<Map<String, ReconnectDisplay>>(emptyMap())

    /** Each disconnected trusted device's reconnect state, for the rings. */
    val reconnectStates: StateFlow<Map<String, ReconnectDisplay>> = mutableReconnectStates.asStateFlow()
    private val mutableRediscover = MutableStateFlow<RediscoverState?>(null)

    /** "Look for devices again" feedback. */
    val rediscover: StateFlow<RediscoverState?> = mutableRediscover.asStateFlow()
    private var rediscoverRun: Triple<Map<String, String>, Set<String>, ScheduledTask>? = null
    private val publishLock = Any()
    private var publishedTarget: String? = null

    /** Aggregate: Connected (to the selected device) while any device is connected, else the pairing flow. */
    private val mutableState = MutableStateFlow<PairingState>(PairingState.Idle)
    val state: StateFlow<PairingState> = mutableState.asStateFlow()

    /** The pairing in progress only: Connecting, WaitingForAllow, Verification, Paired or Failed, else Idle. */
    private val mutablePairingFlow = MutableStateFlow<PairingState>(PairingState.Idle)
    override val pairingFlow: StateFlow<PairingState> = mutablePairingFlow.asStateFlow()

    /** The pairing that owns the prompt; claimed, checked and published in one step (see [PairingSlot]). */
    private val pairingSlot = PairingSlot<Session>()
    private var pairingSession: Session?
        get() = pairingSlot.current
        set(value) = pairingSlot.set(value)

    /** Where the last user pairing went, for Try again. */
    @Volatile private var lastTarget: PairingTarget? = null

    /** Bumped by every new pairing or cancel, so a dial or retry from an older one does nothing. */
    @Volatile private var pairingGeneration = 0
    @Volatile private var allowWaitStartedAt: Long? = null
    private var allowRetryJob: Job? = null

    /** The device the user tapped to pair, for crossed pairing (its ID and addresses); under [pairingSlot]. */
    private var crossedTarget: CrossedPairingTarget? = null

    /** The user's own pairing, set aside while a crossed offer from that device runs; under [pairingSlot]. */
    private var parkedPairing: ParkedPairing? = null

    /** Committed offers are answered only while armed: Allow pairing (two minutes) or a pairing screen on show. */
    private val arming = PairingArming(SystemClock::elapsedRealtime)
    private val mutableArmedSeconds = MutableStateFlow(0)

    /** Seconds left on Allow pairing's two minutes, for the countdown; 0 when it is not running. */
    val armedRemainingSeconds: StateFlow<Int> = mutableArmedSeconds.asStateFlow()
    private val mutablePairingArmed = MutableStateFlow(false)

    /** Whether this phone answers pairing offers now (Allow pairing, or a pairing screen is open). */
    val pairingArmed: StateFlow<Boolean> = mutablePairingArmed.asStateFlow()
    private var armTicker: Job? = null
    private val mutablePairingRequest = MutableStateFlow<PairingRequest?>(null)

    /** A device that asked to pair while this phone was not accepting pairings; kept for two minutes. */
    val pairingRequest: StateFlow<PairingRequest?> = mutablePairingRequest.asStateFlow()
    private var pairingRequestExpiry: Job? = null

    private val mutableConnections = MutableStateFlow<List<DeviceConnection>>(emptyList())

    /** Every connected device with its own features, battery and ringing state, in connection order. */
    val connections: StateFlow<List<DeviceConnection>> = mutableConnections.asStateFlow()
    @Volatile private var selectedDeviceId: String? = null

    private val identity = AndroidIdentity(context.applicationContext)
    private val trust = AndroidTrustRegistry(context.applicationContext)

    /**
     * Agent devices (draft agent_draft1): grants, limits, activity, questions, clipboard requests and the codes
     * broker. Created on first use, after the coordinator's own state.
     */
    val agents: dev.bridgey.android.agents.AgentHub by lazy { dev.bridgey.android.agents.AgentHub(appContext, scope, AgentLink()) }
    private val inboundPairingLimiter = InboundPairingLimiter(SystemClock::elapsedRealtime)
    val trustedDeviceIds: StateFlow<Set<String>> = trust.trustedDeviceIds
    val trustedDevices: StateFlow<List<TrustedDevice>> = trust.trustedDevices

    /** Guests (guest/Guests.kt): what each has used of its limits, files waiting for an answer, and the last text. */
    private val guestUsage = ConcurrentHashMap<String, GuestUsage>()
    private class PendingGuestFile(val session: Session, val ask: GuestAsk, val accept: () -> Unit) { @Volatile var timeout: Job? = null }
    private val guestFiles = java.util.Collections.synchronizedMap(LinkedHashMap<String, PendingGuestFile>())
    private val mutableGuestAsks = MutableStateFlow<List<GuestAsk>>(emptyList())
    val guestAsks: StateFlow<List<GuestAsk>> = mutableGuestAsks.asStateFlow()
    private val mutableGuestText = MutableStateFlow<GuestText?>(null)
    val guestText: StateFlow<GuestText?> = mutableGuestText.asStateFlow()
    private val mutableGuests = MutableStateFlow<Map<String, GuestView>>(emptyMap())

    /** Every guest by device ID, for the screens. */
    val guests: StateFlow<Map<String, GuestView>> = mutableGuests.asStateFlow()
    private val guestsEnding = ConcurrentHashMap.newKeySet<String>()

    /** Files this phone offered whose receiver said it is asking its person (`guest.wait`). */
    private val guestWaits = ConcurrentHashMap.newKeySet<String>()
    private val guestNotifier = dev.bridgey.android.guest.GuestNotifier(appContext).apply { inFront = { dialerInFront() } }
    private var guestTicker: Job? = null

    @Volatile private var localDeviceName = localDeviceName
    private val mutableClipboardStatus = MutableStateFlow<String?>(null)
    val clipboardStatus: StateFlow<String?> = mutableClipboardStatus.asStateFlow()
    /** Clip sends waiting for an answer, by message id. Each one belongs to the device it went to. */
    private val pendingClipboardSends = ConcurrentHashMap<String, PendingClipSend>()
    private val autoClipboardTracker = AutoClipboardTracker()
    private val pendingFileAccepts = ConcurrentHashMap<String, CompletableDeferred<Boolean>>()
    private val pendingFileCompletions = ConcurrentHashMap<String, CompletableDeferred<Boolean>>()
    private val mutableFileTransferStatus = MutableStateFlow<String?>(null)
    val fileTransferStatus: StateFlow<String?> = mutableFileTransferStatus.asStateFlow()
    private val mutableFileTransferActive = MutableStateFlow(false)
    val fileTransferActive: StateFlow<Boolean> = mutableFileTransferActive.asStateFlow()
    private val mutableFileTransfers = MutableStateFlow<Map<String, FileTransferState>>(emptyMap())
    val fileTransfers: StateFlow<Map<String, FileTransferState>> = mutableFileTransfers.asStateFlow()
    private val mutablePhoneRinging = MutableStateFlow(false)
    val phoneRinging: StateFlow<Boolean> = mutablePhoneRinging.asStateFlow()
    @Volatile private var phoneRingingFrom: String? = null

    /** The device that makes this phone ring, for the notification. */
    val phoneRingingName: String? get() = phoneRingingFrom?.let(::knownName)

    /** The device that rings this phone, while [phoneRinging]. */
    val phoneRingingDeviceId: String? get() = phoneRingingFrom
    private val mutableMacRinging = MutableStateFlow(false)

    /** Any connected device is ringing. Per device: [connections]. */
    val macRinging: StateFlow<Boolean> = mutableMacRinging.asStateFlow()
    private val mutableRemoteBattery = MutableStateFlow<RemoteBatteryStatus?>(null)

    /** The selected device's battery. Per device: [connections]. */
    val remoteBattery: StateFlow<RemoteBatteryStatus?> = mutableRemoteBattery.asStateFlow()
    private val mutablePingStatus = MutableStateFlow<String?>(null)
    val pingStatus: StateFlow<String?> = mutablePingStatus.asStateFlow()
    @Volatile private var pendingPing: Pair<String, String>? = null
    private val mutableRemoteFeatures = MutableStateFlow(defaultFeatureState())

    /** The selected device's features. Per device: [connections]. */
    val remoteFeatures: StateFlow<Map<BridgeyFeature, Boolean>> = mutableRemoteFeatures.asStateFlow()
    private val incomingFiles = ConcurrentHashMap<String, IncomingFileTransfer>()
    private val cancelledTransferIds = ConcurrentHashMap.newKeySet<String>()
    /** Wi-Fi and wake locks while transfers or a speed test run (TransferPower.kt). */
    private val transferPower = TransferPowerLock(appContext, scope)

    /** Settings > Developer and experimental > Transfer speed (hidden until the version is tapped five times) (SpeedTest.kt). */
    internal val speedTest = SpeedTest(
        scope, transferPower,
        linkFor = { id -> registry.session(id)?.takeIf { it.pairingKey != null && it.fastTransfers }?.let { SessionSpeedLink(it) } },
        nameOf = { id -> registry.session(id)?.peerName ?: trust.trustedDevices.value.firstOrNull { it.id == id }?.name ?: "Mac" },
        allowIncoming = { id -> registry.session(id)?.let { featureEnabled(BridgeyFeature.FILES, it) } == true },
    )

    private val outgoingFileJobs = ConcurrentHashMap<String, Job>()
    /** Single files this phone offered and the other end may have accepted: they end even if the sender goes quiet. */
    private val offeredFiles = ConcurrentHashMap.newKeySet<String>()
    private var stallSweep: Job? = null
    /** Windows of single files this phone sends to fast peers (FastTransfer.kt), by transfer ID. */
    private val outgoingPacers = ConcurrentHashMap<String, TransferPacer>()
    private val outgoingFileSources = ConcurrentHashMap<String, Uri>()

    /** Which device each file transfer belongs to. */
    private val transferDevices = ConcurrentHashMap<String, String>()

    /** One sequential send queue per device: a device gets one file at a time. */
    private val fileSendQueues = ConcurrentHashMap<String, FileSendQueue<Uri>>()

    /**
     * files_resume_draft1 (FileResume.kt): the partials this phone keeps for a later attempt, their records in a
     * private file (never SharedPreferences). [resumeLock] guards the store; take it after `incomingFiles`, never before.
     */
    private val resumeLock = Any()
    private val resumeFile = ResumeRecordFile(java.io.File(appContext.noBackupFilesDir, "file-resume.json"))
    private val resumeStore: ResumeStore by lazy { ResumeStore.decode(resumeFile.read(), ::isPartialUri) }
    @Volatile private var partialsSwept = false
    /** Single files this phone offered resumable: what answers files.resume, and how long it still waits. */
    private val outgoingResumes = ConcurrentHashMap<String, OutgoingResume>()
    /** Single files to a device that a disconnect interrupted: sent again when it reconnects, if the setting is on. */
    private val interruptedFiles = ConcurrentHashMap<String, InterruptedFile>()
    /** Files and folders cancelled here while their device was away: it hears when it is back. */
    private val lateCancels = LateCancels(java.io.File(appContext.noBackupFilesDir, LateCancels.FILE_NAME))
    /** Files whose every byte went, until the other end answers: from here they may have arrived. */
    private val confirmingFiles = ConcurrentHashMap.newKeySet<String>()
    /** Devices whose latest map showed files_resume_draft1 on a protocol 2 session. */
    private val resumePeers = ConcurrentHashMap.newKeySet<String>()

    /** Send when it reconnects: files for a computer that is away. */
    internal val waitingFiles = dev.bridgey.android.sharing.WaitingFiles(appContext, scope, mutableFileTransfers, object : dev.bridgey.android.sharing.WaitingFiles.Host {
        override fun ready(deviceId: String) =
            registry.session(deviceId) != null && !isAgent(deviceId) && isFeatureAvailable(BridgeyFeature.FILES, deviceId)
        override fun start(deviceId: String, files: List<Pair<String, Uri>>) = startWaitingFiles(deviceId, files)
        override fun sends(uri: Uri) = outgoingFileSources.containsValue(uri)
        override fun releaseRead(uri: Uri) { scope.launch(Dispatchers.Main) { releaseCompletedFolderRead(uri.toString()) } }
        override fun ownersChanged() = outgoingOwnershipChanged()
    })
    /** Tests only: the answer window, the files.resume.wait interval, and a hold before each re-read. */
    internal var resumeAnswerWindowMillis = FileResume.ANSWER_WINDOW_MILLIS
    internal var resumeWaitEveryMillis = FileResume.WAIT_EVERY_MILLIS
    internal var resumeRereadHoldMillis = 0L
    val deviceId: String get() = localDeviceId
    private var server: ServerSocket? = null
    private var acceptJob: Job? = null
    private var findRingtone: Ringtone? = null
    /** Kept on disk, so the night's drops and retries are still in a report exported next morning. */
    private val diagnostics = BridgeyDiagnostics(limit = 1_000, file = java.io.File(appContext.noBackupFilesDir, "diagnostics.json"))

    /** A ping plays a sound and a link request posts a notification: one per Mac every 2 s, extras dropped. */
    private val pingAlerts = DeviceRateLimit(ALERT_INTERVAL_MILLIS)
    private val codeLinkRequests = DeviceRateLimit(ALERT_INTERVAL_MILLIS)
    private val remoteCallRequest = RemoteCallRequest(appContext)
    private var lastRemoteCallRequestAt = 0L
    private val clipboardCache = ClipboardCache(java.io.File(appContext.noBackupFilesDir, CLIPBOARD_CACHE_DIRECTORY))

    /** Clips from the Macs: offers, the cache and the content provider's backend. */
    internal val clipboardInbox = ClipboardInbox(
        clipboardCache, AndroidClipWriter(appContext), eagerLimit = { settings.state.value.clipboardEagerLimit },
    )
    private val clipSources = ContentClipSourceOpener(appContext.contentResolver)
    private val clipboardOutbox = ClipboardOutbox(scope, clipSources)

    /** The Clipboard history screen: text and images moved to or from this phone. Never synced, logged or in diagnostics. */
    val clipHistory = ClipHistoryStore(
        java.io.File(appContext.noBackupFilesDir, ClipHistoryStore.DIRECTORY),
        java.io.File(appContext.cacheDir, ClipHistoryStore.EXPORTS),
        appContext.getSharedPreferences("bridgey.ui", Context.MODE_PRIVATE),
    )
    private val clipSends = ClipHistorySends(clipHistory, { appContext.getString(R.string.stream_list_and) }) { work -> scope.launch { work() } }
    private val mutableRemoteClipboardFiles = MutableStateFlow(false)

    /** The selected device takes clipboard offers (it advertised clipboard_files_draft1). */
    val remoteClipboardFiles: StateFlow<Boolean> = mutableRemoteClipboardFiles.asStateFlow()

    /** Set by the application: a file (transfer ID, name, device ID, device name) was refused because this phone is full. */
    @Volatile var fileRefusedForSpace: (String, String, String, String) -> Unit = { _, _, _, _ -> }

    /** Activity stream hook. Never logged or added to diagnostics. */
    @Volatile
    var activityListener: ((PeerEvent) -> Unit)? = null

    /** Places on this phone (granted folders plus Download/Bridgey). */
    val placesStore = dev.bridgey.android.folders.PlacesStore(appContext)
    private var folderDraftRecoveryComplete = false
    private val deferredFolderGrantReleases = linkedSetOf<String>()
    private var attachDraftStoreValue: dev.bridgey.android.ui.attach.AttachDraftStore? = null
    private var attachDraftObserver: android.content.SharedPreferences.OnSharedPreferenceChangeListener? = null
    private var attachDraftOwnershipJob: Job? = null

    /** A single application owner; Activity ViewModels observe this store rather than owning leases. */
    internal val attachDraftStore: dev.bridgey.android.ui.attach.AttachDraftStore
        get() {
            check(Looper.myLooper() == Looper.getMainLooper()) { "Share draft ownership must change on Main" }
            attachDraftStoreValue?.let { return it }
            val model = dev.bridgey.android.ui.attach.AttachDraftOwner.createStore(appContext, this, !folderDraftRecoveryComplete)
            attachDraftStoreValue = model
            val preferences = appContext.getSharedPreferences(dev.bridgey.android.ui.attach.AttachDraftOwner.PREFERENCES, Context.MODE_PRIVATE)
            val observer = android.content.SharedPreferences.OnSharedPreferenceChangeListener { _, key ->
                if (key == null || key == dev.bridgey.android.ui.attach.AttachDraftOwner.KEY) {
                    scope.launch(Dispatchers.Main.immediate) { attachDraftStoreValue?.reload() }
                }
            }
            attachDraftObserver = observer
            preferences.registerOnSharedPreferenceChangeListener(observer)
            observeAttachDraftOwnership()
            if (folderDraftRecoveryComplete) model.reconcileFolderOwners(model.value.folderLeases.values.flatten().filter { folderSender.owns(it) }.toSet())
            return model
        }

    private fun observeAttachDraftOwnership() {
        if (attachDraftOwnershipJob != null) return
        attachDraftOwnershipJob = scope.launch(Dispatchers.Main) {
            val transferOwners = mutableFileTransfers.map { rows -> rows.keys.toSet() to rows.values
                .filter { !it.active && !it.retryable && it.outcome != null }.map { it.id }.toSet() }
            val placeOwners = placesStore.places.map { places -> places.map { it.treeUri }.toSet() }
            kotlinx.coroutines.flow.combine(transferOwners, placeOwners, placesStore.defaultTree) { transfers, places, default ->
                Triple(transfers, places, default)
            }.distinctUntilChanged().collect { reconcileAttachDraftOwnership() }
        }
    }

    private fun reconcileAttachDraftOwnership() {
        check(Looper.myLooper() == Looper.getMainLooper())
        val prefs = appContext.getSharedPreferences(dev.bridgey.android.ui.attach.AttachDraftOwner.PREFERENCES, Context.MODE_PRIVATE)
        if (attachDraftStoreValue == null && !prefs.contains(dev.bridgey.android.ui.attach.AttachDraftOwner.KEY)) return
        val model = attachDraftStore
        model.transferStates(mutableFileTransfers.value.values.filter { !it.active && !it.retryable && it.outcome != null }.map { it.id }.toSet())
        model.reconcileFileOwners(outgoingFileSources.keys.toSet())
        if (folderDraftRecoveryComplete) model.reconcileFolderOwners(model.value.folderLeases.values.flatten().filter { folderSender.owns(it) }.toSet())
    }

    private fun outgoingOwnershipChanged() { scope.launch(Dispatchers.Main.immediate) { reconcileAttachDraftOwnership() } }

    val placeDirectory = dev.bridgey.android.folders.AndroidPlaceDirectory(appContext.contentResolver, placesStore)
    private val folderJournals = dev.bridgey.android.folders.FolderJournals(java.io.File(appContext.noBackupFilesDir, FOLDER_JOURNAL_DIRECTORY))
    private val folderTimers = java.util.concurrent.Executors.newSingleThreadScheduledExecutor { runnable ->
        Thread(runnable, "bridgey-folder-timers").apply { isDaemon = true }
    }

    /** Folders sent to this phone (draft folders protocol): sessions, places serving and the phone's questions. */
    internal val folders = dev.bridgey.android.folders.FolderReceiver(
        places = placeDirectory,
        settings = { settings.state.value.folderReceiveSettings.copy(allowBrowse = browseAllowedHere()) },
        journals = folderJournals,
        listener = FolderEvents(),
        newWorker = { id -> dev.bridgey.android.folders.ThreadFolderWorker("bridgey-folder-${id.take(8)}") },
        scheduler = dev.bridgey.android.folders.ExecutorFolderScheduler(folderTimers),
        runPlaces = { task -> scope.launch { task() } },
        log = { BridgeyLogging.i(LogCategory.FILES, it) },
        storeFor = ::journalStore,
    )

    /** Files 2.0: folders sent from this phone (phone to Mac, and downloads the Mac asked for). */
    private val folderSendJournals = dev.bridgey.android.folders.FolderSendJournals(java.io.File(appContext.noBackupFilesDir, FOLDER_SEND_JOURNAL_DIRECTORY))
    internal val folderSender = dev.bridgey.android.folders.FolderSender(
        journals = folderSendJournals,
        listener = FolderSendEvents(),
        linkFor = { id -> registry.session(id)?.takeIf { sendsFoldersTo(id) && it.pairingKey != null }?.let(::FolderSendSessionLink) },
        newWorker = { id -> dev.bridgey.android.folders.ThreadFolderWorker("bridgey-folder-send-${id.take(8)}") },
        scheduler = dev.bridgey.android.folders.ExecutorFolderScheduler(folderTimers),
        prepare = { task -> scope.launch { task() } },
        openUri = { uri -> appContext.contentResolver.openInputStream(Uri.parse(uri)) ?: throw java.io.IOException("open failed") },
        log = { BridgeyLogging.i(LogCategory.FILES, it) },
        stateOf = ::sourceState,
    )

    /** Files 2.0: browse servers, one per device session; thumbnails and previews on a small pool. */
    private val browseServers = ConcurrentHashMap<String, dev.bridgey.android.browse.BrowseServer>()
    private val thumbnailPool = java.util.concurrent.Executors.newFixedThreadPool(3) { runnable ->
        Thread(runnable, "bridgey-thumbnails").apply {
            isDaemon = true
            priority = Thread.NORM_PRIORITY - 1
        }
    }
    private val mediaCoordinators = java.util.concurrent.Executors.newCachedThreadPool { runnable ->
        Thread(runnable, "bridgey-media-lane").apply { isDaemon = true }
    }
    private val thumbnailMaker: dev.bridgey.android.browse.ThumbnailMaker =
        dev.bridgey.android.browse.AndroidThumbnails(appContext.contentResolver, appContext)

    /** Questions this phone asks its user about folders (Save to…, conflicts), oldest first. */
    val folderQuestions: StateFlow<List<dev.bridgey.android.folders.FolderQuestion>> = folders.questions

    /** Remote input (draft): decrypted input.* messages from a device, for the remote input controller. */
    @Volatile
    var remoteInputListener: ((deviceId: String, kind: String, payload: ByteArray) -> Unit)? = null

    init {
        settings.guestOpen = { id -> trust.guestPhase(id)?.let { it == GuestPhase.OPEN } }
        // Guests whose time ran out while Bridgey was off: their record and key went as trust loaded, the rest goes now.
        trust.endedAtStart.forEach { id ->
            reconnect.forget(id)
            health.forget(id)
        }
        reconnect.isTrusted = { reconnecting && it in trust.dialled() && !held.isHeld(it) }
        reconnect.isConnected = { registry.session(it) != null }
        reconnect.networks = { localNetworks() }
        reconnect.dial = ::dialTrusted
        reconnect.onEvent = ::recordReconnect
        reconnect.onChange = ::publishReconnectStates
        lanUpgrade.connectedIds = { registry.connectedIds() }
        lanUpgrade.check = ::lanUpgradeCheck
        lanUpgrade.candidates = ::lanUpgradeCandidatesFor
        lanUpgrade.network = { localNetworks().map { "${it.address}/${it.prefixLength}" }.sorted().joinToString(",") }
        lanUpgrade.dial = ::dialLanUpgrade
        lanUpgrade.onEvent = ::recordLanUpgrade
        clipboardInbox.listener = ::onClipboardInboxEvent
        clipboardInbox.onItem = { received, item ->
            clipHistory.keepReceived(received, item) { item.inline ?: clipboardCache.dataFile(received.offer.offerId, item.index).readBytes() }
        }
        // Wi-Fi out of power saving while any transfer runs (TransferPower.kt).
        scope.launch {
            var active = false
            mutableFileTransfers.collect { transfers ->
                val now = transfers.values.any { it.active && !it.queued }
                if (now != active) {
                    active = now
                    if (now) transferPower.acquire("transfers") else transferPower.release("transfers")
                    // LAN first: an upgrade held back by a transfer can go now.
                    if (!now) lanUpgrade.poke("transfer_finished")
                }
            }
        }
        scope.launch {
            var running = false
            speedTest.state.collect { state ->
                if (running && !state.running) lanUpgrade.poke("transfer_finished")
                running = state.running
            }
        }
        clipboardInbox.linkFor = { id -> registry.session(id)?.takeIf { it.pairingKey != null }?.let(::SessionClipLink) }
        scope.launch {
            runCatching {
                clipboardCache.removePartials()
                clipboardCache.evict()
            }
        }
        // The process can live for weeks: clips past 7 days go without waiting for a restart.
        scope.launch {
            while (isActive) {
                delay(CLIP_HISTORY_PRUNE_MILLIS)
                clipHistory.prune()
            }
        }
        // What waited 24 hours to go on ends, also in a process that lives for weeks.
        scope.launch {
            while (isActive) {
                delay(RESUME_EXPIRY_CHECK_MILLIS)
                runCatching { folders.expire() }
                runCatching { folderSender.expire() }
            }
        }
        // Folder journals (6.6): drop the stale ones, delete part files that cannot go on, finish interrupted replaces.
        scope.launch {
            runCatching {
                folderJournals.recover(::journalStore).forEach { record -> record.header.oneOffTree?.let(placesStore::releaseOneOff) }
                folders.showWaiting { id -> trust.trustedDevices.value.firstOrNull { it.id == id }?.name }
            }
            // Folders this phone was sending come back as interrupted rows and resume when their Mac connects.
            if (runCatching { folderSender.loadJournals() }.isSuccess) {
                scope.launch(Dispatchers.Main) {
                    folderDraftRecoveryComplete = true
                    // Reconcile only after real recoverable journals have been loaded. A PREPARING
                    // ID from a previous process is not proof of durable ownership.
                    reconcileAttachDraftOwnership()
                    val deferred = deferredFolderGrantReleases.toList()
                    deferredFolderGrantReleases.clear()
                    deferred.forEach(::releaseCompletedFolderRead)
                }
            }
        }
        settingsSync.transport = object : dev.bridgey.android.sync.SettingsSyncController.Transport {
            override fun send(deviceId: String, kind: String, payload: JSONObject, messageId: String) = sendSettingsMessage(deviceId, kind, payload, messageId)
            override fun peerName(deviceId: String): String? = registry.session(deviceId)?.peerName ?: trust.trustedDevices.value.firstOrNull { it.id == deviceId }?.name
            // Never a guest or a restricted device.
            override fun connected(): Collection<String> = registry.connectedIds().filterNot { isAgent(it) || isGuest(it) }
            override fun relaysWith(deviceId: String): Boolean = !isAgent(deviceId) && !isGuest(deviceId) && !pairedByInvite(deviceId)
            override fun remoteOn(deviceId: String): Boolean = registry.state(deviceId)?.remoteSettingsSync == true
        }
        settingsSync.onSwitchesChanged = {
            scope.launch(settingsLane) { registry.connectedIds().forEach { id -> registry.session(id)?.let(::sendFeatureState) } }
        }
        settingsSync.diagnostics = { event, outcome, deviceId -> diagnostics.record("settings_sync", event, outcome ?: "ok", device = deviceId) }
        scope.launch {
            settings.state.collect {
                // Notification routing preferences change suggestions without new presence samples.
                presenceChanged()
                if (!clipboardOffersEnabledLocally()) clipboardOutbox.supersede(currentClipLink())
                if (!featureEnabled(BridgeyFeature.CLIPBOARD)) mutableClipboardStatus.value = null
                registry.connectedIds().forEach { id ->
                    if (!settings.isEnabled(BridgeyFeature.BATTERY, id)) registry.update(id) { it.copy(battery = null) }
                }
                if (!featureEnabled(BridgeyFeature.PING)) clearPingStatus()
                publish()
                quickActions.policyChanged()
                // Mac actions turned off here for a Mac: its list goes, so controls stop offering it.
                trust.trustedDeviceIds.value.filter { !settings.isEnabled(BridgeyFeature.MAC_ACTIONS, it) }.forEach(macActions::revoked)
                registry.connectedIds().forEach { id -> registry.session(id)?.let(::sendFeatureState) }
                focusSettingsChanged(it.focusShare, it.focusFollow)
                registry.connectedIds().filter { id -> !isFeatureAvailable(BridgeyFeature.CAMERA, id) }.forEach(::endCameraRequest)
                registry.connectedIds().forEach(::screenPolicyChanged)
                registry.connectedIds().forEach { id -> displayListener?.policy(id) }
                phoneControlPolicy()
                smsAvailabilityChanged()
                dialerAvailabilityChanged()
                phonebookAvailabilityChanged()
                // Files turned on while the computer is connected: what waits for it can go.
                registry.connectedIds().forEach { id -> scope.launch { waitingFiles.deviceReady(id) } }
                scope.launch(Dispatchers.Main.immediate) { callQuietPolicyChanged(); phoneMedia.peersChanged() }
            }
        }
    }

    fun start() {
        observeAttachDraftOwnership()
        waitingFiles.start()
        if (!partialsSwept) {
            partialsSwept = true
            scope.launch(Dispatchers.IO) { runCatching { sweepPartials() } }
        }
        callQuietRunning = true
        scope.launch(Dispatchers.Main.immediate) { callQuietPolicyChanged() }
        if (acceptJob != null) return
        startGuestTicker()
        diagnostics.record("transport", "listener_started")
        startReconnecting()
        // Agent grants and questions whose time ran out while Bridgey was off end now (and their timers start).
        if (trust.trustedDevices.value.any { it.isAgent }) scope.launch { agents.checkExpiry() }
        acceptJob = scope.launch {
            runCatching {
                ServerSocket(port).also { server = it }.use { listener ->
                    while (!listener.isClosed) {
                        val socket = listener.accept()
                        // Each connection reads on its own coroutine: a pairing in progress and any
                        // number of trusted reconnects run side by side.
                        scope.launch { handle(socket, initiatedLocally = false, peerHint = null) }
                    }
                }
            }.onFailure { if (server?.isClosed == false) failPairing(null, PairingFailure.COULD_NOT_CONNECT, localDeviceName) }
        }
    }

    /**
     * A pairing (or reconnect) the user started. Never disturbs other connected devices. With [deviceId] of a trusted
     * device this is a reconnect (no code); if that device no longer trusts this phone, it becomes a pairing with a code.
     */
    fun pair(host: String, port: Int, peerName: String, deviceId: String? = null, addresses: List<String> = emptyList()) =
        startPairing(PairingTarget(peerName, host, port, deviceId, addresses = addresses), waiting = false)

    /** Dials [target] for the user's pairing; [waiting]: a retry while the other end has not allowed pairing yet. */
    private fun startPairing(target: PairingTarget, waiting: Boolean) {
        val host = target.host ?: return
        diagnostics.record("pairing", if (waiting) "allow_retry" else "connection_started")
        BridgeyLogging.i(LogCategory.CONNECTION, "PAIRING ${if (waiting) "retry" else "started"} peer=${target.peerName}")
        val (previous, generation) = pairingSlot.locked {
            val old = pairingSession
            pairingSession = null
            lastTarget = target
            if (!waiting) {
                allowWaitStartedAt = null
                allowRetryJob?.cancel()
                parkedPairing = null
                // Crossed pairing only ever applies to a committed pairing (a first pairing, or one with a code
                // again), never to the user's reconnect to a trusted device.
                val committed = target.forceCommit || target.deviceId?.let { trust.savedKey(it) == null } == true
                crossedTarget = target.deviceId?.takeIf { committed }?.let { CrossedPairingTarget(it, listOf(host) + target.addresses) }
                mutablePairingFlow.value = PairingState.Connecting(target.peerName)
            }
            old to ++pairingGeneration
        }
        previous?.let { sendCancel(it, PairingCancelReason.CANCELLED) }
        publish()
        scope.launch {
            runCatching { Socket().apply { connect(InetSocketAddress(host, target.port), CONNECT_TIMEOUT_MILLIS) } }
                .onSuccess { socket ->
                    handle(socket, initiatedLocally = true, peerHint = target.peerName, manual = true, target = target, generation = generation)
                }
                .onFailure {
                    if (generation != pairingGeneration) return@onFailure
                    if (allowWaitStartedAt != null) scheduleAllowRetry(target) else failPairing(null, PairingFailure.COULD_NOT_CONNECT, target.peerName)
                }
        }
    }

    /**
     * The user's own committed pairing with [crossedTarget], until that device answers: the dial is in flight or it waits
     * for Allow pairing there. False for a pairing the other device started, or a target without an ID. Under [pairingSlot].
     */
    private fun ownPairingPendingLocked(): Boolean {
        val target = crossedTarget ?: return false
        if (!lastTarget?.deviceId.equals(target.deviceId, ignoreCase = true)) return false
        if (allowWaitStartedAt != null) return true
        val own = pairingSession ?: return false
        return own.initiatedLocally && !own.closed && own.target != null && own.committed &&
            PairingRules.beforeAnswer(own.answered, own.pairingKey != null, own.prompted)
    }

    /**
     * What crossed pairing makes of a committed offer from [remoteDeviceId] at [sourceAddress], with the state it was
     * judged in: [generation] and [target] are checked again before the own pairing is set aside ([yieldOwnPairing]).
     */
    private class CrossedCheck(val crossed: CrossedPairing, val yields: Boolean, val generation: Int, val target: CrossedPairingTarget?)

    private fun crossedCheck(remoteDeviceId: String, sourceAddress: String?, committedOffer: Boolean, tunnel: Boolean): CrossedCheck =
        pairingSlot.locked {
            val target = crossedTarget
            val pending = !tunnel && ownPairingPendingLocked()
            val crossed = PairingRules.crossedPairing(localDeviceId, remoteDeviceId, sourceAddress, target, pending, committedOffer)
            if (crossed == CrossedPairing.KEEP_OWN) target?.keepOwnDial()
            // Answering the tapped device's offer (crossed, or after Allow pairing here) sets the own pairing aside
            // instead of refusing that offer as busy.
            val yields = pending && committedOffer && target?.admits(remoteDeviceId, sourceAddress) == true
            CrossedCheck(crossed, yields, pairingGeneration, target)
        }

    /**
     * Crossed pairing, the other device's dial won: this phone's own dial or wait for Allow pairing is parked, and the
     * offer being answered becomes the user's pairing, so its code shows here. If that offer ends before its code shows,
     * the parked pairing resumes ([resumeParkedPairing]). The check and the yield are one locked step: false (refuse
     * the offer with `not_armed`) when the user started or cancelled a pairing since [check].
     */
    private fun yieldOwnPairing(current: Session, check: CrossedCheck): Boolean {
        val own = pairingSlot.locked {
            if (check.generation != pairingGeneration || crossedTarget !== check.target || !ownPairingPendingLocked()) {
                return@locked null
            }
            val old = pairingSession?.takeIf { it !== current }
            parkedPairing = lastTarget?.let { ParkedPairing(it, allowWaitStartedAt, current) }
            allowWaitStartedAt = null
            allowRetryJob?.cancel()
            pairingGeneration++
            pairingSession = current
            mutablePairingFlow.value = PairingState.Connecting(current.peerName)
            mutablePairingRequest.value?.takeIf { it.deviceId.equals(current.remoteDeviceId, ignoreCase = true) }?.let { mutablePairingRequest.value = null }
            listOfNotNull(old)
        } ?: return false
        own.forEach {
            it.dropReason = "pairing_crossed"
            it.close()
        }
        publish()
        return true
    }

    /**
     * The crossed offer ended before its code showed: the user's own pairing goes on where it was (dialling again, and
     * still inside the two minutes of a wait for Allow pairing). False when nothing was parked for [current].
     */
    private fun resumeParkedPairing(current: Session): Boolean {
        val parked = pairingSlot.locked {
            val parked = parkedPairing?.takeIf { it.session === current && pairingSession === current && !current.prompted }
                ?: return@locked null
            parkedPairing = null
            pairingSession = null
            lastTarget = parked.target
            allowWaitStartedAt = parked.allowStartedAt
            mutablePairingFlow.value = if (parked.allowStartedAt != null) PairingState.WaitingForAllow(parked.target.peerName)
            else PairingState.Connecting(parked.target.peerName)
            parked
        } ?: return false
        BridgeyLogging.i(LogCategory.CONNECTION, "PAIRING crossed pairing ended before its code: own pairing resumes")
        diagnostics.record("pairing", "crossed", "resumed", device = parked.target.deviceId)
        publish()
        // `waiting`: the crossed target, its addresses and its fall-back stay as they were.
        startPairing(parked.target, waiting = true)
        return true
    }

    /** The other end answered `not_armed`: show WaitingForAllow and dial again in 3 s, for up to two minutes. */
    private fun scheduleAllowRetry(target: PairingTarget) {
        val generation = pairingGeneration
        val started = pairingSlot.locked {
            val since = allowWaitStartedAt ?: SystemClock.elapsedRealtime().also { allowWaitStartedAt = it }
            mutablePairingFlow.value = PairingState.WaitingForAllow(target.peerName)
            since
        }
        publish()
        if (SystemClock.elapsedRealtime() - started >= ALLOW_WAIT_MILLIS) {
            allowWaitStartedAt = null
            return failPairing(null, PairingFailure.NOT_ALLOWED, target.peerName)
        }
        allowRetryJob?.cancel()
        allowRetryJob = scope.launch {
            delay(ALLOW_RETRY_MILLIS)
            if (generation == pairingGeneration && allowWaitStartedAt != null) startPairing(target, waiting = true)
        }
    }

    /**
     * Try again after a failure: the dialler dials the same address again; the dialled end finds the device nearby by
     * its ID and dials it. False when there is nothing to dial (the caller shows the nearby list).
     */
    fun retryPairing(): Boolean {
        if (retryInvite()) return true
        val target = lastTarget
        val dial = when {
            target == null -> null
            target.host != null -> target
            else -> lastPeers.firstOrNull { it.deviceIdHint.equals(target.deviceId, ignoreCase = true) }?.let { peer ->
                (peer.addresses.firstOrNull() ?: peer.host)?.let { target.copy(host = it, port = peer.port ?: ReconnectPolicy.LISTENING_PORT, addresses = peer.addresses) }
            }
        }
        if (dial == null) {
            cancel()
            return false
        }
        startPairing(dial.copy(forceCommit = true), waiting = false)
        return true
    }

    /** Allow pairing: answer pairing offers for two minutes (each tap restarts them). */
    fun armPairing() {
        arming.arm()
        mutablePairingRequest.value?.takeIf { !it.oldVersion }?.let { mutablePairingRequest.value = null }
        refreshArming()
    }

    fun disarmPairing() {
        arming.disarm()
        refreshArming()
    }

    /** A pairing screen is on show ([held] true) or went away: it keeps this phone accepting pairings meanwhile. */
    override fun holdPairingArmed(held: Boolean) {
        arming.hold(held)
        refreshArming()
    }

    private fun refreshArming() {
        mutableArmedSeconds.value = arming.remainingSeconds()
        mutablePairingArmed.value = arming.isArmed()
        if (mutableArmedSeconds.value > 0 && armTicker?.isActive != true) {
            armTicker = scope.launch {
                while (true) {
                    delay(1_000)
                    val left = arming.remainingSeconds()
                    mutableArmedSeconds.value = left
                    mutablePairingArmed.value = arming.isArmed()
                    if (left == 0) break
                }
            }
        }
    }

    /** "<name> wants to pair": shown for two minutes, or until Allow pairing, Not now or the pairing starts. */
    private fun publishPairingRequest(request: PairingRequest) {
        mutablePairingRequest.value = request
        pairingRequestExpiry?.cancel()
        pairingRequestExpiry = scope.launch {
            delay(PAIRING_REQUEST_MILLIS)
            mutablePairingRequest.compareAndSet(request, null)
        }
    }

    /** Not now on "<name> wants to pair". */
    fun dismissPairingRequest() {
        mutablePairingRequest.value = null
    }

    // region Reconnect

    /** NSD's current list: the engine remembers trusted devices' addresses and tries new arrivals. */
    fun discoveryChanged(peers: List<DiscoveredPeer>) {
        lastPeers = peers
        reconnect.discoveryChanged(
            peers.mapNotNull { peer ->
                val id = peer.deviceIdHint ?: return@mapNotNull null
                // IP addresses work when mDNS lookups do not; the host only when there is no IP.
                val hosts = peer.addresses.ifEmpty { listOfNotNull(peer.host) }
                LivePeer(id, hosts, peer.port ?: ReconnectPolicy.LISTENING_PORT)
            },
        )
        // LAN first: NSD may now show a device that is connected some other way.
        lanUpgrade.poke("discovery")
    }

    /** Every trusted device that is not connected is tried straight away at its last known addresses. */
    private fun startReconnecting() {
        reconnecting = true
        reconnect.addressBook.retain(trust.dialled())
        val ids = disconnectedTrustedIds()
        ids.forEach { reconnect.disconnected(it, seenNow = false) }
        reconnect.resetAll(ids)
        synchronized(discoveryLock) {
            discoveryWindowStart = if (ids.isEmpty()) null else SystemClock.elapsedRealtime()
            // NSD has only just started; the first periodic restart is five minutes away.
            lastDiscoveryRestart = SystemClock.elapsedRealtime()
        }
        armDiscoveryRestart()
    }

    private fun disconnectedTrustedIds(): List<String> =
        trust.dialled().filter { registry.session(it) == null }.sorted()

    /** Disconnected trusted devices that are not away: the ones periodic discovery restarts are for. */
    private fun recentlyDroppedTrustedIds(): List<String> = disconnectedTrustedIds().filterNot(reconnect::isAway)

    private fun trustedName(id: String): String =
        trust.trustedDevices.value.firstOrNull { it.id == id }?.name
            ?: lastPeers.firstOrNull { it.deviceIdHint == id }?.deviceNameHint
            ?: "Mac"

    /** The engine's dial: a socket to [address]; [handle] reports the outcome back to the engine. */
    private fun dialTrusted(id: String, address: KnownAddress) {
        scope.launch {
            runCatching {
                Socket().apply { connect(InetSocketAddress(address.host, address.port), ReconnectPolicy.CONNECT_TIMEOUT_MILLIS) }
            }.onSuccess { socket ->
                handle(socket, initiatedLocally = true, peerHint = trustedName(id), dialDeviceId = id)
            }.onFailure { error ->
                val reason = socketDropReason(error)
                BridgeyLogging.i(LogCategory.CONNECTION, "RECONNECT dial failed peer=${id.take(8)} reason=$reason")
                diagnostics.record("reconnect", "dial_failed", reason, device = id)
                reconnect.dialEnded(id)
            }
        }
    }

    // LAN first (LanFirst.kt)

    /** A transfer, folder, clipboard transfer or speed test runs with [deviceId]: no session switch now. */
    internal fun hasActiveTransfer(deviceId: String): Boolean = transferActivity.hasActiveTransfer(deviceId)

    /** Whether the upgrade loop has anything to do for [id]: a peer with LAN first, connected some other way. */
    private fun lanUpgradeCheck(id: String): LanUpgradeCheck {
        if (!reconnecting || held.isHeld(id) || trust.identityKey(id) == null) return LanUpgradeCheck.NOT_NEEDED
        val session = registry.session(id) ?: return LanUpgradeCheck.NOT_NEEDED
        if (session.tier == SessionTier.LAN || registry.state(id)?.remoteLanFirst != true) return LanUpgradeCheck.NOT_NEEDED
        return if (hasActiveTransfer(id)) LanUpgradeCheck.TRANSFER else LanUpgradeCheck.READY
    }

    /** Where [id] may be on this network now: NSD's addresses, then the LAN addresses it reported. */
    private fun lanUpgradeCandidatesFor(id: String): List<LanCandidate> {
        val peer = lastPeers.firstOrNull { it.deviceIdHint == id }
        return lanUpgradeCandidates(
            nsdHosts = peer?.let { it.addresses.ifEmpty { listOfNotNull(it.host) } }.orEmpty(),
            nsdPort = peer?.port,
            learned = connectStore.addresses(id, System.currentTimeMillis()),
            networks = localNetworks(),
        )
    }

    /** The upgrade loop's dial: a reconnect dial (same handshake and checks, no prompt) whose outcome goes back to it. */
    private fun dialLanUpgrade(id: String, address: LanCandidate) {
        scope.launch {
            runCatching {
                Socket().apply { connect(InetSocketAddress(address.host, address.port), ReconnectPolicy.CONNECT_TIMEOUT_MILLIS) }
            }.onSuccess { socket ->
                handle(socket, initiatedLocally = true, peerHint = trustedName(id), dialDeviceId = id, upgradeDial = true)
            }.onFailure { error ->
                lanUpgrade.dialEnded(id, upgraded = false, reason = socketDropReason(error))
            }
        }
    }

    private fun recordLanUpgrade(event: LanUpgradeEvent) {
        val device = event.deviceId
        when (event) {
            is LanUpgradeEvent.Dial -> {
                val tag = addressTag(event.address.host)
                BridgeyLogging.i(LogCategory.CONNECTION, "LAN_UPGRADE dial peer=${device.take(8)} attempt=${event.attempt} reason=${event.reason} from=${event.address.origin} address=$tag")
                diagnostics.record("transport", "lan_upgrade", "dial", device = device, detail = "n${event.attempt}_${event.reason}_${event.address.origin}_$tag")
            }
            is LanUpgradeEvent.Won -> {
                BridgeyLogging.i(LogCategory.CONNECTION, "LAN_UPGRADE won peer=${device.take(8)} by=${event.detail}")
                diagnostics.record("transport", "lan_upgrade", "won", device = device, detail = "${event.detail}_${event.address.origin}")
            }
            is LanUpgradeEvent.Failed -> {
                BridgeyLogging.i(LogCategory.CONNECTION, "LAN_UPGRADE failed peer=${device.take(8)} reason=${event.reason} failures=${event.failures}")
                diagnostics.record("transport", "lan_upgrade", "failed", device = device, detail = "${event.reason}_f${event.failures}")
            }
            is LanUpgradeEvent.SkippedTransfer -> {
                BridgeyLogging.i(LogCategory.CONNECTION, "LAN_UPGRADE waiting for a transfer peer=${device.take(8)}")
                diagnostics.record("transport", "lan_upgrade", "skipped_transfer", device = device)
            }
        }
    }

    private fun recordReconnect(event: ReconnectEvent) {
        when (event) {
            is ReconnectEvent.Dial -> {
                val tag = addressTag(event.address.host)
                BridgeyLogging.i(LogCategory.CONNECTION, "RECONNECT dial peer=${event.deviceId.take(8)} attempt=${event.attempt} reason=${event.reason} source=${event.address.source.key} address=$tag")
                diagnostics.record("reconnect", "dial", event.reason, device = event.deviceId, detail = "n${event.attempt}_${event.address.source.key}_$tag")
                health.dialAttempt(event.deviceId, System.currentTimeMillis())
            }
            is ReconnectEvent.NoAddress -> {
                BridgeyLogging.i(LogCategory.CONNECTION, "RECONNECT no dialable address peer=${event.deviceId.take(8)} attempt=${event.attempt} reason=${event.reason}")
                diagnostics.record("reconnect", "no_address", event.reason, device = event.deviceId, detail = "n${event.attempt}")
            }
            is ReconnectEvent.FoundByDiscovery -> {
                BridgeyLogging.i(LogCategory.CONNECTION, "RECONNECT discovery found peer=${event.deviceId.take(8)} addresses=${event.addresses}")
                diagnostics.record("discovery", "found_trusted", device = event.deviceId, detail = "${event.addresses}_addresses")
            }
        }
    }

    /** NSD trouble (publish or browse failed) or a restart, for diagnostics. */
    fun discoveryEvent(event: String, detail: String) {
        diagnostics.record("discovery", event, detail)
    }

    /** "Retry now" on a disconnected device: every known address at once. */
    fun retryNow(deviceId: String) {
        BridgeyLogging.i(LogCategory.CONNECTION, "RECONNECT retry now peer=${deviceId.take(8)}")
        held.release(deviceId)
        reconnect.dialEverywhere(deviceId, "retry_now")
        syncConnectPeers()
        connect?.takeIf { it.running }?.connectNow(deviceId)
    }

    private fun publishReconnectStates() {
        val states = trust.trustedDeviceIds.value.mapNotNull { id ->
            val display = if (held.isHeld(id) && registry.session(id) == null) {
                ReconnectDisplay(reconnect.addressBook.lastConnected(id), struggling = false, disconnectedByUser = true)
            } else {
                reconnect.display(id)
            }
            display?.let { id to it }
        }.toMap()
        if (mutableReconnectStates.value != states) mutableReconnectStates.value = states
    }

    /** A network, Doze or screen event from the application: recovery runs once the burst settles. */
    fun linkEvent(reason: String) {
        BridgeyLogging.i(LogCategory.CONNECTION, "RECONNECT link event $reason")
        diagnostics.record("link", reason, detail = PowerFacts.summary(appContext))
        linkDebouncer.note(reason)
        val core = connect
        // The default network appeared, went or switched (Wi-Fi to mobile data): routes and the presence
        // connection start over. Address churn on the same network (IPv6 privacy rotation) does not.
        if (core != null && core.running && reason in CONNECT_NETWORK_EVENTS) {
            core.networkChanged(reason)
            probeSessions(reason)
        }
    }

    /** A power change worth seeing next to a drop in diagnostics (screen off, Doze entered). */
    fun observe(event: String) {
        diagnostics.record("power", event, detail = PowerFacts.summary(appContext))
    }

    /** The network changed, the phone left Doze or the screen came on: look again and try every dropped device now. */
    private fun linkChanged(reasons: List<String>) {
        if (!reconnecting) return
        val reason = reasons.joinToString("+")
        val ids = disconnectedTrustedIds()
        // A new network needs this phone announced on it; screen on and Doze exit matter only
        // while a device is away (they happen dozens of times a day).
        val networkChanged = reasons.any { it != "screen_on" && it != "doze_exit" }
        // LAN first: a new network may put a connected device on the same LAN (failure counts start over there).
        if (networkChanged) lanUpgrade.poke("network")
        if (ids.isEmpty() && !networkChanged) return
        BridgeyLogging.i(LogCategory.CONNECTION, "RECONNECT recovering after $reason disconnected=${ids.size}")
        val sinceRestart = SystemClock.elapsedRealtime() - synchronized(discoveryLock) { lastDiscoveryRestart }
        if (sinceRestart >= ReconnectPolicy.EVENT_RESTART_SPACING_MILLIS) restartDiscoveryNow(reason)
        reconnect.resetAll(ids)
        synchronized(discoveryLock) { discoveryWindowStart = if (ids.isEmpty()) null else SystemClock.elapsedRealtime() }
        armDiscoveryRestart()
    }

    private fun restartDiscoveryNow(reason: String) {
        synchronized(discoveryLock) { lastDiscoveryRestart = SystemClock.elapsedRealtime() }
        diagnostics.record("discovery", "restart", reason)
        restartDiscovery(reason)
    }

    /** Every five minutes while a trusted device is away, for the first hour; after a drop the first waits 30 s. */
    private fun armDiscoveryRestart() {
        synchronized(discoveryLock) {
            discoveryRestartTask?.cancel()
            discoveryRestartTask = null
            val start = discoveryWindowStart ?: return
            val now = SystemClock.elapsedRealtime()
            if (!reconnecting || recentlyDroppedTrustedIds().isEmpty() || now - start >= ReconnectPolicy.DISCOVERY_RESTART_WINDOW_MILLIS) return
            val next = maxOf(lastDiscoveryRestart + ReconnectPolicy.DISCOVERY_RESTART_INTERVAL_MILLIS, now + 30_000)
            discoveryRestartTask = reconnectClock.schedule(next - now) {
                val due = synchronized(discoveryLock) {
                    discoveryRestartTask = null
                    val windowStart = discoveryWindowStart
                    reconnecting && windowStart != null && recentlyDroppedTrustedIds().isNotEmpty() &&
                        SystemClock.elapsedRealtime() - windowStart < ReconnectPolicy.DISCOVERY_RESTART_WINDOW_MILLIS
                }
                if (due) {
                    restartDiscoveryNow("periodic")
                    armDiscoveryRestart()
                }
            }
        }
    }

    /**
     * "Look for devices again": restarts NSD, re-announces this phone, resets every backoff and
     * dials every known address of each disconnected trusted device. One run at a time.
     */
    fun lookForDevices() {
        val missing: Map<String, String>
        synchronized(discoveryLock) {
            if (rediscoverRun != null) return
            missing = disconnectedTrustedIds().associateWith(::trustedName)
            val nearbyBefore = lastPeers.mapNotNullTo(HashSet()) { it.deviceIdHint }
            val finish = reconnectClock.schedule(ReconnectPolicy.REDISCOVER_WINDOW_MILLIS) { finishRediscover() }
            rediscoverRun = Triple(missing, nearbyBefore, finish)
            discoveryWindowStart = if (missing.isEmpty()) null else SystemClock.elapsedRealtime()
        }
        mutableRediscover.value = RediscoverState.Running
        BridgeyLogging.i(LogCategory.CONNECTION, "RECONNECT look for devices again disconnected=${missing.size}")
        diagnostics.record("discovery", "manual", detail = "${missing.size}_disconnected")
        restartDiscoveryNow("manual")
        missing.keys.sorted().forEach { reconnect.dialEverywhere(it, "manual") }
        armDiscoveryRestart()
    }

    private fun finishRediscoverIfEveryoneAnswered() {
        val everyone = synchronized(discoveryLock) {
            val run = rediscoverRun ?: return
            run.first.isNotEmpty() && run.first.keys.all { registry.session(it) != null }
        }
        if (everyone) finishRediscover()
    }

    private fun finishRediscover() {
        val run = synchronized(discoveryLock) {
            val current = rediscoverRun ?: return
            rediscoverRun = null
            current
        }
        run.third.cancel()
        val (missing, nearbyBefore, _) = run
        val found = missing.filterKeys { registry.session(it) != null }.values.sorted()
        val stillMissing = missing.filterKeys { registry.session(it) == null }.values.sorted()
        val trusted = trust.trustedDeviceIds.value
        val newNearby = lastPeers.filter { peer -> peer.deviceIdHint?.let { it !in trusted && it !in nearbyBefore } == true }.map { it.deviceNameHint }
        mutableRediscover.value = RediscoverState.Done(found + newNearby, stillMissing)
        diagnostics.record("discovery", "manual_done", detail = "${found.size}_found_${stillMissing.size}_missing")
    }

    /** The UI showed the result. */
    fun clearRediscover() {
        if (mutableRediscover.value is RediscoverState.Done) mutableRediscover.value = null
    }

    /** Per trusted device, for the diagnostics report: no names and no addresses. */
    private fun diagnosticDevices(): JSONArray = JSONArray().apply {
        trust.trustedDeviceIds.value.sorted().forEach { id ->
            val addresses = reconnect.addressBook.addresses(id)
            put(JSONObject().apply {
                put("device", id.take(8))
                put("connected", registry.session(id) != null)
                put("knownAddresses", addresses.size)
                put("addressSources", JSONArray(addresses.map { it.source.key }))
                put("reconnectAttempts", reconnect.entry(id)?.attempts ?: 0)
                reconnect.addressBook.lastConnected(id)?.let { put("lastConnectedAt", java.time.Instant.ofEpochMilli(it).toString()) }
                put("health", healthOf(id).toJson())
            })
        }
    }

    // endregion

    /** The send bar's device picker. Outgoing actions without an explicit device go here. */
    fun selectDevice(deviceId: String?) {
        selectedDeviceId = deviceId
        publish()
    }

    /**
     * Codes match on the prompt shown with [token]; another pairing's prompt is never confirmed by it. With [guestMillis]
     * the other device is a guest here for that long. The check of the code is the same either way.
     */
    fun confirm(token: String, guestMillis: Long? = null) {
        scope.launch {
            val current = pairingSlot.withToken(token) { it.token } ?: return@launch
            if (current.code == null || current.pairingKey == null || current.localConfirmed) return@launch
            current.guestMillis = guestMillis
            confirm(current)
            refreshVerification(current)
        }
    }

    /** Don't match on the prompt shown with [token]: tell the other end (`mismatch`) and show MISMATCH_LOCAL. */
    override fun reject(token: String) {
        val current = pairingSlot.takeWithToken(token) { it.token } ?: return
        current.failure = PairingFailure.MISMATCH_LOCAL
        current.dropReason = "mismatch_local"
        BridgeyLogging.i(LogCategory.CONNECTION, "PAIRING codes did not match")
        diagnostics.record("pairing", "failed", "mismatch_local")
        sendCancel(current, PairingCancelReason.MISMATCH)
        mutablePairingFlow.value = PairingState.Failed(PairingFailure.MISMATCH_LOCAL, current.peerName)
        publish()
    }

    /**
     * Cancels the pairing in progress (`cancelled` to the other end), or clears its failure or success. Connected
     * devices stay connected. With [token], only the prompt shown with it.
     */
    fun cancel(token: String? = null) {
        val current = pairingSlot.locked {
            val owner = pairingSession
            if (token != null && owner != null && owner.token != token) return@locked null
            pairingSession = null
            pairingGeneration++
            allowWaitStartedAt = null
            allowRetryJob?.cancel()
            parkedPairing = null
            crossedTarget = null
            mutablePairingFlow.value = PairingState.Idle
            owner
        }
        endInvite(inviteRun)
        if (current != null) {
            current.failure = PairingFailure.CANCELLED_REMOTE // never shown: the flow is already idle
            sendCancel(current, PairingCancelReason.CANCELLED)
        }
        publish()
    }

    /** Clears a pairing failure or success, as [cancel]. */
    fun dismiss() = cancel()

    /** Sends pairing.cancel with [reason] and closes, off the main thread (sockets may not write there). */
    private fun sendCancel(current: Session, reason: String) {
        scope.launch {
            current.send(Message(kind = "pairing.cancel", sessionId = current.id, reason = reason))
            current.close()
        }
    }

    /**
     * The user disconnected [deviceId] on its device page: it stays disconnected (no redial, and its
     * own reconnects are closed) until the user taps Connect, which goes through [retryNow].
     */
    fun disconnectByUser(deviceId: String) {
        BridgeyLogging.i(LogCategory.CONNECTION, "TRANSPORT disconnected by user peer=${deviceId.take(8)}")
        held.hold(deviceId)
        disconnect(deviceId)
        syncConnectPeers()
        publishReconnectStates()
    }

    /** Disconnects one device; the others stay connected. The link comes back through the normal reconnect, as before. */
    fun disconnect(deviceId: String) {
        val current = registry.session(deviceId) ?: return
        registry.remove(current)
        current.dropReason = "user_disconnect"
        current.close()
        deviceDisconnected(deviceId, "user_disconnect", current.agentSessionToken)
    }

    /**
     * Every session that names [deviceId] and is not connected yet closes, whichever end dialled it. [codesToo] false leaves
     * a pairing whose code is on the screen: people decide about that one.
     */
    private fun closeWaiting(deviceId: String, codesToo: Boolean) {
        val waiting = registry.pendingSessions().filter {
            (codesToo || !it.prompted) &&
                (it.remoteDeviceId.equals(deviceId, ignoreCase = true) || it.expectedDeviceId.equals(deviceId, ignoreCase = true))
        }
        waiting.forEach { session ->
            registry.remove(session)
            session.dropReason = "forgotten"
            pairingSlot.releaseIf(session) { mutablePairingFlow.value = PairingState.Idle }
            session.close()
        }
        if (waiting.isNotEmpty()) publish()
    }

    /**
     * Everything that could go on or go again for [deviceId]: when it is forgotten, and when it becomes a guest, which
     * resumes nothing.
     */
    private fun dropResumable(deviceId: String) {
        // Its partials go too, the one arriving now included (files_resume_draft1).
        incomingFiles.entries.filter { transferDevices[it.key] == deviceId }.forEach { (id, transfer) ->
            if (incomingFiles.remove(id, transfer)) endIncoming(transfer, keep = false)
        }
        synchronized(resumeLock) { partialsChanged(resumeStore.forget(deviceId)) }
        interruptedFiles.entries.removeIf { it.value.deviceId == deviceId }
        lateCancels.forget(deviceId)
        waitingFiles.forget(deviceId)
        resumePeers -= deviceId
        folderJournals.deleteForPeer(deviceId, ::journalStore).forEach { record -> record.header.oneOffTree?.let(placesStore::releaseOneOff) }
        folderSender.forget(deviceId)
        outgoingOwnershipChanged()
    }

    fun forget(deviceId: String) {
        if (trust.guest(deviceId) != null) return endGuest(deviceId)
        forgetNow(deviceId)
        // On this phone only: without this the list would bring it back.
        account?.forgotten(deviceId)
    }

    /** [routesToo] false: it is off the list, and still the one device to reach about it (WaitingWhy.AGAIN). */
    private fun forgetNow(deviceId: String, codesToo: Boolean = true, routesToo: Boolean = true) {
        // An agent's grants, questions, requests and activity go with it.
        if (isAgent(deviceId)) agents.forget(deviceId)
        dropResumable(deviceId)
        held.release(deviceId)
        mutableFileTransfers.update { transfers -> transfers.filterValues { it.kind != TransferKind.FOLDER || it.active || it.deviceId != deviceId } }
        trust.remove(deviceId)
        closeWaiting(deviceId, codesToo)
        if (routesToo) {
            connectStore.forget(deviceId)
            reconnect.forget(deviceId)
        }
        settings.removeDevice(deviceId)
        macActions.forget(deviceId)
        health.forget(deviceId)
        recordFocus(focusSync.forget(deviceId))
        settingsSync.forget(deviceId)
        dialer.forget(deviceId)
        phonebook.forget(deviceId)
        phoneControlForget(deviceId)
        autoClipboardTracker.clear(deviceId)
        clearClipboardCache()
        disconnect(deviceId)
        syncConnectPeers()
        BridgeyLogging.i(LogCategory.CONNECTION, "PAIRING revoked peerId=${deviceId.take(8)}")
    }

    fun updateDeviceName(value: String) {
        localDeviceName = value.trim().take(64).ifBlank { "Android device" }
    }

    /** The session outgoing actions use: [deviceId] when given (null if it is not connected), else the selected device. */
    private fun sessionFor(deviceId: String?): Session? =
        if (deviceId != null) registry.session(deviceId) else targetId()?.let(registry::session)

    /** The selected device, else one that is connected. Never a computer that is here only to check this phone. */
    private fun targetId(): String? = registry.target(selectedDeviceId)?.let { id ->
        if (registry.session(id)?.accountOnly != true) id else registry.connectedIds().lastOrNull { registry.session(it)?.accountOnly != true }
    }

    /**
     * This phone allows [feature] with [current]'s device. For an agent device the grants decide (Set your clipboard,
     * Send you files, Ring your phone, See battery); nothing else is ever on for an agent.
     */
    private fun featureEnabled(feature: BridgeyFeature, current: Session? = sessionFor(null)): Boolean {
        val id = current?.remoteDeviceId?.takeIf(String::isNotEmpty)
        if (id != null && isAgent(id)) return agentFeatureOn(id, feature)
        return settings.isEnabled(feature, id)
    }

    private fun agentFeatureOn(deviceId: String, feature: BridgeyFeature): Boolean = when (feature) {
        BridgeyFeature.CLIPBOARD -> agents.isOn(deviceId, dev.bridgey.android.agents.AgentGrant.CLIPBOARD)
        BridgeyFeature.FILES -> agents.isOn(deviceId, dev.bridgey.android.agents.AgentGrant.FILES)
        BridgeyFeature.BATTERY -> agents.isOn(deviceId, dev.bridgey.android.agents.AgentGrant.BATTERY)
        BridgeyFeature.FIND_DEVICE, BridgeyFeature.PING -> agents.isOn(deviceId, dev.bridgey.android.agents.AgentGrant.RING)
        else -> false
    }

    /** An agent device (paired by invite, platform `cli`). */
    fun isAgent(deviceId: String): Boolean = trust.platform(deviceId) == dev.bridgey.android.agents.AGENT_PLATFORM || trust.restrictedInvite(deviceId) ||
        trust.accountPin(deviceId) != null

    /**
     * Local setting and the device's own setting both allow [feature]; [deviceId] null means the selected device.
     * Never for an agent: this phone starts nothing towards an agent (it only answers it, and sends battery). Files the
     * person sends to a server are the one exception, and ask [canSendFilesTo].
     */
    fun isFeatureAvailable(feature: BridgeyFeature, deviceId: String? = null): Boolean {
        val current = sessionFor(deviceId)
        if (current != null && current.remoteDeviceId.isNotEmpty() && isAgent(current.remoteDeviceId)) return false
        val remote = current?.let { registry.state(it.remoteDeviceId)?.remoteFeatures?.get(feature) }
            ?: defaultFeatureState()[feature]
        return effectiveFeatureAvailable(featureEnabled(feature, current), remote != false)
    }

    /**
     * A file the person picked may go to [deviceId]: a computer as [isFeatureAvailable] says, or a server that saves
     * files. Files only, and only from an explicit send: never a default, suggested or automatic target.
     */
    fun canSendFilesTo(deviceId: String): Boolean =
        if (isAgent(deviceId)) serverFilesBlock(deviceId) == null else isFeatureAvailable(BridgeyFeature.FILES, deviceId)

    /** Why the server [deviceId] cannot take a file now, or null when it can. */
    fun serverFilesBlock(deviceId: String): dev.bridgey.android.agents.ServerFilesBlock? = dev.bridgey.android.agents.serverFilesBlock(
        connected = registry.session(deviceId) != null,
        filesOnHere = settings.isEnabled(BridgeyFeature.FILES, deviceId),
        inbox = registry.state(deviceId)?.remoteInbox == true,
    )

    private val mutableDeviceMedia = MutableStateFlow<Map<String, MacMediaState>>(emptyMap())
    /** Each connected computer's own player, for its device page; [QuickActions.media] is the send target's. */
    val deviceMedia: StateFlow<Map<String, MacMediaState>> = mutableDeviceMedia.asStateFlow()

    /**
     * Send clipboard (Home, a device page): the whole clip, images and files included when the other device
     * takes them. [onResult] may come on any thread.
     */
    fun sendClipboard(deviceId: String? = null, onResult: (ClipboardSendResult) -> Unit = {}) {
        val clip = readClipForManualSend(deviceId)
        if (clip == null || clip == LocalClip.Own) {
            mutableClipboardStatus.value = appContext.getString(if (clip == null) R.string.clip_status_unavailable else R.string.clip_status_own)
            onResult(ClipboardSendResult.EMPTY)
        } else {
            sendClip(clip, deviceId = deviceId, fromClipboard = true, onResult = onResult)
        }
    }

    fun sendText(text: String, sensitive: Boolean = false, deviceId: String? = null, onResult: (ClipboardSendResult) -> Unit = {}) =
        sendClip(LocalClip.Text(text, null, sensitive), deviceId, onResult = onResult)

    /**
     * A manual send of [clip] to one device: text as before, or an offer for images, files and long text, and for text
     * marked sensitive, because only an offer carries the mark that keeps it out of the other device's history.
     * [fromClipboard]: it is what this phone's clipboard holds now.
     */
    fun sendClip(clip: LocalClip, deviceId: String? = null, fromClipboard: Boolean = false, onResult: (ClipboardSendResult) -> Unit = {}) {
        val target = sessionFor(deviceId)
        if (target == null) {
            mutableClipboardStatus.value = appContext.getString(R.string.clip_status_not_sent)
            onResult(ClipboardSendResult.NOT_CONNECTED)
            return
        }
        val id = target.remoteDeviceId
        if (trust.guest(id) != null) return sendGuestText(target, (clip as? LocalClip.Text)?.text, onResult)
        when (clip) {
            LocalClip.Own -> onResult(ClipboardSendResult.EMPTY)
            is LocalClip.Text -> if (clipboardOffersAvailable(id) && clip.text.isNotEmpty() && (clip.sensitive || !textFitsLegacy(clip.text, clip.html))) {
                sendClipOffer(clip, automatic = false, targets = listOf(target), fromClipboard = fromClipboard, onResult = onResult)
            } else {
                sendClipboardContent(clip.text, clip.html, sensitive = clip.sensitive, target = target, fromClipboard = fromClipboard, onResult = onResult)
            }
            is LocalClip.Items -> if (clipboardOffersAvailable(id)) {
                sendClipOffer(clip, automatic = false, targets = listOf(target), fromClipboard = fromClipboard, onResult = onResult)
            } else {
                mutableClipboardStatus.value = appContext.getString(R.string.clip_status_needs_mac, target.peerName)
                onResult(ClipboardSendResult.DISABLED)
            }
        }
    }

    /** Reads the clipboard for an automatic send; call only while Bridgey may read it. */
    fun readClipForAutomaticSend(): LocalClip? =
        if (clipDescription().isOwnCopy()) LocalClip.Own
        else readLocalClip(appContext, registry.connectedIds().any(::clipboardOffersAvailable), includeHtml = false)

    /** Reads the clipboard for a manual send; call only while Bridgey may read it. Text does not go back to the device it came from. */
    fun readClipForManualSend(deviceId: String?): LocalClip? {
        val clip = readLocalClip(appContext, clipboardOffersAvailable(deviceId), includeHtml = true)
        val target = sessionFor(deviceId)?.remoteDeviceId
        if (clip is LocalClip.Text && target != null && lastIncomingText == target to clipboardHash(clip.text) &&
            clipDescription()?.label?.toString() == "Bridgey"
        ) return LocalClip.Own
        return clip
    }

    private fun clipDescription(): ClipDescription? = appContext.getSystemService(ClipboardManager::class.java).primaryClipDescription

    /** The last text a device put on this phone's clipboard: the device and the text's fingerprint. */
    @Volatile private var lastIncomingText: Pair<String, String>? = null

    /** Copy images and files is on here and Clipboard is on for the device. */
    private fun clipboardOffersEnabledLocally(current: Session? = sessionFor(null)): Boolean =
        settings.state.value.clipboardFilesEnabled && featureEnabled(BridgeyFeature.CLIPBOARD, current)

    /** Clipboard offers can be used with [deviceId] (null: the selected device): both sides advertise them. */
    fun clipboardOffersAvailable(deviceId: String? = null): Boolean {
        val current = sessionFor(deviceId) ?: return false
        return clipboardOffersEnabledLocally(current) &&
            registry.state(current.remoteDeviceId)?.remoteClipboardFiles == true &&
            isFeatureAvailable(BridgeyFeature.CLIPBOARD, current.remoteDeviceId)
    }

    /**
     * Automatic clipboard: offered the current clipboard after a copy (listener, resume, tile or
     * notification). Goes to every connected device with automatic clipboard on, so a copy on the
     * phone can be pasted on any Mac. Applies the skip rules, de-duplication and loop prevention
     * per device. Silent except for the size limit, which shows one quiet status and is not retried.
     */
    fun autoSendClipboard(text: String?, sensitive: Boolean) =
        autoSendClip(text?.takeIf(String::isNotEmpty)?.let { LocalClip.Text(it, null, sensitive) })

    fun autoSendClip(clip: LocalClip?) {
        val devices = registry.connectedIds()
        if (devices.isEmpty()) {
            clipboardOutbox.noteLocalClip(clip?.hash())
            return
        }
        val offerTargets = mutableListOf<Session>()
        val textTargets = mutableListOf<Session>()
        var invalidate = false
        devices.forEach { deviceId ->
            val current = registry.session(deviceId) ?: return@forEach
            val available = settings.isAutoClipboardEnabled(deviceId) && isFeatureAvailable(BridgeyFeature.CLIPBOARD, deviceId)
            when (autoClipDecision(clip, available, clipboardOffersAvailable(deviceId), autoClipboardTracker.lastHash(deviceId))) {
                ClipboardAutoDecision.SEND -> {
                    autoClipboardTracker.record(deviceId, clipboardHash((clip as LocalClip.Text).text))
                    textTargets += current
                }
                ClipboardAutoDecision.SEND_OFFER -> {
                    clip!!.hash()?.let { autoClipboardTracker.record(deviceId, it) }
                    offerTargets += current
                }
                ClipboardAutoDecision.SKIP_TOO_LARGE ->
                    mutableClipboardStatus.value = appContext.getString(R.string.clip_status_too_large)
                ClipboardAutoDecision.SKIP_SENSITIVE, ClipboardAutoDecision.SKIP_EMPTY -> invalidate = true
                else -> Unit
            }
        }
        // Something else is on the clipboard now: the last offer no longer matches it.
        if (invalidate) clipboardOutbox.invalidate(currentClipLink())
        if (textTargets.isNotEmpty()) {
            // One copy, one history entry: every device's send shares the group.
            val text = clip as LocalClip.Text
            val groupId = UUID.randomUUID().toString()
            textTargets.forEach { current ->
                sendClipboardContent(text.text, html = null, sensitive = text.sensitive, target = current, fromClipboard = true, groupId = groupId)
            }
        }
        if (offerTargets.isNotEmpty()) sendClipOffer(clip!!, automatic = true, targets = offerTargets, fromClipboard = true)
    }

    /** Resume path: only offer a clip that is fresh (copied within the last 10 minutes). */
    fun autoSendClipboardOnResume(text: String?, sensitive: Boolean, timestampMillis: Long) {
        if (!clipIsFresh(timestampMillis, System.currentTimeMillis())) return
        autoSendClipboard(text, sensitive)
    }

    fun autoSendClipOnResume(clip: LocalClip?, timestampMillis: Long) {
        if (!clipIsFresh(timestampMillis, System.currentTimeMillis())) return
        autoSendClip(clip)
    }

    /** Clear activity and Forget device: the clipboard cache goes too. */
    fun clearClipboardCache() {
        scope.launch { clipboardInbox.clearAll() }
    }

    /** Offers [clip] to [targets] (one offer, the same id for each), then pushes small items straight away. */
    private fun sendClipOffer(
        clip: LocalClip, automatic: Boolean, targets: List<Session>, fromClipboard: Boolean, onResult: (ClipboardSendResult) -> Unit = {},
    ) {
        if (targets.none(registry::isActive)) {
            mutableClipboardStatus.value = appContext.getString(R.string.clip_status_not_sent)
            onResult(ClipboardSendResult.NOT_CONNECTED)
            return
        }
        scope.launch {
            val live = targets.filter { registry.isActive(it) && clipboardOffersAvailable(it.remoteDeviceId) }
            if (live.isEmpty()) {
                onResult(ClipboardSendResult.NOT_CONNECTED)
                return@launch
            }
            val (offer, sources) = buildClipOffer(clip) ?: run {
                mutableClipboardStatus.value = appContext.getString(R.string.clip_status_empty)
                onResult(ClipboardSendResult.EMPTY)
                return@launch
            }
            // This phone's clipboard now holds a local copy: what came from the Mac is superseded. A screenshot or a history
            // item is not on it, so what the Mac put there can still be pasted.
            if (fromClipboard) clipboardInbox.supersede()
            val sent = mutableListOf<SessionClipLink>()
            val messageIds = mutableListOf<String>()
            val reported = AtomicBoolean(false)
            clipSends.hold(offer.offerId, offer.sensitive, historyContents(clip, offer, sources, clipSources))
            live.forEach { current ->
                val link = SessionClipLink(current)
                val messageId = UUID.randomUUID().toString()
                pendingClipboardSends[messageId] = PendingClipSend(current.remoteDeviceId) { result ->
                    if (result == ClipboardSendResult.DELIVERED) clipSends.delivered(offer.offerId, current.remoteDeviceId, current.peerName)
                    // One result per send: the first device's answer (manual sends have one device).
                    if (reported.compareAndSet(false, true)) onResult(result)
                }
                if (link.sendWithId("clipboard.offer", messageId, offer.encode())) {
                    sent += link
                    messageIds += messageId
                } else {
                    // The send as a whole goes on if another device took it.
                    takePendingClip(messageId)
                }
            }
            if (sent.isEmpty()) {
                if (reported.compareAndSet(false, true)) onResult(ClipboardSendResult.CONNECTION_LOST)
                mutableClipboardStatus.value = appContext.getString(R.string.status_connection_lost)
                return@launch
            }
            clipboardOutbox.publish(
                OutgoingClip(offer, sources, sent.first().deviceId, clip.hash(), sent.mapTo(LinkedHashSet()) { it.deviceId }),
                sent,
                settings.state.value.clipboardEagerLimit,
            )
            diagnostics.record("clipboard", "offer_sent")
            if (!automatic) mutableClipboardStatus.value = appContext.getString(R.string.status_sending)
            delay(6_000)
            messageIds.forEach { messageId ->
                takePendingClip(messageId)?.let { callback ->
                    if (!automatic) mutableClipboardStatus.value = appContext.getString(R.string.status_no_ack)
                    callback(ClipboardSendResult.NO_ACKNOWLEDGEMENT)
                }
            }
        }
    }

    private fun currentClipLink(): ClipboardLink? = sessionFor(null)?.takeIf { it.pairingKey != null }?.let(::SessionClipLink)

    private fun clipboardSessionEnded(deviceId: String?) {
        clipboardInbox.disconnected(deviceId)
        clipboardOutbox.disconnected(deviceId)
    }

    /**
     * Takes the waiting send [messageId] so exactly one answer settles it. With [fromDeviceId] it
     * only matches a send that went to that device: another device's ack never settles it.
     */
    private fun takePendingClip(messageId: String, fromDeviceId: String? = null): ((ClipboardSendResult) -> Unit)? {
        val pending = pendingClipboardSends[messageId] ?: return null
        if (fromDeviceId != null && pending.deviceId != fromDeviceId) return null
        return if (pendingClipboardSends.remove(messageId, pending)) pending.callback else null
    }

    /** [deviceId]'s session ended: its waiting clip sends fail now instead of after the timeout. */
    private fun failPendingClips(deviceId: String) {
        pendingClipboardSends.entries.filter { it.value.deviceId == deviceId }.forEach { (messageId, _) ->
            takePendingClip(messageId, deviceId)?.invoke(ClipboardSendResult.CONNECTION_LOST)
        }
    }

    /** Clipboard offer messages on one device's session: encrypted payloads, unique message IDs. */
    private inner class SessionClipLink(private val target: Session) : ClipboardLink {
        override val deviceId: String get() = target.remoteDeviceId
        override val peerName: String get() = target.peerName

        override fun send(kind: String, transferId: String?, payload: ByteArray?, sequence: Long?): Boolean =
            sendWithId(kind, UUID.randomUUID().toString(), payload, transferId, sequence)

        override val fastTransfers: Boolean get() = target.fastTransfers

        override fun sendFastChunk(transferId: String, sequence: Long, bytes: ByteArray, length: Int): Boolean =
            registry.isActive(target) && target.sendFast(FastFrame.CHUNK_KIND, transferId, sequence, bytes, length)

        fun sendWithId(kind: String, messageId: String, payload: ByteArray?, transferId: String? = null, sequence: Long? = null): Boolean {
            if (!registry.isActive(target)) return false
            val key = target.pairingKey ?: return false
            val encrypted = payload?.let { Crypto.encrypt(key, it) }
            return target.send(
                Message(
                    kind = kind,
                    sessionId = target.id,
                    messageId = messageId,
                    nonce = encrypted?.nonce,
                    ciphertext = encrypted?.ciphertext,
                    transferId = transferId,
                    sequence = sequence,
                ),
            )
        }
    }

    /** Clips from the Mac reach loop prevention and diagnostics (event names only); the person hears of one that failed. */
    private fun onClipboardInboxEvent(event: ClipInboxEvent) {
        when (event) {
            is ClipInboxEvent.Received -> diagnostics.record("clipboard", "offer_received")
            is ClipInboxEvent.Pasted -> diagnostics.record("clipboard", "item_pasted")
            is ClipInboxEvent.PasteFailed -> {
                diagnostics.record("clipboard", "paste_failed", event.code)
                clipProblem(appContext.getString(R.string.stream_clip_failed_title, event.peerName), R.string.stream_clip_failed_detail)
            }
            is ClipInboxEvent.TextWritten -> {
                // Our own clip-change event and the next resume read must not bounce it back.
                recordIncomingClip(event.deviceId, event.text)
                diagnostics.record("clipboard", "long_text_received")
            }
            is ClipInboxEvent.WriteFailed -> {
                diagnostics.record("clipboard", "offer_received", "write_failed")
                clipProblem(appContext.getString(R.string.stream_clipboard_failed_title), R.string.stream_clipboard_failed_detail)
            }
        }
    }

    /** A notification, since the person is in another app; without notifications, the line Bridgey shows next time it is open. */
    private fun clipProblem(title: String, detail: Int) {
        val words = appContext.getString(detail)
        if (!ClipProblemNotifier.show(appContext, title, words)) mutableClipboardStatus.value = "$title. $words"
    }

    /** Puts a history item back on this phone's clipboard. Automatic clipboard does not send it on. False when its content is gone. */
    suspend fun copyFromHistory(entry: ClipEntry): Boolean {
        val data = clipHistory.read(entry) ?: return false
        return withContext(Dispatchers.IO) {
            // What this phone offered is no longer what it holds.
            clipboardOutbox.invalidate(currentClipLink())
            if (entry.kind == ClipKind.TEXT && data.size <= ClipLimits.TEXT_IN_MEMORY_BYTES) {
                val text = data.toString(Charsets.UTF_8)
                // Before the write: the clip-change event comes right after it.
                recordOwnCopy(text)
                clipboardInbox.supersede()
                AndroidClipWriter(appContext).write(IncomingClip.Text(entry.id, text, null, sensitive = false))
            } else {
                val kind = if (entry.kind == ClipKind.TEXT) ClipItemKind.TEXT else ClipItemKind.IMAGE
                val item = ClipOfferItem(0, kind, entry.mime ?: "text/plain", null, data.size.toLong(), null, null)
                runCatching { clipboardInbox.putBack(item, data, entry.deviceId.orEmpty(), entry.deviceName) }.getOrDefault(false)
            }
        }
    }

    /**
     * A clip from [deviceId] is now on the phone's clipboard. Loop prevention records it for every
     * connected device: the phone's own clip-change event must not bounce it back to the sender,
     * and other Macs get it only from an explicit send (the copy happened on a Mac, not here).
     */
    private fun recordIncomingClip(deviceId: String, text: String) {
        val hash = clipboardHash(text)
        lastIncomingText = deviceId to hash
        (registry.connectedIds() + deviceId).toSet().forEach { autoClipboardTracker.record(it, hash) }
    }

    /**
     * Copied inside Bridgey: a link in its notification or the timeline, or text from the notification history. Automatic
     * clipboard sends it to nobody. Call before the copy, which should be an [ownCopy] so that this survives a restart.
     */
    fun linkCopied(text: String) = recordOwnCopy(text)

    /** Every paired device, not only the connected ones: one that connects in the next minutes is offered the current clip. */
    private fun recordOwnCopy(text: String) {
        val hash = clipboardHash(text)
        lastIncomingText = null
        (registry.connectedIds() + trust.trustedDevices.value.map { it.id }).toSet().forEach { autoClipboardTracker.record(it, hash) }
    }

    private fun sendClipboardContent(
        text: String,
        html: String?,
        sensitive: Boolean = false,
        target: Session,
        explicitShare: Boolean = false,
        fromClipboard: Boolean = false,
        onResult: (ClipboardSendResult) -> Unit = {},
        groupId: String = UUID.randomUUID().toString(),
    ) {
        val finish: (ClipboardSendResult) -> Unit = { result ->
            if (result == ClipboardSendResult.DELIVERED) clipSends.delivered(groupId, target.remoteDeviceId, target.peerName)
            onResult(result)
        }
        if (!isFeatureAvailable(BridgeyFeature.CLIPBOARD, target.remoteDeviceId)) {
            mutableClipboardStatus.value = appContext.getString(R.string.clip_status_off_somewhere)
            finish(ClipboardSendResult.DISABLED)
            return
        }
        if (text.isEmpty()) {
            mutableClipboardStatus.value = appContext.getString(R.string.clip_status_empty)
            finish(ClipboardSendResult.EMPTY)
            return
        }
        if (!clipboardTextFits(text)) {
            mutableClipboardStatus.value = appContext.getString(R.string.clip_status_too_large)
            finish(ClipboardSendResult.TOO_LARGE)
            return
        }
        if (!registry.isActive(target)) {
            mutableClipboardStatus.value = appContext.getString(R.string.clip_status_clipboard_not_sent)
            finish(ClipboardSendResult.NOT_CONNECTED)
            return
        }
        scope.launch {
            val current = target
            if (!registry.isActive(current)) {
                mutableClipboardStatus.value = appContext.getString(R.string.clip_status_clipboard_not_sent)
                finish(ClipboardSendResult.NOT_CONNECTED)
                return@launch
            }
            if (!isFeatureAvailable(BridgeyFeature.CLIPBOARD, current.remoteDeviceId)) {
                finish(ClipboardSendResult.DISABLED)
                return@launch
            }
            val messageId = UUID.randomUUID().toString()
            clipSends.hold(groupId, sensitive, listOf({ ClipContent.Text(text) }))
            pendingClipboardSends[messageId] = PendingClipSend(current.remoteDeviceId, finish)
            clipboardOutbox.supersede(SessionClipLink(current))
            if (fromClipboard) clipboardInbox.supersede()
            val richContent = RichClipboardContent.create(text, html)
            val plaintext = richContent?.encode() ?: text.toByteArray(Charsets.UTF_8)
            val encrypted = Crypto.encrypt(current.pairingKey!!, plaintext)
            val message = Message(
                kind = if (explicitShare && registry.state(current.remoteDeviceId)?.remoteShareReceive == true) ShareReceiveKinds.TEXT else if (richContent == null) "clipboard.update" else "clipboard.rich",
                sessionId = current.id,
                messageId = messageId,
                nonce = encrypted.nonce,
                ciphertext = encrypted.ciphertext,
            )
            if (!current.send(message)) {
                takePendingClip(messageId)?.invoke(ClipboardSendResult.CONNECTION_LOST)
                mutableClipboardStatus.value = appContext.getString(R.string.status_connection_lost)
                current.close()
                return@launch
            }
            mutableClipboardStatus.value = appContext.getString(R.string.status_sending)
            BridgeyLogging.line(LogLines.clipboard(BridgeyLogging.policy, "sent", text.takeUnless { sensitive }))
            delay(3_000)
            if (pendingClipboardSends.containsKey(messageId) && registry.isActive(current) && isFeatureAvailable(BridgeyFeature.CLIPBOARD, current.remoteDeviceId)) {
                if (!current.send(message)) {
                    takePendingClip(messageId)?.invoke(ClipboardSendResult.CONNECTION_LOST)
                    mutableClipboardStatus.value = appContext.getString(R.string.status_connection_lost)
                    current.close()
                    return@launch
                }
                delay(3_000)
                takePendingClip(messageId)?.let { callback ->
                    mutableClipboardStatus.value = appContext.getString(R.string.status_no_ack)
                    callback(ClipboardSendResult.NO_ACKNOWLEDGEMENT)
                }
            }
        }
    }

    /** Sends one encrypted message to [current] if it is still a live device session. */
    private fun sendEncrypted(
        current: Session,
        kind: String,
        payload: ByteArray,
        messageId: String = UUID.randomUUID().toString(),
        transferId: String? = null,
    ): Boolean {
        if (!registry.isActive(current)) return false
        val key = current.pairingKey ?: return false
        val encrypted = Crypto.encrypt(key, payload)
        return current.send(
            Message(kind = kind, sessionId = current.id, messageId = messageId, nonce = encrypted.nonce, ciphertext = encrypted.ciphertext, transferId = transferId),
        )
    }

    /** This phone receives folders from [deviceId]: Files on for it, Android 10 or newer (what it advertised). */
    private fun receivesFolders(deviceId: String): Boolean =
        settings.isEnabled(BridgeyFeature.FILES, deviceId) && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q

    /** A folder session's way back to its device. */
    private inner class FolderSessionLink(private val current: Session) : dev.bridgey.android.folders.FolderLink {
        override fun send(kind: String, payload: JSONObject, outerTransferId: String?) {
            sendEncrypted(current, kind, payload.toString().toByteArray(Charsets.UTF_8), transferId = outerTransferId)
        }

        override fun sendOuter(kind: String, transferId: String, sequence: Long?) {
            if (registry.isActive(current)) current.send(Message(kind = kind, sessionId = current.id, transferId = transferId, sequence = sequence))
        }

        override val resumesInsideFiles: Boolean get() = current.resumeFiles
    }

    /** A sending folder session's way to its device (phone to Mac). */
    private inner class FolderSendSessionLink(private val current: Session) : dev.bridgey.android.folders.FolderSendLink {
        override fun send(kind: String, payload: JSONObject, outerTransferId: String?): Boolean =
            sendEncrypted(current, kind, payload.toString().toByteArray(Charsets.UTF_8), transferId = outerTransferId)

        override fun sendChunk(transferId: String, sequence: Long, bytes: ByteArray): Boolean {
            if (!registry.isActive(current)) return false
            val key = current.pairingKey ?: return false
            val encrypted = Crypto.encrypt(key, bytes)
            return current.send(
                Message(kind = "files.chunk", sessionId = current.id, messageId = UUID.randomUUID().toString(), transferId = transferId,
                    sequence = sequence, nonce = encrypted.nonce, ciphertext = encrypted.ciphertext),
            )
        }

        override fun sendOuter(kind: String, transferId: String): Boolean =
            registry.isActive(current) && current.send(Message(kind = kind, sessionId = current.id, transferId = transferId))

        override val fastTransfers: Boolean get() = current.fastTransfers
        override val resumesInsideFiles: Boolean get() = current.resumeFiles

        override fun sendFastChunk(transferId: String, sequence: Long, bytes: ByteArray, length: Int): Boolean =
            registry.isActive(current) && current.sendFast(FastFrame.CHUNK_KIND, transferId, sequence, bytes, length)
    }

    /** Rows for folders this phone sends; the one-off "Browse…" grant goes when the folder ends. */
    private inner class FolderSendEvents : dev.bridgey.android.folders.FolderSenderListener {
        override fun snapshot(snapshot: dev.bridgey.android.folders.FolderSnapshot) = updateFolderTransfer(snapshot)

        override fun finished(snapshot: dev.bridgey.android.folders.FolderSnapshot) {
            updateFolderTransfer(snapshot)
            diagnostics.record("folder_send", snapshot.end?.name?.lowercase() ?: "ended", snapshot.endCode ?: "none")
            scope.launch(Dispatchers.Main.immediate) {
                // This callback is delivered independently of Activity lifecycle and before rows can vanish.
                attachDraftStore.transferStates(setOf(snapshot.folderTransferId))
                reconcileAttachDraftOwnership()
            }
        }

        override fun cancelledWaiting(deviceId: String, folderTransferId: String) = tellCancelled(deviceId, folder = true, folderTransferId)

        override fun releaseTree(treeUri: String) {
            scope.launch(Dispatchers.Main.immediate) {
                if (!folderDraftRecoveryComplete) {
                    attachDraftStore.deferCoreReadRelease(treeUri)
                    deferredFolderGrantReleases += treeUri
                }
                else releaseCompletedFolderRead(treeUri)
            }
        }
    }

    private fun releaseCompletedFolderRead(treeUri: String) {
        check(Looper.myLooper() == Looper.getMainLooper())
        if (placesStore.places.value.any { it.treeUri == treeUri } || placesStore.defaultTree.value == treeUri) return
        if (attachDraftStore.adoptReleasedRead(treeUri)) return
        val uri = Uri.parse(treeUri)
        if (hasOutgoingFileSource(uri) || hasOutgoingFolderSource(treeUri)) return
        runCatching { appContext.contentResolver.releasePersistableUriPermission(uri, android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION) }
    }

    /** The browse server of a device session (created on its first browse request). */
    private fun browseServer(current: Session): dev.bridgey.android.browse.BrowseServer {
        val deviceId = current.remoteDeviceId
        return browseServers.getOrPut(deviceId) {
            val env = dev.bridgey.android.browse.BrowseEnvironment(
                places = placeDirectory,
                media = { mediaLibrary },
                documents = { documentIndex },
                thumbnails = thumbnailMaker,
                settings = {
                    dev.bridgey.android.browse.BrowseSettings(browseAllowedFor(deviceId), settings.state.value.allowReplaceFromOtherDevices)
                },
                folderSettings = { settings.state.value.folderReceiveSettings },
                download = { requestId, roots ->
                    val session = registry.session(deviceId) ?: throw dev.bridgey.android.folders.DownloadRefused(dev.bridgey.android.folders.FolderCodes.POLICY)
                    if (!sendsFoldersTo(deviceId)) throw dev.bridgey.android.folders.DownloadRefused(dev.bridgey.android.folders.FolderCodes.UNSUPPORTED)
                    folderSender.download(deviceId, session.peerName, requestId, roots).also { transferDevices[it.folderTransferId] = deviceId }
                },
                runBrowse = { task -> scope.launch { task() } },
                runMedia = { task -> mediaCoordinators.execute(task) },
                mediaPool = thumbnailPool,
                log = { BridgeyLogging.i(LogCategory.FILES, it) },
            )
            dev.bridgey.android.browse.BrowseServer(
                env,
                send = { kind, payload -> registry.session(deviceId)?.let { sendEncrypted(it, kind, payload.toString().toByteArray(Charsets.UTF_8)) } },
                sendLow = { kind, payload -> registry.session(deviceId)?.let { sendEncryptedLow(it, kind, payload.toString().toByteArray(Charsets.UTF_8)) } },
            )
        }
    }

    /** A media-lane answer: written only while nothing else waits for the socket (Session.sendLowPriority). */
    private fun sendEncryptedLow(current: Session, kind: String, payload: ByteArray): Boolean {
        if (!registry.isActive(current)) return false
        val key = current.pairingKey ?: return false
        val encrypted = Crypto.encrypt(key, payload)
        return current.sendLowPriority(
            Message(kind = kind, sessionId = current.id, messageId = UUID.randomUUID().toString(), nonce = encrypted.nonce, ciphertext = encrypted.ciphertext),
        )
    }

    /** Files 2.0 browse requests (draft files_browse_draft1). Decrypted here; the browse server answers. */
    private fun receiveBrowseMessage(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val plaintext = Crypto.decrypt(
            current.pairingKey ?: return,
            message.nonce ?: return fail(current, "Invalid encrypted browse message"),
            message.ciphertext ?: return fail(current, "Invalid encrypted browse message"),
        ) ?: return fail(current, "Invalid encrypted browse message")
        if (message.kind in dev.bridgey.android.browse.BrowseKinds.answers) return
        // Strict JSON, as the Mac writes it (docs/protocol-contract.md): org.json alone also takes comments and quotes.
        val json = plaintext.takeIf { it.size <= dev.bridgey.android.browse.BrowseKinds.requestPlaintextLimit(message.kind) }
            ?.let(::strictJsonObject) ?: return
        browseServer(current).handle(message.kind, json)
    }

    /**
     * folders.* and places.* (draft). A device whose Files is off here gets an outer-only folders.rejected for an
     * offer, without decrypting, then the feature state again. A payload that fails decryption closes the
     * session as before; one that decrypts but is invalid is answered and the session stays.
     */
    private fun receiveFolderMessage(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val deviceId = current.remoteDeviceId
        val allowed = receivesFolders(deviceId)
        val kinds = dev.bridgey.android.folders.FolderKinds
        // Outer-only answers to a folder this phone sends: folders.rejected (Files off there), folders.cancel.ack.
        if (message.ciphertext == null && message.transferId != null && folderSender.owns(message.transferId)) {
            folderSender.handleOuter(deviceId, message.kind, message.transferId, message.sequence)
            return
        }
        if (message.kind == kinds.OFFER && !allowed) {
            message.transferId?.let { current.send(Message(kind = kinds.REJECTED, sessionId = current.id, transferId = it)) }
            BridgeyLogging.i(LogCategory.FILES, "FOLDER offer rejected code=policy")
            sendFeatureState(current)
            return
        }
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val plaintext = Crypto.decrypt(
            current.pairingKey ?: return,
            message.nonce ?: return fail(current, "Invalid encrypted folder message"),
            message.ciphertext ?: return fail(current, "Invalid encrypted folder message"),
        ) ?: return fail(current, "Invalid encrypted folder message")
        val json = plaintext.takeIf { it.size <= kinds.plaintextLimit(message.kind) }
            ?.let { runCatching { JSONObject(it.toString(Charsets.UTF_8)) }.getOrNull() }
        val link = FolderSessionLink(current)
        if (json == null) {
            BridgeyLogging.i(LogCategory.FILES, "FOLDER invalid payload kind=${message.kind}")
            val id = message.transferId?.takeIf { dev.bridgey.android.folders.isWireId(it) }
            when {
                message.kind == kinds.OFFER && id != null ->
                    link.send(kinds.REJECTED, dev.bridgey.android.folders.foldersRejectedJson(id, dev.bridgey.android.folders.FolderCodes.INVALID_MESSAGE), id)
                id != null -> folders.invalid(deviceId, JSONObject().put("folderTransferId", id))
            }
            return
        }
        // Answers to a folder this phone sends (phone to Mac).
        if (message.kind in SENDER_ANSWER_KINDS || (message.kind == kinds.CANCEL && folderSender.owns(json.optString("folderTransferId")))) {
            folderSender.handle(deviceId, message.kind, json)
            return
        }
        // places.list for browsing (Files 2.0): every place whatever the folder mode.
        if (message.kind == kinds.PLACES_LIST && json.optString("purpose") == "browse") {
            browseServer(current).placesForBrowsing(json)
            return
        }
        when (message.kind) {
            kinds.PLACES_LIST, kinds.PLACES_BROWSE, kinds.PLACES_CREATE_FOLDER -> if (allowed) {
                folders.places(deviceId, link, message.kind, json)
            } else {
                json.optString("requestId").takeIf { dev.bridgey.android.folders.isWireId(it) }?.let {
                    link.send(kinds.PLACES_ERROR, dev.bridgey.android.folders.placesErrorJson(it, dev.bridgey.android.folders.FolderCodes.POLICY))
                }
                sendFeatureState(current)
            }
            kinds.OFFER -> folders.offer(deviceId, current.peerName, link, json)
            kinds.MANIFEST -> folders.manifest(deviceId, json, plaintext.size)
            kinds.RESOLVE -> folders.resolve(deviceId, json)
            kinds.COMPLETE -> folders.complete(deviceId, json)
            kinds.CANCEL -> folders.cancel(deviceId, link, json)
        }
    }

    private fun receiveFolderChunk(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val transferId = message.transferId ?: return
        val chunk = Crypto.decrypt(
            current.pairingKey!!,
            message.nonce ?: return fail(current, "Invalid encrypted file chunk"),
            message.ciphertext ?: return fail(current, "Invalid encrypted file chunk"),
        ) ?: return fail(current, "Invalid encrypted file chunk")
        folders.chunk(current.remoteDeviceId, transferId, message.sequence ?: -1, chunk)
    }

    /** A journaled source as it is now: its size, and its change time in the units its listing gave. Null when it is gone. */
    private fun sourceState(source: String): dev.bridgey.android.folders.SourceState? {
        val uri = Uri.parse(source)
        val media = uri.authority == android.provider.MediaStore.AUTHORITY
        val changed = if (media) MediaStore.MediaColumns.DATE_MODIFIED else android.provider.DocumentsContract.Document.COLUMN_LAST_MODIFIED
        return appContext.contentResolver.query(uri, arrayOf(OpenableColumns.SIZE, changed), null, null, null)?.use { cursor ->
            if (!cursor.moveToFirst()) return@use null
            val modified = if (cursor.isNull(1)) null else cursor.getLong(1).takeIf { it > 0 }?.let { if (media) it * 1000 else it }
            dev.bridgey.android.folders.SourceState(if (cursor.isNull(0)) -1 else cursor.getLong(0), modified)
        }
    }

    /** [deviceId] drops what it kept of a transfer cancelled here, now or when it is back. */
    private fun tellCancelled(deviceId: String, folder: Boolean, id: String) {
        val current = registry.session(deviceId)
        if (current == null || current.pairingKey == null) return lateCancels.add(deviceId, folder, id)
        scope.launch { sendCancel(current, folder, id) }
    }

    private fun sendCancel(current: Session, folder: Boolean, id: String) {
        val kinds = dev.bridgey.android.folders.FolderKinds
        if (folder) {
            val reason = dev.bridgey.android.folders.CancelReasons.USER
            val payload = dev.bridgey.android.folders.FolderCancelPayload(id, reason, dev.bridgey.android.folders.FolderCodes.CANCELLED)
            sendEncrypted(current, kinds.CANCEL, payload.toJson().toString().toByteArray(Charsets.UTF_8), transferId = id)
        } else {
            current.send(Message(kind = "files.cancel", sessionId = current.id, transferId = id))
        }
    }

    /** The journal's storage, for recovery on start: its place, or the one-off tree it used. */
    private fun journalStore(record: dev.bridgey.android.folders.FolderJournals.Record): dev.bridgey.android.folders.TreeStore? {
        record.header.oneOffTree?.let { tree ->
            return if (placesStore.hasGrant(tree)) dev.bridgey.android.folders.SafTreeStore(appContext.contentResolver, Uri.parse(tree)) else null
        }
        return placeDirectory.place(record.header.placeId)?.takeIf { it.available }?.open()
    }

    /** Folder sessions report here: the transfer row, recent destinations, one-off grants, lost access. */
    private inner class FolderEvents : dev.bridgey.android.folders.FolderReceiverListener {
        override fun snapshot(snapshot: dev.bridgey.android.folders.FolderSnapshot) = updateFolderTransfer(snapshot)

        override fun finished(snapshot: dev.bridgey.android.folders.FolderSnapshot) {
            updateFolderTransfer(snapshot)
            diagnostics.record("folder", snapshot.end?.name?.lowercase() ?: "ended", snapshot.endCode ?: "none")
            FolderNotifier.finished(appContext, snapshot)
        }

        override fun usedDestination(destination: dev.bridgey.android.folders.FolderDestination) = settings.addRecentFolderDestination(destination)
        override fun releaseOneOff(treeUri: String) = placesStore.releaseOneOff(treeUri)
        override fun lostAccess(placeLabel: String) = FolderNotifier.lostAccess(appContext, placeLabel)

        override fun gaveUp(folderTransferId: String) {
            mutableFileTransfers.update { it - folderTransferId }
            transferDevices.remove(folderTransferId)
            refreshFileTransferSummary()
        }
    }

    /** One row per folder (6.5): the coordinator's transfer list carries the folder summary. */
    private fun updateFolderTransfer(folder: dev.bridgey.android.folders.FolderSnapshot) {
        val id = folder.folderTransferId
        transferDevices[id] = folder.deviceId
        mutableFileTransfers.update { transfers ->
            val previous = transfers[id]
            val percent = if (folder.bytesTotal > 0) ((folder.bytesDone * 100) / folder.bytesTotal).toInt().coerceIn(0, 100) else null
            transfers + (id to FileTransferState(
                id = id,
                name = folder.rootName,
                status = folderStatus(folder),
                active = folder.active,
                progressPercent = percent.takeIf { folder.active && folder.waiting == null },
                startedAtMillis = previous?.startedAtMillis ?: System.currentTimeMillis(),
                retryable = folder.end == dev.bridgey.android.folders.FolderEnd.INTERRUPTED && folder.resumable,
                deviceId = folder.deviceId,
                deviceName = folder.deviceName,
                outgoing = folder.outgoing,
                kind = TransferKind.FOLDER,
                folder = folder,
                outcome = when (folder.end) {
                    dev.bridgey.android.folders.FolderEnd.COMPLETE -> if (folder.outgoing) TransferEnd.SENT else TransferEnd.RECEIVED
                    dev.bridgey.android.folders.FolderEnd.INCOMPLETE, dev.bridgey.android.folders.FolderEnd.TIMED_OUT -> TransferEnd.FAILED
                    dev.bridgey.android.folders.FolderEnd.CANCELLED -> TransferEnd.CANCELLED
                    dev.bridgey.android.folders.FolderEnd.INTERRUPTED -> TransferEnd.INTERRUPTED
                    null -> null
                },
                savedUri = folder.rootUri?.takeIf { !folder.outgoing && !folder.active }?.let(Uri::parse),
            ))
        }
        pruneTransferHistory()
        refreshFileTransferSummary()
    }

    /** The plain status behind the folder row (summary only; the UI builds its own text from the summary). */
    private fun folderStatus(folder: dev.bridgey.android.folders.FolderSnapshot): String = when {
        folder.waiting != null -> "Waiting"
        folder.end == null && folder.outgoing -> "Sending folder: ${folder.filesDone} of ${folder.filesTotal} files"
        folder.end == null -> "Receiving folder: ${folder.filesDone} of ${folder.filesTotal} files"
        else -> "Folder ${folder.end.name.lowercase()}"
    }

    /** Connected devices where [feature] is on at both ends: the targets of a broadcast. */
    private fun broadcastTargets(feature: BridgeyFeature): List<Session> =
        registry.broadcastTargets { id, state ->
            // Agents get battery.update while See battery is on, and no other broadcast.
            if (isAgent(id)) feature == BridgeyFeature.BATTERY && agentFeatureOn(id, feature)
            else effectiveFeatureAvailable(settings.isEnabled(feature, id), state.remoteFeatures[feature] != false)
        }.map { it.second }

    /** Battery goes to every connected device that shows it. */
    fun sendBattery(level: Int, isCharging: Boolean) {
        val targets = broadcastTargets(BridgeyFeature.BATTERY)
        if (targets.isEmpty()) return
        val payload = JSONObject()
            .put("level", level.coerceIn(0, 100))
            .put("isCharging", isCharging)
            .toString()
            .toByteArray()
        scope.launch {
            targets.forEach { current ->
                if (sendEncrypted(current, "battery.update", payload)) {
                    BridgeyLogging.i(LogCategory.GENERAL, "PLUGIN battery sent level=$level charging=$isCharging")
                }
            }
        }
    }

    fun sendPing(deviceId: String? = null) {
        val current = sessionFor(deviceId)
        if (current == null) {
            mutablePingStatus.value = appContext.getString(R.string.ping_status_not_connected)
            return
        }
        if (!isFeatureAvailable(BridgeyFeature.PING, current.remoteDeviceId)) {
            mutablePingStatus.value = appContext.getString(R.string.ping_status_old)
            return
        }
        val messageId = UUID.randomUUID().toString()
        pendingPing = current.remoteDeviceId to messageId
        mutablePingStatus.value = appContext.getString(R.string.ping_status_pinging, current.peerName)
        scope.launch {
            if (!sendEncrypted(current, "ping.request", JSONObject().put("version", 1).toString().toByteArray(), messageId)) {
                if (pendingPing?.second == messageId) {
                    pendingPing = null
                    mutablePingStatus.value = appContext.getString(R.string.ping_status_failed)
                }
                return@launch
            }
            delay(5_000)
            if (pendingPing?.second == messageId) {
                pendingPing = null
                mutablePingStatus.value = appContext.getString(R.string.ping_status_no_ack, current.peerName)
            }
        }
    }

    private fun receivePing(current: Session, message: Message) {
        if (!featureEnabled(BridgeyFeature.PING, current)) {
            sendFeatureState(current)
            return
        }
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val plaintext = Crypto.decrypt(
            current.pairingKey!!,
            message.nonce ?: return fail(current, "Invalid encrypted ping"),
            message.ciphertext ?: return fail(current, "Invalid encrypted ping"),
        ) ?: return fail(current, "Invalid encrypted ping")
        if (runCatching { JSONObject(plaintext.toString(Charsets.UTF_8)).getInt("version") }.getOrNull() != 1) {
            return fail(current, "Invalid ping")
        }
        if (!pingAlerts.allow(current.remoteDeviceId)) {
            // Acknowledged, so the Mac does not report a lost ping, but no second sound within 2 s.
            current.send(Message(kind = "ping.ack", sessionId = current.id, messageId = messageId))
            return
        }
        Handler(Looper.getMainLooper()).post {
            android.widget.Toast.makeText(appContext, appContext.getString(R.string.ping_received, current.peerName), android.widget.Toast.LENGTH_SHORT).show()
            RingtoneManager.getRingtone(appContext, RingtoneManager.getDefaultUri(RingtoneManager.TYPE_NOTIFICATION))?.play()
        }
        current.send(Message(kind = "ping.ack", sessionId = current.id, messageId = messageId))
        if (current.agent) agents.record(current.remoteDeviceId, dev.bridgey.android.agents.AuditAction.PING, dev.bridgey.android.agents.AuditOutcome.DELIVERED)
        BridgeyLogging.i(LogCategory.GENERAL, "PLUGIN ping received")
        activityListener?.invoke(PeerEvent(PeerActivity.PING_RECEIVED, current.remoteDeviceId, current.peerName))
    }

    private fun clearPingStatus() {
        pendingPing = null
        mutablePingStatus.value = null
    }

    /**
     * Sends one encrypted input.* message to [deviceId]. The controller numbers and orders them;
     * blocking, so call it off the main thread.
     */
    fun sendRemoteInput(deviceId: String, kind: String, payload: ByteArray): Boolean =
        registry.session(deviceId)?.let { sendEncrypted(it, kind, payload) } == true

    /** The device's latest map shows remote_edit_draft1: it takes Copy and Paste from remote control. */
    fun remoteEditAvailable(deviceId: String): Boolean = registry.state(deviceId)?.remoteEdit == true

    /** Input messages skip the shared message-ID window: their encrypted sequence guards replays. */
    private fun receiveRemoteInput(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        if (data.size > REMOTE_INPUT_MAX_BYTES) return
        remoteInputListener?.invoke(current.remoteDeviceId, message.kind, data)
    }

    /** Reset > Activity and logs: connection health counters and history (no addresses were ever kept). */
    fun clearConnectionHealth() = health.clearHistory()

    /** Reset > Settings: hands back the Do Not Disturb that Follow turned on, before the Focus settings go. */
    fun releaseFocus() = recordFocus(focusSync.release())

    /** Connection health of [deviceId] now. Holds no address, name or content. */
    fun healthOf(deviceId: String): dev.bridgey.android.health.DeviceHealth = health.snapshot(
        deviceId,
        discoverySeesNow = lastPeers.any { it.deviceIdHint == deviceId },
        batteryOptimisationExempt = PowerFacts.ignoringBatteryOptimizations(appContext),
        nowMillis = System.currentTimeMillis(),
    )

    /** The selected device (or [deviceId]) understands Web links `open` (draft `links_open_draft1`). */
    fun linksOpenSupported(deviceId: String? = null): Boolean {
        val current = sessionFor(deviceId) ?: return false
        return registry.state(current.remoteDeviceId)?.remoteLinksOpen == true
    }

    /** Share or Follow changed: the Macs hear the state, or Bridgey hands back its Do Not Disturb. */
    @Synchronized private fun focusSettingsChanged(share: Boolean, follow: Boolean) {
        if (share != lastFocusShare) {
            lastFocusShare = share
            focusSync.shareChanged()
        }
        if (follow != lastFocusFollow) {
            lastFocusFollow = follow
            recordFocus(focusSync.followChanged())
        }
    }

    /** Android changed Do Not Disturb (the application's receiver calls this). */
    fun interruptionFilterChanged() = focusSync.localChanged()

    /** focus.state to one Mac, only while its latest map shows focus_sync_draft1. */
    private fun sendFocusState(deviceId: String, active: Boolean): Boolean {
        val current = registry.session(deviceId) ?: return false
        if (current.pairingKey == null || registry.state(deviceId)?.remoteFocusSync != true) return false
        val data = dev.bridgey.android.focus.focusStatePayload(active).toString().toByteArray(Charsets.UTF_8)
        scope.launch { sendEncrypted(current, "focus.state", data) }
        return true
    }

    /** focus.state from a Mac: decrypted, replay-checked, bounded; applied only when Follow is on. */
    private fun receiveFocusMessage(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        val id = message.messageId ?: return
        if (!current.acceptMessageId(id)) return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        // Strict JSON at most 256 bytes, as the Mac writes it (docs/protocol-contract.md).
        val active = dev.bridgey.android.focus.decodeFocusState(data) ?: return
        recordFocus(focusSync.remote(current.remoteDeviceId, active), current.remoteDeviceId)
    }

    private fun recordFocus(outcome: dev.bridgey.android.focus.FocusApply, deviceId: String? = null) {
        if (outcome == dev.bridgey.android.focus.FocusApply.IGNORED || outcome == dev.bridgey.android.focus.FocusApply.NO_CHANGE) return
        diagnostics.record("notifications", "focus_follow", outcome.name.lowercase(), device = deviceId)
    }

    /**
     * settings.* from a Mac (draft settings_sync_draft1): replay-checked and decrypted here; a payload that fails
     * decryption closes the session, as for folders. Bounds, rate limits and the rules are in the controller.
     */
    private fun receiveSettingsMessage(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        val id = message.messageId ?: return
        if (!current.acceptMessageId(id)) return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return)
            ?: return fail(current, "Invalid encrypted settings message")
        settingsSync.receive(current.remoteDeviceId, message.kind, id, data)
    }

    /** settings.* to one Mac, only while its latest map shows settings_sync_draft1. */
    private fun sendSettingsMessage(deviceId: String, kind: String, payload: JSONObject, messageId: String): Boolean {
        val current = registry.session(deviceId) ?: return false
        if (current.pairingKey == null || registry.state(deviceId)?.remoteSettingsSync != true) return false
        val data = payload.toString().toByteArray(Charsets.UTF_8)
        scope.launch(settingsLane) { sendEncrypted(current, kind, data, messageId = messageId) }
        return true
    }

    /** camera.request from a Mac: decrypted, replay-checked, bounded, then one open request per Mac. */
    private fun receiveCameraMessage(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        val id = message.messageId ?: return
        if (!current.acceptMessageId(id)) return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        if (data.size > dev.bridgey.android.camera.CAMERA_MESSAGE_MAX_BYTES) return
        val payload = strictJsonObject(data) ?: return
        val deviceId = current.remoteDeviceId
        when (val decision = camera.receive(deviceId, current.peerName, payload, isFeatureAvailable(BridgeyFeature.CAMERA, deviceId))) {
            dev.bridgey.android.camera.CameraDecision.Drop -> Unit
            is dev.bridgey.android.camera.CameraDecision.Refuse -> sendCameraStatus(deviceId, decision.requestId, decision.status)
            is dev.bridgey.android.camera.CameraDecision.Accept -> {
                val request = decision.request
                diagnostics.record("transfer", "camera_request", device = deviceId)
                scope.launch {
                    delay(dev.bridgey.android.camera.CAMERA_REQUEST_LIFETIME_MILLIS)
                    if (camera.finish(deviceId, request.requestId)) {
                        sendCameraStatus(deviceId, request.requestId, dev.bridgey.android.camera.CameraStatus.CANCELLED)
                        cameraEnded(request)
                    }
                }
                cameraRequested(request)
            }
        }
    }

    /** camera.status to the Mac that asked. */
    fun sendCameraStatus(deviceId: String, requestId: String, status: dev.bridgey.android.camera.CameraStatus): Boolean {
        val current = registry.session(deviceId) ?: return false
        if (current.pairingKey == null) return false
        val data = dev.bridgey.android.camera.cameraStatusPayload(requestId, status).toString().toByteArray(Charsets.UTF_8)
        scope.launch { sendEncrypted(current, "camera.status", data) }
        return true
    }

    /** The Mac's request ends without a photo (it disconnected, or the feature went off). */
    private fun endCameraRequest(deviceId: String) {
        camera.ended(deviceId)?.let { cameraEnded(it) }
    }

    /**
     * Sends the photo for an open request as an ordinary file, marked with `cameraRequestId`.
     * [onDone] runs once the transfer ends (true when the Mac saved it). False if nothing was queued.
     */
    fun sendCameraPhoto(request: dev.bridgey.android.camera.CameraRequest, uri: Uri, onDone: (Boolean) -> Unit): Boolean {
        if (camera.current(request.deviceId, request.requestId) == null) return false
        val transferId = queueFiles(listOf(uri), request.deviceId) { id ->
            cameraTransfers[id] = request.requestId
            cameraTransferDone[id] = onDone
        } ?: return false
        camera.finish(request.deviceId, request.requestId)
        return transferId.isNotEmpty()
    }

    /** A camera transfer ended: its callback runs once. */
    private fun cameraTransferEnded(transferId: String) {
        cameraTransfers.remove(transferId)
        val sent = cameraTransferSent.remove(transferId)
        cameraTransferDone.remove(transferId)?.invoke(sent)
    }

    // MARK: Phone screen to Mac (draft screen_draft1, docs/protocol.md "Phone screen to Mac")

    /** What the screen share hub hears from the sessions. */
    interface ScreenListener {
        /**
         * A request was accepted: ask the person (the Mac hears `waiting`, with `needs` when it is allowed without asking
         * but cannot be shown unattended), or start an unattended share (screen.start follows, no status).
         */
        fun requested(request: dev.bridgey.android.screen.ScreenRequest): dev.bridgey.android.screen.ScreenAnswer

        /** A request ended without an answer from the person (expired, Mac gone, feature off). */
        fun requestEnded(request: dev.bridgey.android.screen.ScreenRequest)

        /** screen.started, screen.ack or screen.stop from a Mac. */
        fun message(deviceId: String, message: dev.bridgey.android.screen.ScreenMacMessage)

        /** The Mac's session ended. */
        fun disconnected(deviceId: String)

        /** screen.input (phone_control_draft1), with the nonce of the session it arrived on. */
        fun input(deviceId: String, plaintext: ByteArray, connection: ByteArray)

        /** The switch changed here ([localOn]) or on the Mac ([remoteOn]) for a connected Mac. */
        fun policy(deviceId: String, localOn: Boolean, remoteOn: Boolean)

        /** True while this phone shares its screen with any Mac. */
        fun sharing(): Boolean
    }

    /** screen.request from a Mac: through the message ID window, bounded, then one open request per Mac. */
    private fun receiveScreenRequest(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        val id = message.messageId ?: return
        if (!current.acceptMessageId(id)) return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        val deviceId = current.remoteDeviceId
        val listener = screenListener
        val decision = screenRequests.receive(
            deviceId, current.peerName, data,
            enabled = settings.isEnabled(BridgeyFeature.SCREEN, deviceId), sharing = listener?.sharing() == true,
        )
        when (decision) {
            dev.bridgey.android.screen.ScreenRequestDecision.Drop -> Unit
            is dev.bridgey.android.screen.ScreenRequestDecision.Refuse -> sendScreenStatus(deviceId, decision.requestId, decision.status)
            is dev.bridgey.android.screen.ScreenRequestDecision.Accept -> {
                val request = decision.request
                diagnostics.record("remote", "screen_request", device = deviceId)
                scope.launch {
                    delay(dev.bridgey.android.screen.ScreenLimits.REQUEST_LIFETIME_MILLIS)
                    if (screenRequests.finish(deviceId, request.requestId)) screenListener?.requestEnded(request)
                }
                val answer = listener?.requested(request) ?: dev.bridgey.android.screen.ScreenAnswer.Waiting()
                if (answer is dev.bridgey.android.screen.ScreenAnswer.Waiting) {
                    sendScreenStatus(deviceId, request.requestId, dev.bridgey.android.screen.ScreenStatus.WAITING, answer.needs)
                }
            }
        }
    }

    /**
     * screen.started, screen.ack and screen.stop: decrypted here, outside the message ID window (the stream's
     * own sequence guards replays). Malformed or undecryptable ones are dropped and the session stays.
     */
    private fun receiveScreenStream(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        val decoded = dev.bridgey.android.screen.decodeScreenMacMessage(message.kind, data) ?: return
        screenListener?.message(current.remoteDeviceId, decoded)
    }

    /** The pinned identity key of a trusted device (phone control grants are bound to it). */
    fun pinnedIdentityKey(deviceId: String): String? = trust.identityKey(deviceId)

    /** The Mac shows phone_control_draft1 and screen sharing is available with it. */
    fun macShowsPhoneControl(deviceId: String): Boolean =
        !isAgent(deviceId) && isFeatureAvailable(BridgeyFeature.SCREEN, deviceId) && registry.state(deviceId)?.remotePhoneControl == true

    /** features.update to [deviceId] again (a phone control grant changed). */
    fun refreshFeatureState(deviceId: String) {
        val current = registry.session(deviceId) ?: return
        scope.launch { sendFeatureState(current) }
    }

    /** features.update to every connected device again (Unattended access changed). */
    fun refreshFeatureStateForAll() = registry.connectedIds().forEach(::refreshFeatureState)

    /** Both ends show phone_control_draft1 (and screen_draft1) for [deviceId]. */
    fun phoneControlAvailable(deviceId: String): Boolean =
        !isAgent(deviceId) && isFeatureAvailable(BridgeyFeature.SCREEN, deviceId) && registry.state(deviceId)?.remotePhoneControl == true &&
            phoneControlAdvertised(deviceId)

    /**
     * screen.input: the contract packet, outside the message ID window (its own seq guards replays), handed on with the
     * nonce of the session it arrived on: the packet cannot name its own sender. Undecryptable ones are dropped.
     */
    private fun receiveScreenInput(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        if (!phoneControlAvailable(current.remoteDeviceId)) return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        if (data.size > dev.bridgey.android.control.PhoneControlLimits.INPUT_MAX_BYTES) return
        screenListener?.input(current.remoteDeviceId, data, dev.bridgey.android.display.ScreenControl.connectionNonce(key, current.id))
    }

    /** screen.status to the Mac that asked. */
    fun sendScreenStatus(
        deviceId: String,
        requestId: String,
        status: dev.bridgey.android.screen.ScreenStatus,
        needs: dev.bridgey.android.screen.ScreenNeeds? = null,
    ): Boolean {
        val current = registry.session(deviceId) ?: return false
        if (current.pairingKey == null) return false
        val data = dev.bridgey.android.screen.screenStatusPayload(requestId, status, needs).toString().toByteArray(Charsets.UTF_8)
        scope.launch { sendEncrypted(current, dev.bridgey.android.screen.ScreenKinds.STATUS, data) }
        return true
    }

    /**
     * The way a stream reaches [deviceId]'s current session, or null when it is not connected or screen sharing
     * is not available with it. Bound to that session: after a reconnect the stream's sends fail and it ends.
     * Blocking; call it off the main thread.
     */
    fun screenLink(deviceId: String): dev.bridgey.android.screen.ScreenLink? {
        val current = registry.session(deviceId) ?: return null
        if (current.pairingKey == null || !isFeatureAvailable(BridgeyFeature.SCREEN, deviceId)) return null
        val nonce = dev.bridgey.android.display.ScreenControl.connectionNonce(current.pairingKey ?: return null, current.id)
        return object : dev.bridgey.android.screen.ScreenLink {
            override val connection: ByteArray get() = nonce.copyOf()

            override fun sendJson(kind: String, payload: JSONObject): Boolean =
                sendEncrypted(current, kind, payload.toString().toByteArray(Charsets.UTF_8))

            override fun sendFrame(plaintext: ByteArray): Boolean {
                if (!registry.isActive(current)) return false
                val sessionKey = current.pairingKey ?: return false
                val encrypted = Crypto.encrypt(sessionKey, plaintext)
                return current.sendStream(
                    Message(kind = dev.bridgey.android.screen.ScreenKinds.FRAME, sessionId = current.id, nonce = encrypted.nonce, ciphertext = encrypted.ciphertext),
                )
            }
        }
    }

    /** The request is answered by the person (shared or declined): its notification and timer no longer matter. */
    fun finishScreenRequest(deviceId: String, requestId: String): Boolean = screenRequests.finish(deviceId, requestId)

    /** The connected Macs this phone may share with now, by device ID with their names. */
    fun screenTargets(): List<Pair<String, String>> =
        registry.connectedIds().filter { isFeatureAvailable(BridgeyFeature.SCREEN, it) }
            .mapNotNull { id -> registry.session(id)?.let { id to it.peerName } }

    /** The selected Mac when screen sharing is available with it, else the only Mac it is available with. */
    fun screenTarget(): Pair<String, String>? {
        val targets = screenTargets()
        val selected = registry.target(selectedDeviceId)
        return targets.firstOrNull { it.first == selected } ?: targets.singleOrNull()
    }

    private fun screenPolicyChanged(deviceId: String) {
        val localOn = settings.isEnabled(BridgeyFeature.SCREEN, deviceId)
        val remoteOn = registry.state(deviceId)?.remoteFeatures?.get(BridgeyFeature.SCREEN) == true
        if (!localOn || !remoteOn) screenRequests.ended(deviceId)?.let { screenListener?.requestEnded(it) }
        screenListener?.policy(deviceId, localOn, remoteOn)
    }

    // MARK: Mac screen to phone (draft screen_control_draft1, docs/protocol.md "Mac screen to phone")

    /** What the viewer hub hears from the sessions. */
    interface DisplayListener {
        /** display.status, through the shared message ID window. */
        fun status(deviceId: String, plaintext: ByteArray)

        /** display.start: [link] is that Mac's current session. */
        fun start(deviceId: String, plaintext: ByteArray, link: dev.bridgey.android.display.DisplayLink)

        /** display.stats, display.geometry, display.control or display.stop. */
        fun stream(deviceId: String, kind: String, plaintext: ByteArray)

        /** One display.frame plaintext, on the session's reader thread: must not block. */
        fun frame(deviceId: String, plaintext: ByteArray)

        fun disconnected(deviceId: String)

        /** The feature may have changed here or on the Mac for a connected Mac. */
        fun policy(deviceId: String)
    }

    /** display.status: through the message ID window, only while the feature is on with that Mac. */
    private fun receiveDisplayStatus(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        val id = message.messageId ?: return
        if (!current.acceptMessageId(id)) return
        if (!isFeatureAvailable(BridgeyFeature.SCREEN_CONTROL, current.remoteDeviceId)) return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        displayListener?.status(current.remoteDeviceId, data)
    }

    /**
     * The stream's JSON messages: decrypted here, outside the message ID window (the stream's own sequence guards
     * replays). Malformed or undecryptable ones are dropped and the session stays.
     */
    private fun receiveDisplayStream(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        if (!isFeatureAvailable(BridgeyFeature.SCREEN_CONTROL, current.remoteDeviceId)) return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        val listener = displayListener ?: return
        if (message.kind == dev.bridgey.android.display.DisplayKinds.START) {
            listener.start(current.remoteDeviceId, data, displayLink(current))
        } else {
            listener.stream(current.remoteDeviceId, message.kind, data)
        }
    }

    /** display.frame: decrypted on the reader thread and handed on; the hub never blocks it. */
    private fun receiveDisplayFrame(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        val listener = displayListener ?: return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        listener.frame(current.remoteDeviceId, data)
    }

    /** The way the viewer reaches [current]: every write checks that it is still that Mac's session. */
    private fun displayLink(current: Session): dev.bridgey.android.display.DisplayLink {
        val nonce = dev.bridgey.android.display.ScreenControl.connectionNonce(current.pairingKey ?: ByteArray(32), current.id)
        return object : dev.bridgey.android.display.DisplayLink {
            override val connection: ByteArray get() = nonce.copyOf()

            override fun send(kind: String, payload: ByteArray): Boolean {
                // Only to a Mac whose latest map shows the key; this phone's own switch going off still lets the stop go.
                if (registry.state(current.remoteDeviceId)?.remoteFeatures?.get(BridgeyFeature.SCREEN_CONTROL) != true) return false
                return sendEncrypted(current, kind, payload)
            }
        }
    }

    /** What the viewer hub needs from the sessions. */
    fun displayHost(): dev.bridgey.android.display.DisplayHost = object : dev.bridgey.android.display.DisplayHost {
        override fun link(deviceId: String): dev.bridgey.android.display.DisplayLink? {
            val current = registry.session(deviceId) ?: return null
            if (current.pairingKey == null || !isFeatureAvailable(BridgeyFeature.SCREEN_CONTROL, deviceId)) return null
            return displayLink(current)
        }

        override fun available(deviceId: String): Boolean =
            registry.session(deviceId)?.pairingKey != null && isFeatureAvailable(BridgeyFeature.SCREEN_CONTROL, deviceId)

        override fun enabledHere(deviceId: String): Boolean = settings.isEnabled(BridgeyFeature.SCREEN_CONTROL, deviceId)

        override fun record(event: String, deviceId: String, detail: String) = recordRemoteControlEvent(event, deviceId, detail)

        override fun log(message: String) = BridgeyLogging.i(LogCategory.REMOTE_CONTROL, message)
    }

    /** The connected Macs whose screen this phone may see now, by device ID with their names. */
    fun displayTargets(): List<Pair<String, String>> =
        registry.connectedIds().filter { isFeatureAvailable(BridgeyFeature.SCREEN_CONTROL, it) }
            .mapNotNull { id -> registry.session(id)?.let { id to it.peerName } }

    /** actions.run to one Mac, only while its latest map shows mac_actions_draft1. */
    private fun sendActionsPayload(deviceId: String, kind: String, payload: JSONObject): Boolean {
        val current = registry.session(deviceId) ?: return false
        if (current.pairingKey == null || !isFeatureAvailable(BridgeyFeature.MAC_ACTIONS, deviceId)) return false
        val data = payload.toString().toByteArray(Charsets.UTF_8)
        if (data.size > dev.bridgey.android.actions.MacActionsClient.MAX_RESULT_BYTES) return false
        scope.launch { sendEncrypted(current, kind, data) }
        return true
    }

    /** actions.catalog and actions.result (draft mac_actions_draft1): decrypted, replay-checked, bounded. */
    private fun receiveActionsMessage(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        val id = message.messageId ?: return
        if (!current.acceptMessageId(id)) return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        val limit = if (message.kind == "actions.catalog") {
            dev.bridgey.android.actions.MacActionsClient.MAX_CATALOG_BYTES
        } else {
            dev.bridgey.android.actions.MacActionsClient.MAX_RESULT_BYTES
        }
        if (data.size > limit) return
        // Strict JSON, as the Mac writes it (docs/protocol-contract.md).
        val payload = strictJsonObject(data) ?: return
        macActions.receive(current.remoteDeviceId, message.kind, payload)
    }

    /** Quick actions (links, media) go to the selected device. */
    private fun sendQuickPayload(kind: String, payload: JSONObject): Boolean = sendQuickPayloadTo(sessionFor(null), kind, payload)

    /** A quick payload to [current]; answers go back on the session the request came in on. */
    private fun sendQuickPayloadTo(current: Session?, kind: String, payload: JSONObject): Boolean {
        if (current == null || current.pairingKey == null) return false
        val data = payload.toString().toByteArray(Charsets.UTF_8)
        scope.launch {
            if (kind == "quick.request") {
                val feature = BridgeyFeature.entries.firstOrNull { it.key == payload.optString("feature") }
                if (feature == null || !isFeatureAvailable(feature, current.remoteDeviceId)) return@launch
            }
            sendEncrypted(current, kind, data)
        }
        return true
    }

    private fun receiveQuickPayload(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        val id = message.messageId ?: return
        if (!current.acceptMessageId(id)) return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        if (data.size > if (message.kind == "media.state") 32768 else 8192) return
        val payload = runCatching { JSONObject(data.toString(Charsets.UTF_8)) }.getOrNull() ?: return
        if (message.kind == "quick.request") {
            val raw = payload.opt("sequence")
            if (raw !is Int && raw !is Long) return
            val sequence = (raw as Number).toLong()
            if (!current.quickSequence.accept(payload.optString("feature"), sequence)) return
        }
        // A guest's quick request is a link, within the rate; it is kept for the person and never opens by itself.
        if (current.guest && message.kind == "quick.request" &&
            (payload.optString("feature") != BridgeyFeature.LINKS.key || !guestUsage(current.remoteDeviceId).note(SystemClock.elapsedRealtime()))
        ) return
        if (message.kind == "quick.request" && payload.optString("feature") == BridgeyFeature.MEDIA.key) {
            receivePhoneMediaCommand(current, payload)
            return
        }
        if (message.kind == "media.state") {
            // Each Mac has its own player: keep its state, show the selected device's.
            current.media = payload
            MacMediaState.parse(payload)?.let { state -> mutableDeviceMedia.update { it + (current.remoteDeviceId to state) } }
            if (registry.target(selectedDeviceId) != current.remoteDeviceId) return
        }
        quickActions.receive(message.kind, payload, current.remoteDeviceId) { kind, reply -> sendQuickPayloadTo(current, kind, reply) }
    }

    /**
     * Forwards permitted notification/call state, with one chosen alert presenter when smart routing
     * is on and quiet history on compatible other Macs. [onDelivered] runs after sending, with the devices that
     * received it, and only when one did.
     */
    fun sendNotification(
        packageName: String,
        applicationName: String,
        notificationId: String,
        title: String,
        text: String,
        timestamp: Long,
        actions: List<ForwardedNotificationAction> = emptyList(),
        applicationIcon: String? = null,
        callType: String? = null,
        smsDefaultApp: Boolean = false,
        redacted: Boolean? = null,
        smsReply: Boolean = false,
        smsThreadId: Long? = null,
        emailApp: Boolean = false,
        preview: String? = null,
        detectSmsCodeCandidate: Boolean = false,
        phoneRead: kotlinx.coroutines.Deferred<dev.bridgey.android.codes.PhoneRead>? = null,
        alertEventId: String? = null,
        onDelivered: ((List<dev.bridgey.android.routing.NotificationRecipient>) -> Unit)? = null,
    ): Unit = synchronized(notificationDispatchLock) {
        val ticket = notificationAlertRoutes.plan(notificationId, eventId = alertEventId.takeIf { callType == null }) {
            suggestedDevice(BridgeyFeature.NOTIFICATIONS).deviceId
        } ?: return@synchronized
        val targets = notificationTargets(ticket.owner)
        // A Mac with Calls off still sees the call, but gets no Answer, Decline or Hang Up.
        fun payload(callsEnabled: Boolean) = JSONObject()
            .put("packageName", packageName.take(256))
            .put("applicationName", applicationName.take(128))
            .put("notificationId", notificationId.take(512))
            .put("title", title.take(1_024))
            .put("text", text.take(8_192))
            .put("timestamp", timestamp)
            .apply {
                if (applicationIcon != null && applicationIcon.length <= MAX_NOTIFICATION_ICON_BASE64_LENGTH) {
                    put("applicationIcon", applicationIcon)
                }
                if (callType in setOf("incoming", "ongoing", "screening", "unknown")) {
                    put("callType", callType)
                }
                // Draft sms_codes_draft1: lets the Mac look for a code, or say Android hid the text.
                put("smsDefaultApp", smsDefaultApp)
                if (smsDefaultApp && redacted != null) put("redacted", redacted)
            }
            .put("actions", JSONArray().apply {
                forwardedActionsFor(actions, callType != null, callsEnabled).take(4).forEach { action ->
                    put(JSONObject()
                        .put("actionToken", action.token)
                        .put("title", action.title.take(64))
                        .put("allowsReply", action.allowsReply))
                }
            })
        // Text messages (sms_draft1): only a Mac that shows the key hears that it can reply by SMS.
        // Codes from email (email_codes_draft1): only a Mac that shows the key gets emailApp, redacted and preview.
        fun body(callsEnabled: Boolean, sms: Boolean, email: Map<String, Any>, presentation: String?): ByteArray = payload(callsEnabled).apply {
            if (presentation != null) put("presentation", presentation)
            if (presentation != null && ticket.eventId != null) put("eventId", ticket.eventId)
            if (sms) {
                put("smsReply", true)
                smsThreadId?.takeIf { it >= 1 }?.let { put("smsThreadId", it) }
            }
            email.forEach { (key, value) -> put(key, value) }
        }.toString().toByteArray()
        val smsCapable = smsDefaultApp && smsReply
        scope.launch(notificationLane) {
            val delivered = dispatchNotification(ticket, targets, allDevices = false,
                current = { notificationAlertRoutes.current(ticket) },
                deviceId = { it.remoteDeviceId }, send = send@{ current, alert ->
                    if (!registry.isActive(current) || !isFeatureAvailable(BridgeyFeature.NOTIFICATIONS, current.remoteDeviceId)) return@send false
                    val supportsRouting = current.envelopeKey != null && registry.state(current.remoteDeviceId)?.remoteNotificationRouting == true
                    if (!alert && !supportsRouting) return@send false
                    val callsEnabled = callType == null || settings.isEnabled(BridgeyFeature.CALLS, current.remoteDeviceId)
                    val sms = smsCapable && isFeatureAvailable(BridgeyFeature.SMS, current.remoteDeviceId)
                    val email = dev.bridgey.android.codes.emailPayloadFields(emailApp, preview, redacted,
                        registry.state(current.remoteDeviceId)?.remoteEmailCodes == true, settings.state.value.emailCodes)
                    val sent = sendEncrypted(current, "notifications.post", body(callsEnabled, sms, email,
                        if (supportsRouting) { if (alert) "alert" else "quiet" } else null))
                    if (sent) BridgeyLogging.line(dev.bridgey.android.codes.forwardedNotificationLogLine(
                        BridgeyLogging.policy, applicationName, packageName, smsDefaultApp, title, text))
                    sent
                })
            if (delivered.isNotEmpty()) {
                onDelivered?.invoke(dev.bridgey.android.routing.notificationRecipients(
                    ticket, delivered, allDevices = false, deviceId = { it.remoteDeviceId }, deviceName = { it.peerName },
                ))
            }
            // No receiver and revoked/dead receivers must not suppress permitted detector/cloud fallback.
            // This executes after notification dispatch on the same lane and uses its exact recipients.
            if (detectSmsCodeCandidate && notificationAlertRoutes.current(ticket)) {
                agents.smsCandidate(notificationId, title, applicationName, text, timestamp, phoneRead) { notificationReaderLinks(delivered) }
            }
        }
    }

    /**
     * Retracts a mirrored notification on every Mac. [callEnded] marks a call the phone saw end, so
     * the Mac drops its call card at once instead of waiting for a re-post.
     */
    fun sendNotificationRemoved(notificationId: String, callEnded: Boolean = false) = synchronized(notificationDispatchLock) {
        notificationAlertRoutes.remove(notificationId)
        sendNotificationReference("notifications.remove", notificationId, callEnded)
    }

    fun hasNotificationRoute(notificationId: String): Boolean = notificationAlertRoutes.contains(notificationId)

    fun forgetNotificationRoute(notificationId: String) = synchronized(notificationDispatchLock) {
        notificationAlertRoutes.remove(notificationId)
    }

    /** Listener rebind reconciles against actual Android notifications, independent of its bounded indexes. */
    fun reconcileNotificationRoutes(activeIds: Set<String>, keepCall: (String) -> Boolean) = synchronized(notificationDispatchLock) {
        notificationAlertRoutes.retain(activeIds, keepCall).forEach { id -> sendNotificationReference("notifications.remove", id) }
    }

    /** Call lifecycle event for the exported diagnostics: public tokens only, never caller or app. */
    fun recordCallDiagnostic(event: String, reason: String) {
        diagnostics.record("call", event, detail = reason)
    }

    /** Remote control session start or end, for Logcat and diagnostics (category remote). */
    fun recordRemoteControlEvent(event: String, deviceId: String, detail: String) {
        BridgeyLogging.i(LogCategory.REMOTE_CONTROL, "REMOTE $event peer=${deviceId.take(8)} detail=$detail")
        diagnostics.record("remote", event, device = deviceId, detail = detail)
    }

    /** Settings > Privacy > Logging > Clear logs: the diagnostics log on this phone. */
    fun clearDiagnostics() {
        diagnostics.clear()
    }

    private fun sendNotificationReference(kind: String, notificationId: String, callEnded: Boolean = false) {
        if (notificationId.isBlank()) return
        val targets = broadcastTargets(BridgeyFeature.NOTIFICATIONS)
        if (targets.isEmpty()) return
        val payload = JSONObject()
            .put("notificationId", notificationId.take(512))
            .apply { if (callEnded) put("callEnded", true) }
            .toString()
            .toByteArray()
        scope.launch(notificationLane) { targets.forEach { sendEncrypted(it, kind, payload) } }
    }

    /** Find device: rings [deviceId] (null: the selected device). */
    fun findMac(deviceId: String? = null) {
        val current = sessionFor(deviceId) ?: return
        if (!isFeatureAvailable(BridgeyFeature.FIND_DEVICE, current.remoteDeviceId)) return
        scope.launch { sendFindCommand(current, "find.start") }
    }

    /** Stops this phone ringing and every device that rings. */
    fun stopFinding() {
        stopPhoneRinging()
        scope.launch {
            registry.connectedIds().forEach { id -> registry.session(id)?.let { sendFindCommand(it, "find.stop") } }
        }
    }

    /** Stops [deviceId] ringing (and this phone, when that device rang it). */
    fun stopFinding(deviceId: String) {
        if (phoneRingingFrom == deviceId) stopPhoneRinging()
        val current = registry.session(deviceId) ?: return
        scope.launch { sendFindCommand(current, "find.stop") }
    }

    private fun sendFindCommand(current: Session, kind: String): Boolean {
        if (kind == "find.start" && !isFeatureAvailable(BridgeyFeature.FIND_DEVICE, current.remoteDeviceId)) return false
        return sendEncrypted(current, kind, JSONObject().put("alertId", "active").toString().toByteArray())
    }

    private fun receiveFindCommand(current: Session, message: Message, start: Boolean) {
        // An agent's ring was admitted by its Ring your phone grant (receive).
        if (start && !current.agent && !settings.isEnabled(BridgeyFeature.FIND_DEVICE, current.remoteDeviceId)) return
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val plaintext = Crypto.decrypt(
            current.pairingKey!!,
            message.nonce ?: return fail(current, "Invalid encrypted find-device message"),
            message.ciphertext ?: return fail(current, "Invalid encrypted find-device message"),
        ) ?: return fail(current, "Invalid encrypted find-device message")
        if (runCatching { JSONObject(plaintext.toString(Charsets.UTF_8)).getString("alertId") }.isFailure) {
            return fail(current, "Invalid find-device message")
        }
        if (start) {
            val wasRinging = mutablePhoneRinging.value
            startPhoneRinging(current.remoteDeviceId)
            if (!wasRinging && mutablePhoneRinging.value) {
                activityListener?.invoke(PeerEvent(PeerActivity.FIND_PHONE_STARTED, current.remoteDeviceId, current.peerName))
            }
            if (current.agent) {
                agents.record(current.remoteDeviceId, dev.bridgey.android.agents.AuditAction.RING, dev.bridgey.android.agents.AuditOutcome.DELIVERED)
                if (phoneRingingFrom == current.remoteDeviceId) agentRingStarted(current)
            }
            sendFindCommand(current, if (mutablePhoneRinging.value) "find.started" else "find.stopped")
        } else if (current.agent) {
            // An agent stops only its own ring.
            stopAgentRing(current.remoteDeviceId)
            sendFindCommand(current, "find.stopped")
        } else {
            stopPhoneRinging()
            registry.update(current.remoteDeviceId) { it.copy(ringing = false) }
            publish()
            sendFindCommand(current, "find.stopped")
        }
        BridgeyLogging.i(LogCategory.GENERAL, "PLUGIN find-device ${if (start) "started" else "stopped"}")
    }

    private fun startPhoneRinging(fromDeviceId: String) {
        if (mutablePhoneRinging.value) return
        val uri = RingtoneManager.getDefaultUri(RingtoneManager.TYPE_ALARM)
            ?: RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE)
        val ringtone = RingtoneManager.getRingtone(appContext, uri) ?: return
        ringtone.audioAttributes = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_ALARM)
            .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
            .build()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) ringtone.isLooping = true
        findRingtone = ringtone
        phoneRingingFrom = fromDeviceId
        mutablePhoneRinging.value = true
        ringtone.play()
    }

    private fun stopPhoneRinging() {
        runCatching { findRingtone?.stop() }
        findRingtone = null
        phoneRingingFrom = null
        mutablePhoneRinging.value = false
    }

    /** Sends a file to [deviceId] (null: the selected device). */
    fun sendFile(uri: Uri, deviceId: String? = null) = sendFiles(listOf(uri), deviceId)

    /**
     * Files 2.0: whether [deviceId] (null: the selected device) receives folders from this phone (it advertised
     * folders_receive_draft1). The attach sheet's Folders tab and "Send folder" use it.
     */
    fun canSendFolders(deviceId: String? = null): Boolean {
        val target = sessionFor(deviceId)?.remoteDeviceId ?: return false
        return sendsFoldersTo(target)
    }

    /** Files 2.0: sends a whole folder to [deviceId] (null: the selected device), phone to Mac. */
    fun sendFolder(source: dev.bridgey.android.browse.FolderSource, deviceId: String? = null) {
        queueFolder(source, deviceId, null)
    }

    /** Explicit share acceptance; callback runs on Main and names the queued folder, or null. */
    fun sendFolderForShare(source: dev.bridgey.android.browse.FolderSource, deviceId: String, onQueued: (String?) -> Unit) {
        queueFolder(source, deviceId, onQueued)
    }

    private fun queueFolder(source: dev.bridgey.android.browse.FolderSource, deviceId: String?, onQueued: ((String?) -> Unit)?) {
        fun report(id: String?) { if (onQueued != null) scope.launch(Dispatchers.Main.immediate) { onQueued(id) } }
        val connectedSession = sessionFor(deviceId)
        if (connectedSession == null) {
            mutableFileTransferStatus.value = appContext.getString(R.string.folder_send_not_connected)
            report(null)
            return
        }
        val target = connectedSession.remoteDeviceId
        if (!sendsFoldersTo(target)) {
            mutableFileTransferStatus.value = appContext.getString(R.string.folder_send_unsupported, connectedSession.peerName)
            report(null)
            return
        }
        val peerName = connectedSession.peerName
        scope.launch {
            var accepted: String? = null
            try {
                val (root, releaseTree) = when (source) {
                    is dev.bridgey.android.browse.FolderSource.Tree -> {
                        val tree = Uri.parse(source.treeUri)
                        // A one-off grant: kept for resume after a restart, released when the folder ends.
                        val persisted = runCatching {
                            appContext.contentResolver.takePersistableUriPermission(tree, android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION)
                            true
                        }.getOrDefault(false)
                        val store = runCatching { dev.bridgey.android.folders.SafTreeStore(appContext.contentResolver, tree) }.getOrNull()
                        if (store == null) {
                            mutableFileTransferStatus.value = appContext.getString(R.string.folder_send_unreadable)
                            return@launch
                        }
                        val name = store.rootName() ?: "Folder"
                        dev.bridgey.android.folders.TreeSendNode.folder(store, store.rootId, name) to
                            source.treeUri.takeIf { persisted && placesStore.places.value.none { it.treeUri == source.treeUri } }
                    }
                    is dev.bridgey.android.browse.FolderSource.Place -> {
                        val place = placeDirectory.place(source.placeId)?.takeIf { it.available }
                        val store = place?.let { runCatching { it.open() }.getOrNull() }
                        val dirId = store?.let { runCatching { dev.bridgey.android.folders.resolveExistingPath(it, source.path) }.getOrNull() }
                        if (place == null || store == null || dirId == null) {
                            mutableFileTransferStatus.value = appContext.getString(R.string.folder_send_unreadable)
                            return@launch
                        }
                        val name = if (source.path.isEmpty()) place.label.substringAfterLast('/') else dev.bridgey.android.folders.FolderPaths.leaf(source.path)
                        dev.bridgey.android.folders.TreeSendNode.folder(store, dirId, name) to null
                    }
                }
                accepted = kotlinx.coroutines.withContext(Dispatchers.Main.immediate) {
                    val id = UUID.randomUUID().toString()
                    val treeUri = (source as? dev.bridgey.android.browse.FolderSource.Tree)?.treeUri
                    if (onQueued != null && !attachDraftStore.reserveFolder(treeUri, id)) {
                        mutableFileTransferStatus.value = appContext.getString(R.string.attach_draft_not_queued)
                        return@withContext null
                    }
                    try {
                        folderSender.sendReserved(id, target, peerName, root, releaseTree)
                        transferDevices[id] = target
                        id
                    } catch (error: Exception) {
                        if (onQueued != null) attachDraftStore.rejectReserved(id)
                        mutableFileTransferStatus.value = appContext.getString(R.string.folder_send_unreadable)
                        null
                    }
                }
            } finally { report(accepted) }
        }
    }

    /** The device accepts folders from this phone: it advertised folders_receive_draft1, and Files is on at both ends. */
    private fun sendsFoldersTo(deviceId: String): Boolean =
        registry.state(deviceId)?.remoteFoldersReceive == true && isFeatureAvailable(BridgeyFeature.FILES, deviceId)

    /** "Let other devices browse this phone" and Android 10 or newer (Files is checked per device). */
    private fun browseAllowedHere(): Boolean =
        settings.state.value.allowBrowseFromOtherDevices && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q

    /** files_browse_draft1 for [deviceId]. */
    private fun browseAllowedFor(deviceId: String): Boolean = browseAllowedHere() && settings.isEnabled(BridgeyFeature.FILES, deviceId)

    /** Files 2.0: the phone's photos and videos and its recent documents, for the attach sheet and the Mac. */
    var mediaLibrary: dev.bridgey.android.browse.MediaLibrary = dev.bridgey.android.browse.EmptyMediaLibrary
    var documentIndex: dev.bridgey.android.browse.DocumentIndex = dev.bridgey.android.browse.EmptyDocumentIndex

    /**
     * Adds files to [deviceId]'s outgoing queue (null: the selected device). Files are offered one
     * after another, each as its own transfer, so a failure or cancellation affects only that file.
     */
    fun sendFiles(uris: List<Uri>, deviceId: String? = null) {
        queueFiles(uris, deviceId)
    }

    /** Returns the whole batch before any transfer starts, so the sheet observes exactly its own files. */
    fun sendSharedFiles(uris: List<Uri>, deviceId: String, sessionId: String, admitted: (List<String>) -> Unit): Boolean =
        shareSessionId(deviceId) == sessionId && queueFiles(uris, deviceId, beforeBatch = admitted) != null

    /** Explicit shared text uses the normal clipboard acknowledgement and per-device grants. */
    fun sendSharedText(text: String, deviceId: String, sessionId: String, onResult: (ClipboardSendResult) -> Unit) {
        val target = sessionFor(deviceId)
        if (target == null) { onResult(ClipboardSendResult.NOT_CONNECTED); return }
        if (target.id != sessionId) { onResult(ClipboardSendResult.CONNECTION_LOST); return }
        if (trust.guest(deviceId) != null) return sendGuestText(target, text, onResult)
        sendClipboardContent(text, html = null, target = target, explicitShare = true, onResult = onResult)
    }

    /** All accepted IDs let a saved attach draft hand read grants to the actual queued transfers. */
    fun sendFilesForShare(uris: List<Uri>, deviceId: String): List<String> {
        var accepted = emptyList<String>()
        check(Looper.myLooper() == Looper.getMainLooper())
        queueFiles(uris, deviceId,
            admit = { files -> attachDraftStore.reserveFiles(files.map { it.second.toString() to it.first }) },
            beforeBatch = { accepted = it })
        return accepted
    }

    fun hasOutgoingFileSource(uri: Uri): Boolean = outgoingFileSources.values.contains(uri) || waitingFiles.owns(uri)

    /** A paired computer that is away: files for it can wait on this phone. Never a server. */
    fun filesCanWaitFor(deviceId: String): Boolean = registry.session(deviceId) == null && !isAgent(deviceId) &&
        deviceId in trust.trustedDeviceIds.value && settings.isEnabled(BridgeyFeature.FILES, deviceId)

    /** A dropped connection ended this file, and it goes again without a tap when the device is back. */
    fun resumesByItself(transferId: String): Boolean = settings.state.value.autoResumeFiles && interruptedFiles.containsKey(transferId)

    /** The computer is back: its waiting files join its queue under the same IDs. Returns those it could not queue. */
    private fun startWaitingFiles(deviceId: String, files: List<Pair<String, Uri>>): Set<String> {
        files.forEach { (id, uri) -> outgoingFileSources[id] = uri; transferDevices[id] = deviceId }
        val status = appContext.getString(R.string.file_queued)
        mutableFileTransfers.update { rows ->
            rows + files.mapNotNull { (id, _) -> rows[id]?.takeIf { it.active }?.let { id to it.copy(status = status, waiting = false) } }
        }
        val queue = fileSendQueues.getOrPut(deviceId) { FileSendQueue() }
        files.forEach { (id, uri) -> queue.enqueue(id, uri) }
        // Cancelled a moment ago, or the computer left again: neither may stay in the queue.
        val gone = registry.session(deviceId) == null
        val back = files.map { it.first }.filter { id -> (gone || mutableFileTransfers.value[id]?.active != true) && queue.removePending(id) }.toSet()
        back.forEach { outgoingFileSources.remove(it); transferDevices.remove(it) }
        refreshFileTransferSummary()
        startNextQueuedFile(deviceId)
        return back
    }
    fun hasOutgoingFolderSource(treeUri: String): Boolean = folderSender.ownsTree(treeUri)

    /**
     * Queues [uris]; [admit] may refuse the batch, then [beforeBatch] sees every ID and [beforeStart] the first before any transfer can start.
     * [retryOf] is the row this send replaces: the file keeps its name and its batch. Returns the first ID, or null.
     */
    private fun queueFiles(uris: List<Uri>, deviceId: String?, beforeBatch: ((List<String>) -> Unit)? = null, retryOf: FileTransferState? = null,
                           admit: ((List<Pair<String, Uri>>) -> Boolean)? = null, beforeStart: ((String) -> Unit)? = null): String? {
        if (uris.isEmpty()) return null
        val connectedSession = sessionFor(deviceId)
        if (connectedSession == null) {
            mutableFileTransferStatus.value = appContext.getString(R.string.file_status_not_connected)
            return null
        }
        val target = connectedSession.remoteDeviceId
        // A server only when the person chose it: without a device named, the selected one is never an agent.
        if (if (deviceId == null) !isFeatureAvailable(BridgeyFeature.FILES, target) else !canSendFilesTo(target)) {
            mutableFileTransferStatus.value = appContext.getString(R.string.file_status_off_somewhere)
            return null
        }
        val queuedAt = System.currentTimeMillis()
        val status = appContext.getString(R.string.file_queued)
        val sources = uris.distinct()
        val transferIds = sources.map { UUID.randomUUID().toString() }
        val batch = if (retryOf != null) retryOf.batch else outgoingBatch(transferIds)
        val queued = sources.mapIndexed { index, uri ->
            FileTransferState(
                id = transferIds[index],
                name = retryOf?.name ?: appContext.getString(R.string.file_selected_name),
                status = status,
                active = true,
                progressPercent = null,
                startedAtMillis = queuedAt + index,
                deviceId = target,
                deviceName = connectedSession.peerName,
                queued = true,
                outgoing = true,
                batch = batch,
            ) to uri
        }
        if (admit?.invoke(queued.map { it.first.id to it.second }) == false) {
            mutableFileTransferStatus.value = appContext.getString(R.string.attach_draft_not_queued)
            return null
        }
        queued.forEach { (transfer, uri) -> outgoingFileSources[transfer.id] = uri; transferDevices[transfer.id] = target }
        mutableFileTransfers.update { transfers -> transfers + queued.associate { (transfer, _) -> transfer.id to transfer } }
        queued.firstOrNull()?.let { (transfer, _) -> beforeStart?.invoke(transfer.id) }
        beforeBatch?.invoke(queued.map { it.first.id })
        val queue = fileSendQueues.getOrPut(target) { FileSendQueue() }
        queued.forEach { (transfer, uri) -> queue.enqueue(transfer.id, uri) }
        pruneTransferHistory()
        refreshFileTransferSummary(status)
        scope.launch {
            var photos = 0
            queued.forEach { (transfer, uri) ->
                val name = runCatching { displayName(uri) }.getOrNull() ?: return@forEach
                if (isPhotoName(name)) photos++
                mutableFileTransfers.update { transfers ->
                    val current = transfers[transfer.id]?.takeIf(FileTransferState::queued) ?: return@update transfers
                    transfers + (transfer.id to current.copy(name = name))
                }
            }
            // From here a killed process finds them again; a retry is remembered as the file it replaces.
            if (retryOf == null && settings.state.value.autoResumeFiles && target in resumePeers && !isAgent(target)) {
                waitingFiles.tracked(queued.mapNotNull { (transfer, uri) ->
                    if (cameraTransfers.containsKey(transfer.id)) null else mutableFileTransfers.value[transfer.id]?.takeIf { it.active }?.let { it to uri }
                })
            }
            if (batch != null && retryOf == null && photos == queued.size) mutableFileTransfers.update { markPhotos(it, batch.id) }
        }
        startNextQueuedFile(target)
        return queued.firstOrNull()?.first?.id
    }

    private fun displayName(uri: Uri): String? =
        appContext.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
            if (!cursor.moveToFirst()) return@use null
            cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME).takeIf { it >= 0 }?.let(cursor::getString)?.take(255)
        }

    private fun startNextQueuedFile(deviceId: String) {
        val queue = fileSendQueues[deviceId] ?: return
        if (registry.session(deviceId) == null) return
        if (!canSendFilesTo(deviceId)) {
            stopFileQueue(deviceId, appContext.getString(R.string.file_status_off_somewhere))
            return
        }
        // Up to 4 single files at once while parallel files are on with the device (files_parallel_draft1), else one.
        queue.capacity = if (registry.session(deviceId)?.parallelFiles == true) PARALLEL_FILES else 1
        while (true) {
            val (transferId, uri) = queue.startNext() ?: return
            startFile(transferId, uri, deviceId)
        }
    }

    private fun finishQueuedFile(transferId: String) {
        val deviceId = transferDevices[transferId] ?: return
        if (fileSendQueues[deviceId]?.finish(transferId) == true) startNextQueuedFile(deviceId)
    }

    /** Ends every file of [deviceId] that has not started yet with the given status. They remain retryable. */
    private fun stopFileQueue(deviceId: String, status: String) {
        fileSendQueues[deviceId]?.removeAllPending()?.forEach { removeFileTransfer(it, status, TransferEnd.FAILED) }
    }

    private fun startFile(transferId: String, uri: Uri, deviceId: String) {
        val connectedSession = registry.session(deviceId)
        if (connectedSession == null) {
            removeFileTransfer(transferId, appContext.getString(R.string.file_status_interrupted_retry), TransferEnd.INTERRUPTED)
            finishQueuedFile(transferId)
            return
        }
        val peer = connectedSession.peerName
        diagnostics.record("transfer", "send_started")
        updateFileTransfer(transferId, mutableFileTransfers.value[transferId]?.name ?: appContext.getString(R.string.file_selected_name), appContext.getString(R.string.file_status_preparing), true)
        val job = scope.launch {
            val resolver = appContext.contentResolver
            val metadata = runCatching {
                var name = "file"
                var size = -1L
                resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { cursor ->
                    if (cursor.moveToFirst()) {
                        cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME).takeIf { it >= 0 }?.let { name = cursor.getString(it) ?: name }
                        cursor.getColumnIndex(OpenableColumns.SIZE).takeIf { it >= 0 && !cursor.isNull(it) }?.let { size = cursor.getLong(it) }
                    }
                }
                Triple(name.take(255), resolver.getType(uri) ?: "application/octet-stream", size)
            }.getOrElse {
                updateFileTransfer(transferId, appContext.getString(R.string.file_selected_name), appContext.getString(R.string.file_status_unreadable), false)
                return@launch
            }
            if (metadata.third < 0) {
                mutableFileTransferStatus.value = appContext.getString(R.string.file_status_no_size)
                updateFileTransfer(transferId, metadata.first, mutableFileTransferStatus.value!!, false)
                return@launch
            }
            // 10 GiB, or 256 GiB when both show files_large_draft1: an oversize file fails here, before it is read.
            val limit = FileLimits.maximum(connectedSession.largeFiles)
            if (metadata.third > limit) {
                mutableFileTransferStatus.value = appContext.getString(R.string.file_status_too_large, FileLimits.gigabytes(limit))
                updateFileTransfer(transferId, metadata.first, mutableFileTransferStatus.value!!, false)
                return@launch
            }

            updateRunningTransfer(transferId, metadata.first, appContext.getString(R.string.file_status_preparing_name, metadata.first))
            // The SHA-256 at every 1 MiB from the same pass, so a files.resume is checked without reading the file again.
            val hashed = runCatching {
                resolver.openInputStream(uri)?.use { input ->
                    RunningHash.of(input, ByteArray(FILE_CHUNK_SIZE)) { coroutineContext.ensureActive() }
                } ?: error("File unavailable")
            }.getOrElse {
                mutableFileTransferStatus.value = appContext.getString(R.string.file_status_unreadable)
                updateFileTransfer(transferId, metadata.first, mutableFileTransferStatus.value!!, false)
                return@launch
            }
            // Its length changed while it was read (a download still running): the hash describes no file to send.
            if (hashed.second != metadata.third) {
                mutableFileTransferStatus.value = appContext.getString(R.string.file_status_changed)
                updateFileTransfer(transferId, metadata.first, mutableFileTransferStatus.value!!, false)
                return@launch
            }
            val hash = Base64.encodeToString(hashed.first, Base64.NO_WRAP)

            // files_resume_draft1: a file over one block to a device that shows the key may resume what it kept.
            val resumable = FileResume.resumable(metadata.third) && connectedSession.resumeFiles
            val resume = if (resumable) OutgoingResume(metadata.third, hashed.first, hashed.third, resumeAnswerWindowMillis) else null
            resume?.let { outgoingResumes[transferId] = it }
            val offerPayload = fileOfferPayload(transferId, metadata.first, metadata.second, metadata.third, hash, cameraTransfers[transferId], resumable)
                .toString().toByteArray()
            val offer = Crypto.encrypt(connectedSession.pairingKey!!, offerPayload)
            val accepted = CompletableDeferred<Boolean>()
            pendingFileAccepts[transferId] = accepted
            // The row says "waiting" before the offer leaves: an answer can arrive (and end the file) at once, and a
            // later "waiting" would leave the row active after the file had already ended.
            offeredFiles += transferId
            connectedSession.personsFiles += transferId
            updateRunningTransfer(transferId, metadata.first, appContext.getString(R.string.file_status_waiting, peer))
            if (!registry.isActive(connectedSession) || !connectedSession.send(Message(
                    kind = "files.offer",
                    sessionId = connectedSession.id,
                    messageId = UUID.randomUUID().toString(),
                    transferId = transferId,
                    nonce = offer.nonce,
                    ciphertext = offer.ciphertext,
                ))) {
                pendingFileAccepts.remove(transferId)
                mutableFileTransferStatus.value = appContext.getString(R.string.file_status_connection_lost)
                updateFileTransfer(transferId, metadata.first, mutableFileTransferStatus.value!!, false)
                return@launch
            }
            // A resumable offer waits 120 seconds, and longer while the receiver says it is still re-reading its partial.
            val answered = if (resume == null) {
                withTimeoutOrNull(10_000) { accepted.await() }
                    // The other end is asking its person (guest.wait): one longer wait, never more.
                    ?: if (transferId in guestWaits) withTimeoutOrNull(GuestRules.ASK_WAIT_MILLIS) { accepted.await() } else null
            } else {
                var got: Boolean? = null
                while (got == null) {
                    val left = resume.waitUntil - nowMonotonicMillis()
                    if (left <= 0) break
                    got = withTimeoutOrNull(left) { accepted.await() }
                }
                got
            }
            if (answered != true) {
                pendingFileAccepts.remove(transferId)
                if (transferId in cancelledTransferIds || outgoingFileJobs[transferId] == null) return@launch
                // A late accept would leave the other end holding a transfer nobody sends: tell it to let go.
                abandonOffered(transferId)
                updateFileTransfer(transferId, metadata.first, appContext.getString(R.string.file_status_refused, peer), false)
                return@launch
            }

            // files.resume: the receiver keeps the first bytes; files.resume.ack says where chunks start.
            val answer = resume?.answer
            val completed = CompletableDeferred<Boolean>()
            pendingFileCompletions[transferId] = completed
            val fast = connectedSession.fastTransfers
            val sent = runCatching {
                val (input, startAt) = openSourceAt(uri, answer?.first ?: 0L)
                if (answer != null) {
                    val reason = if (startAt == answer.first) answer.second else "unreadable"
                    check(sendEncrypted(connectedSession, "files.resume.ack", FileResume.ackPayload(transferId, startAt, reason), transferId = transferId))
                    BridgeyLogging.i(LogCategory.FILES, "FILE resume transfer=${transferId.take(8)} offset=$startAt reason=${reason ?: "none"}")
                }
                if (startAt > 0) {
                    updateRunningTransfer(transferId, metadata.first, appContext.getString(R.string.file_status_continuing,
                        android.text.format.Formatter.formatShortFileSize(appContext, startAt)))
                }
                input.use {
                    if (fast) {
                        // Binary frames of 256 KiB in a byte window that follows the link (FastTransfer.kt). With
                        // parallel files on, the device's files in progress share one window, each file allowed one
                        // chunk while none of its own are unacknowledged.
                        val shared = connectedSession.parallelFiles
                        val pacer = if (shared) connectedSession.sharedFilePacer else TransferPacer(fast = true, initialWindow = connectedSession.lastFastWindow)
                        val paced = transferId.takeIf { shared }
                        val job = coroutineContext[Job]
                        outgoingPacers[transferId] = pacer
                        try {
                            val buffer = ByteArray(pacer.chunkSize)
                            var total = startAt
                            var sequence = 0L
                            val progress = TransferProgress(appContext, metadata.third, startAt)
                            while (true) {
                                coroutineContext.ensureActive()
                                val count = input.readFully(buffer)
                                if (count <= 0) break
                                check(pacer.waitForRoom(count, id = paced) { job?.isActive == false })
                                pacer.didSend(transferId, sequence, count)
                                check(connectedSession.sendFast(FastFrame.CHUNK_KIND, transferId, sequence++, buffer, count))
                                total += count
                                progress.status((total - pacer.unacknowledgedBytes).coerceAtLeast(0))?.let {
                                    updateRunningTransfer(transferId, metadata.first, appContext.getString(R.string.file_status_sending, metadata.first, it))
                                }
                            }
                            check(pacer.waitForAll(id = paced) { job?.isActive == false })
                            connectedSession.lastFastWindow = pacer.window
                        } finally {
                            outgoingPacers.remove(transferId)
                            // A shared window outlives this file: what it left unacknowledged no longer counts.
                            if (shared) pacer.forget(transferId)
                        }
                    } else {
                        val buffer = ByteArray(FILE_CHUNK_SIZE)
                        var total = startAt
                        var sequence = 0L
                        val progress = TransferProgress(appContext, metadata.third, startAt)
                        while (true) {
                            coroutineContext.ensureActive()
                            val count = input.read(buffer)
                            if (count < 0) break
                            val encrypted = Crypto.encrypt(connectedSession.pairingKey!!, buffer.copyOf(count))
                            check(connectedSession.send(Message(
                                kind = "files.chunk",
                                sessionId = connectedSession.id,
                                messageId = UUID.randomUUID().toString(),
                                transferId = transferId,
                                sequence = sequence++,
                                nonce = encrypted.nonce,
                                ciphertext = encrypted.ciphertext,
                            )))
                            total += count
                            progress.status(total)?.let {
                                updateRunningTransfer(transferId, metadata.first, appContext.getString(R.string.file_status_sending, metadata.first, it))
                            }
                        }
                    }
                    updateRunningTransfer(transferId, metadata.first, appContext.getString(R.string.file_status_verifying, metadata.first, peer))
                }
                confirmingFiles += transferId
                waitingFiles.confirming(transferId)
                val completionPayload = Crypto.encrypt(
                    connectedSession.pairingKey!!,
                    JSONObject().put("transferId", transferId).put("sha256", hash).toString().toByteArray(),
                )
                check(connectedSession.send(Message(
                    kind = "files.complete",
                    sessionId = connectedSession.id,
                    messageId = UUID.randomUUID().toString(),
                    nonce = completionPayload.nonce,
                    ciphertext = completionPayload.ciphertext,
                )))
            }.isSuccess
            if (!sent) {
                pendingFileCompletions.remove(transferId)
                // A write that failed because the connection dropped is an interruption, not a failure: the disconnect
                // handling (a moment behind the socket) ends this transfer as interrupted, so it can resume.
                if (connectedSession.closed || !registry.isActive(connectedSession)) delay(1_000)
                if (transferId in cancelledTransferIds || outgoingFileJobs[transferId] == null) return@launch
                if (resume != null) {
                    // A resumable file that stopped moving (no acknowledgement for 10 s, or the socket failed) was
                    // interrupted, not refused: the receiver keeps what it has until its own timeout or the end of the
                    // session, so no files.cancel, which would delete it. It goes again on reconnect, or with Retry.
                    markTransferCancelled(transferId)
                    if (deviceId in resumePeers) keepInterrupted(listOfNotNull(mutableFileTransfers.value[transferId]))
                    removeFileTransfer(transferId, appContext.getString(R.string.file_status_interrupted_retry), TransferEnd.INTERRUPTED)
                    showWaitingToContinue()
                    return@launch
                }
                // The other end accepted this file and is waiting for the rest: tell it the transfer is over.
                abandonOffered(transferId)
                updateFileTransfer(transferId, metadata.first, appContext.getString(R.string.file_status_failed), false)
                return@launch
            }
            if (withTimeoutOrNull(15_000) { completed.await() } == true) {
                outgoingFileSources.remove(transferId)
                outgoingOwnershipChanged()
                if (cameraTransfers.containsKey(transferId)) cameraTransferSent.add(transferId)
                updateFileTransfer(transferId, metadata.first, appContext.getString(R.string.file_status_saved_on, metadata.first, peer), false, TransferEnd.SENT)
                diagnostics.record("transfer", "send_completed")
            } else {
                pendingFileCompletions.remove(transferId)
                if (transferId in cancelledTransferIds || outgoingFileJobs[transferId] == null) return@launch
                updateFileTransfer(transferId, metadata.first, appContext.getString(R.string.file_status_unconfirmed, peer), false)
            }
        }
        outgoingFileJobs[transferId] = job
        job.invokeOnCompletion {
            outgoingFileJobs.remove(transferId, job)
            offeredFiles.remove(transferId)
            guestWaits.remove(transferId)
            confirmingFiles.remove(transferId)
            connectedSession.personsFiles -= transferId
            outgoingResumes.remove(transferId)
            cameraTransferEnded(transferId)
            finishQueuedFile(transferId)
        }
    }

    /**
     * Opens a file to send from [offset] (files_resume_draft1): the stream and where it really starts. A source that
     * cannot skip that far (shorter now, or unreadable) starts again from byte zero, and files.resume.ack says so.
     */
    private fun openSourceAt(uri: Uri, offset: Long): Pair<java.io.InputStream, Long> {
        val resolver = appContext.contentResolver
        if (offset > 0) {
            val input = resolver.openInputStream(uri) ?: error("File unavailable")
            if (runCatching { skipFully(input, offset) }.getOrDefault(false)) return input to offset
            runCatching { input.close() }
        }
        return (resolver.openInputStream(uri) ?: error("File unavailable")) to 0L
    }

    /** Skips exactly [count] bytes (a file channel seeks; a provider's pipe reads them). False at the end of the stream. */
    private fun skipFully(input: java.io.InputStream, count: Long): Boolean {
        var left = count
        val scratch = ByteArray(64 * 1024)
        while (left > 0) {
            val skipped = input.skip(left)
            if (skipped > 0) {
                left -= skipped
                continue
            }
            val read = input.read(scratch, 0, minOf(scratch.size.toLong(), left).toInt())
            if (read < 0) return false
            left -= read
        }
        return true
    }

    /** This phone stops a file it offered and the other end may hold: one files.cancel, and late frames are ignored. */
    private fun abandonOffered(transferId: String) {
        markTransferCancelled(transferId)
        val current = transferDevices[transferId]?.let(registry::session) ?: return
        if (registry.isActive(current)) current.send(Message(kind = "files.cancel", sessionId = current.id, transferId = transferId))
    }

    private fun armStallSweep() {
        synchronized(this) {
            if (stallSweep?.isActive == true) return
            stallSweep = scope.launch {
                while (isActive) {
                    delay(TransferStall.SWEEP_MILLIS)
                    failStalledTransfers(System.currentTimeMillis())
                    if (mutableFileTransfers.value.values.none { it.active && it.kind == TransferKind.FILE }) break
                }
            }
        }
    }

    /**
     * Safety net: an accepted single file (either direction) with no progress for [TransferStall.TIMEOUT_MILLIS] is
     * failed, the other end is told to stop, and the row says why, with Retry where this phone still has the file.
     */
    internal fun failStalledTransfers(nowMillis: Long) {
        val tracked = incomingFiles.keys.toSet() + offeredFiles - guestWaits
        for (transferId in TransferStall.stalledIds(mutableFileTransfers.value.values, tracked, nowMillis)) {
            // A timeout, not a cancel: a resumable partial stays for a later attempt (the sender is still told to stop).
            incomingFiles.remove(transferId)?.let { endIncoming(it, keep = true) }
            abandonOffered(transferId)
            outgoingFileJobs.remove(transferId)?.cancel()
            pendingFileAccepts.remove(transferId)?.complete(false)
            pendingFileCompletions.remove(transferId)?.complete(false)
            removeFileTransfer(transferId, appContext.getString(R.string.file_transfer_stalled), TransferEnd.FAILED)
            diagnostics.record("transfer", "stalled", "failed")
            BridgeyLogging.i(LogCategory.FILES, "FILE stalled transfer=${transferId.take(8)}")
        }
    }

    /** The Save to… answer for a waiting folder. */
    fun answerFolderDestination(folderTransferId: String, answer: dev.bridgey.android.folders.DestinationAnswer) =
        folders.answerDestination(folderTransferId, answer)

    /** The conflict answer for a waiting folder (Merge, Replace, New folder or Cancel). */
    fun answerFolderConflict(folderTransferId: String, choice: dev.bridgey.android.folders.ConflictChoice) =
        folders.answerConflict(folderTransferId, choice)

    fun cancelFileTransfer(transferId: String) {
        if (folders.cancel(transferId)) return
        if (folderSender.cancel(transferId)) return
        if (mutableFileTransfers.value[transferId]?.kind == TransferKind.FOLDER) {
            // An interrupted folder: cancel means it no longer resumes. Completed files stay, its cut-off file goes.
            mutableFileTransfers.value[transferId]?.deviceId?.let { tellCancelled(it, folder = true, transferId) }
            folders.giveUp(transferId)
            mutableFileTransfers.update { it - transferId }
            transferDevices.remove(transferId)
            refreshFileTransferSummary()
            return
        }
        val queueDevice = transferDevices[transferId]
        if (queueDevice != null && fileSendQueues[queueDevice]?.removePending(transferId) == true) {
            endCancelled(transferId)
            return
        }
        val current = transferDevices[transferId]?.let(registry::session)
        markTransferCancelled(transferId)
        if (current != null) {
            scope.launch {
                repeat(3) { attempt ->
                    if (registry.isActive(current)) current.send(Message(kind = "files.cancel", sessionId = current.id, transferId = transferId))
                    if (attempt < 2) delay(250)
                }
            }
        }
        outgoingFileJobs.remove(transferId)?.cancel()
        incomingFiles.remove(transferId)?.let { endIncoming(it, keep = false) }
        pendingFileAccepts.remove(transferId)?.complete(false)
        pendingFileCompletions.remove(transferId)?.complete(false)
        interruptedFiles.remove(transferId)
        endCancelled(transferId)
    }

    /**
     * Cancelled here on purpose: nothing to retry, so the source and its read grant go. Last, after the send's own work
     * was stopped: a failure that work still reports must find the source, or the stream would list it as failed.
     */
    private fun endCancelled(transferId: String) {
        if (outgoingFileSources.remove(transferId) != null) outgoingOwnershipChanged()
        removeFileTransfer(transferId, appContext.getString(R.string.file_status_cancelled))
        diagnostics.record("transfer", "cancelled")
    }

    fun cancelFileTransfer() = cancelFileTransfers(mutableFileTransfers.value.values.filter { it.active }.map { it.id })

    /** Waiting files first: cancelling the one that runs would start the next. */
    fun cancelFileTransfers(transferIds: List<String>) {
        val rows = mutableFileTransfers.value
        transferIds.sortedBy { rows[it]?.queued != true }.forEach { cancelFileTransfer(it) }
    }

    /** Retries to the same device the file first went to. */
    fun retryFileTransfer(transferId: String) {
        scope.launch(Dispatchers.Main.immediate) {
            val row = mutableFileTransfers.value[transferId]
            if (folderSender.owns(transferId)) {
                val folderDevice = row?.deviceId ?: return@launch
                // Offline, the folder resumes as soon as its device is back: Retry brings it back now.
                if (registry.session(folderDevice) == null) retryNow(folderDevice)
                else if (sendsFoldersTo(folderDevice)) folderSender.deviceReady(folderDevice)
                return@launch
            }
            val uri = outgoingFileSources[transferId] ?: return@launch
            val deviceId = transferDevices[transferId] ?: row?.deviceId
            if (deviceId == null || registry.session(deviceId) == null) {
                // An interrupted file stays interrupted, so it still goes by itself on reconnect, also when the device came
                // back and left again before this ran.
                if (row?.outcome == TransferEnd.INTERRUPTED && row.deviceId in resumePeers) {
                    interruptedFiles.putIfAbsent(transferId, InterruptedFile(row.deviceId!!, System.currentTimeMillis()))
                }
                removeFileTransfer(transferId, appContext.getString(R.string.file_status_reconnect),
                    if (row?.outcome == TransferEnd.INTERRUPTED) TransferEnd.INTERRUPTED else TransferEnd.FAILED)
                return@launch
            }
            if (!canSendFilesTo(deviceId)) {
                removeFileTransfer(transferId, appContext.getString(R.string.file_status_off_somewhere), TransferEnd.FAILED)
                return@launch
            }
            // Keep F1's source until its read lease has moved to F2, before F2 can start.
            val replacement = queueFiles(listOf(uri), deviceId, retryOf = row,
                admit = { files -> attachDraftStore.replaceFileTransfer(transferId, files.single().first) }) ?: return@launch
            check(replacement != transferId)
            waitingFiles.replaced(transferId, replacement)
            mutableFileTransfers.update { it - transferId }
            outgoingFileSources.remove(transferId)
            transferDevices.remove(transferId)
            interruptedFiles.remove(transferId)
            reconcileAttachDraftOwnership()
            diagnostics.record("transfer", "retry_started")
        }
    }

    fun diagnosticsReport(): String {
        val stateName = when (mutableState.value) {
            PairingState.Idle -> "idle"
            is PairingState.Connecting -> "connecting"
            is PairingState.WaitingForAllow -> "waiting_for_allow"
            is PairingState.Verification -> "verification"
            is PairingState.Paired -> "paired"
            is PairingState.Connected -> "connected"
            is PairingState.Failed -> "failed"
        }
        val localFeatures = BridgeyFeature.entries.associateWith { settings.isEnabled(it, null) }
        return diagnostics.report(
            appContext, stateName, mutableFileTransfers.value.values, localFeatures, mutableRemoteFeatures.value,
            devices = diagnosticDevices(),
            power = PowerFacts.summary(appContext),
        )
    }

    /** Dismiss on one card: that transfer goes, every other keeps its Retry and its automatic resume. */
    fun dismissTransfer(id: String) {
        scope.launch(Dispatchers.Main.immediate) {
            val row = mutableFileTransfers.value[id]
            if (row?.active != false) return@launch
            // Cancel on one that waits to go on: it is given up on both devices.
            if (row.outcome == TransferEnd.INTERRUPTED) {
                if (row.kind == TransferKind.FOLDER) cancelFileTransfer(id)
                else if (interruptedFiles.containsKey(id)) row.deviceId?.let { tellCancelled(it, folder = false, id) }
            }
            outgoingFileSources.remove(id)
            transferDevices.remove(id)
            interruptedFiles.remove(id)
            mutableFileTransfers.update { leaveBatch(it, id) - id }
            reconcileAttachDraftOwnership()
            refreshFileTransferSummary()
        }
    }

    fun clearTransferHistory() {
        scope.launch(Dispatchers.Main.immediate) {
            val inactiveIds = mutableFileTransfers.value.values.filterNot(FileTransferState::active).map(FileTransferState::id)
            inactiveIds.forEach { outgoingFileSources.remove(it); transferDevices.remove(it); interruptedFiles.remove(it) }
            mutableFileTransfers.value = mutableFileTransfers.value.filterValues(FileTransferState::active)
            reconcileAttachDraftOwnership()
            refreshFileTransferSummary()
        }
    }

    fun stop() {
        pause()
        attachDraftObserver?.let { appContext.getSharedPreferences(dev.bridgey.android.ui.attach.AttachDraftOwner.PREFERENCES, Context.MODE_PRIVATE)
            .unregisterOnSharedPreferenceChangeListener(it) }
        attachDraftObserver = null
        scope.cancel()
    }

    /** Bridgey turned off: every session closes and nothing redials. */
    fun pause() {
        callQuietRunning = false
        scope.launch(Dispatchers.Main.immediate) {
            callQuietHub.stop()
            callQuietSources.update(false)
            phoneMedia.stop()
        }
        reconnecting = false
        synchronized(discoveryLock) {
            discoveryRestartTask?.cancel()
            discoveryRestartTask = null
            discoveryWindowStart = null
        }
        pairingSlot.locked {
            pairingSession = null
            pairingGeneration++
            allowWaitStartedAt = null
            allowRetryJob?.cancel()
            parkedPairing = null
            crossedTarget = null
        }
        registry.clear().forEach { current ->
            if (current.agent) agents.sessionEnded(current.remoteDeviceId, current.agentSessionToken)
            current.close()
        }
        notificationAlertRoutes.clear()
        stopPhoneRinging()
        clearPingStatus()
        devicePresence.clear()
        presenceExpiry.values.forEach(Job::cancel)
        presenceExpiry.clear()
        presenceChanged()
        quickActions.reset()
        mutableDeviceMedia.value = emptyMap()
        macActions.reset()
        clipboardSessionEnded(null)
        server?.close()
        server = null
        acceptJob?.cancel()
        acceptJob = null
        pendingClipboardSends.keys.toList().forEach { takePendingClip(it)?.invoke(ClipboardSendResult.NOT_CONNECTED) }
        pendingFileAccepts.values.forEach { it.complete(false) }
        pendingFileAccepts.clear()
        pendingFileCompletions.values.forEach { it.complete(false) }
        pendingFileCompletions.clear()
        // Quitting: resumable partials stay for a later attempt, the rest go.
        incomingFiles.values.forEach { endIncoming(it, keep = true) }
        incomingFiles.clear()
        folders.deviceGone(null)
        rememberInterrupted(null)
        interruptFileQueue()
        outgoingFileJobs.values.forEach(Job::cancel)
        outgoingFileJobs.clear()
        mutableFileTransfers.value = recoverInterruptedTransfers(mutableFileTransfers.value, appContext.getString(R.string.file_status_interrupted_retry))
        showWaitingToContinue()
        refreshFileTransferSummary(appContext.getString(R.string.file_status_interrupted))
        mutablePairingFlow.value = PairingState.Idle
        publish()
    }

    /** Reset: every session closes, then every saved device goes, so none is saved again by a session that was open. */
    fun resetPairings() {
        pause()
        trust.clear()
    }

    /** Recomputes the per-device list and the aggregate flows (selected device, any ringing). */
    private fun publish() {
        synchronized(publishLock) {
            val list = registry.connections().filter { registry.session(it.deviceId)?.accountOnly != true }
            mutableConnections.value = list
            val targetId = targetId()
            val target = list.firstOrNull { it.deviceId == targetId }
            mutableState.value = target?.let { PairingState.Connected(it.deviceId, it.peerName) } ?: mutablePairingFlow.value
            mutableRemoteFeatures.value = target?.state?.remoteFeatures ?: defaultFeatureState()
            mutableRemoteBattery.value = target?.state?.battery
            mutableRemoteClipboardFiles.value = target?.state?.remoteClipboardFiles == true
            mutableMacRinging.value = list.any { it.state.ringing }
            if (targetId != publishedTarget) {
                publishedTarget = targetId
                quickActions.targetChanged(targetId?.let(registry::session)?.media)
            }
        }
    }

    /** One device's session ended: only its state, transfers and clipboard fetches go, and its reconnect starts. */
    private fun deviceDisconnected(deviceId: String, reason: String, agentSessionToken: String) {
        scope.launch(Dispatchers.Main.immediate) { callQuietHub.disconnected(deviceId); phoneMedia.peersChanged() }
        dev.bridgey.android.connect.ConnectTiming.mark("app.disconnected", deviceId, reason)
        cancelTransfers(deviceId)
        dropGuestFiles(deviceId)
        clipboardSessionEnded(deviceId)
        failPendingClips(deviceId)
        if (phoneRingingFrom == deviceId) stopPhoneRinging()
        agentRingStops.remove(deviceId)?.cancel()
        if (pendingPing?.first == deviceId) clearPingStatus()
        if (isAgent(deviceId)) agents.sessionEnded(deviceId, agentSessionToken)
        macActions.sessionEnded(deviceId)
        mutableDeviceMedia.update { it - deviceId }
        devicePresence.remove(deviceId)
        presenceExpiry.remove(deviceId)?.cancel()
        presenceChanged()
        focusSync.sessionEnded(deviceId)
        speedTest.disconnected(deviceId)
        settingsSync.sessionEnded(deviceId)
        endCameraRequest(deviceId)
        screenRequests.ended(deviceId)?.let { screenListener?.requestEnded(it) }
        screenListener?.disconnected(deviceId)
        displayListener?.disconnected(deviceId)
        updates?.disconnected(deviceId)
        if (smsPeers.remove(deviceId)) sms.peerGone(deviceId)
        if (dialerPeers.remove(deviceId)) dialer.peerGone(deviceId)
        dev.bridgey.android.phonebook.Book.entries.forEach { if (phonebookPeers.remove(deviceId to it)) phonebook.peerGone(deviceId, it) }
        health.disconnected(deviceId, reason, System.currentTimeMillis())
        syncConnectPeers()
        // The power state at the moment of the drop: Doze, screen, saver, standby bucket, exemption.
        diagnostics.record("transport", "disconnected", reason, device = deviceId, detail = PowerFacts.summary(appContext))
        BridgeyLogging.i(LogCategory.CONNECTION, "TRANSPORT disconnected peerId=${deviceId.take(8)} reason=$reason")
        publish()
        if (!reconnecting || deviceId !in trust.dialled()) return
        reconnect.disconnected(deviceId)
        synchronized(discoveryLock) { discoveryWindowStart = SystemClock.elapsedRealtime() }
        armDiscoveryRestart()
    }

    private fun handle(
        socket: Socket,
        initiatedLocally: Boolean,
        peerHint: String?,
        manual: Boolean = false,
        dialDeviceId: String? = null,
        tunnel: dev.bridgey.android.connect.TunnelInfo? = null,
        target: PairingTarget? = null,
        generation: Int? = null,
        invite: dev.bridgey.android.agents.AgentInvite? = null,
        upgradeDial: Boolean = false,
    ) {
        val current = runCatching {
            socket.keepAlive = true
            socket.tcpNoDelay = true
            // A tunnel is kept alive by QUIC (15 s on NATed paths) and ICE checks; the session heartbeat over it
            // only needs to catch a dead peer, so it runs less often and spares the radio on mobile data.
            socket.soTimeout = (if (tunnel != null) TUNNEL_HEARTBEAT_INTERVAL_MILLIS else ReconnectPolicy.HEARTBEAT_INTERVAL_MILLIS).toInt()
            Session(socket, scope) { current, kind, payload -> sendEncrypted(current, kind, payload) }
        }.getOrElse {
            runCatching { socket.close() }
            dialDeviceId?.let { id -> if (upgradeDial) lanUpgrade.dialEnded(id, upgraded = false, reason = "socket_setup") else reconnect.dialEnded(id) }
            return
        }
        current.mayLeave = { kind -> guestMaySend(current, kind) }
        current.initiatedLocally = initiatedLocally
        current.accountPair = invite != null && inviteRun?.let { it.account && it.invite === invite } == true
        current.dialDeviceId = dialDeviceId
        current.lanUpgrade = upgradeDial
        current.tunnel = tunnel
        // Both ends see the same addresses, so both put this session in the same tier (duplicate rule).
        current.tier = sessionTier(tunnel != null, if (tunnel == null) socket.inetAddress?.hostAddress else null)
        current.invite = invite
        // Where the other end is: once it authenticates, the next reconnect can dial it there. A
        // tunnel's socket is the loopback bridge, never an address worth keeping.
        current.remoteHost = if (tunnel == null) socket.inetAddress?.hostAddress?.let(::normalizedHost) else null
        current.remotePort = socket.port
        if (!initiatedLocally && tunnel != null) {
            // A tunnel: the core already capped unauthenticated inbound tunnels per source address and in all,
            // so it does not use (or fill) the LAN connection caps below.
            registry.addPending(current, initiatedLocally = false)
        } else if (!initiatedLocally) {
            BridgeyLogging.i(LogCategory.CONNECTION, "TRANSPORT inbound connection address=${current.remoteHost?.let(::addressTag) ?: "unknown"}")
            // Connections that have not authenticated yet are capped, in all and per address.
            val admitted = registry.addPendingIf(current, initiatedLocally = false) { pendingSessions ->
                admitsPendingConnection(pendingSessions.filterNot { it.initiatedLocally }.map { it.remoteHost }, current.remoteHost)
            }
            if (!admitted) {
                BridgeyLogging.w(LogCategory.CONNECTION, "TRANSPORT inbound connection refused: too many unauthenticated connections")
                diagnostics.record("transport", "inbound_refused", "pending_limit")
                current.close()
                return
            }
        }
        current.tagSender = localDeviceId
        current.target = target
        if (manual && initiatedLocally) {
            // Where the user's own pairing dial landed: a crossed offer from that device may come from there.
            pairingSlot.locked { if (generation == null || generation == pairingGeneration) crossedTarget?.note(current.remoteHost) }
        }
        if (initiatedLocally) registry.addPending(current, initiatedLocally)
        if (manual) {
            // The user's pairing owns the prompt from the start; a cancel or newer pairing meanwhile wins.
            val owned = pairingSlot.locked { (generation == null || generation == pairingGeneration).also { if (it) pairingSession = current } }
            if (!owned) {
                registry.remove(current)
                current.close()
                return
            }
        }
        if (initiatedLocally) {
            current.peerName = peerHint ?: "Mac"
            current.keyPair = Crypto.generateKeyPair()
            current.localEphemeralKey = Crypto.encodePublicKey(current.keyPair!!)
            current.id = UUID.randomUUID().toString()
            // A user's reconnect to a trusted device checks that the answer comes from that device.
            // Paired, that is: a device that may only say something about the list is paired with a code like any other.
            val reconnectTo = target?.deviceId?.takeIf { !target.forceCommit && trust.savedKey(it) != null }
            // A tunnel's dial is a background reconnect to the paired device the core reached. An invite tunnel's
            // label names no device: the pairing over it is a first pairing with whoever holds the invite.
            val tunnelPeer = tunnel?.peer?.takeIf { invite == null }
            current.expectedDeviceId = dialDeviceId ?: reconnectTo ?: tunnelPeer
            // A first pairing commits to its key and reveals it after the answer (protocol 2); a reconnect to a
            // trusted device sends the key, because that device's pinned identity signature authenticates it.
            val backgroundTrusted = (dialDeviceId ?: tunnelPeer)?.let { trust.identityKey(it) != null } ?: false
            if (!manual && !PairingRules.backgroundDialAllowed(backgroundTrusted)) {
                // Forgotten since this reconnect was scheduled: no offer, no pairing.
                BridgeyLogging.i(LogCategory.CONNECTION, "RECONNECT dial dropped: no longer trusted peer=${dialDeviceId?.take(8)}")
                current.dropReason = "not_trusted"
                current.close()
            }
            current.committed = PairingRules.diallerCommits(userStarted = manual, targetTrusted = !manual || reconnectTo != null)
            if (!current.closed) current.send(
                Message(
                    kind = "pairing.offer",
                    sessionId = current.id,
                    deviceId = localDeviceId,
                    deviceName = localDeviceName,
                    publicKey = current.localEphemeralKey.takeUnless { current.committed },
                    targetDeviceId = dialDeviceId ?: reconnectTo ?: tunnelPeer,
                    commitment = if (current.committed) SessionSecurity.commitment(current.id, current.localEphemeralKey) else null,
                    protocolVersion = SessionSecurity.PROTOCOL_VERSION,
                    platform = current.ownInvitePlatform,
                ),
            )
        }
        // Its own timer as well as the read loop's checks: bytes that never end a frame keep the read waiting.
        val watchdog = scope.launchPendingWatchdog(
            settled = { current.closed || registry.isActive(current) },
            expired = { pendingExpired(current, SystemClock.elapsedRealtime()) },
            onExpire = {
                expire(current)
                current.close()
            },
        )
        val result = runCatching {
            while (true) {
                try {
                    if (current.closed) break
                    when (val frame = current.frames.next() ?: break) {
                        is ProtocolFrame.Json -> {
                            current.lastReceivedAtMillis = SystemClock.elapsedRealtime()
                            val message = Message.decode(frame.text)
                            if (admitFrame(current, message)) {
                                receive(current, message)
                                // A frame that ended the session (a cancel) is the last one read: frames already buffered
                                // behind it, such as an answer in the same write, never reach a dead session.
                                if (current.closed) break
                            } else if (current.droppedFrames >= MAX_DROPPED_FRAMES) {
                                current.dropReason = "unauthenticated_frames"
                                break
                            }
                        }
                        is ProtocolFrame.Binary -> {
                            // Read only once the session is authenticated on protocol 2 (FastTransfer.kt).
                            val context = current.binaryContext ?: continue
                            // Like a frame with a bad envelope tag: a forged, damaged, reflected or replayed frame is
                            // dropped and counted, whatever its kind (the kind is in the associated data); 16 close the
                            // session. A genuine frame of a kind this version does not know is skipped.
                            val payload = runCatching { openFastFrameBody(frame.kind, frame.body, context.key, context.remote, frame.size) }.getOrNull()
                            val known = frame.kind == FastFrame.CHUNK_KIND || frame.kind == FastFrame.SPEED_KIND
                            val reason = when {
                                payload == null -> "bad_binary_tag"
                                !known -> continue
                                !current.fastReplay.accept(payload) -> "binary_replay"
                                else -> null
                            }
                            if (reason == null) {
                                current.lastReceivedAtMillis = SystemClock.elapsedRealtime()
                                receiveFast(current, payload!!)
                            } else if (dropFrame(current, reason)) {
                                current.dropReason = "unauthenticated_frames"
                                break
                            }
                        }
                    }
                    // The handshake deadline holds even while the other end keeps sending.
                    if (!current.closed && !registry.isActive(current) && pendingExpired(current, SystemClock.elapsedRealtime())) {
                        expire(current)
                        break
                    }
                } catch (_: SocketTimeoutException) {
                    if (current.closed) break
                    val now = SystemClock.elapsedRealtime()
                    if (registry.isActive(current)) {
                        if (heartbeatExpired(
                                supported = current.heartbeatSupported,
                                lastReceivedAtMillis = current.lastReceivedAtMillis,
                                nowMillis = now,
                                timeoutMillis = if (current.tunnel != null) TUNNEL_HEARTBEAT_TIMEOUT_MILLIS else ReconnectPolicy.HEARTBEAT_TIMEOUT_MILLIS,
                            )
                        ) {
                            BridgeyLogging.w(LogCategory.CONNECTION, "TRANSPORT heartbeat timed out peerId=${current.remoteDeviceId.take(8)}")
                            current.dropReason = "heartbeat_timeout"
                            break
                        }
                        val pingId = UUID.randomUUID().toString()
                        health.heartbeatSent(current.remoteDeviceId, pingId, SystemClock.elapsedRealtime())
                        if (!current.send(Message(
                                kind = "heartbeat.ping",
                                sessionId = current.id,
                                messageId = pingId,
                            ))
                        ) {
                            current.dropReason = "send_failed"
                            break
                        }
                        reconnect.stillConnected(current.remoteDeviceId)
                    } else if (pendingExpired(current, now)) {
                        expire(current)
                        break
                    }
                }
            }
        }
        watchdog.cancel()
        // Why it ended: set on purpose (heartbeat, replaced, user), else from the socket.
        val reason = current.dropReason ?: result.exceptionOrNull()?.let(::socketDropReason) ?: if (current.closed) "closed" else "closed_by_peer"
        current.close()
        dialFinished(current, reason)
        val deviceId = registry.remove(current)
        when {
            deviceId != null -> deviceDisconnected(deviceId, reason, current.agentSessionToken)
            pairingSession === current -> {
                if (result.exceptionOrNull() != null) BridgeyLogging.w(LogCategory.CONNECTION, "PAIRING disconnected before confirmation")
                manualPairingEnded(current)
            }
            current.dialDeviceId != null && !current.authenticated && reason != "duplicate" && !current.lanUpgrade -> {
                // A reconnect that never authenticated: the schedule tries again.
                val dialed = current.dialDeviceId!!
                BridgeyLogging.i(LogCategory.CONNECTION, "RECONNECT dial failed peer=${dialed.take(8)} reason=$reason")
                diagnostics.record("reconnect", "dial_failed", reason, device = dialed)
            }
        }
    }

    /**
     * The user's pairing socket closed before it authenticated: wait for Allow pairing and dial again, pair with a code
     * when the device no longer trusts this phone, or show why it failed.
     */
    private fun manualPairingEnded(current: Session) {
        if (current.invite != null) {
            // An invite pairing has one tunnel: no Allow pairing to wait for, no second dial.
            endInvite(inviteRun)
            val failure = current.failure ?: if (current.answered) PairingFailure.CONNECTION_LOST else PairingFailure.INVITE_UNREACHED
            lastInvite = lastInvite?.takeIf { it.second == null }
            return failPairing(current, failure)
        }
        if (resumeParkedPairing(current)) return
        val target = current.target
        val waiting = allowWaitStartedAt != null
        val failure = current.failure ?: if (current.initiatedLocally && current.committed && !current.answered) {
            PairingFailure.NO_ANSWER
        } else {
            PairingFailure.CONNECTION_LOST
        }
        // Waiting for Allow pairing only ever applies before the other end answered; later it is a plain failure.
        val beforeAnswer = PairingRules.beforeAnswer(current.answered, current.pairingKey != null, current.prompted)
        when {
            target != null && beforeAnswer && current.remoteCancelReason == PairingCancelReason.NOT_ARMED -> {
                // This phone kept its own dial, yet that device is not armed for it either: it does not know this
                // phone's ID, so its offer gets the usual card and Allow pairing here (no two-minute stall).
                val fellBack = pairingSlot.locked { pairingSession === current && current.committed && crossedTarget?.ownDialNotArmed() == true }
                if (fellBack) {
                    BridgeyLogging.i(LogCategory.CONNECTION, "PAIRING crossed: the other device does not know this phone, usual rules")
                    diagnostics.record("pairing", "crossed", "fell_back", device = target.deviceId)
                }
                if (!pairingSlot.releaseIf(current)) return
                scheduleAllowRetry(target)
            }
            target != null && current.remoteCancelReason == PairingCancelReason.NOT_TRUSTED && !current.committed -> {
                if (!pairingSlot.releaseIf(current)) return
                BridgeyLogging.i(LogCategory.CONNECTION, "PAIRING ${current.peerName} no longer trusts this phone: pairing with a code")
                startPairing(target.copy(forceCommit = true), waiting = false)
            }
            // While waiting for Allow pairing, an attempt that got no answer or dropped just tries again.
            target != null && waiting && beforeAnswer &&
                failure in setOf(PairingFailure.NO_ANSWER, PairingFailure.CONNECTION_LOST, PairingFailure.TIMEOUT) -> {
                if (!pairingSlot.releaseIf(current)) return
                scheduleAllowRetry(target)
            }
            else -> failPairing(current, failure)
        }
    }

    /** The pending deadline passed: a code nobody finished (the other end hears `timeout`), or a handshake that stalled. */
    private fun expire(current: Session) {
        current.failure = when {
            current.prompted -> {
                current.send(Message(kind = "pairing.cancel", sessionId = current.id, reason = PairingCancelReason.TIMEOUT))
                PairingRules.timeoutFailure(current.localConfirmed, current.remoteConfirmed)
            }
            current.initiatedLocally && current.committed && !current.answered -> PairingFailure.NO_ANSWER
            else -> PairingFailure.TIMEOUT
        }
        current.dropReason = "handshake_timeout"
        BridgeyLogging.w(LogCategory.CONNECTION, "PAIRING timed out")
    }

    /** A dial is over (connected, lost the duplicate rule or failed): it no longer blocks the next attempt. */
    private fun dialFinished(current: Session, reason: String? = null) {
        val dialed = current.dialDeviceId ?: return
        if (current.dialFinished.getAndSet(true)) return
        if (!current.lanUpgrade) return reconnect.dialEnded(dialed)
        // On the LAN now: this dial's session won, or the other end's LAN dial did at the same time.
        val upgraded = registry.session(dialed)?.tier == SessionTier.LAN
        val outcome = when {
            registry.isActive(current) -> "accepted"
            upgraded -> "peer_dial"
            else -> reason ?: current.dropReason ?: "closed"
        }
        lanUpgrade.dialEnded(dialed, upgraded, outcome)
    }

    /**
     * Only pairing frames reach [receive] before authentication; after it, frames must belong to this session
     * and, on protocol 2, carry a valid envelope tag from the other end. See [PairingRules.admitFrame].
     */
    private fun admitFrame(current: Session, message: Message): Boolean {
        val key = current.envelopeKey
        val verdict = PairingRules.admitFrame(
            kind = message.kind,
            authenticated = registry.isActive(current),
            sameSession = message.sessionId == current.id,
            hasEnvelopeKey = key != null,
            tagged = message.tag != null,
            tagValid = { key != null && SessionSecurity.tagMatches(key, current.remoteDeviceId, message) },
        )
        val reason = when (verdict) {
            FrameVerdict.ADMIT -> return true
            FrameVerdict.UNAUTHENTICATED -> "unauthenticated"
            FrameVerdict.BAD_TAG -> "bad_tag"
            FrameVerdict.PAIRING_AFTER_AUTHENTICATION -> "pairing_after_authentication"
        }
        if (current.droppedFrames++ == 0) {
            BridgeyLogging.w(LogCategory.CONNECTION, "TRANSPORT frame dropped kind=${message.kind.take(32)} reason=$reason")
            diagnostics.record("protocol", "frame_dropped", reason)
        }
        return false
    }

    /** A binary frame dropped (FastTransfer.kt), counted with the frames dropped for bad tags; true when the session must close. */
    private fun dropFrame(current: Session, reason: String): Boolean {
        if (current.droppedFrames++ == 0) {
            BridgeyLogging.w(LogCategory.CONNECTION, "TRANSPORT binary frame dropped reason=$reason")
            diagnostics.record("protocol", "frame_dropped", reason)
        }
        return current.droppedFrames >= MAX_DROPPED_FRAMES
    }

    /** Session key in place: protocol 2 on both ends also turns on envelope tags. */
    private fun applyPairingMaterial(current: Session, material: Crypto.PairingMaterial) {
        current.code = material.code
        current.pairingKey = material.key
        if (current.remoteProtocol >= SessionSecurity.PROTOCOL_VERSION) current.envelopeKey = SessionSecurity.envelopeKey(material.key)
    }

    /** A pending session waits 20 s for the handshake, or two minutes from the prompt for both to confirm the code. */
    private fun pendingExpired(current: Session, now: Long): Boolean {
        val prompted = current.promptedAtMillis
        return if (prompted != null) now - prompted >= VERIFICATION_TIMEOUT_MILLIS else now - current.createdAtMillis >= HANDSHAKE_TIMEOUT_MILLIS
    }

    private fun receive(current: Session, message: Message) {
        // An agent device speaks the agent kinds, what its grants cover and answers to a file the person sent it;
        // anything else from it is dropped.
        if (current.agent && message.kind in dev.bridgey.android.agents.AGENT_FILE_ANSWER_KINDS) {
            if (message.transferId?.let(current.personsFiles::contains) != true) return
        } else if (current.agent && !dev.bridgey.android.agents.agentMaySend(message.kind)) {
            if (current.agentDropped++ == 0) BridgeyLogging.w(LogCategory.CONNECTION, "AGENT frame dropped kind=${message.kind.take(32)}")
            val ref = message.messageId
            if (ref != null && registry.isActive(current) && message.sessionId == current.id && current.acceptMessageId(ref)) {
                agents.unsupported(current.remoteDeviceId, ref, message.kind)
            }
            return
        }
        // A guest link carries the kinds in GuestRules and nothing else, whatever either device's switches say. This runs
        // before anything is decrypted or handled.
        if (current.authenticated) guestPhase(current)?.let { phase ->
            if (phase == GuestPhase.OVER) {
                current.dropReason = "guest_ended"
                current.close()
                return
            }
            if (!GuestRules.allowed(message.kind, phase)) {
                if (message.kind == "files.offer") current.send(Message(kind = "files.rejected", sessionId = current.id, transferId = message.transferId))
                return
            }
        }
        // A computer that is here only to check this phone (account/AccountProtocol.kt) is not paired.
        if (current.accountOnly && message.kind !in dev.bridgey.android.account.ACCOUNT_ONLY_KINDS) return
        when (message.kind) {
            in dev.bridgey.android.account.ACCOUNT_KINDS -> receiveAccountMessage(current, message)
            GuestKinds.STATE -> receiveGuestState(current, message)
            GuestKinds.TEXT -> receiveGuestText(current, message)
            GuestKinds.WAIT -> message.transferId?.let { id ->
                if (current.guest && ownsTransfer(current, id) && pendingFileAccepts.containsKey(id)) guestWaits += id
            }
            "calls.quiet_state", "calls.quiet_result" -> receiveCallQuiet(current, message)
            "quick.request", "quick.result", "media.state" -> receiveQuickPayload(current, message)
            "heartbeat.ping" -> {
                if (message.sessionId != current.id || !registry.isActive(current)) return
                current.heartbeatSupported = true
                current.send(Message(kind = "heartbeat.pong", sessionId = current.id, messageId = message.messageId))
                if (phoneMediaAvailable(current)) scope.launch(Dispatchers.Main) { phoneMedia.heartbeat() }
            }
            "heartbeat.pong" -> {
                if (message.sessionId == current.id && registry.isActive(current)) {
                    current.heartbeatSupported = true
                    health.heartbeatAnswered(current.remoteDeviceId, message.messageId, SystemClock.elapsedRealtime())
                }
            }
            "pairing.offer" -> {
                // On the invite tunnel this phone makes the one offer; an offer from the other end closes it. On an invite
                // `v: 2` made here it is the other way round.
                if (current.invite?.second != null && !current.initiatedLocally) return answerInviteOffer(current, message)
                if (current.invite != null) {
                    current.dropReason = "tunnel_untrusted"
                    current.close()
                    return
                }
                if (!PairingRules.acceptsOffer(current.position())) return
                // A reconnect meant for another device (it dialled an address that is now ours):
                // close without a pairing prompt.
                if (message.targetDeviceId != null && !message.targetDeviceId.equals(localDeviceId, ignoreCase = true)) {
                    current.dropReason = "not_for_this_device"
                    current.close()
                    return
                }
                // Tunnels carry paired devices only: no pairing prompt for anyone reaching this phone from the
                // internet (pairing stays on the local network), so a committed offer (a new pairing) and an
                // offer without protocol 2 (no envelope tags) close the tunnel quietly.
                val tunnelPeer = current.tunnel?.peer
                if (current.tunnel != null && (!tunnelOfferAllowed(message) ||
                        (tunnelPeer != null && !tunnelPeer.equals(message.deviceId, ignoreCase = true)))
                ) {
                    current.dropReason = "tunnel_untrusted"
                    current.close()
                    return
                }
                current.id = message.sessionId
                current.peerName = sanitizedPeerName(message.deviceName, "Android device")
                current.remoteProtocol = message.protocolVersion ?: 1L
                val trusted = message.deviceId?.let { trust.identityKey(it) != null } == true
                // Both ends started pairing with each other: one deterministic dial goes on (docs/protocol.md).
                val offerCheck = message.deviceId?.let {
                    crossedCheck(it, current.remoteHost, committedOffer = message.publicKey == null && message.commitment != null, tunnel = current.tunnel != null)
                }
                val crossed = offerCheck?.crossed ?: CrossedPairing.NONE
                if (crossed != CrossedPairing.NONE) {
                    BridgeyLogging.i(LogCategory.CONNECTION, "PAIRING crossed peer=${message.deviceId!!.take(8)} answer=${crossed == CrossedPairing.ANSWER}")
                    diagnostics.record("pairing", "crossed", if (crossed == CrossedPairing.ANSWER) "answered" else "kept_own", device = message.deviceId)
                }
                val verdict = PairingRules.offerVerdict(
                    message.deviceId, message.publicKey, message.commitment, current.remoteProtocol, trusted,
                    arming.isArmed() || crossed == CrossedPairing.ANSWER,
                ).let { if (crossed == CrossedPairing.KEEP_OWN && it == OfferVerdict.ANSWER) OfferVerdict.NOT_ARMED else it }
                if (verdict == OfferVerdict.MALFORMED) {
                    BridgeyLogging.w(LogCategory.CONNECTION, "PAIRING malformed offer closed")
                    diagnostics.record("pairing", "inbound_refused", "malformed")
                    current.failure = PairingFailure.INVALID
                    current.dropReason = "malformed_offer"
                    current.close()
                    return
                }
                current.remoteDeviceId = message.deviceId!!
                when (verdict) {
                    OfferVerdict.NEEDS_PROTOCOL_2 -> {
                        refuseOffer(current, PairingCancelReason.NEEDS_PROTOCOL_2)
                        // Armed, the person is pairing now: say why here. Otherwise the request card says it.
                        if (arming.isArmed()) showOldVersion(current) else publishPairingRequest(PairingRequest(current.remoteDeviceId, current.peerName, oldVersion = true))
                        return
                    }
                    OfferVerdict.NOT_TRUSTED -> return refuseOffer(current, PairingCancelReason.NOT_TRUSTED)
                    OfferVerdict.NOT_ARMED -> {
                        refuseOffer(current, PairingCancelReason.NOT_ARMED)
                        // A crossed pairing this phone's own dial wins needs no request card.
                        if (crossed == CrossedPairing.NONE) publishPairingRequest(PairingRequest(current.remoteDeviceId, current.peerName, oldVersion = false))
                        return
                    }
                    else -> Unit
                }
                val revealed = message.publicKey
                // Every answered offer from an untrusted device, and every committed one, costs a slot, even one that never reveals.
                if (PairingRules.chargesInboundAttempt(current.initiatedLocally, trusted, committedOffer = revealed == null) &&
                    !inboundPairingLimiter.tryAcquire()
                ) {
                    BridgeyLogging.w(LogCategory.CONNECTION, "PAIRING rejected: too many pairing attempts")
                    return refuseOffer(current, PairingCancelReason.RATE_LIMITED)
                }
                if (offerCheck?.yields == true && !yieldOwnPairing(current, offerCheck)) {
                    // The user started or cancelled a pairing since the check: that offer no longer counts as armed.
                    if (crossed == CrossedPairing.ANSWER || !arming.isArmed()) return refuseOffer(current, PairingCancelReason.NOT_ARMED)
                }
                current.keyPair = Crypto.generateKeyPair()
                current.localEphemeralKey = Crypto.encodePublicKey(current.keyPair!!)
                val answer = Message(
                    kind = "pairing.answer",
                    sessionId = current.id,
                    deviceId = localDeviceId,
                    deviceName = localDeviceName,
                    publicKey = current.localEphemeralKey,
                    protocolVersion = SessionSecurity.PROTOCOL_VERSION,
                )
                current.answered = true
                if (revealed == null) {
                    // Protocol 2 first pairing: answer first; the key and the code come with pairing.reveal.
                    current.remoteCommitment = message.commitment
                    current.send(answer)
                    return
                }
                current.remoteEphemeralKey = revealed
                applyPairingMaterial(current, Crypto.pairingMaterial(current.keyPair!!, current.remoteEphemeralKey, current.id))
                current.send(answer)
                authenticateOrPrompt(current)
            }
            "pairing.reveal" -> {
                if (!PairingRules.acceptsReveal(current.position()) || message.sessionId != current.id) return
                val commitment = current.remoteCommitment ?: return
                val revealed = message.publicKey
                if (revealed == null || !SessionSecurity.commitmentMatches(commitment, current.id, revealed)) {
                    return failHandshake(current, PairingFailure.CODE_REJECTED, "Pairing commitment did not match")
                }
                current.remoteEphemeralKey = revealed
                applyPairingMaterial(
                    current,
                    Crypto.pairingMaterial(current.keyPair!!, revealed, current.id, sasKeys = revealed to current.localEphemeralKey),
                )
                authenticateOrPrompt(current)
            }
            "pairing.answer" -> {
                if (message.sessionId != current.id) return
                if (!PairingRules.acceptsAnswer(current.position())) {
                    // An answer to the dialled end would stand in for the reveal with a key chosen afterwards.
                    if (!current.initiatedLocally) failHandshake(current, PairingFailure.INVALID, "Unexpected pairing answer")
                    return
                }
                // A reconnect reached some other device at the old address: never prompt to pair it.
                val expected = current.expectedDeviceId
                if (expected != null && !expected.equals(message.deviceId, ignoreCase = true)) {
                    current.dropReason = "wrong_device"
                    current.close()
                    return
                }
                if (current.invite?.second != null) {
                    // Another kind of device than the link named, or one this phone already trusts: no code at all.
                    val platform = dev.bridgey.android.agents.acceptedInvitePlatform(message.platform, current.invite?.platform)
                    if (platform == null || message.deviceId?.let { trust.savedKey(it) } != null) {
                        return failHandshake(current, if (platform == null) PairingFailure.INVALID else PairingFailure.ALREADY_PAIRED, "Invite answer refused")
                    }
                    current.remotePlatform = platform
                }
                current.peerName = sanitizedPeerName(message.deviceName, current.peerName)
                current.remoteDeviceId = message.deviceId ?: return
                current.remoteEphemeralKey = message.publicKey ?: return
                current.answered = true
                current.remoteProtocol = message.protocolVersion ?: 1L
                if (current.committed && current.remoteProtocol < SessionSecurity.PROTOCOL_VERSION) {
                    return failHandshake(current, PairingFailure.OLD_VERSION, "Pairing answer without protocol 2")
                }
                val sasKeys = if (current.committed) current.localEphemeralKey to current.remoteEphemeralKey else null
                applyPairingMaterial(current, Crypto.pairingMaterial(current.keyPair!!, current.remoteEphemeralKey, current.id, sasKeys))
                if (current.committed) {
                    current.send(Message(kind = "pairing.reveal", sessionId = current.id, publicKey = current.localEphemeralKey))
                }
                authenticateOrPrompt(current)
            }
            "pairing.confirm" -> {
                if (message.sessionId != current.id || current.pairingKey == null) return
                val remoteId = message.deviceId ?: return failHandshake(current, PairingFailure.INVALID, "Invalid pairing confirmation")
                val identityKey = message.identityKey ?: return failHandshake(current, PairingFailure.INVALID, "Invalid pairing confirmation")
                val proof = message.proof ?: return failHandshake(current, PairingFailure.INVALID, "Invalid pairing confirmation")
                val signature = message.signature ?: return failHandshake(current, PairingFailure.INVALID, "Invalid pairing confirmation")
                // The kind it signs is the kind it showed before the code; the signature below covers both.
                if (current.invite?.second != null && (message.platform == null || message.platform != current.remotePlatform)) {
                    return failHandshake(current, PairingFailure.INVALID, "Invite confirmation names another kind of device")
                }
                val pinnedKey = trust.identityKey(remoteId)
                if (!PairingRules.mayTrust(current.prompted, pinnedKey, identityKey)) return refuseIdentity(current, pinnedKey)
                if (
                    remoteId != current.remoteDeviceId || !Crypto.verifyConfirmationProof(
                        current.pairingKey!!,
                        current.id,
                        remoteId,
                        identityKey,
                        proof,
                    ) || !Crypto.verifySignature(identityKey, authTranscript(current), signature)
                ) return failHandshake(current, PairingFailure.CODE_REJECTED, "Pairing authentication failed")
                current.remoteIdentityKey = identityKey
                current.remoteConfirmed = true
                completeIfConfirmed(current)
                refreshVerification(current)
            }
            // Only ever ends the session it arrived on: never another device's.
            "pairing.cancel" -> {
                if (message.sessionId != current.id && current.id.isNotEmpty()) return
                val reason = PairingCancelReason.normalized(message.reason)
                current.remoteCancelReason = reason
                current.failure = PairingRules.cancelFailure(
                    reason, current.localConfirmed, current.remoteConfirmed, current.prompted,
                    answered = current.answered, hasSessionKey = current.pairingKey != null,
                )
                BridgeyLogging.i(LogCategory.CONNECTION, "PAIRING cancelled by peer reason=$reason")
                current.dropReason = "cancelled_remote"
                current.close()
            }
            "features.update" -> receiveFeatureState(current, message)
            in dev.bridgey.android.agents.AGENT_TO_PHONE_KINDS -> receiveAgentMessage(current, message)
            dev.bridgey.android.agents.AgentKinds.CODES_FOUND, dev.bridgey.android.agents.AgentKinds.AGENTS_GRANT_SET ->
                receiveMirrorMessage(current, message)
            "clipboard.update", "clipboard.rich" -> {
                if (current.agent && !admitAgentRequest(
                        current, message, dev.bridgey.android.agents.AgentGrant.CLIPBOARD,
                        dev.bridgey.android.agents.AgentAction.CLIP_SET, dev.bridgey.android.agents.AuditAction.CLIPBOARD_SET,
                    )
                ) return
                receiveClipboard(current, message, rich = message.kind == "clipboard.rich")
            }
            "clipboard.offer" -> receiveClipboardOffer(current, message)
            "clipboard.fetch" -> receiveClipboardFetch(current, message)
            "clipboard.error" -> receiveClipboardError(current, message)
            // An answer settles only a send that went to this session's device.
            "clipboard.ack", GuestKinds.TEXT_ACK -> {
                val messageId = message.messageId ?: return
                takePendingClip(messageId, current.remoteDeviceId)?.let { callback ->
                    mutableClipboardStatus.value = appContext.getString(R.string.status_delivered)
                    callback(ClipboardSendResult.DELIVERED)
                    BridgeyLogging.line(LogLines.clipboard(BridgeyLogging.policy, "acknowledged"))
                }
            }
            "clipboard.rejected" -> {
                val messageId = message.messageId ?: return
                takePendingClip(messageId, current.remoteDeviceId)?.let { callback ->
                    mutableClipboardStatus.value = appContext.getString(R.string.clip_status_off_on, current.peerName)
                    callback(ClipboardSendResult.DISABLED)
                }
            }
            "notifications.dismiss" -> receiveNotificationDismiss(current, message)
            NotificationAppOffKinds.REQUEST -> receiveNotificationAppOff(current, message)
            "codes.advertise_result", "codes.link_request" -> receiveCodesMessage(current, message)
            "actions.catalog", "actions.result" -> receiveActionsMessage(current, message)
            "presence.state" -> receivePresence(current, message)
            "focus.state" -> receiveFocusMessage(current, message)
            "updates.status", "updates.start", "updates.result" -> receiveUpdatesMessage(current, message)
            dev.bridgey.android.connect.ConnectKinds.SETUP, dev.bridgey.android.connect.ConnectKinds.SETUP_ACK,
            dev.bridgey.android.connect.ConnectKinds.ADDRESSES -> receiveConnectMessage(current, message)
            "camera.request" -> receiveCameraMessage(current, message)
            "screen.request" -> receiveScreenRequest(current, message)
            "screen.started", "screen.ack", "screen.stop" -> receiveScreenStream(current, message)
            dev.bridgey.android.screen.ScreenKinds.CONTROL -> if (phoneControlAvailable(current.remoteDeviceId)) receiveScreenStream(current, message)
            dev.bridgey.android.screen.ScreenKinds.INPUT -> receiveScreenInput(current, message)
            dev.bridgey.android.display.DisplayKinds.STATUS -> receiveDisplayStatus(current, message)
            dev.bridgey.android.display.DisplayKinds.START, dev.bridgey.android.display.DisplayKinds.STATS,
            dev.bridgey.android.display.DisplayKinds.GEOMETRY, dev.bridgey.android.display.DisplayKinds.CONTROL,
            dev.bridgey.android.display.DisplayKinds.STOP -> receiveDisplayStream(current, message)
            dev.bridgey.android.display.DisplayKinds.FRAME -> receiveDisplayFrame(current, message)
            // Every kind in SmsKinds.fromMac (SmsProtocolTest checks this line lists them all).
            "sms.threads", "sms.messages", "sms.sync", "sms.send", "sms.attachment", "sms.contacts",
            "sms.mark_read", "sms.blocked_numbers" -> receiveSmsMessage(current, message)
            "settings.snapshot", "settings.update", "settings.ack", "settings.error" -> receiveSettingsMessage(current, message)
            "notifications.action" -> receiveNotificationAction(current, message)
            "calls.request" -> receiveCallRequest(current, message)
            // Every kind in DialerKinds.fromMac (DialerProtocolTest checks this line lists them all).
            "dialer.contacts", "dialer.recents", "dialer.call" -> receiveDialerMessage(current, message)
            in dev.bridgey.android.phonebook.PhonebookKinds.fromComputer -> receivePhonebookMessage(current, message)
            "find.start" -> {
                if (current.agent && !admitAgentRequest(
                        current, message, dev.bridgey.android.agents.AgentGrant.RING,
                        dev.bridgey.android.agents.AgentAction.RING, dev.bridgey.android.agents.AuditAction.RING,
                    )
                ) return
                receiveFindCommand(current, message, start = true)
            }
            "find.stop" -> receiveFindCommand(current, message, start = false)
            "find.started" -> receiveFindAcknowledgement(current, message, started = true)
            "find.stopped" -> receiveFindAcknowledgement(current, message, started = false)
            "ping.request" -> {
                if (current.agent && !admitAgentRequest(
                        current, message, dev.bridgey.android.agents.AgentGrant.RING, null, dev.bridgey.android.agents.AuditAction.PING,
                    )
                ) return
                receivePing(current, message)
            }
            "ping.ack" -> {
                if (!registry.isActive(current) || message.sessionId != current.id) return
                val messageId = message.messageId ?: return
                if (pendingPing == (current.remoteDeviceId to messageId)) {
                    pendingPing = null
                    mutablePingStatus.value = appContext.getString(R.string.ping_status_delivered)
                    activityListener?.invoke(PeerEvent(PeerActivity.PING_SENT, current.remoteDeviceId, current.peerName))
                }
            }
            "battery.update" -> receiveBattery(current, message)
            "files.accept" -> message.transferId?.let {
                if (folderSender.ownsFile(it)) folderSender.handleOuter(current.remoteDeviceId, message.kind, it, message.sequence)
                else if (clipboardOutbox.handles(it)) clipboardOutbox.onAccepted(it)
                else if (ownsTransfer(current, it)) {
                    guestWaits.remove(it)
                    pendingFileAccepts.remove(it)?.complete(true)
                }
            }
            "files.chunk.ack" -> message.transferId?.let {
                if (folderSender.ownsFile(it) && registry.isActive(current) && message.sessionId == current.id) {
                    folderSender.handleOuter(current.remoteDeviceId, message.kind, it, message.sequence)
                } else if (ownsTransfer(current, it)) {
                    // Fast transfers (FastTransfer.kt): single files and clipboard files from this phone are paced.
                    message.sequence?.let { sequence ->
                        outgoingPacers[it]?.acknowledged(it, sequence)
                        clipboardOutbox.onChunkAcknowledged(it, sequence)
                    }
                }
            }
            "files.complete.ack" -> message.transferId?.let {
                if (folderSender.ownsFile(it)) folderSender.handleOuter(current.remoteDeviceId, message.kind, it, message.sequence)
                else if (clipboardOutbox.handles(it)) clipboardOutbox.onCompleteAcknowledged(it)
                else if (ownsTransfer(current, it)) pendingFileCompletions.remove(it)?.complete(true)
            }
            "files.resume" -> receiveFileResume(current, message)
            "files.resume.ack" -> receiveFileResumeAck(current, message)
            "files.resume.wait" -> message.transferId?.let { transferId ->
                // A folder this phone goes on with: the other end reads its cut-off file again.
                if (registry.isActive(current) && message.sessionId == current.id && folderSender.owns(transferId)) {
                    folderSender.handleOuter(current.remoteDeviceId, message.kind, transferId, null)
                    return@let
                }
                // The receiver is still re-reading what it kept of this file: wait for its answer a while longer.
                if (!registry.isActive(current) || message.sessionId != current.id || !ownsTransfer(current, transferId)) return@let
                val resume = outgoingResumes[transferId]?.takeIf { it.answer == null && pendingFileAccepts.containsKey(transferId) } ?: return@let
                resume.waitUntil = nowMonotonicMillis() + resumeAnswerWindowMillis
                mutableFileTransfers.value[transferId]?.let { updateRunningTransfer(transferId, it.name, it.status) }
            }
            "files.offer" -> {
                if (current.agent) {
                    // Send you files: single files only, into Download/Bridgey/<agent name>.
                    if (!admitAgentRequest(
                            current, message, dev.bridgey.android.agents.AgentGrant.FILES,
                            dev.bridgey.android.agents.AgentAction.SEND, dev.bridgey.android.agents.AuditAction.FILES_RECEIVE,
                        )
                    ) {
                        current.send(Message(kind = "files.rejected", sessionId = current.id, transferId = message.transferId))
                        return
                    }
                    return receiveFileOffer(current, message)
                }
                if (receiveClipboardTransferOffer(current, message)) return
                // A folder that was accepted finishes even if Files is turned off meanwhile (receiveFileOffer routes it).
                if (settings.isEnabled(BridgeyFeature.FILES, current.remoteDeviceId) || folders.activeFor(current.remoteDeviceId) != null) {
                    receiveFileOffer(current, message)
                } else {
                    current.send(Message(kind = "files.rejected", sessionId = current.id, transferId = message.transferId))
                    sendFeatureState(current)
                }
            }
            "files.rejected" -> message.transferId?.let { transferId ->
                if (folderSender.ownsFile(transferId)) return folderSender.handleOuter(current.remoteDeviceId, message.kind, transferId, null).let { }
                if (clipboardOutbox.handles(transferId)) return clipboardOutbox.onCancelled(transferId)
                if (!ownsTransfer(current, transferId)) return
                stopFileQueue(current.remoteDeviceId, appContext.getString(R.string.file_status_off_on, current.peerName))
                pendingFileAccepts.remove(transferId)?.complete(false)
                outgoingFileJobs.remove(transferId)?.cancel()
                removeFileTransfer(transferId, appContext.getString(R.string.file_status_off_on, current.peerName), TransferEnd.FAILED)
            }
            // Once an offer has been accepted, let that transfer finish even if the
            // setting changes. Disabling Files blocks the next offer instead.
            "files.chunk" -> when {
                clipboardInbox.handles(message.transferId) -> receiveClipboardChunk(current, message)
                folders.handles(message.transferId) -> receiveFolderChunk(current, message)
                else -> receiveFileChunk(current, message)
            }
            "files.complete" -> if (clipboardInbox.handles(message.transferId)) receiveClipboardComplete(current, message) else receiveFileComplete(current, message)
            "files.cancel" -> when {
                folderSender.ownsFile(message.transferId) -> {
                    if (registry.isActive(current) && message.sessionId == current.id) {
                        folderSender.handleOuter(current.remoteDeviceId, message.kind, message.transferId!!, null)
                    }
                }
                folders.handles(message.transferId) -> {
                    if (registry.isActive(current) && message.sessionId == current.id) {
                        folders.fileCancel(current.remoteDeviceId, message.transferId!!, FolderSessionLink(current))
                    }
                }
                clipboardInbox.handles(message.transferId) || clipboardOutbox.handles(message.transferId) -> {
                    val transferId = message.transferId!!
                    clipboardInbox.onCancelled(transferId)
                    clipboardOutbox.onCancelled(transferId)
                    current.send(Message(kind = "files.cancel.ack", sessionId = current.id, transferId = transferId))
                }
                else -> receiveFileCancel(current, message)
            }
            "files.cancel.ack" -> message.transferId?.let {
                if (folderSender.ownsFile(it)) return@let
                // Only a row still running: an answer to a cancel this phone sent must not rewrite why it ended.
                if (ownsTransfer(current, it) && mutableFileTransfers.value[it]?.active == true) removeFileTransfer(it, appContext.getString(R.string.file_status_cancelled))
            }
            dev.bridgey.android.folders.FolderKinds.PLACES_LIST, dev.bridgey.android.folders.FolderKinds.PLACES_BROWSE,
            dev.bridgey.android.folders.FolderKinds.PLACES_CREATE_FOLDER, dev.bridgey.android.folders.FolderKinds.OFFER,
            dev.bridgey.android.folders.FolderKinds.MANIFEST, dev.bridgey.android.folders.FolderKinds.RESOLVE,
            dev.bridgey.android.folders.FolderKinds.COMPLETE, dev.bridgey.android.folders.FolderKinds.CANCEL,
            dev.bridgey.android.folders.FolderKinds.WAITING, dev.bridgey.android.folders.FolderKinds.CONFLICT,
            dev.bridgey.android.folders.FolderKinds.ACCEPT, dev.bridgey.android.folders.FolderKinds.REJECTED,
            dev.bridgey.android.folders.FolderKinds.ENTRY_FAILED, dev.bridgey.android.folders.FolderKinds.RESULT,
            -> receiveFolderMessage(current, message)
            // Only folders this phone sends wait for a cancel acknowledgement.
            dev.bridgey.android.folders.FolderKinds.CANCEL_ACK -> message.transferId?.let {
                if (registry.isActive(current) && message.sessionId == current.id) folderSender.handleOuter(current.remoteDeviceId, message.kind, it, null)
            }
            in dev.bridgey.android.browse.BrowseKinds.requests, in dev.bridgey.android.browse.BrowseKinds.answers -> receiveBrowseMessage(current, message)
            else -> when {
                message.kind.startsWith("input.") -> receiveRemoteInput(current, message)
                message.kind.startsWith("speed.") -> receiveSpeedMessage(current, message)
            }
        }
    }

    /**
     * speed.* (draft files_fast_draft1): checked like other encrypted messages; one that does not decrypt is dropped and
     * the session stays, as for the other drafts. Outer-only kinds (pings, acknowledgements, cancel) carry the test ID as
     * transferId.
     */
    private fun receiveSpeedMessage(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id || !current.fastTransfers) return
        var plaintext: ByteArray? = null
        if (message.ciphertext != null) {
            val messageId = message.messageId ?: return
            if (!current.acceptMessageId(messageId)) return
            plaintext = Crypto.decrypt(current.pairingKey ?: return, message.nonce ?: return, message.ciphertext) ?: return
        }
        speedTest.receive(current.remoteDeviceId, message.kind, plaintext, message.transferId, message.sequence)
    }

    /** Speed test messages to one device over its session (SpeedTest.kt). */
    private inner class SessionSpeedLink(private val target: Session) : SpeedTestLink {
        override fun sendEncrypted(kind: String, payload: ByteArray): Boolean = sendEncrypted(target, kind, payload)

        override fun sendOuter(kind: String, testId: String, sequence: Long?): Boolean =
            registry.isActive(target) && target.send(Message(kind = kind, sessionId = target.id, transferId = testId, sequence = sequence))

        override fun sendData(testId: String, sequence: Long, plaintext: ByteArray): Boolean =
            registry.isActive(target) && target.sendFast(FastFrame.SPEED_KIND, testId, sequence, plaintext)

        override fun localLink(lockHeld: Boolean): SpeedLink =
            PhoneSpeedLink.current(appContext, target.localAddress, lockHeld, transferPower.screenOn)
    }

    /** Connected devices that can run the speed test: they advertise files_fast_draft1. */
    /** Settings > Developer and experimental: how files travel to each connected device right now. */
    fun transferPaths(): List<TransferPath> = registry.connections().map { connection ->
        val session = registry.session(connection.deviceId)
        TransferPath(connection.peerName, session?.fastTransfers == true, session?.tunnel?.route?.route)
    }

    fun speedTestDevices(): List<Pair<String, String>> =
        registry.connections().filter { !isAgent(it.deviceId) && it.state.remoteFastTransfers }.map { it.deviceId to it.peerName }

    /**
     * A binary frame (draft files_fast_draft1) from an authenticated session. A file chunk goes where the same chunk as
     * JSON would go, with the larger size limit, and is acknowledged so the Mac's window moves; test bytes go to the
     * speed test. A chunk for an unknown transfer closes the session, like JSON.
     */
    private fun receiveFast(current: Session, payload: FastFramePayload) {
        if (!registry.isActive(current)) return
        guestPhase(current)?.let { phase ->
            if (phase == GuestPhase.OVER) {
                current.dropReason = "guest_ended"
                current.close()
                return
            }
            if (payload.kind != FastFrame.CHUNK_KIND) return
        }
        if (payload.kind == FastFrame.SPEED_KIND) {
            speedTest.receiveData(current.remoteDeviceId, payload)
            return
        }
        val transferId = payload.id
        val sequence = payload.sequence
        fun acknowledge() {
            current.send(Message(kind = "files.chunk.ack", sessionId = current.id, transferId = transferId, sequence = sequence))
        }
        when {
            clipboardInbox.handles(transferId) -> {
                // Only the device the clipboard transfer is with.
                if (!clipboardInbox.isTransfer(transferId, current.remoteDeviceId)) return
                if (clipboardInbox.onChunk(transferId, sequence, payload.plaintext, FastFrame.MAXIMUM_PLAINTEXT)) acknowledge()
            }
            // The folder session acknowledges its own chunks.
            folders.handles(transferId) -> folders.chunk(current.remoteDeviceId, transferId, sequence, payload.plaintext)
            else -> {
                if (!ownsTransfer(current, transferId)) return
                val transfer = incomingFiles[transferId] ?: run {
                    if (transferId in cancelledTransferIds) return
                    return fail(current, "Unknown file transfer")
                }
                val appended = runCatching { transfer.append(payload.plaintext, sequence, FastFrame.MAXIMUM_PLAINTEXT) }
                if (appended.isFailure) {
                    // Bad data (or a chunk before files.resume.ack): the partial goes before the session closes.
                    if (incomingFiles.remove(transfer.transferId, transfer)) endIncoming(transfer, keep = false)
                    return fail(current, "Invalid file data")
                }
                // A resumable file's record follows it every 64 MiB, once its bytes are synced (files_resume_draft1).
                appended.getOrNull()?.let { saveResumeRecord(transfer.record(it)) }
                transfer.progress.status(transfer.receivedSize)?.let {
                    updateRunningTransfer(transferId, transfer.displayName, appContext.getString(R.string.file_status_receiving, transfer.displayName, it))
                }
                acknowledge()
            }
        }
    }

    /** File transfer messages only count from the device the transfer belongs to. */
    private fun ownsTransfer(current: Session, transferId: String): Boolean =
        transferDevices[transferId]?.let { it == current.remoteDeviceId } ?: true

    private fun receiveNotificationDismiss(current: Session, message: Message) {
        if (!settings.isEnabled(BridgeyFeature.NOTIFICATIONS, current.remoteDeviceId)) {
            sendFeatureState(current)
            return
        }
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val plaintext = Crypto.decrypt(
            current.pairingKey!!,
            message.nonce ?: return fail(current, "Invalid encrypted notification command"),
            message.ciphertext ?: return fail(current, "Invalid encrypted notification command"),
        ) ?: return fail(current, "Invalid encrypted notification command")
        val notificationId = runCatching {
            JSONObject(plaintext.toString(Charsets.UTF_8)).getString("notificationId")
        }.getOrNull()?.takeIf { it.isNotBlank() && it.length <= 512 }
            ?: return fail(current, "Invalid notification command")
        BridgeyNotificationListenerService.dismiss(notificationId)
        diagnostics.record("notification", "dismiss_requested")
    }

    /**
     * notifications.app_off from a Mac (draft notification_app_off_draft1): turns one app off in the Notification apps
     * list, the same switch as that screen, and answers notifications.app_off.result. Package names are never logged.
     */
    private fun receiveNotificationAppOff(current: Session, message: Message) {
        if (current.agent || !registry.isActive(current) || message.sessionId != current.id) return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val plaintext = Crypto.decrypt(
            current.pairingKey ?: return,
            message.nonce ?: return fail(current, "Invalid encrypted notification command"),
            message.ciphertext ?: return fail(current, "Invalid encrypted notification command"),
        ) ?: return fail(current, "Invalid encrypted notification command")
        val request = decodeNotificationAppOff(plaintext)
        if (request == null) {
            // Answer a payload that does not fit when its request ID can still be read, so the Mac is not left waiting.
            val requestId = runCatching { JSONObject(plaintext.toString(Charsets.UTF_8)).opt("requestId") as? String }
                .getOrNull()?.takeIf { it.isNotEmpty() && it.length <= 64 } ?: return
            sendEncrypted(current, NotificationAppOffKinds.RESULT, notificationAppOffResult(requestId, NotificationAppOffCode.INVALID))
            return
        }
        val snapshot = settings.state.value
        val code = applyNotificationAppOff(
            request,
            notificationsOn = settings.isEnabled(BridgeyFeature.NOTIFICATIONS, current.remoteDeviceId),
            known = snapshot.notificationApplications,
            disabled = snapshot.disabledNotificationPackages,
        ) { packageName ->
            settings.setNotificationApplicationEnabled(packageName, false)
            scope.launch(Dispatchers.Main) { BridgeyNotificationListenerService.filterChanged(packageName, false) }
        }
        sendEncrypted(current, NotificationAppOffKinds.RESULT, notificationAppOffResult(request.requestId, code))
        diagnostics.record("notification", "app_off_requested", code?.wire ?: "ok", device = current.remoteDeviceId)
    }

    private fun receiveCallRequest(current: Session, message: Message) {
        val messageId = message.messageId ?: return
        if (!registry.isActive(current) || message.sessionId != current.id || !current.acceptMessageId(messageId)) return
        if (!settings.isEnabled(BridgeyFeature.CALLS, current.remoteDeviceId)) {
            current.send(Message(kind = "calls.rejected", sessionId = current.id, messageId = messageId))
            sendFeatureState(current)
            return
        }
        val now = SystemClock.elapsedRealtime()
        if (lastRemoteCallRequestAt != 0L && now - lastRemoteCallRequestAt < 3_000) {
            current.send(Message(kind = "calls.rejected", sessionId = current.id, messageId = messageId))
            return
        }
        val nonce = message.nonce ?: return fail(current, "Invalid encrypted call request")
        val ciphertext = message.ciphertext ?: return fail(current, "Invalid encrypted call request")
        val plaintext = Crypto.decrypt(
            current.pairingKey!!,
            nonce,
            ciphertext,
        ) ?: return fail(current, "Invalid encrypted call request")
        val number = callRequestNumber(plaintext)
        if (number == null) {
            current.send(Message(kind = "calls.rejected", sessionId = current.id, messageId = messageId))
            return
        }
        lastRemoteCallRequestAt = now
        val result = remoteCallRequest.execute(number, settings.state.value.directCallsEnabled, current.peerName)
        current.send(Message(kind = result.wireKind, sessionId = current.id, messageId = messageId))
        diagnostics.record("calls", "request", outcome = result.name.lowercase())
        if (result == RemoteCallResult.STARTED) {
            activityListener?.invoke(PeerEvent(PeerActivity.CALL_STARTED, current.remoteDeviceId, current.peerName))
        }
    }

    private fun receiveNotificationAction(current: Session, message: Message) {
        if (!settings.isEnabled(BridgeyFeature.NOTIFICATIONS, current.remoteDeviceId)) {
            sendFeatureState(current)
            return
        }
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val plaintext = Crypto.decrypt(
            current.pairingKey!!,
            message.nonce ?: return fail(current, "Invalid encrypted notification action"),
            message.ciphertext ?: return fail(current, "Invalid encrypted notification action"),
        ) ?: return fail(current, "Invalid encrypted notification action")
        val payload = runCatching { JSONObject(plaintext.toString(Charsets.UTF_8)) }.getOrNull()
            ?: return fail(current, "Invalid notification action")
        val notificationId = payload.optString("notificationId")
        val actionToken = payload.optString("actionToken")
        val replyText = payload.optString("replyText").takeIf { payload.has("replyText") }
        if (notificationId.isBlank() || notificationId.length > 512 ||
            !actionToken.matches(Regex("[0-9a-f]{64}")) ||
            (replyText?.length ?: 0) > 4_096) return fail(current, "Invalid notification action")
        BridgeyNotificationListenerService.perform(
            notificationId, actionToken, replyText,
            callsEnabled = settings.isEnabled(BridgeyFeature.CALLS, current.remoteDeviceId),
        )
        diagnostics.record("notification", if (replyText == null) "action_requested" else "reply_requested")
    }

    private fun receiveClipboard(current: Session, message: Message, rich: Boolean) {
        // An agent's clip was admitted by its Set your clipboard grant (receive).
        if (!current.agent && !settings.isEnabled(BridgeyFeature.CLIPBOARD, current.remoteDeviceId)) {
            current.send(Message(kind = "clipboard.rejected", sessionId = current.id, messageId = message.messageId))
            sendFeatureState(current)
            return
        }
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val plaintext = Crypto.decrypt(
            current.pairingKey!!,
            message.nonce ?: return,
            message.ciphertext ?: return,
        ) ?: return fail(current, "Invalid encrypted clipboard message")
        // The Mac may one day flag a clip as sensitive in the rich JSON; it does not today, so
        // we read it only if present and otherwise treat the clip as not sensitive.
        val text: String
        val sensitive: Boolean
        val clip = if (rich) {
            val content = RichClipboardContent.decode(plaintext)
                ?: return fail(current, "Invalid rich clipboard message")
            text = content.text
            sensitive = runCatching { JSONObject(plaintext.toString(Charsets.UTF_8)).optBoolean("sensitive", false) }.getOrDefault(false)
            ClipData.newHtmlText("Bridgey", content.text, content.html)
        } else {
            text = plaintext.toString(Charsets.UTF_8)
            if (!clipboardTextFits(text)) return fail(current, "Invalid clipboard message")
            sensitive = false
            ClipData.newPlainText("Bridgey", text)
        }
        if (sensitive && android.os.Build.VERSION.SDK_INT >= 33) {
            clip.description.extras = (clip.description.extras ?: PersistableBundle())
                .apply { putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true) }
        }
        // Writing to the clipboard is allowed from the background and while the screen is off;
        // only reading is restricted. A write can still fail on some OEMs, so record it, don't swallow.
        val written = runCatching { appContext.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip) }.isSuccess
        if (!written) {
            diagnostics.record("clipboard", if (rich) "rich_received" else "text_received", "write_failed")
            BridgeyLogging.w(LogCategory.CLIPBOARD, "CLIPBOARD write failed")
            clipProblem(appContext.getString(R.string.stream_clipboard_failed_title), R.string.stream_clipboard_failed_detail)
            current.send(Message(kind = "clipboard.ack", sessionId = current.id, messageId = messageId))
            return
        }
        // Remember what we wrote so our own clip-change event and the next resume read do not bounce it back.
        recordIncomingClip(current.remoteDeviceId, text)
        // Text replaces any clip offer, in both directions.
        clipboardInbox.supersede()
        clipboardOutbox.supersede(SessionClipLink(current))
        diagnostics.record("clipboard", if (rich) "rich_received" else "text_received")
        // Never the clip itself in an agent's activity.
        if (current.agent) agents.record(current.remoteDeviceId, dev.bridgey.android.agents.AuditAction.CLIPBOARD_SET, dev.bridgey.android.agents.AuditOutcome.DELIVERED)
        BridgeyLogging.line(LogLines.clipboard(BridgeyLogging.policy, "received", text.takeUnless { sensitive }))
        clipHistory.record(ClipContent.Text(text), ClipDirection.RECEIVED, current.remoteDeviceId, current.peerName, sensitive)
        activityListener?.invoke(PeerEvent(PeerActivity.CLIPBOARD_RECEIVED, current.remoteDeviceId, current.peerName, text))
        current.send(Message(kind = "clipboard.ack", sessionId = current.id, messageId = messageId))
    }

    /** Decrypts an encrypted clipboard offer message; null (ignored, session kept) when it does not check out. */
    private fun clipboardPlaintext(current: Session, message: Message, consumeId: Boolean = true): ByteArray? {
        if (!registry.isActive(current) || message.sessionId != current.id) return null
        val key = current.pairingKey ?: return null
        val messageId = message.messageId ?: return null
        val plaintext = Crypto.decrypt(key, message.nonce ?: return null, message.ciphertext ?: return null) ?: return null
        if (consumeId && !current.acceptMessageId(messageId)) return null
        return plaintext
    }

    private fun receiveClipboardOffer(current: Session, message: Message) {
        if (!clipboardOffersEnabledLocally(current)) {
            current.send(Message(kind = "clipboard.rejected", sessionId = current.id, messageId = message.messageId))
            sendFeatureState(current)
            return
        }
        val plaintext = clipboardPlaintext(current, message) ?: return
        val offer = ClipOffer.decode(plaintext) ?: return diagnostics.record("clipboard", "offer_rejected", "invalid")
        if (clipboardInbox.currentOfferId != offer.offerId) {
            // The Mac's copy replaces whatever this phone offered.
            clipboardOutbox.supersede(SessionClipLink(current))
            clipboardInbox.link = SessionClipLink(current)
            clipboardInbox.accept(offer, SessionClipLink(current))
        }
        current.send(Message(kind = "clipboard.ack", sessionId = current.id, messageId = message.messageId))
        BridgeyLogging.line(LogLines.clipboard(BridgeyLogging.policy, "offer received"))
    }

    private fun receiveClipboardFetch(current: Session, message: Message) {
        val plaintext = clipboardPlaintext(current, message) ?: return
        val request = parseClipReference(plaintext, message.transferId) ?: return
        val link = SessionClipLink(current)
        if (!clipboardOffersEnabledLocally(current)) {
            link.send("clipboard.error", request.transferId, clipErrorPayload(request.offerId, request.index, request.transferId, ClipErrorCode.DISABLED))
            return
        }
        clipboardOutbox.onFetch(link, request)
    }

    private fun receiveClipboardError(current: Session, message: Message) {
        val plaintext = clipboardPlaintext(current, message) ?: return
        val (reference, code) = parseClipError(plaintext, message.transferId) ?: return
        clipboardInbox.onError(reference.transferId, code)
    }

    /** A files.offer marked for the clipboard: never the Files path, prompt or Downloads. True when handled. */
    private fun receiveClipboardTransferOffer(current: Session, message: Message): Boolean {
        val transferId = message.transferId ?: return false
        if (!clipboardInbox.handles(transferId) && registry.state(current.remoteDeviceId)?.remoteClipboardFiles != true) return false
        val plaintext = clipboardPlaintext(current, message, consumeId = false) ?: return false
        val payload = runCatching { JSONObject(plaintext.toString(Charsets.UTF_8)) }.getOrNull() ?: return false
        if (payload.optString("purpose") != "clipboard") return false
        if (!current.acceptMessageId(message.messageId ?: return true)) return true
        val offer = parseClipTransferOffer(payload)
        if (offer == null || offer.transferId != transferId || !clipboardOffersEnabledLocally(current)) {
            current.send(Message(kind = "files.cancel", sessionId = current.id, transferId = transferId))
            return true
        }
        clipboardInbox.onTransferOffer(SessionClipLink(current), offer)
        return true
    }

    private fun receiveClipboardChunk(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val transferId = message.transferId ?: return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        if (!clipboardInbox.isTransfer(transferId, current.remoteDeviceId)) return
        val chunk = Crypto.decrypt(current.pairingKey ?: return, message.nonce ?: return, message.ciphertext ?: return)
        if (chunk == null || !clipboardInbox.onChunk(transferId, message.sequence ?: -1, chunk)) return
        current.send(Message(kind = "files.chunk.ack", sessionId = current.id, transferId = transferId, sequence = message.sequence))
    }

    private fun receiveClipboardComplete(current: Session, message: Message) {
        val transferId = message.transferId ?: return
        val plaintext = clipboardPlaintext(current, message) ?: return
        val payload = runCatching { JSONObject(plaintext.toString(Charsets.UTF_8)) }.getOrNull() ?: return
        val sha256 = parseClipCompletion(payload, transferId) ?: return clipboardInbox.onError(transferId, ClipErrorCode.INVALID)
        clipboardInbox.onComplete(SessionClipLink(current), transferId, sha256)
    }

    private fun receiveFindAcknowledgement(current: Session, message: Message, started: Boolean) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val plaintext = Crypto.decrypt(
            current.pairingKey!!,
            message.nonce ?: return fail(current, "Invalid encrypted find-device acknowledgement"),
            message.ciphertext ?: return fail(current, "Invalid encrypted find-device acknowledgement"),
        ) ?: return fail(current, "Invalid encrypted find-device acknowledgement")
        if (runCatching { JSONObject(plaintext.toString(Charsets.UTF_8)).getString("alertId") }.getOrNull() != "active") {
            return fail(current, "Invalid find-device acknowledgement")
        }
        val wasRinging = registry.state(current.remoteDeviceId)?.ringing == true
        registry.update(current.remoteDeviceId) { it.copy(ringing = started) }
        if (started && !wasRinging) {
            activityListener?.invoke(PeerEvent(PeerActivity.FIND_REMOTE_STARTED, current.remoteDeviceId, current.peerName))
        }
        publish()
    }

    private fun receiveFileOffer(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val plaintext = Crypto.decrypt(
            current.pairingKey!!,
            message.nonce ?: return fail(current, "Invalid encrypted file offer"),
            message.ciphertext ?: return fail(current, "Invalid encrypted file offer"),
        ) ?: return fail(current, "Invalid encrypted file offer")
        val payload = runCatching { JSONObject(plaintext.toString(Charsets.UTF_8)) }.getOrNull()
            ?: return fail(current, "Invalid file offer")
        // A file inside a folder transfer (4.6): the folder session checks it against the manifest. Agents send single files.
        if (payload.has("folderTransferId") && (current.agent || current.guest)) {
            current.send(Message(kind = "files.rejected", sessionId = current.id, transferId = message.transferId))
            return
        }
        if (payload.has("folderTransferId")) {
            val folderFileId = payload.optString("transferId").takeIf { dev.bridgey.android.folders.isWireId(it) } ?: return
            if (message.transferId != null && message.transferId != folderFileId) return
            folders.fileOffer(current.remoteDeviceId, folderFileId, payload)
            return
        }
        if (!current.agent && !settings.isEnabled(BridgeyFeature.FILES, current.remoteDeviceId)) {
            current.send(Message(kind = "files.rejected", sessionId = current.id, transferId = message.transferId))
            sendFeatureState(current)
            return
        }
        val transferId = payload.optString("transferId")
        val name = payload.optString("name")
        val mimeType = payload.optString("mimeType", "application/octet-stream")
        val size = payload.optLong("size", -1)
        val hash = payload.optString("sha256")
        // Over 10 GiB only between two peers that show files_large_draft1 (FileLimits.kt).
        if (runCatching { UUID.fromString(transferId) }.isFailure || name.isBlank() || !FileLimits.allows(size, current.largeFiles) ||
            runCatching { Base64.decode(hash, Base64.DEFAULT).size == 32 }.getOrDefault(false).not() ||
            incomingFiles.containsKey(transferId)
        ) return fail(current, "Invalid file offer")
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            return fail(current, "Receiving files requires Android 10 or newer")
        }
        if (current.guest) {
            admitGuestFile(current, transferId, IncomingFileTransfer.sanitize(name), size) { takeOfferedFile(current, transferId, name, mimeType, size, hash, resumable = false) }
            return
        }
        // files_resume_draft1: the sender marked it, both show the key on protocol 2, and it is more than one block.
        takeOfferedFile(current, transferId, name, mimeType, size, hash, payload.opt("resumable") == true && FileResume.resumable(size) && current.resumeFiles)
    }

    /** A checked offer: makes room for the file and answers `files.accept`, or refuses it. */
    private fun takeOfferedFile(current: Session, transferId: String, name: String, mimeType: String, size: Long, hash: String, resumable: Boolean) {
        // Single files land in Download/Bridgey through MediaStore: refuse up front when the file, what the files
        // already arriving still need, plus 64 MiB do not fit, instead of failing when the disk fills mid-way; and
        // refuse with busy past 4 files from one Mac or 8 in all. The answer is the existing outer files.cancel
        // (the Mac ends the file and moves on), with an encrypted {transferId, code, neededBytes, freeBytes} a newer
        // Mac can read; older Macs ignore it.
        val free = runCatching { dev.bridgey.android.folders.MediaStoreTreeStore(appContext.contentResolver).freeBytes() }.getOrNull()
        val deviceId = current.remoteDeviceId
        val (admission, transfer) = synchronized(incomingFiles) {
            // Only this device's partial of this very content, never a path or ID from the sender; its bytes are read
            // again and checked against the record before anything is offered. What it holds needs no new room.
            val kept = if (resumable) claimPartial(deviceId, transferId, size, hash, name, mimeType) else null
            val inFlight = incomingFiles.entries.toList()
            val admission = incomingFileAdmission(
                size = size - (kept?.keptLength ?: 0L),
                deviceInFlight = inFlight.count { transferDevices[it.key] == deviceId },
                totalInFlight = inFlight.size,
                reservedBytes = inFlight.sumOf { it.value.expectedSize - it.value.receivedSize },
                freeBytes = free,
            )
            // Refused (busy or no room): a claimed partial stays as it was for a later attempt.
            if (admission != IncomingFileAdmission.Accept) kept?.let { endIncoming(it, keep = true) }
            val created = if (admission == IncomingFileAdmission.Accept) {
                // An agent's files land in Download/Bridgey/<its name>.
                val subfolder = if (current.agent) dev.bridgey.android.agents.agentFolderName(current.peerName) else null
                (kept ?: runCatching { IncomingFileTransfer.create(appContext, transferId, name, mimeType, size, hash, subfolder, resumable, deviceId) }.getOrNull())?.also {
                    incomingFiles[transferId] = it
                    transferDevices[transferId] = deviceId
                    // A record from the start, so a crash before the first checkpoint leaves no partial behind.
                    if (kept == null && it.resumable) saveResumeRecord(it.startRecord())
                }
            } else {
                null
            }
            admission to created
        }
        if (admission != IncomingFileAdmission.Accept) {
            val code = if (admission is IncomingFileAdmission.NoSpace) {
                dev.bridgey.android.folders.FolderCodes.INSUFFICIENT_SPACE
            } else {
                dev.bridgey.android.folders.FolderCodes.BUSY
            }
            val detail = JSONObject().put("version", 1).put("transferId", transferId).put("code", code)
            if (admission is IncomingFileAdmission.NoSpace) detail.put("neededBytes", admission.neededBytes).put("freeBytes", admission.freeBytes)
            val encrypted = Crypto.encrypt(current.pairingKey!!, detail.toString().toByteArray(Charsets.UTF_8))
            current.send(Message(kind = "files.cancel", sessionId = current.id, messageId = UUID.randomUUID().toString(), transferId = transferId,
                nonce = encrypted.nonce, ciphertext = encrypted.ciphertext))
            markTransferCancelled(transferId)
            if (admission is IncomingFileAdmission.NoSpace) {
                mutableFileTransferStatus.value = appContext.getString(R.string.file_receive_no_space)
                fileRefusedForSpace(transferId, IncomingFileTransfer.sanitize(name), deviceId, current.peerName)
            }
            diagnostics.record("transfer", "receive_refused", code)
            BridgeyLogging.i(LogCategory.FILES, "FILE refused code=$code transfer=${transferId.take(8)}")
            return
        }
        if (transfer == null) return fail(current, "Could not create file in Downloads")
        if (transfer.phase is IncomingPhase.Checking) {
            updateFileTransfer(transferId, transfer.displayName, appContext.getString(R.string.file_resume_checking, transfer.displayName), true)
            checkPartial(current, transfer)
            BridgeyLogging.i(LogCategory.FILES, LogLines.file(BridgeyLogging.policy, "checking kept part", transferId, transfer.displayName, "size=$size"))
            return
        }
        updateFileTransfer(transferId, transfer.displayName, appContext.getString(R.string.file_status_receiving, transfer.displayName, transfer.progress.status(0, force = true)), true)
        current.send(Message(kind = "files.accept", sessionId = current.id, transferId = transferId))
        BridgeyLogging.i(LogCategory.FILES, LogLines.file(BridgeyLogging.policy, "accepted", transferId, transfer.displayName, "size=$size"))
    }

    /**
     * files_resume_draft1: the partial this device kept of this content in Download/Bridgey, reopened "rw" for
     * [transferId], or null. Partials it can no longer serve (the same name with other content: the source changed)
     * go. Called under the `incomingFiles` lock.
     */
    private fun claimPartial(deviceId: String, transferId: String, size: Long, sha256: String, offeredName: String, mimeType: String): IncomingFileTransfer? {
        val record = synchronized(resumeLock) {
            val (found, gone) = resumeStore.claim(deviceId, size, sha256, IncomingFileTransfer.sanitize(offeredName), FileResume.RECEIVE_DIR, System.currentTimeMillis())
            if (gone.isNotEmpty()) partialsChanged(gone)
            found
        } ?: return null
        val reopened = IncomingFileTransfer.reopen(appContext, transferId, record, offeredName, mimeType)
        if (reopened == null) {
            // It cannot be opened "rw" any more: it goes, and the file comes from byte zero.
            synchronized(resumeLock) {
                resumeStore.release(record.part, keep = false)
                partialsChanged(listOf(record.part))
            }
        }
        return reopened
    }

    /**
     * Reads a kept partial's verified bytes again off the session's thread (up to 256 GiB), sending files.resume.wait
     * every 30 seconds meanwhile so the sender keeps waiting (and the row stays alive), then answers files.resume or,
     * when the bytes no longer match their record, files.accept from byte zero.
     */
    private fun checkPartial(current: Session, transfer: IncomingFileTransfer) {
        val transferId = transfer.transferId
        scope.launch(Dispatchers.IO) {
            val waits = launch {
                while (true) {
                    delay(resumeWaitEveryMillis)
                    if (transfer.phase !is IncomingPhase.Checking || incomingFiles[transferId] !== transfer || !registry.isActive(current)) break
                    current.send(Message(kind = "files.resume.wait", sessionId = current.id, transferId = transferId))
                    updateRunningTransfer(transferId, transfer.displayName, appContext.getString(R.string.file_resume_checking, transfer.displayName))
                }
            }
            if (resumeRereadHoldMillis > 0) delay(resumeRereadHoldMillis)
            val result = transfer.reread { if (transfer.ended) throw java.io.InterruptedIOException("ended") }
            waits.cancel()
            partialChecked(current, transfer, result)
        }
    }

    /** A kept partial was read again: propose resuming after its bytes, or start from byte zero. */
    private fun partialChecked(current: Session, transfer: IncomingFileTransfer, result: Pair<MessageDigest, ByteArray>?) {
        val transferId = transfer.transferId
        if (incomingFiles[transferId] !== transfer || !registry.isActive(current)) return
        if (transfer.propose(result)) {
            val offset = transfer.proposed ?: return
            transfer.progress.status(offset, force = true)?.let {
                updateRunningTransfer(transferId, transfer.displayName, appContext.getString(R.string.file_status_receiving, transfer.displayName, it))
            }
            sendEncrypted(current, "files.resume", FileResume.resumePayload(transferId, offset, result!!.second), transferId = transferId)
            BridgeyLogging.i(LogCategory.FILES, "FILE resume proposed transfer=${transferId.take(8)} offset=$offset")
            return
        }
        // Damaged, changed or unreadable: emptied, and the file comes from byte zero as without the key.
        if (!transfer.restart()) return dropIncoming(current, transfer, appContext.getString(R.string.file_status_write_failed))
        saveResumeRecord(transfer.startRecord())
        updateRunningTransfer(transferId, transfer.displayName, appContext.getString(R.string.file_status_receiving, transfer.displayName, transfer.progress.status(0, force = true)))
        current.send(Message(kind = "files.accept", sessionId = current.id, transferId = transferId))
        BridgeyLogging.i(LogCategory.FILES, "FILE kept part did not check out transfer=${transferId.take(8)}")
    }

    /** An incoming single file fails here: its partial and record go, and the sender is told (files.cancel). */
    private fun dropIncoming(current: Session, transfer: IncomingFileTransfer, status: String) {
        val transferId = transfer.transferId
        if (!incomingFiles.remove(transferId, transfer)) return
        endIncoming(transfer, keep = false)
        markTransferCancelled(transferId)
        if (registry.isActive(current)) current.send(Message(kind = "files.cancel", sessionId = current.id, transferId = transferId))
        updateFileTransfer(transferId, transfer.displayName, status, false)
    }

    /**
     * An incoming single file ends without being saved. With [keep] (an interruption: disconnect, timeout, quitting)
     * a resumable partial stays with its record for a later attempt; otherwise (a cancel, a failed check, bad data,
     * forgetting the device) it goes with its record.
     */
    private fun endIncoming(transfer: IncomingFileTransfer, keep: Boolean) {
        val kept = if (keep && transfer.resumable) {
            when (val k = transfer.keep()) {
                Kept.Unchanged -> true
                is Kept.Verified -> {
                    saveResumeRecord(transfer.record(k.length to k.prefix))
                    true
                }
                Kept.Nothing -> false
            }
        } else false
        if (!kept) transfer.cancel()
        if (transfer.resumable) releaseResume(transfer.uri.toString(), keep = kept)
    }

    /** Saves a partial's record (its bytes are synced first) and deletes what the limits push out. */
    private fun saveResumeRecord(record: ResumeRecord) = synchronized(resumeLock) {
        partialsChanged(resumeStore.save(record, System.currentTimeMillis()))
    }

    private fun releaseResume(part: String, keep: Boolean) = synchronized(resumeLock) {
        if (resumeStore.release(part, keep)) partialsChanged(emptyList())
    }

    /** Deletes the partials that went and writes the records. Called under [resumeLock]. */
    private fun partialsChanged(gone: List<String>) {
        gone.forEach { part -> runCatching { appContext.contentResolver.delete(Uri.parse(part), null, null) } }
        resumeFile.write(resumeStore.encode())
    }

    /** A record may name only a MediaStore entry, so a damaged one cannot point a deletion anywhere else. */
    private fun isPartialUri(part: String): Boolean =
        part.startsWith("content://media/") && runCatching { Uri.parse(part).lastPathSegment?.toLongOrNull() }.getOrNull() != null

    /** A kept partial's length now, or null when it is gone. */
    private fun partialLength(part: String): Long? =
        runCatching { appContext.contentResolver.openFileDescriptor(Uri.parse(part), "r")?.use { it.statSize } }.getOrNull()

    /**
     * Once per process, before any file arrives: records that can no longer be resumed go with their partials, and
     * pending entries in Download/Bridgey that no record names (a process death used to leave them behind) are
     * deleted. Under the same lock that creates incoming single files, so nothing in use is touched.
     */
    private fun sweepPartials() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return
        synchronized(incomingFiles) {
            synchronized(resumeLock) {
                val gone = resumeStore.sweep(System.currentTimeMillis(), ::partialLength)
                if (gone.isNotEmpty()) partialsChanged(gone)
                val named = resumeStore.records.map { it.part }.toSet() + incomingFiles.values.map { it.uri.toString() }
                val orphans = pendingDownloads().filter { it.toString() !in named }
                orphans.forEach { runCatching { appContext.contentResolver.delete(it, null, null) } }
                if (gone.isNotEmpty() || orphans.isNotEmpty()) {
                    BridgeyLogging.i(LogCategory.FILES, "FILE swept kept=${resumeStore.records.size} expired=${gone.size} orphans=${orphans.size}")
                }
            }
        }
    }

    /** This app's pending entries directly in Download/Bridgey (single files; folders write below it). */
    @android.annotation.TargetApi(Build.VERSION_CODES.Q)
    private fun pendingDownloads(): List<Uri> = runCatching {
        val collection = MediaStore.Downloads.EXTERNAL_CONTENT_URI
        val projection = arrayOf(MediaStore.Downloads._ID)
        val selection = "${MediaStore.Downloads.RELATIVE_PATH} = ? AND ${MediaStore.Downloads.IS_PENDING} = 1"
        val arguments = arrayOf(FileResume.RECEIVE_DIR)
        val cursor = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            appContext.contentResolver.query(collection, projection, android.os.Bundle().apply {
                putString(android.content.ContentResolver.QUERY_ARG_SQL_SELECTION, selection)
                putStringArray(android.content.ContentResolver.QUERY_ARG_SQL_SELECTION_ARGS, arguments)
                putInt(MediaStore.QUERY_ARG_MATCH_PENDING, MediaStore.MATCH_INCLUDE)
            }, null)
        } else {
            @Suppress("DEPRECATION")
            appContext.contentResolver.query(MediaStore.setIncludePending(collection), projection, selection, arguments, null)
        }
        cursor?.use { c ->
            val id = c.getColumnIndexOrThrow(MediaStore.Downloads._ID)
            buildList { while (c.moveToNext()) add(android.content.ContentUris.withAppendedId(collection, c.getLong(id))) }
        }.orEmpty()
    }.getOrDefault(emptyList())

    /**
     * files.resume for a file this phone offered: continue after the receiver's bytes when their SHA-256 is this file's
     * own over the same length, else from byte zero; the sending coroutine answers files.resume.ack. One that decrypts
     * but was never asked for (the offer was not resumable) ends the file.
     */
    private fun receiveFileResume(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val transferId = message.transferId ?: return
        if (!ownsTransfer(current, transferId)) return
        val plaintext = Crypto.decrypt(
            current.pairingKey!!,
            message.nonce ?: return fail(current, "Invalid encrypted file resume"),
            message.ciphertext ?: return fail(current, "Invalid encrypted file resume"),
        ) ?: return fail(current, "Invalid encrypted file resume")
        val accepted = pendingFileAccepts[transferId] ?: return
        val resume = outgoingResumes[transferId]
        if (resume == null) {
            // Never offered resumable: the receiver broke the rules, so the file ends here.
            pendingFileAccepts.remove(transferId)?.complete(false)
            abandonOffered(transferId)
            outgoingFileJobs.remove(transferId)?.cancel()
            mutableFileTransfers.value[transferId]?.let { updateFileTransfer(transferId, it.name, appContext.getString(R.string.file_status_failed), false) }
            return
        }
        if (resume.answer != null) return
        resume.answer = FileResume.senderAnswer(plaintext, transferId, resume.size, resume.sha256, resume.blocks)
        pendingFileAccepts.remove(transferId)
        accepted.complete(true)
    }

    /**
     * files.resume.ack for a file this phone proposed to resume: chunks follow from the offset proposed, or from byte
     * zero. Anything else cancels the file and its partial goes.
     */
    private fun receiveFileResumeAck(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val transferId = message.transferId ?: return
        if (!ownsTransfer(current, transferId)) return
        val plaintext = Crypto.decrypt(
            current.pairingKey!!,
            message.nonce ?: return fail(current, "Invalid encrypted file resume answer"),
            message.ciphertext ?: return fail(current, "Invalid encrypted file resume answer"),
        ) ?: return fail(current, "Invalid encrypted file resume answer")
        val transfer = incomingFiles[transferId] ?: return
        val proposed = transfer.proposed
        when (proposed?.let { FileResume.parseAck(plaintext, transferId, it) }) {
            null -> dropIncoming(current, transfer, appContext.getString(R.string.file_status_failed))
            proposed -> transfer.agreed()
            else -> {
                if (!transfer.restart()) return dropIncoming(current, transfer, appContext.getString(R.string.file_status_write_failed))
                saveResumeRecord(transfer.startRecord())
                updateRunningTransfer(transferId, transfer.displayName, appContext.getString(R.string.file_status_receiving, transfer.displayName, transfer.progress.status(0, force = true)))
            }
        }
    }

    private fun receiveFileChunk(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val transferId = message.transferId ?: return
        if (!ownsTransfer(current, transferId)) return
        val transfer = incomingFiles[transferId] ?: run {
            if (transferId in cancelledTransferIds) return
            return fail(current, "Unknown file transfer")
        }
        val chunk = Crypto.decrypt(
            current.pairingKey!!,
            message.nonce ?: return fail(current, "Invalid encrypted file chunk"),
            message.ciphertext ?: return fail(current, "Invalid encrypted file chunk"),
        ) ?: return fail(current, "Invalid encrypted file chunk")
        val appended = runCatching { transfer.append(chunk, message.sequence ?: -1) }
        if (appended.isFailure) {
            if (incomingFiles.remove(transfer.transferId, transfer)) endIncoming(transfer, keep = false)
            return fail(current, "Invalid file data")
        }
        appended.getOrNull()?.let { saveResumeRecord(transfer.record(it)) }
        transfer.progress.status(transfer.receivedSize)?.let {
            updateRunningTransfer(transferId, transfer.displayName, appContext.getString(R.string.file_status_receiving, transfer.displayName, it))
        }
        current.send(
            Message(
                kind = "files.chunk.ack",
                sessionId = current.id,
                transferId = transferId,
                sequence = message.sequence,
            ),
        )
    }

    private fun receiveFileComplete(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val plaintext = Crypto.decrypt(
            current.pairingKey!!,
            message.nonce ?: return fail(current, "Invalid encrypted file completion"),
            message.ciphertext ?: return fail(current, "Invalid encrypted file completion"),
        ) ?: return fail(current, "Invalid encrypted file completion")
        val payload = runCatching { JSONObject(plaintext.toString(Charsets.UTF_8)) }.getOrNull()
            ?: return fail(current, "Invalid file completion")
        val transferId = payload.optString("transferId")
        if (folders.handles(transferId)) return folders.fileComplete(current.remoteDeviceId, transferId, payload.optString("sha256"))
        if (!ownsTransfer(current, transferId)) return
        val transfer = incomingFiles.remove(transferId) ?: run {
            if (transferId in cancelledTransferIds) return
            return fail(current, "Unknown file transfer")
        }
        val savedUri = runCatching { transfer.finish(payload.optString("sha256")) }.getOrNull()
        // Saved or failed, this partial is never resumed again.
        if (transfer.resumable) releaseResume(transfer.uri.toString(), keep = false)
        if (savedUri == null) {
            transfer.cancel()
            mutableFileTransferStatus.value = appContext.getString(R.string.file_status_verify_failed)
            return fail(current, "File verification failed")
        }
        updateFileTransfer(transferId, transfer.displayName, appContext.getString(R.string.file_status_saved, transfer.displayName), false, TransferEnd.RECEIVED, savedUri = savedUri)
        if (current.agent) {
            agents.record(
                current.remoteDeviceId, dev.bridgey.android.agents.AuditAction.FILES_RECEIVE, dev.bridgey.android.agents.AuditOutcome.DELIVERED,
                "${transfer.displayName}, ${transfer.expectedSize} bytes",
            )
        }
        ReceivedFileNotifier.show(appContext, transfer.displayName, savedUri, current.peerName)
        current.send(Message(kind = "files.complete.ack", sessionId = current.id, transferId = transferId))
        BridgeyLogging.i(LogCategory.FILES, LogLines.file(BridgeyLogging.policy, "received", transferId, transfer.displayName))
    }

    private fun receiveFileCancel(current: Session, message: Message) {
        val transferId = message.transferId
        if (transferId == null || !ownsTransfer(current, transferId)) return
        if (guestFiles[transferId]?.session === current) {
            takeGuestFile(transferId)
            markTransferCancelled(transferId)
            current.send(Message(kind = "files.cancel.ack", sessionId = current.id, transferId = transferId))
            return
        }
        // A file this phone was sending did not arrive, whether the other end refused it or someone cancelled it there: it
        // ends as failed, with Retry. A cancel that comes after the end changes nothing.
        val row = mutableFileTransfers.value[transferId]
        val sending = row?.outgoing ?: outgoingFileSources.containsKey(transferId)
        markTransferCancelled(transferId)
        // A cancel is someone saying they do not want the file: a kept partial goes too.
        incomingFiles.remove(transferId)?.let { endIncoming(it, keep = false) }
        // Also one that waited for its device, which cancelled it there meanwhile.
        synchronized(resumeLock) { resumeStore.dropTransfer(current.remoteDeviceId, transferId).let { if (it.isNotEmpty()) partialsChanged(it) } }
        outgoingFileJobs.remove(transferId)?.cancel()
        pendingFileAccepts.remove(transferId)?.complete(false)
        pendingFileCompletions.remove(transferId)?.complete(false)
        if (!sending) removeFileTransfer(transferId, appContext.getString(R.string.file_status_cancelled_by, current.peerName))
        else if (row?.active == true) {
            val reason = when (cancelCode(current, message)) {
                dev.bridgey.android.folders.FolderCodes.INSUFFICIENT_SPACE -> R.string.ux_file_no_space_there
                dev.bridgey.android.folders.FolderCodes.BUSY -> R.string.ux_file_busy_there
                GUEST_DECLINED -> R.string.guest_declined_there
                GUEST_LIMIT -> R.string.guest_limit_there
                else -> R.string.file_status_refused
            }
            removeFileTransfer(transferId, appContext.getString(reason, current.peerName), TransferEnd.FAILED)
        }
        current.send(Message(kind = "files.cancel.ack", sessionId = current.id, transferId = transferId))
        BridgeyLogging.i(LogCategory.FILES, LogLines.file(BridgeyLogging.policy, "cancellation received", transferId))
    }

    /** Why the other end refused a file, from the encrypted detail of its files.cancel; null when it does not say. */
    private fun cancelCode(current: Session, message: Message): String? {
        val key = current.pairingKey ?: return null
        val plaintext = Crypto.decrypt(key, message.nonce ?: return null, message.ciphertext ?: return null) ?: return null
        return runCatching { JSONObject(plaintext.toString(Charsets.UTF_8)) }.getOrNull()
            ?.takeIf { it.optString("transferId") == message.transferId }?.optString("code")
    }

    /**
     * Before a disconnect ends them: the single files this phone was sending or had queued for [deviceId] (null: every
     * device) that can resume there, to send again when it reconnects (Settings > Files > Resume interrupted files
     * automatically).
     */
    private fun rememberInterrupted(deviceId: String?) = keepInterrupted(
        mutableFileTransfers.value.values.filter {
            it.active && it.kind == TransferKind.FILE && outgoingFileSources.containsKey(it.id) && !incomingFiles.containsKey(it.id) &&
                (deviceId == null || it.deviceId == deviceId) && it.deviceId in resumePeers
        },
    )

    /** These go again on reconnect; where that needs no tap, a restart of Bridgey does not lose them either. */
    private fun keepInterrupted(rows: List<FileTransferState>) {
        val now = System.currentTimeMillis()
        rows.forEach { row -> row.deviceId?.let { interruptedFiles[row.id] = InterruptedFile(it, now) } }
        if (!settings.state.value.autoResumeFiles) return
        waitingFiles.interrupted(
            rows.filter { row -> row.deviceId?.let(::isAgent) == false }.sortedBy { it.startedAtMillis }
                .mapNotNull { row -> outgoingFileSources[row.id]?.let { row to it } },
            confirmingFiles::contains,
        )
    }

    /**
     * [deviceId] is back with Files on and the resume key: the single files a disconnect interrupted within the last 24
     * hours go again, in the order they were queued, unless the person turned that off while it was a setting.
     */
    private fun resendInterrupted(deviceId: String) {
        if (interruptedFiles.values.none { it.deviceId == deviceId }) return
        if (!settings.state.value.autoResumeFiles || deviceId !in resumePeers || !isFeatureAvailable(BridgeyFeature.FILES, deviceId)) return
        val now = System.currentTimeMillis()
        val due = interruptedFiles.entries.filter { it.value.deviceId == deviceId }.mapNotNull { (id, file) ->
            interruptedFiles.remove(id)
            val row = mutableFileTransfers.value[id] ?: return@mapNotNull null
            val fresh = now - file.atMillis in 0 until FileResume.LIFETIME_MILLIS
            if (fresh && !row.active && row.outcome == TransferEnd.INTERRUPTED && outgoingFileSources.containsKey(id)) row else null
        }.sortedBy { it.startedAtMillis }
        if (due.isNotEmpty()) BridgeyLogging.i(LogCategory.FILES, "FILE resending interrupted count=${due.size} peer=${deviceId.take(8)}")
        due.forEach { retryFileTransfer(it.id) }
    }

    /** The files a disconnect stopped that go on by themselves say so. */
    private fun showWaitingToContinue() {
        val status = appContext.getString(R.string.file_status_waiting_to_continue)
        mutableFileTransfers.update { rows ->
            rows.mapValues { (id, row) ->
                if (row.kind == TransferKind.FILE && row.outcome == TransferEnd.INTERRUPTED && resumesByItself(id)) row.copy(status = status) else row
            }
        }
    }

    /** An interrupted transfer that goes on without anyone here, once its device is back. */
    fun resumesByItself(transfer: FileTransferState): Boolean = when {
        transfer.folder != null -> transfer.folder.resumable
        outgoingFileSources.containsKey(transfer.id) -> resumesByItself(transfer.id)
        // The sender sends it again when both ends can resume.
        else -> transfer.deviceId?.let(resumePeers::contains) == true
    }

    /**
     * Ends the current and waiting outgoing files of [deviceId] (null: all) after the session is lost. They remain
     * retryable. A file that already ended (cancelled, its job still winding down as the current file) keeps how it ended.
     */
    private fun interruptFileQueue(deviceId: String? = null) {
        val queues = if (deviceId == null) fileSendQueues.values.toList() else listOfNotNull(fileSendQueues[deviceId])
        queues.flatMap { it.removeAll() }.filter { mutableFileTransfers.value[it]?.active == true }
            .forEach { removeFileTransfer(it, appContext.getString(R.string.file_status_interrupted_retry), TransferEnd.INTERRUPTED) }
    }

    private fun markTransferCancelled(transferId: String) {
        cancelledTransferIds += transferId
        while (cancelledTransferIds.size > 64) cancelledTransferIds.firstOrNull()?.let(cancelledTransferIds::remove)
    }

    /**
     * Sets a transfer's row. Rows change on several threads at once (a send's own job, the session reading the other
     * end's messages, the screen), so every change is one atomic step on the map: a change made from a map another
     * thread has just replaced would undo that thread's change.
     */
    private fun updateFileTransfer(
        id: String,
        name: String,
        status: String,
        active: Boolean,
        outcome: TransferEnd? = if (active) null else TransferEnd.FAILED,
        running: Boolean = false,
        savedUri: Uri? = null,
    ) {
        val deviceId = transferDevices[id]
        val deviceName = deviceId?.let { device ->
            registry.connections().firstOrNull { it.deviceId == device }?.peerName
                ?: trust.trustedDevices.value.firstOrNull { it.id == device }?.name
        }
        val percent = Regex("(\\d{1,3})%").find(status)?.groupValues?.get(1)?.toIntOrNull()?.coerceIn(0, 100)
        var changed = true
        mutableFileTransfers.update { transfers ->
            val previous = transfers[id]
            if (running && previous?.active != true) {
                changed = false
                return@update transfers
            }
            // A file cancelled here stays cancelled: its own work, winding down, must not turn it into a failure.
            if (outcome == TransferEnd.FAILED && previous?.active == false && previous.outcome == TransferEnd.CANCELLED) {
                changed = false
                return@update transfers
            }
            changed = true
            batched(transfers + (id to FileTransferState(
                id = id,
                name = name,
                status = status,
                active = active,
                progressPercent = percent,
                startedAtMillis = previous?.startedAtMillis ?: System.currentTimeMillis(),
                retryable = !active && outgoingFileSources.containsKey(id),
                deviceId = deviceId ?: previous?.deviceId,
                deviceName = deviceName ?: previous?.deviceName.orEmpty(),
                outgoing = previous?.outgoing ?: outgoingFileSources.containsKey(id),
                batch = previous?.batch,
                outcome = outcome,
                savedUri = savedUri ?: previous?.savedUri,
            )), id, System.currentTimeMillis())
        }
        if (!changed) return
        pruneTransferHistory()
        refreshFileTransferSummary(status)
        if (active) armStallSweep()
    }

    /**
     * A line from a transfer's own work (preparing, waiting, progress, verifying, re-reading a kept part): it counts
     * only while the row is still running. A cancel, an interruption or a stall can end the row while a chunk is on its
     * way; that chunk's progress line must not bring the row back as running, or a disconnect afterwards takes it for
     * an interrupted file and sends it again on reconnect (the 28 Nov soak).
     */
    private fun updateRunningTransfer(id: String, name: String, status: String) =
        updateFileTransfer(id, name, status, active = true, running = true)

    private fun removeFileTransfer(id: String, status: String, outcome: TransferEnd = TransferEnd.CANCELLED) {
        // A camera photo that never started (queue stopped, disconnected): its request learns now.
        if (outgoingFileJobs[id] == null) cameraTransferEnded(id)
        mutableFileTransfers.update { transfers ->
            val previous = transfers[id] ?: return@update transfers
            batched(transfers + (id to previous.copy(
                status = status,
                active = false,
                progressPercent = null,
                retryable = outgoingFileSources.containsKey(id),
                queued = false,
                outcome = outcome,
            )), id, System.currentTimeMillis())
        }
        pruneTransferHistory()
        refreshFileTransferSummary(status)
    }

    private fun pruneTransferHistory() {
        var discarded: Set<String> = emptySet()
        mutableFileTransfers.update { transfers ->
            val retained = retainedTransfers(transfers)
            discarded = transfers.keys - retained.keys
            retained
        }
        discarded.forEach { outgoingFileSources.remove(it); transferDevices.remove(it); interruptedFiles.remove(it) }
        if (discarded.isNotEmpty()) outgoingOwnershipChanged()
    }

    private fun refreshFileTransferSummary(fallback: String? = null) {
        val activeTransfers = mutableFileTransfers.value.values.filter { it.active }
        mutableFileTransferActive.value = activeTransfers.isNotEmpty()
        mutableFileTransferStatus.value = (activeTransfers.firstOrNull { !it.queued } ?: activeTransfers.firstOrNull())?.status ?: fallback
    }

    /** Refuses an offer before answering it: pairing.cancel with [reason] (no tag, there is no key yet), then close. */
    private fun refuseOffer(current: Session, reason: String) {
        diagnostics.record("pairing", "inbound_refused", reason)
        current.dropReason = "refused_$reason"
        current.send(Message(kind = "pairing.cancel", sessionId = current.id, reason = reason))
        current.close()
    }

    /** An older Bridgey offered to pair while this phone was accepting pairings: say so, unless a pairing is on screen. */
    private fun showOldVersion(current: Session) {
        val shown = pairingSlot.locked {
            val flow = mutablePairingFlow.value
            val free = pairingSession == null && (flow is PairingState.Idle || flow is PairingState.Failed || flow is PairingState.Paired)
            if (free) {
                lastTarget = PairingTarget(current.peerName, deviceId = current.remoteDeviceId)
                mutablePairingFlow.value = PairingState.Failed(PairingFailure.OLD_VERSION, current.peerName)
            }
            free
        }
        if (shown) publish()
    }

    private fun verificationState(current: Session) = PairingState.Verification(
        current.peerName, current.code!!, current.token, current.localConfirmed, current.remoteConfirmed,
        invitedPlatform = current.remotePlatform,
    )

    /** Codes match tapped here or there: the prompt shows who is still to tap. */
    private fun refreshVerification(current: Session) {
        val changed = pairingSlot.locked {
            val shows = pairingSession === current && current.prompted && !current.authenticated && !current.closed
            if (shows) mutablePairingFlow.value = verificationState(current)
            shows
        }
        if (changed) publish()
    }

    /** An offer over a tunnel: a plain reconnect, protocol 2, from a device this phone already trusts. */
    private fun tunnelOfferAllowed(message: Message): Boolean = dev.bridgey.android.connect.TunnelRules.offerAllowed(
        trusted = message.deviceId?.let(::tunnelTrusted) == true,
        committed = message.commitment != null || message.publicKey == null,
        protocolVersion = message.protocolVersion ?: 1L,
    )

    private fun authenticateOrPrompt(current: Session) {
        // The invite tunnel the user started carries exactly one committed protocol 2 first pairing, from this phone.
        if (current.invite != null && !dev.bridgey.android.connect.TunnelRules.inviteSessionAllowed(
                // The end that made a `v: 2` invite answers the other end's commitment instead ([answerInviteOffer]).
                initiatedLocally = current.initiatedLocally || current.invite?.second != null,
                committed = current.committed || (current.invite?.second != null && current.remoteCommitment != null),
                tagged = current.envelopeKey != null,
            )
        ) {
            BridgeyLogging.w(LogCategory.CONNECTION, "CONNECT invite session refused")
            diagnostics.record("transport", "tunnel_refused", "invite_session")
            return failHandshake(current, PairingFailure.INVALID, "Invite pairing without a protocol 2 commitment")
        }
        // A tunnel never prompts and never runs without envelope tags: it is a reconnect of a paired device.
        if (current.tunnel != null && current.invite == null && !dev.bridgey.android.connect.TunnelRules.sessionAllowed(
                trusted = tunnelTrusted(current.remoteDeviceId),
                autoConfirms = PairingRules.autoConfirms(current.position(), trust.identityKey(current.remoteDeviceId) != null),
                tagged = current.envelopeKey != null,
            )
        ) {
            BridgeyLogging.w(LogCategory.CONNECTION, "CONNECT tunnel session refused peer=${current.remoteDeviceId.take(8)}")
            diagnostics.record("transport", "tunnel_refused", device = current.remoteDeviceId)
            current.dropReason = "tunnel_refused"
            current.close()
            return
        }
        // A device that once spoke protocol 2 keeps it: a session without envelope tags is a downgrade.
        if (current.envelopeKey == null && trust.pinnedProtocol(current.remoteDeviceId) >= SessionSecurity.PROTOCOL_VERSION) {
            return failHandshake(current, PairingFailure.INVALID, "Protocol downgrade refused")
        }
        // Only a plain reconnect confirms by itself; a committed pairing prompts even under a trusted device ID.
        if (PairingRules.autoConfirms(current.position(), trust.identityKey(current.remoteDeviceId) != null)) {
            confirm(current)
            return
        }
        // A first pairing needs the dialler's commitment (protocol 2 on both ends); without it the code proves nothing.
        if (!PairingRules.mayPromptUntrusted(current.position())) {
            current.dropReason = if (current.initiatedLocally) "wrong_device" else "pairing_needs_protocol_2"
            current.send(
                Message(
                    kind = "pairing.cancel",
                    sessionId = current.id,
                    reason = if (current.initiatedLocally) PairingCancelReason.CANCELLED else PairingCancelReason.NOT_TRUSTED,
                ),
            )
            return failHandshake(current, PairingFailure.INVALID, "Pairing without a key commitment refused")
        }
        // The code prompt belongs to one pairing at a time. A pairing this phone started keeps it even before its code
        // is ready, also between its dials while it waits for Allow pairing on that device (the slot is empty then): only
        // the tapped device's own offer sets that wait aside first ([yieldOwnPairing]). The busy check, the claim and the
        // published prompt are one step, so two pairings cannot race.
        val claimed = pairingSlot.locked {
            val ownWaitForAllow = allowWaitStartedAt != null && !current.initiatedLocally && pairingSession !== current
            !ownWaitForAllow && pairingSlot.claim(current, busy = { existing -> !existing.closed && (existing.code != null || existing.initiatedLocally) }) {
                current.prompted = true
                current.promptedAtMillis = SystemClock.elapsedRealtime()
                allowWaitStartedAt = null
                allowRetryJob?.cancel()
                // The code shows: a parked pairing does not come back after this.
                parkedPairing = null
                lastTarget = current.target ?: PairingTarget(current.peerName, deviceId = current.remoteDeviceId)
                mutablePairingRequest.value?.takeIf { it.deviceId.equals(current.remoteDeviceId, ignoreCase = true) }?.let { mutablePairingRequest.value = null }
                mutablePairingFlow.value = verificationState(current)
            }
        }
        if (!claimed) {
            BridgeyLogging.w(LogCategory.CONNECTION, "PAIRING rejected: another pairing is waiting for confirmation")
            current.failure = PairingFailure.BUSY
            current.dropReason = "busy"
            current.send(Message(kind = "pairing.cancel", sessionId = current.id, reason = PairingCancelReason.BUSY))
            current.close()
            return
        }
        publish()
    }

    private fun confirm(current: Session) {
        if (current.localConfirmed || current.closed) return
        // The other end may finish as soon as it hears this, so what has to come first is done before it goes.
        if (current.remoteConfirmed) tellAccount(current)
        current.localConfirmed = true
        val identityKey = identity.publicKey()
        current.send(
            Message(
                kind = "pairing.confirm",
                sessionId = current.id,
                deviceId = localDeviceId,
                identityKey = identityKey,
                proof = Crypto.confirmationProof(current.pairingKey!!, current.id, localDeviceId, identityKey),
                signature = identity.sign(authTranscript(current)),
                platform = current.ownInvitePlatform,
            ),
        )
        completeIfConfirmed(current)
    }

    /** The key [current] proved may not be trusted: another one is saved, or none is and no code was shown. */
    private fun refuseIdentity(current: Session, savedKey: String?) {
        if (savedKey != null) return failHandshake(current, PairingFailure.IDENTITY_CHANGED, "Pinned identity changed")
        current.dropReason = PairingCancelReason.NOT_TRUSTED
        current.send(Message(kind = "pairing.cancel", sessionId = current.id, reason = PairingCancelReason.NOT_TRUSTED))
        failHandshake(current, PairingFailure.INVALID, "Reconnect without a saved identity")
    }

    private fun authTranscript(current: Session): ByteArray {
        val fields = if (current.initiatedLocally) {
            listOf(localDeviceId, current.remoteDeviceId, current.localEphemeralKey, current.remoteEphemeralKey)
        } else {
            listOf(current.remoteDeviceId, localDeviceId, current.remoteEphemeralKey, current.localEphemeralKey)
        }
        // On a Connect anywhere tunnel the signatures also bind the QUIC connection (its exporter),
        // so a relay or anyone in the middle cannot splice two tunnels together.
        current.tunnel?.let { tunnel ->
            val transcript = dev.bridgey.android.connect.tunnelTranscript(current.id, fields[0], fields[1], fields[2], fields[3], tunnel.exporter)
            // An invite pairing also binds the invite: a tunnel made from someone else's invite cannot complete.
            current.invite?.second?.let { second ->
                val theirs = current.remotePlatform.orEmpty()
                val own = dev.bridgey.android.agents.OWN_PLATFORM
                return if (current.initiatedLocally) dev.bridgey.android.agents.meshInviteTranscript(transcript, second.hash, own, theirs)
                else dev.bridgey.android.agents.meshInviteTranscript(transcript, second.hash, theirs, own)
            }
            return current.invite?.let { dev.bridgey.android.agents.inviteTranscript(transcript, it.secret) } ?: transcript
        }
        return (listOf("bridgey-auth-v1", current.id) + fields).joinToString("\u0000").toByteArray()
    }

    /**
     * People compared a code with this device, whatever for: the list hears it before the pairing is written down, or an old
     * removal would take the device away again. Never under this coordinator's lock: the list's answer needs it.
     */
    private fun tellAccount(current: Session) {
        if (!current.prompted || current.accountTold) return
        account?.paired(accountPeer(current))
        current.accountTold = true
    }

    private fun completeIfConfirmed(current: Session) {
        if (!current.localConfirmed || !current.remoteConfirmed || current.authenticated) return
        tellAccount(current)
        finishConfirmed(current)
    }

    @Synchronized private fun finishConfirmed(current: Session) {
        if (!current.localConfirmed || !current.remoteConfirmed || current.authenticated) return
        // Trusted when it confirmed by itself, and taken off since (a removal on the list, a Forget): it does not come back.
        // Asked here so that nothing below runs for it, and again with the write ([AndroidTrustRegistry.saveIf]).
        val identityKey = current.remoteIdentityKey ?: return
        val pinnedKey = trust.identityKey(current.remoteDeviceId)
        if (!PairingRules.mayTrust(current.prompted, pinnedKey, identityKey)) return refuseIdentity(current, pinnedKey)
        val deliberate = current.prompted || current.target != null
        if (deliberate) held.release(current.remoteDeviceId)
        if (PairingRules.heldBlocksCompletion(held.isHeld(current.remoteDeviceId), deliberate)) {
            // Disconnected by the user on this phone: its own reconnect closes until the user connects again.
            current.dropReason = "user_disconnect"
            dialFinished(current)
            current.close()
            publish()
            return
        }
        // A device paired by invite is always an agent: the link never chooses how far it is trusted (H1). A first pairing
        // over the tailnet starts the same way, whatever the device says it is, until the person trusts it as theirs.
        // A new identity key counts as a first pairing, also under a device ID this phone already trusts (the ID is the
        // other device's own choice).
        // A guest, new or known, connects on the same network only: never the tailnet, a tunnel or a public address.
        val ends = current.guestMillis?.takeIf { current.prompted }?.let { GuestRules.endsAt(trust.guestClock.now(), it) }
        val known = trust.guest(current.remoteDeviceId).takeUnless { current.prompted }
        if ((ends != null || known != null) &&
            (current.tunnel != null || current.invite != null || !GuestRules.sameNetwork(current.remoteAddress, current.localAddress))
        ) return failHandshake(current, PairingFailure.GUEST_NETWORK, "Guest on another network")
        // A device joining one's own list, or let onto it (account/AccountController.kt), is one's own once the codes match:
        // it is not restricted as other devices paired by a link or over the tailnet are.
        val accountPair = current.prompted && current.accountPair
        val newHere = trust.recordKey(current.remoteDeviceId) != current.remoteIdentityKey
        val viaTailnet = !accountPair && current.tunnel == null && current.invite == null && trust.savedKey(current.remoteDeviceId) != current.remoteIdentityKey &&
            current.remoteHost?.let { dev.bridgey.android.agents.isTailnetAddress(it) } == true
        if (accountPair && newHere) holdBack(current.remoteDeviceId)
        val saved = trust.saveIf(current.remoteDeviceId, current.peerName, identityKey,
            // An invite `v: 2` stores the kind the device signed, and starts restricted all the same ([CodePairing.invited]).
            platform = current.remotePlatform.takeIf { current.invite?.second != null }
                ?: if (current.invite != null || viaTailnet) dev.bridgey.android.agents.AGENT_PLATFORM else null,
            pairing = if (!current.prompted) null else CodePairing(
                guest = ends?.let { GuestRecord(it, ownEndsAt = it, peerEndsAt = null, seenAt = trust.guestClock.now()) },
                invited = current.invite?.second != null && !accountPair,
                own = accountPair,
            ),
        ) { savedKey -> !current.closed && PairingRules.mayTrust(current.prompted, savedKey, identityKey) }
        if (saved == TrustWrite.REFUSED) {
            if (!current.closed) refuseIdentity(current, trust.identityKey(current.remoteDeviceId))
            return
        }
        val accountOnly = saved == TrustWrite.ACCOUNT_ONLY
        current.guest = ends != null || known != null || trust.guest(current.remoteDeviceId) != null
        current.accountOnly = accountOnly
        if (current.prompted) {
            // A pairing with a code starts over: nothing a guest had, or had before it became one, carries on.
            guestUsage.remove(current.remoteDeviceId)
            guestsEnding.remove(current.remoteDeviceId)
            if (current.guest) {
                dropResumable(current.remoteDeviceId)
                connectStore.forget(current.remoteDeviceId)
                settings.removeDevice(current.remoteDeviceId)
            }
        }
        if (viaTailnet) {
            trust.markTailnet(current.remoteDeviceId)
            agents.paired(current.remoteDeviceId)
        }
        // From here on only answers and agent messages go to an agent on this session.
        current.agent = !accountOnly && isAgent(current.remoteDeviceId)
        // The core resets its back-off for this peer only once a session on the tunnel authenticated.
        current.tunnel?.let { tunnel ->
            dev.bridgey.android.connect.ConnectTiming.mark("app.authenticated", current.remoteDeviceId, tunnel.route.route)
            connect?.tunnelAuthenticated(tunnel.tunnelId)
        }
        if (current.envelopeKey != null && !accountOnly) trust.pinProtocol(current.remoteDeviceId, SessionSecurity.PROTOCOL_VERSION)
        // Fast transfers only on protocol 2: binary frames are bound to the sender's ID like envelope tags. Allowed
        // before the session becomes active, so the reader is ready before anything can tell the peer about them.
        val sessionKey = current.pairingKey
        if (sessionKey != null && current.envelopeKey != null) {
            current.allowBinaryFrames(SessionSecurity.fastFrameKey(sessionKey), current.tagSender, current.remoteDeviceId)
        }
        val stale = { session: Session ->
            sessionLooksStale(session.heartbeatSupported, session.lastReceivedAtMillis, SystemClock.elapsedRealtime(), session.tunnel != null)
        }
        // LAN first: a live session that carries a transfer keeps it. Worked out here, never under the registry's lock.
        val activeTransfer = registry.session(current.remoteDeviceId)?.let { it !== current && hasActiveTransfer(current.remoteDeviceId) } ?: false
        var verdict: DuplicateVerdict? = null
        when (val admission = registry.authenticate(
            current, current.remoteDeviceId, current.peerName,
            tierOf = { it.tier }, activeTransfer = activeTransfer, rememberedLanFirst = trust.lanFirstRemembered(current.remoteDeviceId),
            onVerdict = { verdict = it }, isStale = stale,
        )) {
            SessionRegistry.Admission.Rejected -> {
                // A live session for this device wins the duplicate rule; this socket closes quietly.
                BridgeyLogging.i(LogCategory.CONNECTION, "TRANSPORT duplicate session closed peerId=${current.remoteDeviceId.take(8)} tier=${current.tier.wire} verdict=${verdict?.name?.lowercase()}")
                // "transfer": the live session carries a transfer; "tier": it is on a better path (LAN first).
                diagnostics.record("transport", "duplicate_closed", device = current.remoteDeviceId, detail = verdict?.detail)
                pairingSlot.releaseIf(current) { mutablePairingFlow.value = PairingState.Idle }
                current.dropReason = "duplicate"
                dialFinished(current)
                current.close()
                publish()
                return
            }
            is SessionRegistry.Admission.Accepted -> admission.replaced?.let {
                BridgeyLogging.i(LogCategory.CONNECTION, "TRANSPORT duplicate session replaced peerId=${current.remoteDeviceId.take(8)} tier=${it.tier.wire}->${current.tier.wire}")
                // "stale": the old session had gone silent, so the new one won whichever side dialled it; "tier": the new
                // one is on a better path (LAN first).
                diagnostics.record("transport", "duplicate_replaced", device = current.remoteDeviceId, detail = verdict?.detail)
                if (it.agent) agents.sessionEnded(it.remoteDeviceId, it.agentSessionToken)
                it.dropReason = "replaced"
                it.close()
                // The registry already gave this device to the new session, so the old one's close finds nothing to
                // disconnect: its transfers end here, or they would stay active for good. With LAN first a session
                // carrying a transfer is never replaced (only a stale one), so this is a safety net.
                cancelTransfers(current.remoteDeviceId)
                // Clipboard pushes and paste fetches ran on the old session, which is gone: they fail now instead of
                // waiting out the 30 s stall timeout, so a paste in progress ends at once.
                clipboardSessionEnded(current.remoteDeviceId)
            }
        }
        devicePresence.remove(current.remoteDeviceId)
        presenceExpiry.remove(current.remoteDeviceId)?.cancel()
        presenceChanged()
        current.authenticated = true
        dialFinished(current)
        val source = if (current.initiatedLocally) AddressSource.OUTBOUND else AddressSource.INBOUND
        val port = if (current.initiatedLocally) current.remotePort else ReconnectPolicy.LISTENING_PORT
        val attempts = reconnect.entry(current.remoteDeviceId)?.attempts ?: 0
        reconnect.connected(current.remoteDeviceId, current.remoteHost, port, source)
        health.connected(current.remoteDeviceId, current.remoteHost, current.initiatedLocally, System.currentTimeMillis(), current.tunnel?.let { routeClass(it.route) })
        val tunnelRoute = current.tunnel?.route
        registry.update(current.remoteDeviceId) { it.copy(connectRoute = tunnelRoute) }
        BridgeyLogging.i(LogCategory.CONNECTION, "RECONNECT connected peer=${current.remoteDeviceId.take(8)} via=${source.key} address=${current.remoteHost?.let(::addressTag) ?: "unknown"} attempts=$attempts")
        diagnostics.record("transport", "connected", source.key, device = current.remoteDeviceId, detail = "after_${attempts}_attempts")
        val prompted = current.prompted
        val invited = current.invite != null
        pairingSlot.releaseIf(current) {
            // An invite pairing goes straight to the agent's permissions (agentPaired), which say it paired.
            mutablePairingFlow.value = if (prompted && !invited) PairingState.Paired(current.remoteDeviceId, current.peerName, current.guest) else PairingState.Idle
        }
        if (invited) {
            endInvite(inviteRun)
            lastInvite = null
            if (current.agent) {
                agents.paired(current.remoteDeviceId)
                mutableAgentPaired.value = current.remoteDeviceId
            }
            diagnostics.record("pairing", "invite_paired")
        }
        // A finished pairing closes Allow pairing's window: the next one needs a new tap.
        if (prompted) {
            if (!current.guest && !current.agent) account?.codeCompared(accountPeer(current))
            arming.disarm()
            refreshArming()
        }
        // A device that just connected becomes the selection only when nothing was picked.
        publish()
        diagnostics.record("pairing", "connected")
        if (current.guest) {
            // Before anything else, the switches included, so the other side never opens up first. Every released version
            // ignores a kind it does not know (docs/protocol-v1.md).
            sendGuestState(current)
            startGuestTicker()
            if (prompted) activityListener?.invoke(PeerEvent(PeerActivity.GUEST_STARTED, current.remoteDeviceId, current.peerName))
        }
        publishGuests()
        sendFeatureState(current)
        syncConnectPeers()
        if (!current.agent) BridgeyNotificationListenerService.resendActiveCalls()
        BridgeyLogging.i(LogCategory.CONNECTION, "PAIRING verified peerId=${current.remoteDeviceId.take(8)}${current.tunnel?.let { " route=${it.route.route}" }.orEmpty()} tier=${current.tier.wire}")
        finishRediscoverIfEveryoneAnswered()
        if (current.tier != SessionTier.LAN) lanUpgrade.poke("session")
    }

    private fun sendFeatureState(current: Session) {
        if (!registry.isActive(current) || current.pairingKey == null) return
        if (current.agent) {
            // An agent's map lists what Rahul granted it; agent.grants follows with the windows.
            val payload = JSONObject().put("version", 1).put("features", agentFeatureValues(current)).toString().toByteArray()
            if (sendEncrypted(current, "features.update", payload)) agents.sendGrants(current.remoteDeviceId)
            return
        }
        if (current.accountOnly) {
            val values = JSONObject()
            BridgeyFeature.entries.forEach { values.put(it.key, false) }
            values.put(dev.bridgey.android.account.ACCOUNT_FEATURE_KEY, true)
            sendEncrypted(current, "features.update", JSONObject().put("version", 1).put("features", values).toString().toByteArray())
            return
        }
        guestPhase(current)?.let { phase ->
            // The guest list, whole: files and links read off once the time is up.
            val values = JSONObject()
            BridgeyFeature.entries.forEach { values.put(it.key, false) }
            GuestRules.SHOWN.forEach { values.put(it, phase == GuestPhase.OPEN || it == GUEST_FEATURE_KEY) }
            sendEncrypted(current, "features.update", JSONObject().put("version", 1).put("features", values).toString().toByteArray())
            return
        }
        val featureValues = JSONObject()
        BridgeyFeature.entries.forEach { feature ->
            featureValues.put(feature.key, settings.isEnabled(feature, current.remoteDeviceId))
        }
        featureValues.put(BridgeyFeature.CALL_QUIET.key,
            settings.isEnabled(BridgeyFeature.CALL_QUIET, current.remoteDeviceId) && current.envelopeKey != null)
        // Calls window: protocol 2 only, like call quieting.
        featureValues.put(BridgeyFeature.DIALER.key, dialerAllowed(current.remoteDeviceId))
        // Contacts and call history on computers: protocol 2 only, each allowed for this computer, never for a phone.
        dev.bridgey.android.phonebook.Book.entries.forEach { featureValues.put(phonebookFeature(it).key, phonebookAllowed(current.remoteDeviceId, it)) }
        // Draft, edition only: images, files and long text through clipboard offers.
        featureValues.put(
            CLIPBOARD_FILES_FEATURE_KEY,
            settings.isEnabled(BridgeyFeature.CLIPBOARD, current.remoteDeviceId) && settings.state.value.clipboardFilesEnabled,
        )
        // Draft, edition only: this phone receives folders and serves its places. Both mirror Files;
        // receiving needs Android 10 (scoped storage), like receiving files.
        val receivesFolders = settings.isEnabled(BridgeyFeature.FILES, current.remoteDeviceId) &&
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
        featureValues.put(dev.bridgey.android.folders.FOLDERS_FEATURE_KEY, receivesFolders)
        featureValues.put(dev.bridgey.android.folders.PLACES_FEATURE_KEY, receivesFolders)
        // Files 2.0 (draft): this phone accepts folders (the same rule), and serves browsing while its
        // "Let other devices browse this phone" switch is on.
        featureValues.put(dev.bridgey.android.folders.FOLDERS_RECEIVE_FEATURE_KEY, receivesFolders)
        featureValues.put(dev.bridgey.android.folders.FILES_BROWSE_FEATURE_KEY, browseAllowedFor(current.remoteDeviceId))
        // Draft, edition only: SMS notifications are marked for the Mac's code reader, and this phone
        // reports code access and makes the companion link.
        featureValues.put(dev.bridgey.android.codes.SMS_CODES_FEATURE_KEY, settings.isEnabled(BridgeyFeature.NOTIFICATIONS, current.remoteDeviceId))
        // Draft, edition only: mail-app notifications carry emailApp and preview for this Mac, while notifications
        // are on for it and Also read codes in email is on (settings.state changes re-advertise).
        featureValues.put(
            dev.bridgey.android.codes.EMAIL_CODES_FEATURE_KEY,
            dev.bridgey.android.codes.emailCodesAdvertised(
                settings.isEnabled(BridgeyFeature.NOTIFICATIONS, current.remoteDeviceId), settings.state.value.emailCodes,
            ),
        )
        // Draft, edition only: Focus and Do Not Disturb sync, while either direction is on.
        featureValues.put(dev.bridgey.android.focus.FOCUS_SYNC_FEATURE_KEY, focusSync.advertised())
        featureValues.put(DEVICE_PRESENCE_FEATURE_KEY, current.envelopeKey != null)
        featureValues.put(NOTIFICATION_ROUTING_FEATURE_KEY, current.envelopeKey != null)
        // Draft, edition only: a Mac may turn an app off in the Notification apps list (Stop forwarding), while
        // Notifications is on for it.
        featureValues.put(NOTIFICATION_APP_OFF_FEATURE_KEY, settings.isEnabled(BridgeyFeature.NOTIFICATIONS, current.remoteDeviceId))
        // Draft, edition only: Update all. Always advertised; whether paired devices may start this phone's
        // update is the remoteStart field of updates.status.
        featureValues.put(dev.bridgey.android.updates.UPDATES_FEATURE_KEY, true)
        // Draft, edition only: invites any device can join, and Update all passed on once. A capability, so always on.
        featureValues.put(dev.bridgey.android.updates.MESH_FEATURE_KEY, true)
        // Draft, edition only: settings sync with this Mac, while both sync switches are on.
        featureValues.put(dev.bridgey.android.sync.SETTINGS_SYNC_FEATURE_KEY, settingsSync.advertised(current.remoteDeviceId) && !isGuest(current.remoteDeviceId))
        // Draft, edition only: Connect anywhere, while the setting is on and the core runs.
        featureValues.put(dev.bridgey.android.connect.CONNECT_FEATURE_KEY, connectAdvertised())
        // Draft, edition only: binary chunk frames and a byte window (FastTransfer.kt). A capability, so always on.
        featureValues.put(FILES_FAST_FEATURE_KEY, true)
        // Draft, edition only: resuming files from the last verified chunk (FileResume.kt). A capability, on protocol 2 only.
        featureValues.put(FILES_RESUME_FEATURE_KEY, current.envelopeKey != null)
        // Draft, edition only: single files up to 256 GiB (FileLimits.kt). A capability, on protocol 2 only.
        featureValues.put(FILES_LARGE_FEATURE_KEY, current.envelopeKey != null)
        // Draft, edition only: up to 4 single files at once (FileSendQueue.kt). A capability, so always on.
        featureValues.put(FILES_PARALLEL_FEATURE_KEY, true)
        // Draft, edition only: this phone understands guest.* messages (guest/Guests.kt). A capability, on protocol 2 only.
        featureValues.put(GUEST_FEATURE_KEY, current.envelopeKey != null)
        // Draft, edition only: accounts, while this phone is on a list, joining or waiting (account/AccountController.kt).
        // A build without accounts leaves the key out.
        dev.bridgey.android.account.accountAdvertised(account, protocol2 = current.envelopeKey != null)
            ?.let { featureValues.put(dev.bridgey.android.account.ACCOUNT_FEATURE_KEY, it) }
        // Draft, edition only: the agents mirror (agents.state, agents.grant_set, codes.found, codes.read). A capability.
        featureValues.put(dev.bridgey.android.agents.AGENTS_MIRROR_FEATURE_KEY, true)
        // Draft, edition only: LAN first (LanFirst.kt). Capabilities, so always on: the duplicate rule both ends run
        // depends on them, and they must agree. draft2 says this phone remembers the devices that advertise it.
        featureValues.put(LAN_FIRST_FEATURE_KEY, true)
        featureValues.put(LAN_FIRST_DRAFT2_FEATURE_KEY, true)
        // Draft, edition only: a Mac may control this phone inside a screen share, only while it has a grant here.
        featureValues.put(dev.bridgey.android.control.PHONE_CONTROL_FEATURE_KEY, phoneControlAdvertised(current.remoteDeviceId))
        // Draft, edition only: this phone's player shows on that device too (media/PhoneMediaSource.kt), while Media is on.
        featureValues.put(dev.bridgey.android.media.MEDIA_PEERS_FEATURE_KEY,
            settings.isEnabled(BridgeyFeature.MEDIA, current.remoteDeviceId) && current.envelopeKey != null)
        val payload = JSONObject()
            .put("version", 1)
            .put("features", featureValues)
            .toString()
            .toByteArray()
        if (sendEncrypted(current, "features.update", payload)) {
            scope.launch(Dispatchers.Main.immediate) { callQuietHub.peersChanged() }
        }
    }

    private fun receiveFeatureState(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val received = Crypto.decrypt(
            current.pairingKey!!,
            message.nonce ?: return,
            message.ciphertext ?: return,
        ) ?: return fail(current, "Invalid encrypted feature state")
        if (current.accountOnly) return accountReady(current, shows = true)
        current.peerGuest = decodeFeatureFlag(received, GUEST_FEATURE_KEY)
        // On a guest link everything outside the guest list reads off, so nothing below starts for it.
        val plaintext = if (current.guest) GuestRules.maskFeatures(received) else received
        // Unknown keys are ignored; an unknown version keeps the previous state (docs/protocol-contract.md).
        val decoded = when (val state = decodeFeatureState(plaintext)) {
            FeatureStateDecoding.Invalid -> return fail(current, "Invalid feature state")
            FeatureStateDecoding.Ignored -> return
            is FeatureStateDecoding.State -> state
        }
        val features = decoded.features
        val drafts = decoded.drafts
        val lanFirst = decodeFeatureFlag(plaintext, LAN_FIRST_FEATURE_KEY)
        val deviceId = current.remoteDeviceId
        // Remembered only with both keys: a build that remembers this phone too (docs/protocol.md "LAN first").
        trust.rememberLanFirst(deviceId, lanFirstRemembered(lanFirst, decodeFeatureFlag(plaintext, LAN_FIRST_DRAFT2_FEATURE_KEY)))
        if (!current.agent && dev.bridgey.android.agents.advertisesAgent(drafts)) {
            // A server paired over the tailnet (not by invite) says what it is in its own authenticated map: from now on it
            // is an agent here, with every grant off, exactly as one paired by invite (docs/mesh-and-codes.md, phase 2).
            // It changes the saved record and leaves a guest one; it never makes a record.
            val identityKey = current.remoteIdentityKey ?: return fail(current, "Invalid feature state")
            val saved = trust.saveIf(deviceId, current.peerName, identityKey, dev.bridgey.android.agents.AGENT_PLATFORM, pairing = null) { it == identityKey }
            if (saved != TrustWrite.SAVED) {
                current.dropReason = PairingCancelReason.NOT_TRUSTED
                return fail(current, "Feature state without a saved identity")
            }
            current.agent = true
            agents.paired(deviceId)
            scope.launch { sendFeatureState(current) }
        }
        // Two listed devices compare their lists before anything else starts between them.
        if (!current.agent && !current.guest && current.envelopeKey != null) {
            accountReady(current, decodeFeatureFlag(plaintext, dev.bridgey.android.account.ACCOUNT_FEATURE_KEY))
            if (current.closed) return
        }
        current.peerFast = drafts[FILES_FAST_FEATURE_KEY] == true
        current.peerResume = drafts[FILES_RESUME_FEATURE_KEY] == true
        // Read outside the golden vectors' draft list, like LAN first.
        current.peerLarge = decodeFeatureFlag(plaintext, FILES_LARGE_FEATURE_KEY)
        current.peerParallel = decodeFeatureFlag(plaintext, FILES_PARALLEL_FEATURE_KEY)
        if (current.resumeFiles) resumePeers += deviceId else resumePeers -= deviceId
        BridgeyLogging.i(LogCategory.CONNECTION, "TRANSPORT fast transfers=${current.fastTransfers} peerKey=${current.peerFast} protocol2=${current.envelopeKey != null} lanFirst=$lanFirst tier=${current.tier.wire}")
        // Mac screen to phone: read outside the golden vectors' draft list, like LAN first.
        val screenControl = decodeFeatureFlag(plaintext, dev.bridgey.android.display.SCREEN_CONTROL_FEATURE_KEY)
        val phoneControl = !current.agent && decodeFeatureFlag(plaintext, dev.bridgey.android.control.PHONE_CONTROL_FEATURE_KEY)
        registry.update(deviceId) { state ->
            state.copy(
                remoteFeatures = features + (BridgeyFeature.SCREEN_CONTROL to screenControl) +
                    (BridgeyFeature.CONTACTS_SYNC to decodeFeatureFlag(plaintext, dev.bridgey.android.phonebook.CONTACTS_SYNC_FEATURE_KEY)) +
                    (BridgeyFeature.CALL_HISTORY_SYNC to decodeFeatureFlag(plaintext, dev.bridgey.android.phonebook.CALL_HISTORY_SYNC_FEATURE_KEY)),
                remotePhone = decodeFeatureFlag(plaintext, NOTIFICATION_APP_OFF_FEATURE_KEY),
                remoteClipboardFiles = drafts[CLIPBOARD_FILES_FEATURE_KEY] == true,
                remoteFolders = drafts[dev.bridgey.android.folders.FOLDERS_FEATURE_KEY] == true,
                remotePlaces = drafts[dev.bridgey.android.folders.PLACES_FEATURE_KEY] == true,
                remoteFoldersReceive = drafts[dev.bridgey.android.folders.FOLDERS_RECEIVE_FEATURE_KEY] == true,
                remoteSmsCodes = drafts[dev.bridgey.android.codes.SMS_CODES_FEATURE_KEY] == true,
                remoteEmailCodes = drafts[dev.bridgey.android.codes.EMAIL_CODES_FEATURE_KEY] == true,
                remoteLinksOpen = drafts[dev.bridgey.android.actions.LINKS_OPEN_FEATURE_KEY] == true,
                remoteFocusSync = drafts[dev.bridgey.android.focus.FOCUS_SYNC_FEATURE_KEY] == true,
                remoteDevicePresence = !current.agent && current.envelopeKey != null && drafts[DEVICE_PRESENCE_FEATURE_KEY] == true,
                remoteShareReceive = drafts["share_receive_draft1"] == true,
                remoteNotificationRouting = !current.agent && current.envelopeKey != null && drafts[NOTIFICATION_ROUTING_FEATURE_KEY] == true,
                remoteUpdates = drafts[dev.bridgey.android.updates.UPDATES_FEATURE_KEY] == true,
                remoteMesh = decodeFeatureFlag(plaintext, dev.bridgey.android.updates.MESH_FEATURE_KEY),
                remoteFastTransfers = drafts[FILES_FAST_FEATURE_KEY] == true,
                updateStatus = state.updateStatus.takeIf { drafts[dev.bridgey.android.updates.UPDATES_FEATURE_KEY] == true },
                remoteSettingsSync = drafts[dev.bridgey.android.sync.SETTINGS_SYNC_FEATURE_KEY] == true,
                remoteConnect = drafts[dev.bridgey.android.connect.CONNECT_FEATURE_KEY] == true,
                remoteLanFirst = lanFirst,
                remotePhoneControl = phoneControl,
                remoteEdit = !current.agent && decodeFeatureFlag(plaintext, dev.bridgey.android.remote.REMOTE_EDIT_FEATURE_KEY),
                remoteMediaPeers = !current.agent && decodeFeatureFlag(plaintext, dev.bridgey.android.media.MEDIA_PEERS_FEATURE_KEY),
                remoteShowsPlayers = !current.agent && decodeFeatureFlag(plaintext, dev.bridgey.android.media.MAC_ONLY_FEATURE_KEY),
                remoteAgentsMirror = !current.agent && drafts[dev.bridgey.android.agents.AGENTS_MIRROR_FEATURE_KEY] == true,
                remoteInbox = current.agent && current.envelopeKey != null && current.peerLarge && features[BridgeyFeature.FILES] != false,
                remoteCodesDetect = current.agent && drafts[dev.bridgey.android.agents.CODES_DETECT_FEATURE_KEY] == true,
                battery = state.battery.takeIf { features[BridgeyFeature.BATTERY] != false },
                ringing = state.ringing && features[BridgeyFeature.FIND_DEVICE] != false,
            )
        }
        if (current.guest) publishGuests()
        // Parallel files just came on: files waiting behind the one in progress may start now.
        if (current.parallelFiles && fileSendQueues.containsKey(deviceId)) startNextQueuedFile(deviceId)
        // LAN first: a device that can move to the LAN is tried now.
        if (lanFirst && current.tier != SessionTier.LAN) lanUpgrade.poke("features")
        if (current.agent) {
            // An agent's map lists what it can do; this phone starts nothing towards it. Once per session, the endings
            // of its questions go now, and Connect anywhere sets up the pair secret.
            scope.launch(Dispatchers.Main.immediate) { callQuietHub.peersChanged(); phoneMedia.peersChanged() }
            publish()
            if (!current.agentStarted) {
                current.agentStarted = true
                agents.sessionStarted(deviceId, current.agentSessionToken)
            }
            if (connectAvailable(deviceId)) sendConnectAddresses(current)
            // An agent never sees or controls this phone: a request, a share or control with it ends now.
            screenRequests.ended(deviceId)?.let { screenListener?.requestEnded(it) }
            screenListener?.policy(deviceId, localOn = false, remoteOn = registry.state(deviceId)?.remoteFeatures?.get(BridgeyFeature.SCREEN) == true)
            phoneControlPolicy()
            return
        }
        if (drafts[DEVICE_PRESENCE_FEATURE_KEY] != true) {
            devicePresence.invalidate(deviceId)
            presenceExpiry.remove(deviceId)?.cancel()
        }
        presenceChanged()
        if (!clipboardOffersAvailable(deviceId)) clipboardOutbox.disconnected(deviceId)
        if (features[BridgeyFeature.FILES] == false) stopFileQueue(deviceId, appContext.getString(R.string.file_status_off_on, current.peerName))
        if (features[BridgeyFeature.FIND_DEVICE] == false && phoneRingingFrom == deviceId) stopPhoneRinging()
        val isTarget = registry.target(selectedDeviceId) == deviceId
        scope.launch(Dispatchers.Main.immediate) { callQuietHub.peersChanged(); phoneMedia.peersChanged() }
        if (isTarget && features[BridgeyFeature.CLIPBOARD] == false) mutableClipboardStatus.value = null
        if (features[BridgeyFeature.PING] == false && pendingPing?.first == deviceId) clearPingStatus()
        publish()
        quickActions.policyChanged()
        // The Mac (or this phone) no longer allows Mac actions: its list goes.
        if (!isFeatureAvailable(BridgeyFeature.MAC_ACTIONS, deviceId)) macActions.revoked(deviceId)
        if (drafts[dev.bridgey.android.codes.SMS_CODES_FEATURE_KEY] == true) sendCodeStatus(current)
        // First what was cancelled here meanwhile, so nothing of it is kept there any longer.
        if (isFeatureAvailable(BridgeyFeature.FILES, deviceId)) lateCancels.take(deviceId).forEach { sendCancel(current, it.folder, it.id) }
        // Folders waiting for this device (queued, or interrupted within 24 hours) start or resume now.
        if (sendsFoldersTo(deviceId)) folderSender.deviceReady(deviceId)
        // Single files a disconnect interrupted go again and resume from what it kept (files_resume_draft1).
        resendInterrupted(deviceId)
        // Files sent while this computer was away go now.
        scope.launch { waitingFiles.deviceReady(deviceId) }
        // Focus sync: a Mac that understands it hears this phone's Do Not Disturb once per map.
        if (drafts[dev.bridgey.android.focus.FOCUS_SYNC_FEATURE_KEY] == true && focusSync.advertised()) focusSync.peerReady(deviceId)
        if (!isFeatureAvailable(BridgeyFeature.CAMERA, deviceId)) endCameraRequest(deviceId)
        screenPolicyChanged(deviceId)
        displayListener?.policy(deviceId)
        phoneControlPolicy()
        // Settings sync: the snapshot goes once both sides show the key; sync stops when either turns it off.
        settingsSync.peerChanged(deviceId)
        // Update all: a device that understands it hears this phone's version and update state once per map.
        if (drafts[dev.bridgey.android.updates.UPDATES_FEATURE_KEY] == true) updates?.peerReady(deviceId)
        // Text messages: each map that shows the key on both sides is answered with the status.
        if (isFeatureAvailable(BridgeyFeature.SMS, deviceId)) {
            smsPeers.add(deviceId)
            sms.peerReady(deviceId)
        } else if (smsPeers.remove(deviceId)) {
            sms.peerGone(deviceId)
        }
        // Calls window: each map that shows the key on both sides is answered with the status.
        if (dialerAvailable(deviceId)) {
            dialerPeers.add(deviceId)
            dialer.peerReady(deviceId)
        } else if (dialerPeers.remove(deviceId)) {
            dialer.peerGone(deviceId)
        }
        // Contacts and call history: each map that shows a key on both sides is answered with whether they may be read.
        dev.bridgey.android.phonebook.Book.entries.forEach { book ->
            if (phonebookAvailable(deviceId, book)) {
                phonebookPeers.add(deviceId to book)
                phonebook.peerReady(deviceId, book)
            } else if (phonebookPeers.remove(deviceId to book)) {
                phonebook.peerGone(deviceId, book)
            }
        }
        // Connect anywhere: where this phone can be reached, and the pair check, once per map.
        if (connectAvailable(deviceId)) sendConnectAddresses(current)
        // Agents mirror: a Mac that speaks it hears the agents (and stops hearing them when it turns the key off).
        if (drafts[dev.bridgey.android.agents.AGENTS_MIRROR_FEATURE_KEY] == true) agents.macReady(deviceId)
    }

    // MARK: Quiet media during calls (draft call_quiet_draft1)

    private fun callQuietEnabled(): Boolean = callQuietRunning &&
        settings.state.value.globalFeatures[BridgeyFeature.CALL_QUIET] == true

    private fun callQuietAvailable(current: Session): Boolean = callQuietEnabled() &&
        registry.isActive(current) && !current.agent && !isAgent(current.remoteDeviceId) &&
        current.envelopeKey != null && current.remoteProtocol >= SessionSecurity.PROTOCOL_VERSION &&
        settings.isEnabled(BridgeyFeature.CALL_QUIET, current.remoteDeviceId) &&
        registry.state(current.remoteDeviceId)?.remoteFeatures?.get(BridgeyFeature.CALL_QUIET) == true

    private fun callQuietPeers(): List<dev.bridgey.android.media.CallQuietPeer> = registry.connectedIds().mapNotNull { id ->
        registry.session(id)?.takeIf(::callQuietAvailable)?.let { dev.bridgey.android.media.CallQuietPeer(id, it.id) }
    }

    private fun sendCallQuiet(peer: dev.bridgey.android.media.CallQuietPeer, kind: String, payload: JSONObject): Boolean {
        val current = registry.session(peer.deviceId)?.takeIf { it.id == peer.sessionId && callQuietAvailable(it) } ?: return false
        val bytes = payload.toString().toByteArray(Charsets.UTF_8)
        scope.launch(settingsLane) {
            if (registry.session(peer.deviceId) === current && callQuietAvailable(current)) sendEncrypted(current, kind, bytes)
        }
        return true
    }

    private fun receiveCallQuiet(current: Session, message: Message) {
        if (!callQuietAvailable(current) || message.sessionId != current.id) return
        val id = message.messageId ?: return
        if (!current.acceptMessageId(id)) return
        val plaintext = Crypto.decrypt(current.pairingKey ?: return, message.nonce ?: return, message.ciphertext ?: return) ?: return
        val state = if (message.kind == "calls.quiet_state") dev.bridgey.android.media.decodeCallQuietState(plaintext) ?: return else null
        val result = if (message.kind == "calls.quiet_result") dev.bridgey.android.media.decodeCallQuietResult(plaintext) ?: return else null
        val peer = dev.bridgey.android.media.CallQuietPeer(current.remoteDeviceId, current.id)
        scope.launch(Dispatchers.Main.immediate) {
            if (!registry.isActive(current) || current.id != peer.sessionId || !callQuietAvailable(current)) return@launch
            if (state != null) callQuietHub.receiveState(peer, state)
            if (result != null) callQuietHub.receiveResult(peer, result)
        }
    }

    private fun callQuietPolicyChanged() {
        callQuietHub.policyChanged()
        callQuietSources.update(callQuietEnabled())
        if (callQuietEnabled()) BridgeyNotificationListenerService.refreshCallQuietSources()
    }

    /** Notification call classification is independent of ordinary forwarding/filter settings. */
    fun callQuietNotificationPosted(notification: android.service.notification.StatusBarNotification, cellular: Boolean) {
        scope.launch(Dispatchers.Main.immediate) { callQuietSources.notificationPosted(notification, cellular) }
    }

    fun callQuietNotificationRemoved(notification: android.service.notification.StatusBarNotification) {
        scope.launch(Dispatchers.Main.immediate) { callQuietSources.notificationRemoved(notification) }
    }

    fun callQuietNotificationsConnected(notifications: List<Pair<android.service.notification.StatusBarNotification, Boolean>>) {
        scope.launch(Dispatchers.Main.immediate) { callQuietSources.notificationsConnected(notifications) }
    }

    fun callQuietNotificationsDisconnected() {
        scope.launch(Dispatchers.Main.immediate) { callQuietSources.notificationsDisconnected() }
    }

    /** The reset UI calls this before any hooks or data deletion; no player is resumed. */
    fun prepareCallMediaReset(): Boolean = callMediaPlatform.prepareForReset()

    // MARK: This phone's player on other devices (draft media_peers_draft1)

    private fun phoneMediaAvailable(current: Session): Boolean {
        val remote = registry.state(current.remoteDeviceId) ?: return false
        return registry.isActive(current) && dev.bridgey.android.media.phoneMediaAllowed(
            mediaHere = settings.isEnabled(BridgeyFeature.MEDIA, current.remoteDeviceId),
            mediaThere = remote.remoteFeatures[BridgeyFeature.MEDIA] == true,
            peersThere = remote.remoteMediaPeers,
            showsPlayers = remote.remoteShowsPlayers,
            protocol2 = current.envelopeKey != null,
            restricted = current.agent || isAgent(current.remoteDeviceId),
        )
    }

    /** Set by the application: this app is left out of the notification history. */
    @Volatile var keptOutOfHistory: (packageName: String) -> Boolean = { false }

    /** An app the person turned off in Notification apps, or left out of the history, does not show what it plays either. */
    private fun mediaMayLeave(packageName: String): Boolean =
        packageName !in settings.state.value.disabledNotificationPackages && !keptOutOfHistory(packageName)

    private fun phoneMediaPeers(): Map<String, String> = registry.connectedIds().mapNotNull { id ->
        registry.session(id)?.takeIf(::phoneMediaAvailable)?.let { id to it.id }
    }.toMap()

    private fun sendPhoneMedia(deviceId: String, sessionId: String, payload: JSONObject) {
        val current = registry.session(deviceId)?.takeIf { it.id == sessionId } ?: return
        scope.launch(settingsLane) {
            if (phoneMediaAvailable(current)) sendEncrypted(current, "media.state", payload.toString().toByteArray(Charsets.UTF_8))
        }
    }

    /** A command from a device that shows this phone's player; its sequence was checked already. */
    private fun receivePhoneMediaCommand(current: Session, payload: JSONObject) {
        val id = payload.optString("requestId")
        if (payload.opt("version") != 1 || runCatching { UUID.fromString(id) }.isFailure) return
        scope.launch(Dispatchers.Main) {
            val accepted = phoneMediaAvailable(current) && phoneMedia.command(payload.opt("action") as? String, payload.opt("value") as? String)
            sendQuickPayloadTo(current, "quick.result", JSONObject().put("version", 1).put("requestId", id)
                .put("feature", BridgeyFeature.MEDIA.key).put("accepted", accepted))
        }
    }

    /** Notification access came or went: it is what lets Bridgey see the media sessions. */
    fun phoneMediaAccessChanged() {
        scope.launch(Dispatchers.Main.immediate) { phoneMedia.accessChanged() }
    }

    // MARK: Update all (draft updates_draft1)

    /** Connected devices whose latest map shows updates_draft1. */
    fun updatePeers(): List<String> = registry.connectedIds().filter { registry.state(it)?.remoteUpdates == true }

    /** updates.status to one device, only while its latest map shows updates_draft1. */
    fun sendUpdateStatus(deviceId: String, status: dev.bridgey.android.updates.UpdateStatus): Boolean {
        val current = registry.session(deviceId) ?: return false
        if (current.pairingKey == null || registry.state(deviceId)?.remoteUpdates != true) return false
        val data = dev.bridgey.android.updates.updateStatusPayload(status).toString().toByteArray(Charsets.UTF_8)
        scope.launch { sendEncrypted(current, "updates.status", data) }
        return true
    }

    /** updates.start: "update yourself now". It carries no version, URL or file. */
    fun sendUpdateStart(deviceId: String, start: dev.bridgey.android.updates.UpdateStart): Boolean {
        val current = registry.session(deviceId) ?: return false
        if (current.pairingKey == null || registry.state(deviceId)?.remoteUpdates != true) return false
        // Only a device that shows mesh_draft1 hears which run this is.
        val sent = if (registry.state(deviceId)?.remoteMesh == true) start else start.copy(runId = null, forward = false)
        val data = dev.bridgey.android.updates.updateStartPayload(sent).toString().toByteArray(Charsets.UTF_8)
        scope.launch { sendEncrypted(current, "updates.start", data) }
        return true
    }

    /** updates.status, updates.start and updates.result: decrypted, replay-checked, bounded; malformed is dropped, the session stays. */
    private fun receiveUpdatesMessage(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        val id = message.messageId ?: return
        if (!current.acceptMessageId(id)) return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        val deviceId = current.remoteDeviceId
        // Only from a device whose latest map shows the key (docs/protocol.md "Update all").
        if (registry.state(deviceId)?.remoteUpdates != true) return
        val host = updates
        when (message.kind) {
            "updates.status" -> {
                val status = dev.bridgey.android.updates.decodeUpdateStatus(data) ?: return
                registry.update(deviceId) { it.copy(updateStatus = status) }
                publish()
                host?.statusReceived(deviceId, status)
            }
            "updates.start" -> {
                val start = dev.bridgey.android.updates.decodeUpdateStart(data) ?: return
                val refusal = if (host == null) dev.bridgey.android.updates.UpdateRefusal.MANUAL else host.startReceived(deviceId, start)
                diagnostics.record("updates", "start_received", refusal?.wire ?: "accepted", device = deviceId)
                val result = dev.bridgey.android.updates.UpdateResult(
                    start.requestId,
                    if (refusal == null) dev.bridgey.android.updates.UpdateResultStatus.ACCEPTED else dev.bridgey.android.updates.UpdateResultStatus.REFUSED,
                    refusal,
                )
                val payload = dev.bridgey.android.updates.updateResultPayload(result).toString().toByteArray(Charsets.UTF_8)
                scope.launch { sendEncrypted(current, "updates.result", payload) }
                if (refusal == null) host?.startAccepted(deviceId, start)
            }
            "updates.result" -> {
                val result = dev.bridgey.android.updates.decodeUpdateResult(data) ?: return
                host?.resultReceived(deviceId, result)
            }
        }
    }

    // MARK: Text messages (draft sms_draft1)

    /** This phone's switch changed: Macs that now have the feature at both ends hear the status; the others stop. */
    private fun smsAvailabilityChanged() {
        val available = registry.connectedIds().filter { isFeatureAvailable(BridgeyFeature.SMS, it) }.toSet()
        available.filter(smsPeers::add).forEach(sms::peerReady)
        smsPeers.filter { it !in available }.forEach { id ->
            smsPeers.remove(id)
            sms.peerGone(id)
        }
        sms.refresh()
    }

    /** Permissions or SIMs may have changed (the app came to the front): the Macs hear a changed status. */
    fun smsPermissionsChanged() {
        sms.refresh()
        // Text messages asks for contacts too.
        phonebook.refresh()
    }

    /** sms.* to one Mac, only while its latest map shows sms_draft1. Pages and images use the media lane. */
    private fun sendSmsPayload(deviceId: String, kind: String, payload: JSONObject): Boolean {
        val current = registry.session(deviceId) ?: return false
        if (current.pairingKey == null || registry.state(deviceId)?.remoteFeatures?.get(BridgeyFeature.SMS) != true) return false
        val data = payload.toString().toByteArray(Charsets.UTF_8)
        fun write(): Boolean = when (kind) {
            dev.bridgey.android.sms.SmsKinds.THREADS_PAGE, dev.bridgey.android.sms.SmsKinds.MESSAGES_PAGE,
            dev.bridgey.android.sms.SmsKinds.SYNC_PAGE, dev.bridgey.android.sms.SmsKinds.ATTACHMENT_DATA -> sendEncryptedLow(current, kind, data)
            else -> sendEncrypted(current, kind, data)
        }
        // Sent and delivered results arrive in a broadcast on the main thread, where a socket write
        // throws NetworkOnMainThreadException (seen on the emulator): those go out from the IO scope.
        if (Looper.myLooper() == Looper.getMainLooper()) {
            scope.launch { write() }
            return true
        }
        return write()
    }

    /** sms.* requests from a Mac: decrypted and replay-checked here; malformed or undecryptable ones are dropped. */
    private fun receiveSmsMessage(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        val id = message.messageId ?: return
        if (!current.acceptMessageId(id)) return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        // A Mac that asks while the switch is off here hears the map again (and the request is refused).
        if (!settings.isEnabled(BridgeyFeature.SMS, current.remoteDeviceId)) sendFeatureState(current)
        sms.receive(current.remoteDeviceId, message.kind, data)
    }

    // MARK: Calls window (draft dialer_draft1)

    /** This phone allows the Calls window for [deviceId]: switch on, that Mac allowed, protocol 2, not an agent. */
    private fun dialerAllowed(deviceId: String): Boolean {
        if (isAgent(deviceId) || !settings.isEnabled(BridgeyFeature.DIALER, deviceId)) return false
        return registry.session(deviceId)?.envelopeKey != null
    }

    /** Allowed here, and the Mac's latest map shows the key. */
    private fun dialerAvailable(deviceId: String): Boolean =
        dialerAllowed(deviceId) && registry.state(deviceId)?.remoteFeatures?.get(BridgeyFeature.DIALER) == true

    /** A switch or grant changed: Macs that now have the feature at both ends hear the status; the others stop. */
    private fun dialerAvailabilityChanged() {
        val available = registry.connectedIds().filter(::dialerAvailable).toSet()
        available.filter(dialerPeers::add).forEach(dialer::peerReady)
        dialerPeers.filter { it !in available }.forEach { id ->
            dialerPeers.remove(id)
            dialer.peerGone(id)
        }
        dialer.refresh()
    }

    /** Permissions or SIMs may have changed (the app came to the front): the Macs hear a changed status. */
    fun dialerPermissionsChanged() {
        dialer.refresh()
        phonebook.refresh()
    }

    /** dialer.* to one Mac, only while its latest map shows dialer_draft1. Result pages use the media lane. */
    private fun sendDialerPayload(deviceId: String, kind: String, payload: JSONObject): Boolean {
        val current = registry.session(deviceId) ?: return false
        if (current.pairingKey == null || registry.state(deviceId)?.remoteFeatures?.get(BridgeyFeature.DIALER) != true) return false
        val data = payload.toString().toByteArray(Charsets.UTF_8)
        fun write(): Boolean = when (kind) {
            dev.bridgey.android.dialer.DialerKinds.RECENTS_RESULT, dev.bridgey.android.dialer.DialerKinds.CONTACTS_RESULT -> sendEncryptedLow(current, kind, data)
            else -> sendEncrypted(current, kind, data)
        }
        if (Looper.myLooper() == Looper.getMainLooper()) {
            scope.launch { write() }
            return true
        }
        return write()
    }

    /** dialer.* requests from a Mac: decrypted and replay-checked here; malformed or undecryptable ones are dropped. */
    private fun receiveDialerMessage(current: Session, message: Message) {
        if (current.agent || !registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        val id = message.messageId ?: return
        if (!current.acceptMessageId(id)) return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        // A Mac that asks while it is not allowed here hears the map again (and the request is refused).
        if (!dialerAllowed(current.remoteDeviceId)) sendFeatureState(current)
        dialer.receive(current.remoteDeviceId, message.kind, data)
    }

    // MARK: Contacts and call history on computers (drafts contacts_sync_draft1, call_history_sync_draft1)

    private fun phonebookFeature(book: dev.bridgey.android.phonebook.Book): BridgeyFeature = when (book) {
        dev.bridgey.android.phonebook.Book.CONTACTS -> BridgeyFeature.CONTACTS_SYNC
        dev.bridgey.android.phonebook.Book.CALLS -> BridgeyFeature.CALL_HISTORY_SYNC
    }

    /** The switch is on, [deviceId] is allowed, on protocol 2, and it is neither a server nor another phone. */
    private fun phonebookAllowed(deviceId: String, book: dev.bridgey.android.phonebook.Book): Boolean =
        !isAgent(deviceId) && settings.isEnabled(phonebookFeature(book), deviceId) &&
            registry.session(deviceId)?.envelopeKey != null && registry.state(deviceId)?.remotePhone != true

    /** Allowed here, and the computer's latest map shows the key. */
    private fun phonebookAvailable(deviceId: String, book: dev.bridgey.android.phonebook.Book): Boolean =
        phonebookAllowed(deviceId, book) && registry.state(deviceId)?.remoteFeatures?.get(phonebookFeature(book)) == true

    private fun phonebookAvailabilityChanged() {
        dev.bridgey.android.phonebook.Book.entries.forEach { book ->
            val available = registry.connectedIds().filter { phonebookAvailable(it, book) }.toSet()
            available.filter { phonebookPeers.add(it to book) }.forEach { phonebook.peerReady(it, book) }
            phonebookPeers.filter { it.second == book && it.first !in available }.forEach { peer ->
                phonebookPeers.remove(peer)
                phonebook.peerGone(peer.first, book)
            }
        }
        phonebook.refresh()
    }

    /** contacts.* and calllog.* to one computer, only while its latest map shows that key. Pages use the media lane. */
    private fun sendPhonebookPayload(deviceId: String, book: dev.bridgey.android.phonebook.Book, kind: String, payload: JSONObject): Boolean {
        val current = registry.session(deviceId) ?: return false
        if (current.agent || current.pairingKey == null || registry.state(deviceId)?.remoteFeatures?.get(phonebookFeature(book)) != true) return false
        val data = payload.toString().toByteArray(Charsets.UTF_8)
        return if (kind == book.statusKind || kind == book.changedKind) sendEncrypted(current, kind, data) else sendEncryptedLow(current, kind, data)
    }

    /** A computer's request: decrypted and replay-checked here; malformed or undecryptable ones are dropped. */
    private fun receivePhonebookMessage(current: Session, message: Message) {
        if (current.agent || !registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        val id = message.messageId ?: return
        if (!current.acceptMessageId(id)) return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        val book = if (message.kind == dev.bridgey.android.phonebook.PhonebookKinds.CALLS_SYNC) dev.bridgey.android.phonebook.Book.CALLS else dev.bridgey.android.phonebook.Book.CONTACTS
        // A computer that asks while it is not allowed here hears the map again (and the request is refused).
        if (!phonebookAllowed(current.remoteDeviceId, book)) sendFeatureState(current)
        phonebook.receive(current.remoteDeviceId, message.kind, data)
    }

    // MARK: Connect anywhere (draft connect_draft1)

    /** The application hands over the core once; tunnels and route changes come back here. */
    fun attachConnect(core: dev.bridgey.android.connect.ConnectAnywhere) {
        connect = core
        core.onTunnel = ::acceptTunnel
        core.onRoute = ::tunnelRouteChanged
        core.onTunnelClosed = ::tunnelClosed
    }

    /** The core started or stopped: tell every device (the key changes) and refresh the core's peers. */
    fun connectChanged() {
        syncConnectPeers()
        registry.connectedIds().forEach { id -> registry.session(id)?.let(::sendFeatureState) }
    }

    private fun connectAdvertised(): Boolean = settings.state.value.connectAway && connect?.running == true

    /** Both sides run Connect anywhere for [deviceId]. */
    private fun connectAvailable(deviceId: String): Boolean =
        connectAdvertised() && registry.state(deviceId)?.remoteConnect == true

    /** A tunnel from the core: the normal session runs over its bridge socket. */
    private fun acceptTunnel(socket: Socket, info: dev.bridgey.android.connect.TunnelInfo) {
        if (!reconnecting) {
            runCatching { socket.close() }
            return
        }
        if (info.peer?.let { it.startsWith(dev.bridgey.android.agents.INVITE_PEER_PREFIX) || it.startsWith(dev.bridgey.android.agents.MESH_INVITE_PEER_PREFIX) } == true) return acceptInviteTunnel(socket, info)
        scope.launch {
            handle(socket, initiatedLocally = info.quicClient, peerHint = info.peer?.let(::trustedName), tunnel = info)
        }
    }

    /**
     * The core's tunnel ended: the session on it ends now, rather than when its loopback socket notices (which can
     * be much later after the phone slept), so the reconnect starts at once.
     */
    private fun tunnelClosed(tunnelId: String) {
        val current = registry.connectedIds().mapNotNull(registry::session).firstOrNull { it.tunnel?.tunnelId == tunnelId } ?: return
        current.dropReason = "tunnel_closed"
        current.close()
    }

    private fun tunnelRouteChanged(tunnelId: String, route: dev.bridgey.android.connect.ConnectRoute, rttMillis: Long) {
        val deviceId = registry.connectedIds().firstOrNull { id -> registry.session(id)?.tunnel?.tunnelId == tunnelId } ?: return
        val session = registry.session(deviceId) ?: return
        session.tunnel = session.tunnel?.copy(route = route)
        registry.update(deviceId) { it.copy(connectRoute = route) }
        health.routeChanged(deviceId, routeClass(route))
        diagnostics.record("transport", "route_changed", route.route, device = deviceId, detail = "rtt_${rttMillis}ms")
        publish()
    }

    private fun routeClass(route: dev.bridgey.android.connect.ConnectRoute): dev.bridgey.android.health.RouteClass = when (route.route) {
        "lan" -> dev.bridgey.android.health.RouteClass.SAME_NETWORK
        "vpn" -> dev.bridgey.android.health.RouteClass.PRIVATE_NETWORK
        "direct" -> dev.bridgey.android.health.RouteClass.DIRECT
        "relay" -> dev.bridgey.android.health.RouteClass.RELAY
        else -> dev.bridgey.android.health.RouteClass.OTHER
    }

    /** Every paired device with a pair secret, for the core: its side, secret, learned addresses and whether it is connected. */
    private fun syncConnectPeers() {
        val core = connect ?: return
        if (!core.running) return
        val now = System.currentTimeMillis()
        // A device the user disconnected here stays off every route, the relay included, until Connect.
        val peers = trust.dialled().filterNot { held.isHeld(it) || trust.guest(it) != null }.mapNotNull { id ->
            val secret = connectStore.pairSecret(id) ?: return@mapNotNull null
            dev.bridgey.android.connect.ConnectPeer(
                id = id,
                side = dev.bridgey.android.connect.connectSide(localDeviceId, id),
                pairSecret = secret,
                addresses = connectStore.addresses(id, now),
                connected = registry.session(id) != null,
            )
        }.toMutableList()
        // The invite the user opened: the core registers its one rendezvous ID and dials as side 0 (this phone joins).
        inviteRun?.let { run ->
            peers += dev.bridgey.android.connect.ConnectPeer(
                // The end that joins is side 0; an invite made here answers as side 1.
                id = run.invite.peerLabel, side = if (run.made == null) 0 else 1, pairSecret = run.invite.secret, addresses = emptyList(),
                connected = run.tunnelTaken.get(), invite = true, inviteVersion = if (run.invite.second != null) 2 else 1,
            )
        }
        // One lane, in order: a stale "connected" must never land after a newer "not connected".
        scope.launch(connectLane) { core.setPeers(peers) }
    }

    /** connect.addresses: where this phone can be reached, and the pair check (never the secret). */
    private fun sendConnectAddresses(current: Session) {
        val core = connect ?: return
        scope.launch {
            // Never a virtual interface's range (LAN first): a peer would try it as this phone's LAN address.
            val addresses = advertisedConnectAddresses(core.localAddresses())
            val check = connectStore.pairSecret(current.remoteDeviceId)?.let { dev.bridgey.android.connect.pairCheck(it) }
            sendEncrypted(current, dev.bridgey.android.connect.ConnectKinds.ADDRESSES, dev.bridgey.android.connect.connectAddressesPayload(core.udpPort, addresses, check))
        }
    }

    /** Opens a connect.setup exchange: our contribution; the pair secret follows the other side's. */
    private fun beginConnectSetup(current: Session, rotate: Boolean) {
        if (current.connectContribution != null) return
        val contribution = ByteArray(32).also(java.security.SecureRandom()::nextBytes)
        current.connectContribution = contribution
        sendEncrypted(current, dev.bridgey.android.connect.ConnectKinds.SETUP, dev.bridgey.android.connect.connectSetupPayload(contribution, rotate))
    }

    /** connect.setup, connect.setup.ack and connect.addresses: decrypted, replay-checked, bounded; malformed ones are dropped. */
    private fun receiveConnectMessage(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        val id = message.messageId ?: return
        if (!current.acceptMessageId(id)) return
        val deviceId = current.remoteDeviceId
        if (!connectAvailable(deviceId)) return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        when (message.kind) {
            dev.bridgey.android.connect.ConnectKinds.SETUP -> {
                val setup = dev.bridgey.android.connect.decodeConnectSetup(data) ?: return
                val mine = current.connectContribution ?: ByteArray(32).also(java.security.SecureRandom()::nextBytes).also { contribution ->
                    // The other side opened the exchange: answer with ours.
                    sendEncrypted(current, dev.bridgey.android.connect.ConnectKinds.SETUP, dev.bridgey.android.connect.connectSetupPayload(contribution, setup.rotate))
                }
                current.connectContribution = null
                val secret = dev.bridgey.android.connect.pairSecret(localDeviceId, deviceId, mine, setup.contribution)
                connectStore.setPairSecret(deviceId, secret)
                sendEncrypted(current, dev.bridgey.android.connect.ConnectKinds.SETUP_ACK, dev.bridgey.android.connect.connectSetupAckPayload())
                diagnostics.record("transport", "connect_setup", if (setup.rotate) "rotate" else "new", device = deviceId)
                BridgeyLogging.i(LogCategory.CONNECTION, "CONNECT pair secret set peer=${deviceId.take(8)}")
                syncConnectPeers()
            }
            dev.bridgey.android.connect.ConnectKinds.SETUP_ACK -> Unit
            dev.bridgey.android.connect.ConnectKinds.ADDRESSES -> {
                val addresses = dev.bridgey.android.connect.decodeConnectAddresses(data) ?: return
                val now = System.currentTimeMillis()
                // The newest report replaces the old one (spec 4.5); VPN and LAN first, at most 16.
                connectStore.setAddresses(deviceId, addresses.addrs.map { dev.bridgey.android.connect.LearnedAddress(it.a, addresses.port, it.kind, it.vpn, now) })
                val mine = connectStore.pairSecret(deviceId)?.let { dev.bridgey.android.connect.pairCheck(it) }
                val lower = dev.bridgey.android.connect.connectSide(localDeviceId, deviceId) == 0
                if (!dev.bridgey.android.connect.samePairCheck(mine, addresses.pairCheck) && lower) beginConnectSetup(current, rotate = mine != null)
                syncConnectPeers()
                // A LAN address it reported may be on this network: the upgrade loop looks again.
                if (current.tier != SessionTier.LAN) lanUpgrade.poke("addresses")
            }
        }
    }

    /** Reset away-from-home identity: new pair secrets with every connected device that runs Connect anywhere. */
    fun resetConnectIdentity() {
        connectStore.forgetAll()
        registry.connectedIds().forEach { id ->
            val current = registry.session(id) ?: return@forEach
            if (connectAvailable(id)) {
                current.connectContribution = null
                beginConnectSetup(current, rotate = true)
            }
        }
        syncConnectPeers()
    }

    /**
     * After a network change: every session must answer a ping within 1.5 s or it is dropped, so a
     * device that moved away is found on another route at once instead of after 30 s of silence.
     */
    private fun probeSessions(reason: String) {
        val started = SystemClock.elapsedRealtime()
        registry.connectedIds().mapNotNull(registry::session).forEach { current ->
            scope.launch {
                current.send(Message(kind = "heartbeat.ping", sessionId = current.id, messageId = UUID.randomUUID().toString()))
                delay(NETWORK_PROBE_MILLIS)
                if (!current.closed && current.lastReceivedAtMillis < started) {
                    BridgeyLogging.i(LogCategory.CONNECTION, "CONNECT no answer after $reason peer=${current.remoteDeviceId.take(8)}")
                    current.dropReason = "network_changed"
                    current.close()
                }
            }
        }
    }

    // MARK: Agent devices (draft agent_draft1) and remote pairing by invite

    /** The session layer for [agents]: encrypted sends, who is connected, names and routes. */
    private inner class AgentLink : dev.bridgey.android.agents.AgentTransport {
        override fun send(deviceId: String, kind: String, payload: ByteArray): Boolean =
            registry.withSession(deviceId) { it?.enqueueAgentReply(kind, payload) == true }

        override fun currentSessionToken(deviceId: String): String? = registry.session(deviceId)?.agentSessionToken

        override fun sendIfCurrent(deviceId: String, sessionToken: String, kind: String, payload: ByteArray): Boolean =
            registry.withSession(deviceId) { current ->
                current?.takeIf { it.agentSessionToken == sessionToken }?.enqueueAgentReply(kind, payload) == true
            }

        override fun notificationSnapshot(limit: Int): dev.bridgey.android.agents.AgentNotificationsSnapshot =
            BridgeyNotificationListenerService.agentNotificationSnapshot(limit)

        override fun connectedAgents(): List<String> = registry.connectedIds().filter(::isAgent)

        override fun mirrorMacs(): List<String> =
            registry.connectedIds().filter { !isAgent(it) && registry.state(it)?.remoteAgentsMirror == true }

        override fun readerLinks(): List<dev.bridgey.android.agents.ReaderLink> {
            val notified = notificationTargets().mapTo(HashSet()) { it.remoteDeviceId }
            return registry.connectedIds().map { id ->
                val state = registry.state(id)
                dev.bridgey.android.agents.ReaderLink(
                    agent = isAgent(id), smsCodes = state?.remoteSmsCodes == true, notifiedHere = id in notified,
                    mirror = state?.remoteAgentsMirror == true,
                )
            }
        }

        override fun canDetect(deviceId: String): Boolean = isAgent(deviceId) && registry.state(deviceId)?.remoteCodesDetect == true

        override fun deviceName(deviceId: String): String = trust.trustedDevices.value.firstOrNull { it.id == deviceId }?.name ?: "Agent"

        override fun agentIds(): List<String> = trust.trustedDevices.value.filter { it.isAgent }.map { it.id }

        override fun route(deviceId: String): String? =
            registry.session(deviceId)?.let { registry.state(deviceId)?.connectRoute?.route ?: "lan" }

        override fun refreshFeatures(deviceId: String) {
            val current = registry.session(deviceId) ?: return
            scope.launch { sendFeatureState(current) }
            agentGrantsChanged()
        }

        override fun stopRing(deviceId: String) = stopAgentRing(deviceId)
    }

    /** Paired over the tailnet and still restricted: its page offers Trust as my device. */
    fun pairedOverTailnet(deviceId: String): Boolean = trust.pairedOverTailnet(deviceId)

    /** Trust as my device (a device paired over the tailnet): it reconnects as an ordinary paired device. */
    fun trustAsMyDevice(deviceId: String) {
        trust.promote(deviceId)
        registry.session(deviceId)?.let { it.dropReason = "trusted_as_device"; it.close() }
        publish()
    }

    // MARK: Accounts (docs/protocol.md "Accounts", account/AccountController.kt)

    /** Set by the application once. */
    @Volatile internal var account: dev.bridgey.android.account.AccountLink? = null

    override fun self() = dev.bridgey.android.account.AccountSelf(localDeviceId.lowercase(), identity.publicKey(), localDeviceName)

    override fun sign(data: ByteArray): ByteArray = Base64.decode(identity.sign(data), Base64.NO_WRAP)

    private fun accountPeer(current: Session) =
        dev.bridgey.android.account.AccountPeer(current.remoteDeviceId, current.remoteIdentityKey.orEmpty(), current.peerName, trust.platform(current.remoteDeviceId))

    /** Once per session, as soon as the other device's first map says what it is. */
    private fun accountReady(current: Session, shows: Boolean) {
        registry.update(current.remoteDeviceId) { it.copy(remoteAccount = shows) }
        if (current.accountGreeted) return
        current.accountGreeted = true
        account?.peerReady(accountPeer(current), shows)
    }

    /** account.*: from one's own permanent devices on protocol 2, or a computer that may check this phone. */
    private fun receiveAccountMessage(current: Session, message: Message) {
        if (account == null) return
        if (!registry.isActive(current) || message.sessionId != current.id || current.agent || current.guest || current.envelopeKey == null) return
        val key = current.pairingKey ?: return
        if (!current.acceptMessageId(message.messageId ?: return)) return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        if (data.size <= dev.bridgey.android.account.ACCOUNT_MAX_MESSAGE_BYTES) account?.received(accountPeer(current), message.kind, data.toString(Charsets.UTF_8))
    }

    override fun sendAccount(message: dev.bridgey.android.account.AccountSend): Boolean {
        val current = registry.session(message.to) ?: return false
        if (current.agent || current.guest || current.envelopeKey == null) return false
        val data = message.plaintext.toByteArray(Charsets.UTF_8)
        return data.size <= dev.bridgey.android.account.ACCOUNT_MAX_MESSAGE_BYTES && sendEncrypted(current, message.kind, data)
    }

    override fun advertiseAccount() = refreshFeatureStateForAll()

    override fun confirmForAccount(token: String) {
        scope.launch {
            val current = pairingSlot.withToken(token) { it.token } ?: return@launch
            if (current.code == null || current.pairingKey == null || current.localConfirmed) return@launch
            current.accountPair = true
            confirm(current)
            refreshVerification(current)
        }
    }

    override fun cancelPairing() = cancel()

    override fun needsPairSecret(deviceId: String): Boolean = deviceId in trust.trustedDeviceIds.value && !isAgent(deviceId) && connectStore.pairSecret(deviceId) == null

    override fun setPairSecret(deviceId: String, secret: ByteArray) {
        if (secret.size != 32 || !needsPairSecret(deviceId)) return
        connectStore.setPairSecret(deviceId, secret)
        syncConnectPeers()
    }

    override fun accountPaired(): List<dev.bridgey.android.account.AccountPaired> = trust.trustedDevices.value.filterNot { it.isGuest }.map { device ->
        val hint = lastPeers.firstOrNull { it.deviceIdHint == device.id }?.platformHint
        val platform = dev.bridgey.android.ui.devicePlatform(device.platform, hint, device.name)
        dev.bridgey.android.account.AccountPaired(
            dev.bridgey.android.account.AccountPeer(device.id, trust.recordKey(device.id).orEmpty(), device.name, if (platform == "ipados") "ios" else platform),
            connected = registry.session(device.id) != null,
            shows = registry.state(device.id)?.remoteAccount == true,
            restricted = isAgent(device.id),
        )
    }

    /**
     * What a new device of one's own starts without, before it is trusted: seeing this phone or being seen, control either
     * way, and Mac actions. The person turns them on here.
     */
    private fun holdBack(deviceId: String) {
        dev.bridgey.android.account.ACCOUNT_HELD_FEATURES.forEach { settings.setForDevice(deviceId, it, false) }
        phoneControlForget(deviceId)
    }

    /**
     * The pairing records follow the list. Removals first, and in one step with [completeIfConfirmed], so a handshake that
     * is under way cannot bring a removed device back.
     */
    @Synchronized override fun applyAccountTrust(trust: dev.bridgey.android.account.AccountTrust): dev.bridgey.android.account.AccountApplied {
        val records = this.trust
        val plan = dev.bridgey.android.account.trustPlan(records.accountRecords(), trust)
        val again = plan.pins.filter { it.why == dev.bridgey.android.account.WaitingWhy.AGAIN }.mapTo(HashSet()) { it.pin.deviceId }
        plan.remove.forEach { gone ->
            forgetNow(gone.deviceId, codesToo = false, routesToo = gone.deviceId !in again)
            guestUsage.remove(gone.deviceId)
            diagnostics.record("pairing", "account_removed", device = gone.deviceId)
        }
        val dialled = records.dialled()
        records.setAccountPins(plan.pins)
        val added = plan.add.mapTo(HashSet()) { it.deviceId }
        // Nothing left to say to these: a check that is over, or a removed device that has heard that it is off.
        val over = registry.connectedIds().filter { id -> registry.session(id)?.accountOnly == true && records.accountPin(id) == null && id !in added }
        plan.mark.forEach { records.markAccount(it, on = true) }
        plan.unmark.forEach { records.markAccount(it, on = false) }
        plan.add.forEach { member ->
            holdBack(member.deviceId)
            records.saveFromList(member)
            diagnostics.record("pairing", "account_added", device = member.deviceId)
            val check = registry.session(member.deviceId)?.takeIf { it.accountOnly }
            if (check != null) {
                // It came to check this phone. It is one's own now, and comes back as that once it has said everything.
                scope.launch { delay(ACCOUNT_SETTLE_MILLIS); check.dropReason = "account_joined"; check.close() }
            } else {
                reconnect.disconnected(member.deviceId, seenNow = false)
            }
        }
        // Discovery may show the new ones already.
        val follow = again - dialled
        follow.forEach { reconnect.disconnected(it, seenNow = false) }
        if (plan.add.isNotEmpty() || follow.isNotEmpty()) discoveryChanged(lastPeers)
        if (dialled != records.dialled()) syncConnectPeers()
        if (plan.remove.isNotEmpty()) publishGuests()
        return dev.bridgey.android.account.AccountApplied(plan.clashes, over)
    }

    override fun closeAccountOnly(deviceIds: Collection<String>) = deviceIds.forEach { id ->
        val current = registry.session(id)?.takeIf { it.accountOnly && trust.accountPin(id) == null } ?: return@forEach
        current.dropReason = "account_over"
        current.close()
    }

    // MARK: Guests (docs/protocol.md "Guests", guest/Guests.kt)

    /**
     * The guest link [current] is, or null. A session that has been one stays one: with its record gone the link is over,
     * and the device never falls back to what a device without a record may do before the socket closes.
     */
    private fun guestPhase(current: Session): GuestPhase? {
        val phase = trust.guestPhase(current.remoteDeviceId)
        if (phase != null) current.guest = true
        return phase ?: if (current.guest) GuestPhase.OVER else null
    }

    /** Only the listed kinds leave on a guest link; after its end only the word that it ended. */
    private fun guestMaySend(current: Session, kind: String): Boolean {
        if (current.accountOnly) return kind in dev.bridgey.android.account.ACCOUNT_ONLY_KINDS
        if (!current.guest && !current.authenticated) return true
        val phase = guestPhase(current) ?: return true
        return if (phase == GuestPhase.OVER) kind == GuestKinds.STATE || kind == "pairing.cancel" else GuestRules.allowed(kind, phase)
    }

    /**
     * A tunnel is for permanent devices, and for the device this phone is asked to follow to a new list. Guests work on the
     * same network only, a check needs Tailscale itself, and a removed device is never helped to get here.
     */
    private fun tunnelTrusted(deviceId: String): Boolean =
        trust.identityKey(deviceId) != null && trust.guest(deviceId) == null && (trust.accountPin(deviceId) == null || deviceId in trust.dialled())

    private fun guestUsage(deviceId: String): GuestUsage = guestUsage.getOrPut(deviceId) { GuestUsage() }

    private fun publishGuests() {
        mutableGuests.value = trust.trustedDevices.value.mapNotNull { device ->
            val record = trust.guest(device.id) ?: return@mapNotNull null
            device.id to GuestView(
                device.id, device.name, record.expiresAt, ending = trust.guestPhase(device.id) != GuestPhase.OPEN,
                own = record.ownEndsAt != null, acceptAll = guestUsage[device.id]?.acceptAll == true,
                takesText = registry.session(device.id)?.peerGuest == true,
            )
        }.toMap()
    }

    /** How long is left, to the other device, when this phone chose guest. Rounded up: 0 only ever means it ended. */
    private fun sendGuestState(current: Session) {
        val end = trust.guest(current.remoteDeviceId)?.ownEndsAt ?: return
        val seconds = ((end - trust.guestClock.now() + 999) / 1_000).coerceIn(1, GuestRules.MAX_MILLIS / 1_000)
        sendEncrypted(current, GuestKinds.STATE, GuestRules.statePayload(seconds))
    }

    /**
     * The other device chose guest: this side becomes a guest link too, ends when that one does (or earlier, by this
     * side's own choice) and cleans up. It can only take away what that device had here.
     */
    private fun receiveGuestState(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id || current.agent) return
        if (!current.acceptMessageId(message.messageId ?: return)) return
        val data = Crypto.decrypt(current.pairingKey ?: return, message.nonce ?: return, message.ciphertext ?: return) ?: return
        val seconds = GuestRules.decodeState(data) ?: return
        val deviceId = current.remoteDeviceId
        if (seconds == 0L) {
            if (trust.guest(deviceId) != null) endGuest(deviceId, byPeer = true)
            return
        }
        val now = trust.guestClock.now()
        val old = trust.guest(deviceId)
        val peerEnd = GuestRules.endsAt(now, seconds * 1_000)
        trust.setGuest(deviceId, GuestRecord(GuestRules.earliest(old?.ownEndsAt, peerEnd)!!, old?.ownEndsAt, peerEnd, now))
        current.guest = true
        if (old == null) {
            dropResumable(deviceId)
            connectStore.forget(deviceId)
            settings.removeDevice(deviceId)
            syncConnectPeers()
            sendFeatureState(current)
            activityListener?.invoke(PeerEvent(PeerActivity.GUEST_STARTED, deviceId, current.peerName))
        }
        startGuestTicker()
        publishGuests()
    }

    private fun receiveGuestText(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id || !current.guest) return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        if (!guestUsage(current.remoteDeviceId).note(SystemClock.elapsedRealtime())) return
        val data = Crypto.decrypt(current.pairingKey ?: return, message.nonce ?: return, message.ciphertext ?: return) ?: return
        val text = GuestRules.decodeText(data) ?: return
        val shown = GuestText(messageId, current.remoteDeviceId, current.peerName, text)
        mutableGuestText.value = shown
        guestNotifier.text(shown)
        activityListener?.invoke(PeerEvent(PeerActivity.GUEST_TEXT, current.remoteDeviceId, current.peerName))
        current.send(Message(kind = GuestKinds.TEXT_ACK, sessionId = current.id, messageId = messageId))
    }

    /** The person copied the guest's text here, or dismissed it. Copied text is not sent on by Automatic clipboard. */
    fun guestTextDone(id: String, copy: Boolean) {
        val text = mutableGuestText.value?.takeIf { it.id == id } ?: return
        if (copy) {
            val clip = android.content.ClipData.newPlainText("Bridgey", text.text)
            runCatching { appContext.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip) }
            recordOwnCopy(text.text)
        }
        mutableGuestText.compareAndSet(text, null)
        guestNotifier.cancelText()
    }

    /** Text to a guest, or over a guest link to the device that chose it: to read there, never onto its clipboard. */
    private fun sendGuestText(target: Session, text: String?, onResult: (ClipboardSendResult) -> Unit) {
        if (text.isNullOrEmpty()) return onResult(if (text == null) ClipboardSendResult.DISABLED else ClipboardSendResult.EMPTY)
        if (text.toByteArray(Charsets.UTF_8).size > GuestRules.MAX_TEXT_BYTES) return onResult(ClipboardSendResult.TOO_LARGE)
        // An older Bridgey has no guest text: a file or a link still reaches it.
        if (!target.peerGuest) return onResult(ClipboardSendResult.DISABLED)
        scope.launch {
            val messageId = UUID.randomUUID().toString()
            pendingClipboardSends[messageId] = PendingClipSend(target.remoteDeviceId, onResult)
            if (!sendEncrypted(target, GuestKinds.TEXT, GuestRules.textPayload(text), messageId)) {
                takePendingClip(messageId)?.invoke(ClipboardSendResult.CONNECTION_LOST)
                return@launch
            }
            delay(10_000)
            takePendingClip(messageId)?.invoke(ClipboardSendResult.NO_ACKNOWLEDGEMENT)
        }
    }

    /**
     * A guest's file: inside its limits, and accepted by the person unless this side did not choose guest or Accept all is
     * on. [accept] then takes the file as any other.
     */
    private fun admitGuestFile(current: Session, transferId: String, name: String, size: Long, accept: () -> Unit) {
        val deviceId = current.remoteDeviceId
        if (trust.guest(deviceId)?.ownEndsAt == null) return accept()
        val usage = guestUsage(deviceId)
        if (!usage.fits(size)) return refuseForLimit(current, transferId, usage)
        if (usage.acceptAll) return if (usage.take(size)) accept() else refuseForLimit(current, transferId, usage)
        if (synchronized(guestFiles) { guestFiles.values.count { it.ask.deviceId == deviceId } } >= GuestRules.MAX_ASKS) {
            return refuseGuestFile(current, transferId, dev.bridgey.android.folders.FolderCodes.BUSY)
        }
        val pending = PendingGuestFile(current, GuestAsk(transferId, deviceId, current.peerName, name, size)) {
            if (usage.take(size)) accept() else refuseForLimit(current, transferId, usage)
        }
        guestFiles[transferId] = pending
        pending.timeout = scope.launch {
            delay(GuestRules.ASK_WINDOW_MILLIS)
            answerGuestFile(transferId, accept = false)
        }
        // A sender that knows guests waits for the answer; an older one gives up on its own and can send again.
        if (current.peerGuest) current.send(Message(kind = GuestKinds.WAIT, sessionId = current.id, transferId = transferId))
        guestFilesChanged()
    }

    private fun refuseForLimit(current: Session, transferId: String, usage: GuestUsage) {
        if (usage.tellLimit()) mutableFileTransferStatus.value = appContext.getString(R.string.guest_limit, current.peerName)
        refuseGuestFile(current, transferId, GUEST_LIMIT)
    }

    private fun refuseGuestFile(current: Session, transferId: String, code: String) {
        markTransferCancelled(transferId)
        sendEncrypted(current, "files.cancel", JSONObject().put("version", 1).put("transferId", transferId).put("code", code).toString().toByteArray(), transferId = transferId)
    }

    private fun takeGuestFile(transferId: String): PendingGuestFile? = guestFiles.remove(transferId)?.also {
        it.timeout?.cancel()
        guestFilesChanged()
    }

    private fun guestFilesChanged() {
        val asks = synchronized(guestFiles) { guestFiles.values.map { it.ask } }
        mutableGuestAsks.value = asks
        guestNotifier.asks(asks)
    }

    /** Accept or Decline on a guest's file. */
    fun answerGuestFile(transferId: String, accept: Boolean) {
        val pending = takeGuestFile(transferId) ?: return
        scope.launch {
            if (!registry.isActive(pending.session)) return@launch
            if (accept && guestPhase(pending.session) == GuestPhase.OPEN) pending.accept()
            else refuseGuestFile(pending.session, transferId, GUEST_DECLINED)
        }
    }

    /** Accept all from this guest, until its link ends: the files waiting now too. The limits still hold. */
    fun acceptAllFromGuest(deviceId: String, on: Boolean) {
        if (trust.guest(deviceId)?.ownEndsAt == null) return
        guestUsage(deviceId).acceptAll = on
        publishGuests()
        if (on) mutableGuestAsks.value.filter { it.deviceId == deviceId }.forEach { answerGuestFile(it.transferId, accept = true) }
    }

    private fun dropGuestFiles(deviceId: String) {
        mutableGuestAsks.value.filter { it.deviceId == deviceId }.forEach { takeGuestFile(it.transferId) }
    }

    /** An hour more, at most 24 hours from now, for a guest chosen on this phone. */
    fun extendGuest(deviceId: String) {
        val record = trust.guest(deviceId) ?: return
        val now = trust.guestClock.now()
        val own = GuestRules.extended(now, record.ownEndsAt ?: return)
        trust.setGuest(deviceId, record.copy(expiresAt = GuestRules.earliest(own, record.peerEndsAt)!!, ownEndsAt = own, seenAt = now))
        val wasEnding = guestsEnding.remove(deviceId)
        startGuestTicker()
        publishGuests()
        scope.launch {
            val current = registry.session(deviceId) ?: return@launch
            sendGuestState(current)
            if (wasEnding) sendFeatureState(current)
        }
    }

    /** End now, or the end of its time: the other device hears it, then the record, the key and everything kept for it go. */
    fun endGuest(deviceId: String, byPeer: Boolean = false) {
        val name = knownName(deviceId) ?: return
        scope.launch {
            if (trust.guest(deviceId) == null) return@launch
            if (!byPeer) registry.session(deviceId)?.takeIf { it.peerGuest }?.let { sendEncrypted(it, GuestKinds.STATE, GuestRules.statePayload(0)) }
            dropGuestFiles(deviceId)
            forgetNow(deviceId)
            guestUsage.remove(deviceId)
            guestsEnding.remove(deviceId)
            mutableGuestText.value?.takeIf { it.deviceId == deviceId }?.let { guestTextDone(it.id, copy = false) }
            publishGuests()
            diagnostics.record("pairing", "guest_ended", if (byPeer) "there" else "here", device = deviceId)
            activityListener?.invoke(PeerEvent(PeerActivity.GUEST_ENDED, deviceId, name))
        }
    }

    /**
     * Runs while there are guests: remembers the time each minute, starts the grace period of a guest whose time is up,
     * and ends it once nothing is moving or the grace period is over. The session refuses new things from the end time on
     * by itself, also while this phone was asleep.
     */
    private fun startGuestTicker() = synchronized(guestUsage) {
        if (guestTicker?.isActive == true) return@synchronized
        guestTicker = scope.launch {
            while (isActive) {
                val ids = trust.guestIds()
                if (ids.isEmpty()) break
                val now = trust.guestClock.now()
                trust.guestsSeen(now)
                ids.forEach { id ->
                    when (trust.guestPhase(id)) {
                        GuestPhase.OPEN -> Unit
                        GuestPhase.ENDING -> guestEnding(id)
                        else -> endGuest(id)
                    }
                }
                publishGuests()
                val next = ids.mapNotNull { trust.guest(it)?.expiresAt }.minOrNull()?.minus(now) ?: 0L
                delay(if (next <= 0) 2_000L else next.coerceIn(1_000L, 30_000L))
            }
        }
    }

    private fun guestEnding(deviceId: String) {
        val current = registry.session(deviceId) ?: return endGuest(deviceId)
        if (guestsEnding.add(deviceId)) {
            mutableGuestAsks.value.filter { it.deviceId == deviceId }.forEach { answerGuestFile(it.transferId, accept = false) }
            val ended = appContext.getString(R.string.guest_ended)
            stopFileQueue(deviceId, ended)
            // Offered and not accepted yet: it never started.
            pendingFileAccepts.keys.filter { transferDevices[it] == deviceId }.forEach { id ->
                outgoingFileJobs.remove(id)?.cancel()
                pendingFileAccepts.remove(id)?.complete(false)
                abandonOffered(id)
                removeFileTransfer(id, ended, TransferEnd.FAILED)
            }
            sendFeatureState(current)
            return
        }
        if (mutableFileTransfers.value.values.none { it.active && transferDevices[it.id] == deviceId }) endGuest(deviceId)
    }

    /** Set by the application: an agent's grants changed (See battery: the battery goes out at once). */
    @Volatile var agentGrantsChanged: () -> Unit = {}

    /** The invite pairing the user started: its invite, its pairing generation, and whether its one tunnel came. */
    private class InviteRun(
        val invite: dev.bridgey.android.agents.AgentInvite,
        val generation: Int,
        /** Set for an invite made here, which waits for the other device. */
        val made: dev.bridgey.android.agents.MadeInvite? = null,
        /** It introduces a device to the person's own list; the account pages show it. */
        val account: Boolean = false,
    ) {
        val tunnelTaken = AtomicBoolean(false)
    }

    @Volatile private var inviteRun: InviteRun? = null
    @Volatile private var lastInvite: dev.bridgey.android.agents.AgentInvite? = null
    private var inviteTimeout: Job? = null
    private val mutableAgentPaired = MutableStateFlow<String?>(null)

    /** An agent that just paired by invite: the app opens its permissions with the presets. */
    val agentPaired: StateFlow<String?> = mutableAgentPaired.asStateFlow()

    fun agentPairedHandled() {
        mutableAgentPaired.value = null
    }

    /** An invite needs Connect anywhere running with its control service. */
    fun inviteReady(): Boolean = connect?.running == true && settings.state.value.connectAway

    /**
     * Pair with the device that showed [invite]: the core looks for it through the invite's rendezvous ID for two
     * minutes, then a protocol 2 first pairing runs as the initiator over that one tunnel. False when Connect
     * anywhere is not running.
     */
    fun startInvitePairing(invite: dev.bridgey.android.agents.AgentInvite): Boolean = startInvite(invite, account = false)

    private fun startInvite(invite: dev.bridgey.android.agents.AgentInvite, account: Boolean): Boolean {
        if (!inviteReady()) return false
        val (previous, generation) = pairingSlot.locked {
            val old = pairingSession
            pairingSession = null
            lastTarget = PairingTarget(invite.name)
            allowWaitStartedAt = null
            allowRetryJob?.cancel()
            parkedPairing = null
            crossedTarget = null
            mutablePairingFlow.value = PairingState.Connecting(invite.name)
            old to ++pairingGeneration
        }
        previous?.let { sendCancel(it, PairingCancelReason.CANCELLED) }
        val run = InviteRun(invite, generation, account = account)
        inviteRun = run
        lastInvite = invite.takeUnless { account }
        diagnostics.record("pairing", "invite_started")
        BridgeyLogging.i(LogCategory.CONNECTION, "PAIRING invite started")
        inviteTimeout?.cancel()
        inviteTimeout = scope.launch {
            delay(INVITE_TUNNEL_TIMEOUT_MILLIS)
            if (inviteRun === run && !run.tunnelTaken.get() && generation == pairingGeneration) {
                endInvite(run)
                diagnostics.record("pairing", "failed", "invite_unreached")
                failPairing(null, PairingFailure.INVITE_UNREACHED, invite.name)
            }
        }
        syncConnectPeers()
        publish()
        return true
    }

    /** The invite pairing ended (paired, failed or cancelled): the core drops the invite peer. */
    private fun endInvite(run: InviteRun?) {
        if (run == null || inviteRun !== run) return
        inviteRun = null
        mutableMadeInvite.value = null
        inviteTimeout?.cancel()
        syncConnectPeers()
    }

    private val mutableMadeInvite = MutableStateFlow<dev.bridgey.android.agents.MadeInvite?>(null)

    /** The invite made here that still waits for the other device, for its screen. */
    val madeInvite: StateFlow<dev.bridgey.android.agents.MadeInvite?> = mutableMadeInvite.asStateFlow()

    /**
     * Make an invite for one of the person's own devices: a link and a QR code for 10 minutes, used up by the first
     * device that answers it. A new one replaces it. False when Connect anywhere is not running.
     */
    fun makeInvite(controlUrl: String): Boolean = makeInvite(controlUrl, localDeviceName, account = false) != null

    /** For the account pages, which show no link: it names nobody, because the service passes it on. */
    override fun makeAccountInvite(controlUrl: String) = makeInvite(controlUrl, "", account = true)

    private fun makeInvite(controlUrl: String, name: String, account: Boolean): dev.bridgey.android.agents.MadeInvite? {
        if (!inviteReady()) return null
        val made = dev.bridgey.android.agents.MeshInvites.make(controlUrl, name) ?: return null
        cancel()
        val generation = pairingSlot.locked {
            lastTarget = null
            ++pairingGeneration
        }
        val run = InviteRun(made.invite, generation, made, account)
        inviteRun = run
        lastInvite = null
        if (!account) mutableMadeInvite.value = made
        diagnostics.record("pairing", "invite_made")
        inviteTimeout?.cancel()
        inviteTimeout = scope.launch {
            delay((made.invite.expiresAtMillis - System.currentTimeMillis()).coerceAtLeast(0))
            if (inviteRun === run && !run.tunnelTaken.get()) endInvite(run)
        }
        syncConnectPeers()
        return made
    }

    /** Takes the invite of a device that asks to join, once the person said that it is theirs. */
    override fun startAccountInvite(link: String, controlUrl: String): Boolean {
        val read = dev.bridgey.android.agents.MeshInvites.read(link, controlUrl, System.currentTimeMillis()) as? dev.bridgey.android.agents.InviteParse.Ok
        // Only a link of the newer kind, which names what the device is. A server's own invite never comes this way.
        return read?.invite?.takeIf { it.second != null && it.platform != dev.bridgey.android.agents.AGENT_PLATFORM }?.let { startInvite(it, account = true) } == true
    }

    /** Cancel on the invite's screen: the link stops working at once. */
    fun cancelInvite() = endInvite(inviteRun?.takeIf { it.made != null })

    /**
     * The one offer on the tunnel of an invite `v: 2` made here: a committed first pairing from a device this phone does
     * not trust yet, that says which kind of device it is. Anything else closes the tunnel, and the invite is used.
     */
    private fun answerInviteOffer(current: Session, message: Message) {
        val platform = dev.bridgey.android.agents.acceptedInvitePlatform(message.platform, null)
        val deviceId = message.deviceId?.takeIf { it.isNotEmpty() && !it.equals(localDeviceId, ignoreCase = true) }
        val trusted = deviceId?.let { trust.savedKey(it) } != null
        val ok = platform != null && deviceId != null && PairingRules.acceptsOffer(current.position()) &&
            dev.bridgey.android.connect.TunnelRules.madeInviteOfferAllowed(
                trusted, committed = message.publicKey == null && message.commitment != null, protocolVersion = message.protocolVersion ?: 1L,
            )
        if (!ok || !inboundPairingLimiter.tryAcquire()) {
            diagnostics.record("transport", "tunnel_refused", "invite_offer")
            current.dropReason = "tunnel_untrusted"
            current.failure = if (trusted) PairingFailure.ALREADY_PAIRED else PairingFailure.INVALID
            current.close()
            return
        }
        current.id = message.sessionId
        current.peerName = sanitizedPeerName(message.deviceName, "Bridgey device")
        current.remoteProtocol = message.protocolVersion ?: 1L
        current.remoteDeviceId = deviceId!!
        current.remotePlatform = platform
        current.keyPair = Crypto.generateKeyPair()
        current.localEphemeralKey = Crypto.encodePublicKey(current.keyPair!!)
        current.answered = true
        current.remoteCommitment = message.commitment
        current.send(
            Message(
                kind = "pairing.answer", sessionId = current.id, deviceId = localDeviceId, deviceName = localDeviceName,
                publicKey = current.localEphemeralKey, protocolVersion = SessionSecurity.PROTOCOL_VERSION, platform = current.ownInvitePlatform,
            ),
        )
    }

    /** A guest never counts for Update all or settings sync, and never uses an invite. */
    fun isGuest(deviceId: String): Boolean = trust.guest(deviceId) != null

    /** What decides whether a start from [deviceId] may be passed on to this phone's other devices. */
    fun forwardFacts(deviceId: String) = dev.bridgey.android.updates.ForwardFacts(
        mayForward = trust.mayForward(deviceId), restricted = isAgent(deviceId), byInvite = pairedByInvite(deviceId), guest = isGuest(deviceId),
    )

    /** May start updates for my other devices: off by default, never for a server, a guest or a device paired by link. */
    fun canForward(deviceId: String): Boolean = forwardFacts(deviceId).let { !it.restricted && !it.byInvite && !it.guest }

    fun setMayForward(deviceId: String, on: Boolean) {
        if (on && !canForward(deviceId)) return
        trust.setMayForward(deviceId, on)
        publish()
    }

    /** Paired by an invite `v: 2`, whatever the person turned on since: its page always says so. */
    fun pairedByInvite(deviceId: String): Boolean = trust.trustedDevices.value.any { it.id == deviceId && it.byInvite }

    /** Paired by an invite with everything still off, and a kind of device that may get the usual features. */
    fun inviteRestricted(deviceId: String): Boolean = trust.trustedDevices.value.any { it.id == deviceId && it.restricted && it.platform != dev.bridgey.android.agents.AGENT_PLATFORM }

    /**
     * Turn on the usual features for a device of one's own paired by an invite: it reconnects as an ordinary paired
     * device. With [chooseEach], every switch for that device starts off instead. Never for a server.
     */
    fun liftInviteRestriction(deviceId: String, chooseEach: Boolean) {
        val device = trust.trustedDevices.value.firstOrNull { it.id == deviceId && it.restricted } ?: return
        if (device.platform == dev.bridgey.android.agents.AGENT_PLATFORM) return
        if (chooseEach) BridgeyFeature.entries.forEach { settings.setForDevice(deviceId, it, false) }
        trust.liftInvite(deviceId)
        registry.session(deviceId)?.let { it.dropReason = "trusted_as_device"; it.close() }
        publish()
    }

    /** The invite's one tunnel from the core: anything else labelled as an invite closes. */
    private fun acceptInviteTunnel(socket: Socket, info: dev.bridgey.android.connect.TunnelInfo) {
        val run = inviteRun
        val ok = run != null && info.peer == run.invite.peerLabel && info.quicClient == (run.made == null) && run.generation == pairingGeneration &&
            System.currentTimeMillis() < run.invite.expiresAtMillis + dev.bridgey.android.agents.INVITE_SKEW_MILLIS &&
            run.tunnelTaken.compareAndSet(false, true)
        if (!ok) {
            BridgeyLogging.w(LogCategory.CONNECTION, "CONNECT invite tunnel refused")
            diagnostics.record("transport", "tunnel_refused", "invite")
            runCatching { socket.close() }
            return
        }
        inviteTimeout?.cancel()
        // A device answered: the link is used, so its code leaves the screen.
        mutableMadeInvite.value = null
        syncConnectPeers()
        val invite = run!!.invite
        scope.launch {
            // An invite made here names this phone, so the other device is not known until it says who it is.
            handle(socket, initiatedLocally = run.made == null, peerHint = invite.name, manual = true, tunnel = info,
                target = if (run.made == null) PairingTarget(invite.name) else null, generation = run.generation, invite = invite)
        }
    }

    /** Try again after an invite pairing failed: the same invite while it lasts. */
    private fun retryInvite(): Boolean {
        val invite = lastInvite ?: return false
        if (lastTarget?.peerName != invite.name || System.currentTimeMillis() >= invite.expiresAtMillis) return false
        return startInvitePairing(invite)
    }

    /** agent.*, notify.*, ask.*, clipboard.request and codes.query/cancel from an agent device. */
    private fun receiveAgentMessage(current: Session, message: Message) {
        if (!current.agent || !registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val plaintext = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        agents.receive(current.remoteDeviceId, current.agentSessionToken, message.kind, messageId, plaintext)
    }

    /** codes.found and agents.grant_set from a Mac that speaks the agents mirror. */
    private fun receiveMirrorMessage(current: Session, message: Message) {
        if (current.agent || !registry.isActive(current) || message.sessionId != current.id) return
        if (registry.state(current.remoteDeviceId)?.remoteAgentsMirror != true) return
        val key = current.pairingKey ?: return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val plaintext = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        agents.receiveFromMac(current.remoteDeviceId, current.peerName, message.kind, plaintext)
    }

    /**
     * An existing kind from an agent (Set your clipboard, Ring your phone, Send you files): its grant and rate limit
     * first. A refusal answers agent.request_result and is recorded as [action].
     */
    private fun admitAgentRequest(
        current: Session,
        message: Message,
        grant: dev.bridgey.android.agents.AgentGrant,
        rate: dev.bridgey.android.agents.AgentAction?,
        action: String,
    ): Boolean {
        if (!registry.isActive(current) || message.sessionId != current.id) return false
        val ref = message.messageId ?: message.transferId ?: return false
        return agents.admit(current.remoteDeviceId, ref, message.kind, grant, rate, action)
    }

    /** An agent rang this phone: it stops by itself after 60 seconds. */
    private val agentRingStops = ConcurrentHashMap<String, Job>()

    private fun agentRingStarted(current: Session) {
        val deviceId = current.remoteDeviceId
        agentRingStops.remove(deviceId)?.cancel()
        agentRingStops[deviceId] = scope.launch {
            delay(AGENT_RING_MILLIS)
            stopAgentRing(deviceId)
        }
    }

    private fun stopAgentRing(deviceId: String) {
        agentRingStops.remove(deviceId)?.cancel()
        if (phoneRingingFrom != deviceId) return
        stopPhoneRinging()
        registry.session(deviceId)?.let { session -> scope.launch { sendFindCommand(session, "find.stopped") } }
        publish()
    }

    /** The features.update this phone sends an agent: its grants, every other key false (agents.featureValues). */
    private fun agentFeatureValues(current: Session): JSONObject {
        val values = JSONObject()
        BridgeyFeature.entries.forEach { values.put(it.key, false) }
        agents.featureValues(current.remoteDeviceId).forEach { (key, value) -> values.put(key, value) }
        // Capabilities the session needs: Connect anywhere for the pair secret, binary frames for its files, and LAN
        // first, which the duplicate rule on both ends reads.
        values.put(dev.bridgey.android.connect.CONNECT_FEATURE_KEY, connectAdvertised())
        values.put(FILES_FAST_FEATURE_KEY, true)
        values.put(LAN_FIRST_FEATURE_KEY, true)
        values.put(LAN_FIRST_DRAFT2_FEATURE_KEY, true)
        return values
    }

    // MARK: Codes from messages (draft sms_codes_draft1)

    /** Set by the application: the current code access status, sent to each Mac that reads codes. */
    @Volatile var codeAccessStatus: () -> dev.bridgey.android.codes.CodeAccessStatus? = { null }

    /** Set by the application: a Mac asked this phone to start the companion link (its Settings button). */
    @Volatile var codeLinkRequested: (deviceId: String, peerName: String) -> Unit = { _, _ -> }

    private val pendingAdvertising = java.util.concurrent.ConcurrentHashMap<String, (Boolean, String?) -> Unit>()
    private val mainHandler by lazy { android.os.Handler(android.os.Looper.getMainLooper()) }

    /** codes.status to every connected Mac that reads codes. */
    fun sendCodeStatus() {
        registry.broadcastTargets { _, state -> state.remoteSmsCodes }.forEach { (_, current) -> sendCodeStatus(current) }
    }

    private fun sendCodeStatus(current: Session) {
        val status = codeAccessStatus() ?: return
        val payload = JSONObject().put("version", 1).put("status", status.wire).toString().toByteArray()
        scope.launch { sendEncrypted(current, "codes.status", payload) }
    }

    /** The Mac "Link this phone to the Mac" talks to: the selected one if it reads codes, else any that does. */
    fun companionLinkTarget(): String? {
        val connections = registry.connections()
        val selected = registry.target(selectedDeviceId)
        return connections.firstOrNull { it.deviceId == selected && it.state.remoteSmsCodes }?.deviceId
            ?: connections.firstOrNull { it.state.remoteSmsCodes }?.deviceId
    }

    /** Connected, but no Mac speaks sms_codes_draft1 (an older Bridgey). */
    fun companionLinkMacTooOld(): Boolean {
        val connections = registry.connections()
        return connections.isNotEmpty() && connections.none { it.state.remoteSmsCodes }
    }

    /** codes.advertise: the Mac advertises [serviceUuid] over Bluetooth LE for a minute. */
    fun requestCompanionAdvertising(deviceId: String, serviceUuid: java.util.UUID, onResult: (Boolean, String?) -> Unit) {
        val current = registry.session(deviceId)
        if (current == null) {
            mainHandler.post { onResult(false, null) }
            return
        }
        val key = serviceUuid.toString()
        pendingAdvertising[key] = onResult
        val payload = JSONObject().put("version", 1).put("serviceUuid", key).toString().toByteArray()
        scope.launch {
            if (!sendEncrypted(current, "codes.advertise", payload)) {
                pendingAdvertising.remove(key)?.let { callback -> mainHandler.post { callback(false, null) } }
            }
        }
        // The Mac may first ask for Bluetooth permission; give the person time to answer it.
        mainHandler.postDelayed({ pendingAdvertising.remove(key)?.invoke(false, null) }, COMPANION_ADVERTISE_TIMEOUT_MS)
    }

    fun stopCompanionAdvertising(deviceId: String, serviceUuid: java.util.UUID, linked: Boolean) {
        pendingAdvertising.remove(serviceUuid.toString())
        val current = registry.session(deviceId) ?: return
        val payload = dev.bridgey.android.codes.codesAdvertiseStopPayload(serviceUuid, linked)
        scope.launch { sendEncrypted(current, "codes.advertise_stop", payload) }
    }

    private fun receiveCodesMessage(current: Session, message: Message) {
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val key = current.pairingKey ?: return
        val id = message.messageId ?: return
        if (!current.acceptMessageId(id)) return
        val data = Crypto.decrypt(key, message.nonce ?: return, message.ciphertext ?: return) ?: return
        if (data.size > 1024) return
        val payload = runCatching { JSONObject(data.toString(Charsets.UTF_8)) }.getOrNull() ?: return
        if (payload.optInt("version") != 1) return
        when (message.kind) {
            "codes.advertise_result" -> {
                val uuid = payload.optString("serviceUuid")
                val ok = payload.opt("ok") == true
                val reason = payload.optString("reason").takeIf { it.isNotEmpty() }
                pendingAdvertising.remove(uuid)?.let { callback -> mainHandler.post { callback(ok, reason ?: if (ok) null else "failed") } }
            }
            "codes.link_request" -> {
                if (!settings.isEnabled(BridgeyFeature.NOTIFICATIONS, current.remoteDeviceId)) return
                if (!codeLinkRequests.allow(current.remoteDeviceId)) return
                val deviceId = current.remoteDeviceId
                val name = current.peerName
                mainHandler.post { codeLinkRequested(deviceId, name) }
            }
        }
    }

    private fun receiveBattery(current: Session, message: Message) {
        if (!featureEnabled(BridgeyFeature.BATTERY, current)) return
        if (!registry.isActive(current) || message.sessionId != current.id) return
        val messageId = message.messageId ?: return
        if (!current.acceptMessageId(messageId)) return
        val plaintext = Crypto.decrypt(
            current.pairingKey!!,
            message.nonce ?: return fail(current, "Invalid encrypted battery status"),
            message.ciphertext ?: return fail(current, "Invalid encrypted battery status"),
        ) ?: return fail(current, "Invalid encrypted battery status")
        val battery = decodeBatteryStatus(plaintext) ?: return fail(current, "Invalid battery status")
        registry.update(current.remoteDeviceId) { it.copy(battery = battery) }
        publish()
        BridgeyLogging.i(LogCategory.GENERAL, "PLUGIN battery received level=${battery.level}")
    }

    /** A protocol error on one session: that session closes (and reconnects); nothing else changes. */
    private fun fail(current: Session, message: String) {
        BridgeyLogging.w(LogCategory.CONNECTION, "PROTOCOL session closed: $message")
        diagnostics.record("protocol", "session_failed", "rejected")
        if (current.failure == null) current.failure = PairingFailure.INVALID
        if (current.dropReason == null) current.dropReason = "protocol_error"
        current.close()
    }

    /** The handshake on [current] failed with [reason]; the pairing flow shows it if it was the user's pairing. */
    private fun failHandshake(current: Session, reason: PairingFailure, message: String) {
        BridgeyLogging.w(LogCategory.CONNECTION, "PAIRING failed: $message")
        diagnostics.record("protocol", "session_failed", "rejected")
        current.failure = reason
        if (current.dropReason == null) current.dropReason = "handshake_failed"
        current.close()
    }

    /** Shows [reason] for the user's pairing; never touches connected devices. */
    private fun failPairing(current: Session?, reason: PairingFailure, peerName: String? = null) {
        val name = peerName ?: current?.peerName ?: lastTarget?.peerName ?: "Mac"
        val failed = pairingSlot.locked {
            if (current != null && pairingSession !== current) return@locked false
            pairingSession = null
            allowWaitStartedAt = null
            parkedPairing = null
            mutablePairingFlow.value = PairingState.Failed(reason, name)
            true
        }
        if (!failed) return
        diagnostics.record("pairing", "failed", reason.name.lowercase())
        publish()
    }

    /** Cancels the file transfers of [deviceId] (null: all). */
    private fun cancelTransfers(deviceId: String?) {
        // Folders: the session deletes the file in progress and keeps its journal, so the folder resumes.
        folders.deviceGone(deviceId)
        folderSender.deviceGone(deviceId)
        if (deviceId == null) {
            browseServers.values.forEach { it.close() }
            browseServers.clear()
        } else {
            browseServers.remove(deviceId)?.close()
        }
        val ids = if (deviceId == null) null else transferDevices.filterValues { it == deviceId }.keys
        fun mine(transferId: String) = (ids == null || transferId in ids) && mutableFileTransfers.value[transferId]?.kind != TransferKind.FOLDER
        val hadActiveTransfers = mutableFileTransfers.value.values.any { it.active && mine(it.id) }
        rememberInterrupted(deviceId)
        interruptFileQueue(deviceId)
        // An interruption: resumable partials stay with their records for the next attempt (files_resume_draft1).
        incomingFiles.entries.filter { mine(it.key) }.forEach { (id, transfer) ->
            if (incomingFiles.remove(id, transfer)) endIncoming(transfer, keep = true)
        }
        outgoingFileJobs.entries.filter { mine(it.key) }.forEach { (id, job) ->
            job.cancel()
            outgoingFileJobs.remove(id)
        }
        pendingFileAccepts.entries.filter { mine(it.key) }.forEach { (id, deferred) ->
            deferred.complete(false)
            pendingFileAccepts.remove(id)
        }
        pendingFileCompletions.entries.filter { mine(it.key) }.forEach { (id, deferred) ->
            deferred.complete(false)
            pendingFileCompletions.remove(id)
        }
        val interrupted = appContext.getString(R.string.file_status_interrupted_retry)
        mutableFileTransfers.update { transfers ->
            val (affected, others) = transfers.entries.partition { mine(it.key) }
            recoverInterruptedTransfers(affected.associate { it.key to it.value }, interrupted) + others.associate { it.key to it.value }
        }
        showWaitingToContinue()
        pruneTransferHistory()
        refreshFileTransferSummary(if (hadActiveTransfers) appContext.getString(R.string.file_status_interrupted) else null)
        if (hadActiveTransfers) diagnostics.record("transfer", "interrupted", "retry_available")
    }

    private companion object {
        fun defaultFeatureState(): Map<BridgeyFeature, Boolean> = BridgeyFeature.entries.associateWith(::featureEnabledByLegacyPeer)
        const val FILE_CHUNK_SIZE = 24 * 1024
        const val MAX_NOTIFICATION_ICON_BASE64_LENGTH = 28 * 1024
        const val CONNECT_TIMEOUT_MILLIS = ReconnectPolicy.CONNECT_TIMEOUT_MILLIS
        const val HANDSHAKE_TIMEOUT_MILLIS = 20_000L
        const val COMPANION_ADVERTISE_TIMEOUT_MS = 45_000L
        const val VERIFICATION_TIMEOUT_MILLIS = 120_000L
        const val ALLOW_WAIT_MILLIS = 120_000L
        const val ALLOW_RETRY_MILLIS = 3_000L
        const val PAIRING_REQUEST_MILLIS = 120_000L

        /** An invite pairing waits this long for the inviter's tunnel. */
        const val INVITE_TUNNEL_TIMEOUT_MILLIS = 120_000L

        /** An agent's ring stops by itself after this long. */
        const val AGENT_RING_MILLIS = 60_000L
        const val CLIPBOARD_CACHE_DIRECTORY = "clipboard-cache"
        private const val RESUME_EXPIRY_CHECK_MILLIS = 60L * 60 * 1000
        private const val CLIP_HISTORY_PRUNE_MILLIS = 6L * 60 * 60 * 1000
        const val FOLDER_JOURNAL_DIRECTORY = "folder-transfers"
        const val FOLDER_SEND_JOURNAL_DIRECTORY = "folder-sends"

        /** Answers from a device to a folder this phone sends. */
        val SENDER_ANSWER_KINDS = setOf(
            dev.bridgey.android.folders.FolderKinds.WAITING, dev.bridgey.android.folders.FolderKinds.CONFLICT,
            dev.bridgey.android.folders.FolderKinds.ACCEPT, dev.bridgey.android.folders.FolderKinds.REJECTED,
            dev.bridgey.android.folders.FolderKinds.ENTRY_FAILED, dev.bridgey.android.folders.FolderKinds.RESULT,
        )
        const val REMOTE_INPUT_MAX_BYTES = 2_048
        /** Long enough for a ping over a relay with a transfer queued ahead of it, short enough to fail over quickly. */
        const val NETWORK_PROBE_MILLIS = 1_500L
        val CONNECT_NETWORK_EVENTS = setOf("network_available", "network_lost", "local_network_available", "local_network_lost", "debug_relay_only")
        const val TUNNEL_HEARTBEAT_INTERVAL_MILLIS = 25_000L
        const val TUNNEL_HEARTBEAT_TIMEOUT_MILLIS = 75_000L
        const val LOW_PRIORITY_MAX_WAIT_MILLIS = 2_000
        const val LOW_PRIORITY_CHUNK_GAP_MILLIS = 2L
        const val MAX_DROPPED_FRAMES = 16

        /** Between a computer's yes and its session starting again as a paired device's: the key and settings come first. */
        const val ACCOUNT_SETTLE_MILLIS = 3_000L

        /** Codes in the encrypted detail of files.cancel on a guest link. */
        const val GUEST_DECLINED = "declined"
        const val GUEST_LIMIT = "guest_limit"
    }

    private class Session(
        private val socket: Socket,
        replyScope: CoroutineScope,
        sendReply: (Session, String, ByteArray) -> Boolean,
    ) {
        private val agentReplyLock = Any()
        private val agentReplyQueue = lazy {
            AgentSessionOutbox(replyScope, write = { reply -> sendReply(this, reply.kind, reply.payload) }, onFailure = { close() })
        }

        /** No encryption or socket access here: called under the Hub/registry admission boundary. */
        fun enqueueAgentReply(kind: String, payload: ByteArray): Boolean = synchronized(agentReplyLock) {
            if (closed) false else agentReplyQueue.value.enqueue(kind, payload)
        }

        /** Local generation, never reused even if the peer reuses its protocol session ID. */
        val agentSessionToken: String = UUID.randomUUID().toString()
        /** Frames of both kinds, read with the reader's own buffer (FastTransfer.kt). */
        val frames = ProtocolStreamReader(socket.getInputStream(), reuseBinaryBuffer = true)
        private val output = java.io.BufferedOutputStream(socket.getOutputStream(), 64 * 1024)

        /** This end's address of the socket, for the speed test's link facts (which interface carries the session). */
        val localAddress: java.net.InetAddress? get() = runCatching { socket.localAddress }.getOrNull()
        val remoteAddress: java.net.InetAddress? get() = runCatching { socket.inetAddress }.getOrNull()

        /** Which kinds may leave now (a guest link carries few), asked for every message. */
        @Volatile var mayLeave: ((String) -> Boolean)? = null

        /** This session is, or has been, a guest link (guest/Guests.kt). */
        @Volatile var guest = false

        /** Paired through the account pages: one's own device, once the codes match (account/AccountController.kt). */
        @Volatile var accountPair = false

        /** Not paired: a computer that may check this phone, and send it the list. Only account.* passes. */
        @Volatile var accountOnly = false

        /** The list knows that this session's code was compared. */
        @Volatile var accountTold = false

        /** The lists were compared on this session. */
        @Volatile var accountGreeted = false

        /** Codes match was tapped as a guest, for this long. */
        @Volatile var guestMillis: Long? = null

        /** The peer's latest features.update shows guest_draft1. */
        @Volatile var peerGuest = false

        /** The session key and both device IDs, once the session is authenticated on protocol 2 (FastTransfer.kt). */
        class BinaryContext(val key: ByteArray, val local: String, val remote: String)

        @Volatile var binaryContext: BinaryContext? = null
            private set

        /** Binary frames already taken, by kind and ID (read loop only). */
        val fastReplay = FastReplayGuard()

        /** The peer's latest features.update shows files_fast_draft1. */
        @Volatile var peerFast = false

        /** Where the byte window ended for the last single file sent to this device; the next one starts there. */
        @Volatile var lastFastWindow: Long? = null

        /** Fast transfers with this peer (FastTransfer.kt), read by senders when a transfer starts. */
        val fastTransfers: Boolean get() = peerFast && binaryContext != null

        /** The peer's latest features.update shows files_resume_draft1. */
        @Volatile var peerResume = false

        /** Resuming files with this peer (FileResume.kt): both show the key, on protocol 2, never with an agent. */
        val resumeFiles: Boolean get() = peerResume && envelopeKey != null && !agent

        /** The peer's latest features.update shows files_large_draft1. */
        @Volatile var peerLarge = false

        /**
         * Single files up to 256 GiB with this peer (FileLimits.kt): both show the key, on protocol 2. This phone does
         * not show it to an agent, whose limit for a file from here is 10 GiB.
         */
        val largeFiles: Boolean get() = peerLarge && envelopeKey != null && !agent

        /** Files the person is sending on this session: the only ones an agent's session carries (AgentFiles.kt). */
        val personsFiles: MutableSet<String> = ConcurrentHashMap.newKeySet()

        /** The peer's latest features.update shows files_parallel_draft1. */
        @Volatile var peerParallel = false

        /** Up to 4 single files at once with this peer (FileSendQueue.kt): both show the key; never with an agent. */
        val parallelFiles: Boolean get() = peerParallel && !agent

        /** The byte window this peer's single files share while parallel files are on, from where the last one ended. */
        val sharedFilePacer: TransferPacer by lazy { TransferPacer(fast = true, initialWindow = lastFastWindow) }

        fun allowBinaryFrames(key: ByteArray, localDeviceId: String, remoteDeviceId: String) {
            binaryContext = BinaryContext(key, localDeviceId, remoteDeviceId)
            frames.binaryAllowed = true
        }
        var id = ""
        var peerName = "Device"
        @Volatile var remoteDeviceId = ""
        var remoteIdentityKey: String? = null
        var initiatedLocally = false
        var localEphemeralKey = ""
        var remoteEphemeralKey = ""
        var keyPair: KeyPair? = null
        var code: String? = null
        var pairingKey: ByteArray? = null

        /** Protocol 2: this end sent a commitment instead of its key (a first pairing it started). */
        var committed = false

        /** Protocol 2: the initiator's commitment, until pairing.reveal opens it. */
        var remoteCommitment: String? = null
        var remoteProtocol = 1L

        /** Protocol 2 on both ends: the key for envelope tags, and this device's ID they are made with. */
        @Volatile var envelopeKey: ByteArray? = null
        @Volatile var tagSender = ""

        /** Frames dropped for arriving before authentication or with a bad tag; the session closes at 16. */
        var droppedFrames = 0

        fun position() = PairingPosition(initiatedLocally, committed, remoteCommitment != null, pairingKey != null)

        /** Identifies this session's code prompt: confirm and reject act only on the matching token. */
        val token: String = UUID.randomUUID().toString()

        /** The code prompt was shown for this session (not a plain reconnect), and when. */
        @Volatile var prompted = false
        @Volatile var promptedAtMillis: Long? = null

        /** An answer was sent (dialled end) or received (dialler). */
        @Volatile var answered = false

        /** The `reason` of the pairing.cancel the other end sent, normalized. */
        @Volatile var remoteCancelReason: String? = null

        /** The user's pairing: where it dialled, for retries. Null for reconnects and incoming sessions. */
        @Volatile var target: PairingTarget? = null

        /** A reconnect (background or the user's) must reach this device; any other answer closes quietly. */
        @Volatile var expectedDeviceId: String? = null
        @Volatile var localConfirmed = false
        @Volatile var remoteConfirmed = false

        /** Authenticated and registered as its device's session. */
        @Volatile var authenticated = false
        @Volatile var closed = false

        /** Why the session ended, for the pairing flow. */
        @Volatile var failure: PairingFailure? = null

        /** Why the socket ended, for logs and diagnostics ("reset_by_peer", "heartbeat_timeout"). */
        @Volatile var dropReason: String? = null

        /** A reconnect to this trusted device; null for pairings and incoming sessions. */
        @Volatile var dialDeviceId: String? = null
        val dialFinished = java.util.concurrent.atomic.AtomicBoolean(false)

        /** Connect anywhere: this session runs over a QUIC tunnel (its bridge socket); null on LAN TCP. */
        @Volatile var tunnel: dev.bridgey.android.connect.TunnelInfo? = null

        /** LAN first: how good this session's path is (tunnel, other socket, LAN), set once from the socket. */
        @Volatile var tier = SessionTier.TUNNEL

        /** A LAN upgrade dial (LanFirst.kt): its outcome goes to the upgrade loop, not the reconnect schedule. */
        @Volatile var lanUpgrade = false

        /** Connect anywhere: our contribution while a connect.setup exchange is open. */
        @Volatile var connectContribution: ByteArray? = null

        /**
         * An agent device (platform `cli`): set once the session authenticated. From then on only the kinds
         * [dev.bridgey.android.agents.phoneMaySendToAgent] allows leave this phone on it, and the files the person
         * sends ([personsFiles]).
         */
        @Volatile var agent = false

        /** Messages from an agent of kinds it may not send (logged once per session). */
        @Volatile var agentDropped = 0

        /** The agent's first features.update in this session arrived (its questions' endings go then). */
        @Volatile var agentStarted = false

        /** The one invite tunnel the user started: it may carry exactly one committed first pairing. */
        @Volatile var invite: dev.bridgey.android.agents.AgentInvite? = null

        /** With an invite `v: 2`: the kind of device the other end says it is, and this phone's own for its frames. */
        @Volatile var remotePlatform: String? = null
        val ownInvitePlatform: String? get() = dev.bridgey.android.agents.OWN_PLATFORM.takeIf { invite?.second != null }

        /** The other end's address (normalized) and port. */
        @Volatile var remoteHost: String? = null
        @Volatile var remotePort: Int = ReconnectPolicy.LISTENING_PORT
        val createdAtMillis = SystemClock.elapsedRealtime()

        /** The device's last media.state, replayed when it becomes the selected device. */
        @Volatile var media: JSONObject? = null
        @Volatile var lastReceivedAtMillis = SystemClock.elapsedRealtime()
        @Volatile var heartbeatSupported = false
        private val seenMessageIds = ReplayWindow()

        private val writeLock = Any()

        /** Each sending thread's frame buffer for [sendFast]. */
        private val frameBuffers = ThreadLocal.withInitial { ByteArray(0) }

        /** Senders waiting for, or holding, the socket (everything but the media lane). */
        private val urgentSenders = java.util.concurrent.atomic.AtomicInteger(0)
        @Volatile private var lastChunkAtMillis = 0L

        fun send(message: Message): Boolean {
            urgentSenders.incrementAndGet()
            try {
                if (message.kind == "files.chunk") lastChunkAtMillis = SystemClock.elapsedRealtime()
                return write(message)
            } finally {
                urgentSenders.decrementAndGet()
            }
        }

        /**
         * Screen frames (draft screen_draft1): written in turn with everything else, but not counted as an urgent
         * sender, so the media lane is not held back while a stream runs. The stream paces itself on the Mac's
         * acks, so at most a quarter of a second of video waits in the socket.
         */
        fun sendStream(message: Message): Boolean = write(message)

        /**
         * Media-lane answers (thumbnails, previews, ranges): written only while no other message waits for the
         * socket and no file chunk went out in the last 2 ms, so they never get ahead of chunks, acknowledgements
         * or control messages. They wait at most 2 seconds per message, so a long transfer cannot starve them.
         */
        fun sendLowPriority(message: Message): Boolean {
            var waited = 0
            while (waited < LOW_PRIORITY_MAX_WAIT_MILLIS &&
                (urgentSenders.get() > 0 || SystemClock.elapsedRealtime() - lastChunkAtMillis < LOW_PRIORITY_CHUNK_GAP_MILLIS)
            ) {
                Thread.sleep(1)
                waited++
            }
            return write(message)
        }

        /**
         * One binary frame (draft files_fast_draft1), encrypted on the calling thread before it waits for the socket.
         * Counts as a file chunk for the media lane, like a files.chunk message.
         */
        fun sendFast(kind: Int, id: String, sequence: Long, plaintext: ByteArray, length: Int = plaintext.size): Boolean {
            // Binary frames carry this phone's files and speed tests: to an agent only a file the person sent it.
            if (accountOnly || agent && (kind != FastFrame.CHUNK_KIND || id !in personsFiles)) return false
            if (guest && (kind != FastFrame.CHUNK_KIND || mayLeave?.invoke("files.chunk") == false)) return false
            val context = binaryContext ?: return false
            // One frame buffer per sending thread, reused for every chunk (no 256 KiB garbage per chunk).
            val needed = runCatching { fastFrameSize(id, length) }.getOrElse { return false }
            val frame = frameBuffers.get()!!.let { if (it.size >= needed) it else ByteArray(maxOf(needed, FastFrame.CHUNK_SIZE + 1024)).also(frameBuffers::set) }
            val frameLength = runCatching { sealFastFrameInto(frame, kind, id, sequence, plaintext, context.key, context.local, 0, length) }.getOrElse { return false }
            urgentSenders.incrementAndGet()
            try {
                lastChunkAtMillis = SystemClock.elapsedRealtime()
                return synchronized(writeLock) {
                    val result = runCatching {
                        output.write(frame, 0, frameLength)
                        output.flush()
                    }
                    result.exceptionOrNull()?.let { BridgeyLogging.w(LogCategory.CONNECTION, "TRANSPORT send failed kind=binary", it) }
                    result.isSuccess
                }
            } finally {
                urgentSenders.decrementAndGet()
            }
        }

        private fun write(message: Message): Boolean = synchronized(writeLock) {
            if (closed) return@synchronized false
            if (mayLeave?.invoke(message.kind) == false) return@synchronized false
            // The phone never pushes its own clipboard, notifications, texts or settings to an agent, and files only
            // when the person sent them.
            if (agent && !dev.bridgey.android.agents.phoneMaySendToAgent(message.kind) &&
                !dev.bridgey.android.agents.personsFileToAgent(message.kind, message.transferId, personsFiles)
            ) {
                BridgeyLogging.w(LogCategory.CONNECTION, "AGENT send refused kind=${message.kind.take(32)}")
                return false
            }
            val key = envelopeKey
            // pairing.cancel is tagged too once there is a key, so a forged cancel cannot end an authenticated session.
            val framed = if (key != null && (!SessionSecurity.allowedBeforeAuthentication(message.kind) || message.kind == "pairing.cancel")) {
                message.copy(tag = SessionSecurity.tag(key, tagSender, message))
            } else {
                message
            }
            val result = runCatching {
                output.write(framed.encode().toByteArray(Charsets.UTF_8))
                output.write('\n'.code)
                output.flush()
            }
            result.exceptionOrNull()?.let {
                BridgeyLogging.w(LogCategory.CONNECTION, "TRANSPORT send failed kind=${message.kind}", it)
            }
            result.isSuccess
        }

        fun close() {
            val outbox = synchronized(agentReplyLock) {
                closed = true
                if (agentReplyQueue.isInitialized()) agentReplyQueue.value else null
            }
            outbox?.close()
            runCatching { socket.close() }
        }

        val quickSequence = QuickRequestSequence()

        fun acceptMessageId(id: String): Boolean = seenMessageIds.accept(id)
    }
}

/** "45% · 812 MB of 2.3 GB · 12 MB/s · 2 min left", in the phone's language and number format (FolderText's pieces). */
private class TransferProgress(private val context: Context, private val totalBytes: Long, startBytes: Long = 0L) {
    private var lastUpdateAt = SystemClock.elapsedRealtime()
    private var lastBytes = startBytes
    private var smoothedBytesPerSecond = 0.0

    /** A resumed transfer goes on from [bytes]: they do not count towards the speed. */
    fun startAt(bytes: Long) {
        lastUpdateAt = SystemClock.elapsedRealtime()
        lastBytes = bytes
    }

    fun status(transferred: Long, force: Boolean = false): String? {
        val now = SystemClock.elapsedRealtime()
        val elapsedMs = now - lastUpdateAt
        if (!force && elapsedMs < 250 && transferred < totalBytes) return null
        if (elapsedMs > 0) {
            val sample = (transferred - lastBytes).coerceAtLeast(0) * 1000.0 / elapsedMs
            smoothedBytesPerSecond = smoothedRate(smoothedBytesPerSecond, sample, elapsedMs / 1000.0)
        }
        lastUpdateAt = now
        lastBytes = transferred
        val percent = if (totalBytes == 0L) 100 else ((transferred * 100) / totalBytes).coerceIn(0, 100)
        val remaining = (totalBytes - transferred).coerceAtLeast(0)
        val eta = if (smoothedBytesPerSecond >= 1 && remaining > 0) {
            context.getString(R.string.folder_time_left, FolderText.duration(context, (remaining / smoothedBytesPerSecond).toLong()))
        } else {
            context.getString(R.string.file_status_estimating)
        }
        val bytes = context.getString(R.string.folder_bytes_progress, FolderText.size(context, transferred), FolderText.size(context, totalBytes))
        val speed = context.getString(R.string.folder_speed, FolderText.size(context, smoothedBytesPerSecond.toLong()))
        // The percentage leads and stays "45%": updateFileTransfer reads it back for the bar.
        return "$percent% · $bytes · $speed · $eta"
    }
}

/** Where an incoming single file is (files_resume_draft1): re-reading a kept partial, waiting for files.resume.ack, or taking chunks. */
private sealed class IncomingPhase {
    /** Re-reading a kept partial whose record says [length] verified bytes with SHA-256 [prefix]. */
    class Checking(val length: Long, val prefix: ByteArray) : IncomingPhase()
    /** files.resume sent for [offset]; chunks wait for files.resume.ack. */
    class Proposed(val offset: Long) : IncomingPhase()
    object Receiving : IncomingPhase()
}

/** What an interrupted incoming file leaves: its partial unchanged, a verified prefix to record, or nothing to keep. */
private sealed class Kept {
    object Unchanged : Kept()
    class Verified(val length: Long, val prefix: ByteArray) : Kept()
    object Nothing : Kept()
}

/**
 * One single file arriving in Download/Bridgey: a pending MediaStore entry, opened read-write ("rw", never "w", which
 * may truncate), hashed as it comes. A resumable file (files_resume_draft1) is kept on an interruption with a private
 * record ([record]) and reopened by [reopen] for the next attempt.
 */
@android.annotation.TargetApi(Build.VERSION_CODES.Q)
private class IncomingFileTransfer private constructor(
    private val context: Context,
    val transferId: String,
    val displayName: String,
    val mimeType: String,
    val expectedSize: Long,
    private val expectedHash: String,
    val uri: Uri,
    /** The name the pending entry has (a kept one may have been offered under another name since). */
    private val rowName: String,
    private val descriptor: android.os.ParcelFileDescriptor?,
    private val stream: OutputStream,
    /** Kept on an interruption, with a private record (files_resume_draft1). */
    val resumable: Boolean,
    /** The device it comes from (authenticated), for the record. */
    val deviceId: String,
    phase: IncomingPhase,
) {
    val progress = TransferProgress(context, expectedSize)
    private val resolver = context.contentResolver
    private val channel: java.nio.channels.FileChannel? = (stream as? java.io.FileOutputStream)?.channel
    private var hash = RunningHash(keepAll = false)
    var receivedSize = 0L
        private set
    private var nextSequence = 0L
    /** [receivedSize] when the record was last written. */
    private var recordedAt = 0L
    @Volatile var phase: IncomingPhase = phase
        private set
    /** Saved, cancelled or kept: nothing more is written. */
    @Volatile var ended = false
        private set

    /** The offset files.resume proposed, while files.resume.ack is awaited. */
    val proposed: Long? get() = (phase as? IncomingPhase.Proposed)?.offset

    /** The verified bytes of a kept partial being checked (0 for a new file): room it needs no more. */
    val keptLength: Long get() = (phase as? IncomingPhase.Checking)?.length ?: 0L

    /** This file's record with [verified] bytes and their SHA-256. */
    fun record(verified: Pair<Long, ByteArray>): ResumeRecord = ResumeRecord(
        peer = deviceId, size = expectedSize, sha256 = expectedHash, length = verified.first,
        prefix = java.util.Base64.getEncoder().encodeToString(verified.second), dir = FileResume.RECEIVE_DIR, part = uri.toString(),
        name = displayName, updated = 0, transfer = transferId,
    )

    /** What a new resumable file records at once: nothing verified, so a crash leaves nothing the next start keeps. */
    fun startRecord(): ResumeRecord = record(hash.checkpoint(expectedSize))

    /**
     * [maximumChunk] is 24 KiB for JSON chunks and 1 MiB for binary ones (draft files_fast_draft1). A resumable file
     * returns a checkpoint to record every 64 MiB, once its bytes are synced to storage.
     */
    @Synchronized fun append(bytes: ByteArray, sequence: Long, maximumChunk: Int = 24 * 1024): Pair<Long, ByteArray>? {
        check(!ended && phase === IncomingPhase.Receiving)
        check(sequence == nextSequence)
        check(bytes.size <= maximumChunk)
        check(receivedSize + bytes.size <= expectedSize)
        stream.write(bytes)
        hash.update(bytes)
        receivedSize += bytes.size
        nextSequence++
        if (resumable && receivedSize - recordedAt >= FileResume.CHECKPOINT_EVERY && sync()) {
            recordedAt = receivedSize
            return hash.checkpoint(expectedSize)
        }
        return null
    }

    private fun sync(): Boolean = runCatching { stream.flush(); descriptor?.fileDescriptor?.sync() ?: error("no descriptor") }.isSuccess

    @Synchronized fun finish(completionHash: String): Uri? {
        ended = true
        runCatching { stream.flush(); descriptor?.fileDescriptor?.sync() }
        runCatching { stream.close() }
        runCatching { descriptor?.close() }
        val actual = java.util.Base64.getEncoder().encodeToString(hash.finish())
        if (phase !== IncomingPhase.Receiving || receivedSize != expectedSize || completionHash != expectedHash || actual != expectedHash) {
            resolver.delete(uri, null, null)
            return null
        }
        resolver.update(uri, ContentValues().apply {
            put(MediaStore.Downloads.IS_PENDING, 0)
            if (displayName != rowName) put(MediaStore.Downloads.DISPLAY_NAME, displayName)
        }, null, null)
        return uri
    }

    @Synchronized fun cancel() {
        ended = true
        runCatching { stream.close() }
        runCatching { descriptor?.close() }
        resolver.delete(uri, null, null)
    }

    /** An interruption: the bytes are synced and the verified prefix comes back to record, or [Kept.Nothing]. */
    @Synchronized fun keep(): Kept {
        if (ended) return Kept.Nothing
        ended = true
        val kept = when (phase) {
            // The partial is as its record says: not touched yet, or cut back to the offset proposed.
            is IncomingPhase.Checking, is IncomingPhase.Proposed -> Kept.Unchanged
            IncomingPhase.Receiving -> {
                val (length, prefix) = hash.checkpoint(expectedSize)
                if (length > 0 && sync()) Kept.Verified(length, prefix) else Kept.Nothing
            }
        }
        runCatching { stream.close() }
        runCatching { descriptor?.close() }
        return kept
    }

    /**
     * Reads the recorded prefix of a kept partial again (off the session's thread), through its own read-only
     * descriptor: the running hash and the SHA-256, or null when it could not be read or is shorter. [keepGoing] runs
     * between pieces and may throw to stop.
     */
    fun reread(keepGoing: () -> Unit): Pair<MessageDigest, ByteArray>? {
        val checking = phase as? IncomingPhase.Checking ?: return null
        return runCatching {
            resolver.openInputStream(uri)!!.use { RunningHash.prefixOf(it, checking.length, keepGoing) }
        }.getOrNull()
    }

    /**
     * The re-read [result] matches the record: cut the partial to the verified length and go on from there
     * ([IncomingPhase.Proposed]). False when it does not match or the partial could not be cut.
     */
    @Synchronized fun propose(result: Pair<MessageDigest, ByteArray>?): Boolean {
        val checking = phase as? IncomingPhase.Checking ?: return false
        if (ended || result == null || !MessageDigest.isEqual(result.second, checking.prefix)) return false
        val channel = channel ?: return false
        if (runCatching { channel.truncate(checking.length); channel.position(checking.length) }.isFailure) return false
        hash = RunningHash.resumed(result.first, checking.length, result.second)
        receivedSize = checking.length
        recordedAt = checking.length
        progress.startAt(checking.length)
        phase = IncomingPhase.Proposed(checking.length)
        return true
    }

    /** files.resume.ack agreed: chunks from the proposed offset. */
    @Synchronized fun agreed() {
        if (phase is IncomingPhase.Proposed) phase = IncomingPhase.Receiving
    }

    /** From byte zero: the partial is emptied. False when it could not be. */
    @Synchronized fun restart(): Boolean {
        if (ended) return false
        val channel = channel ?: return false
        if (runCatching { channel.truncate(0); channel.position(0) }.isFailure) return false
        hash = RunningHash(keepAll = false)
        receivedSize = 0
        recordedAt = 0
        nextSequence = 0
        progress.startAt(0)
        phase = IncomingPhase.Receiving
        return true
    }

    companion object {
        /** A new pending entry in Download/Bridgey (or [subfolder] under it), opened "rw" so a resumable one can be kept. */
        fun create(
            context: Context, transferId: String, offeredName: String, mimeType: String, expectedSize: Long, expectedHash: String,
            subfolder: String?, resumable: Boolean, deviceId: String,
        ): IncomingFileTransfer {
            val resolver = context.contentResolver
            val displayName = sanitize(offeredName)
            val values = ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, displayName)
                put(MediaStore.Downloads.MIME_TYPE, mimeType.take(255))
                put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/Bridgey" + subfolder?.let { "/$it" }.orEmpty())
                put(MediaStore.Downloads.IS_PENDING, 1)
            }
            val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: error("Could not allocate download")
            // "rw" can be reopened later without truncating; a provider without it gets "w" and nothing is kept there.
            val descriptor = runCatching { resolver.openFileDescriptor(uri, "rw") }.getOrNull()
            val stream: OutputStream = descriptor?.let { java.io.FileOutputStream(it.fileDescriptor) }
                ?: resolver.openOutputStream(uri, "w")
                ?: run {
                    resolver.delete(uri, null, null)
                    error("Could not open download")
                }
            return IncomingFileTransfer(context, transferId, displayName, mimeType, expectedSize, expectedHash, uri, displayName, descriptor, stream,
                resumable && descriptor != null, deviceId, IncomingPhase.Receiving)
        }

        /**
         * A kept partial reopened "rw" (never "w") for a new attempt ([transferId]) of the file now offered as
         * [offeredName], re-read before anything is offered. Null when it cannot be reopened.
         */
        fun reopen(context: Context, transferId: String, record: ResumeRecord, offeredName: String, mimeType: String): IncomingFileTransfer? {
            val uri = Uri.parse(record.part)
            val prefix = FileResume.hash32(record.prefix) ?: return null
            val descriptor = runCatching { context.contentResolver.openFileDescriptor(uri, "rw") }.getOrNull() ?: return null
            return IncomingFileTransfer(context, transferId, sanitize(offeredName), mimeType, record.size, record.sha256, uri, record.name,
                descriptor, java.io.FileOutputStream(descriptor.fileDescriptor), resumable = true, deviceId = record.peer,
                IncomingPhase.Checking(record.length, prefix))
        }

        fun sanitize(name: String): String {
            val leaf = name.substringAfterLast('/').substringAfterLast('\\')
                .replace(Regex("[\\u0000-\\u001f:]"), "_")
                .take(255)
            return leaf.ifBlank { "file" }
        }
    }
}

internal data class Message(
    val kind: String,
    val sessionId: String,
    val deviceId: String? = null,
    val deviceName: String? = null,
    val publicKey: String? = null,
    val identityKey: String? = null,
    val proof: String? = null,
    val signature: String? = null,
    val messageId: String? = null,
    val nonce: String? = null,
    val ciphertext: String? = null,
    val transferId: String? = null,
    val sequence: Long? = null,
    /** On a reconnect offer: the trusted device it is meant for. Any other device declines quietly. */
    val targetDeviceId: String? = null,
    /** Protocol 2 first pairing: SHA-256 commitment to the offer's ephemeral key, revealed in pairing.reveal. */
    val commitment: String? = null,
    /** In pairing.offer and pairing.answer: the highest protocol version the sender speaks (absent means 1). */
    val protocolVersion: Long? = null,
    /** Protocol 2: HMAC over the envelope, see [SessionSecurity.tag]. */
    val tag: String? = null,
    /** In pairing.cancel: why, one of [PairingCancelReason] (absent from older peers). */
    val reason: String? = null,
    /** Only in the pairing frames of an invite `v: 2`: the sender's kind of device, signed in pairing.confirm. */
    val platform: String? = null,
) {
    fun encode(): String = JSONObject().apply {
        put("kind", kind)
        put("sessionId", sessionId)
        deviceId?.let { put("deviceId", it) }
        deviceName?.let { put("deviceName", it) }
        publicKey?.let { put("publicKey", it) }
        identityKey?.let { put("identityKey", it) }
        proof?.let { put("proof", it) }
        signature?.let { put("signature", it) }
        messageId?.let { put("messageId", it) }
        nonce?.let { put("nonce", it) }
        ciphertext?.let { put("ciphertext", it) }
        transferId?.let { put("transferId", it) }
        sequence?.let { put("sequence", it) }
        targetDeviceId?.let { put("targetDeviceId", it) }
        commitment?.let { put("commitment", it) }
        protocolVersion?.let { put("protocolVersion", it) }
        tag?.let { put("tag", it) }
        reason?.let { put("reason", it) }
        platform?.let { put("platform", it) }
    }.toString()

    companion object {
        /** Strict: see [decodeProtocolMessage] and docs/protocol-contract.md. */
        fun decode(value: String): Message = decodeProtocolMessage(value)
    }
}

internal object Crypto {
    data class PairingMaterial(val code: String, val key: ByteArray)
    data class EncryptedPayload(val nonce: String, val ciphertext: String)

    fun generateKeyPair(): KeyPair = KeyPairGenerator.getInstance("EC").apply {
        initialize(ECGenParameterSpec("secp256r1"))
    }.generateKeyPair()

    fun encodePublicKey(pair: KeyPair): String {
        val public = pair.public as java.security.interfaces.ECPublicKey
        val raw = byteArrayOf(4) + fixed(public.w.affineX) + fixed(public.w.affineY)
        return java.util.Base64.getEncoder().encodeToString(raw)
    }

    /**
     * The session key and the six-digit code. [sasKeys] (initiator's then responder's ephemeral key) selects the
     * protocol 2 code from its own label (see [SessionSecurity.sasCode]); without it the code is protocol 1's.
     */
    fun pairingMaterial(pair: KeyPair, remoteBase64: String, sessionId: String, sasKeys: Pair<String, String>? = null): PairingMaterial {
        val agreement = KeyAgreement.getInstance("ECDH")
        agreement.init(pair.private)
        agreement.doPhase(decodePublicKey(java.util.Base64.getDecoder().decode(remoteBase64)), true)
        val sharedSecret = agreement.generateSecret()
        val salt = MessageDigest.getInstance("SHA-256").digest(sessionId.toByteArray())
        val extract = Mac.getInstance("HmacSHA256").apply { init(SecretKeySpec(salt, "HmacSHA256")) }
        val prk = extract.doFinal(sharedSecret)
        val expand = Mac.getInstance("HmacSHA256").apply { init(SecretKeySpec(prk, "HmacSHA256")) }
        val output = expand.doFinal("bridgey-pairing-v1".toByteArray() + byteArrayOf(1))
        if (sasKeys != null) return PairingMaterial(SessionSecurity.sasCode(prk, sasKeys.first, sasKeys.second), output)
        val number = ((output[0].toLong() and 0xff) shl 24) or
            ((output[1].toLong() and 0xff) shl 16) or
            ((output[2].toLong() and 0xff) shl 8) or (output[3].toLong() and 0xff)
        return PairingMaterial((number % 1_000_000).toString().padStart(6, '0'), output)
    }

    fun confirmationProof(key: ByteArray, sessionId: String, deviceId: String, identityKey: String): String {
        val data = "bridgey-confirm-v1\u0000$sessionId\u0000$deviceId\u0000$identityKey".toByteArray()
        val proof = Mac.getInstance("HmacSHA256").apply {
            init(SecretKeySpec(key, "HmacSHA256"))
        }.doFinal(data)
        return java.util.Base64.getEncoder().encodeToString(proof)
    }

    fun verifyConfirmationProof(
        key: ByteArray,
        sessionId: String,
        deviceId: String,
        identityKey: String,
        proof: String,
    ): Boolean = runCatching {
        MessageDigest.isEqual(
            java.util.Base64.getDecoder().decode(proof),
            java.util.Base64.getDecoder().decode(confirmationProof(key, sessionId, deviceId, identityKey)),
        )
    }.getOrDefault(false)

    fun encrypt(key: ByteArray, plaintext: ByteArray): EncryptedPayload {
        val nonce = ByteArray(12).also(SecureRandom()::nextBytes)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding").apply {
            init(Cipher.ENCRYPT_MODE, SecretKeySpec(key, "AES"), GCMParameterSpec(128, nonce))
        }
        return EncryptedPayload(
            java.util.Base64.getEncoder().encodeToString(nonce),
            java.util.Base64.getEncoder().encodeToString(cipher.doFinal(plaintext)),
        )
    }

    fun decrypt(key: ByteArray, nonce: String, ciphertext: String): ByteArray? = runCatching {
        Cipher.getInstance("AES/GCM/NoPadding").apply {
            init(
                Cipher.DECRYPT_MODE,
                SecretKeySpec(key, "AES"),
                GCMParameterSpec(128, java.util.Base64.getDecoder().decode(nonce)),
            )
        }.doFinal(java.util.Base64.getDecoder().decode(ciphertext))
    }.getOrNull()

    fun verifySignature(identityKey: String, data: ByteArray, signature: String): Boolean = runCatching {
        Signature.getInstance("SHA256withECDSA").apply {
            initVerify(decodePublicKey(java.util.Base64.getDecoder().decode(identityKey)))
            update(data)
        }.verify(java.util.Base64.getDecoder().decode(signature))
    }.getOrDefault(false)

    private fun decodePublicKey(raw: ByteArray): java.security.PublicKey {
        require(raw.size == 65 && raw[0] == 4.toByte())
        val parameters = AlgorithmParameters.getInstance("EC").apply {
            init(ECGenParameterSpec("secp256r1"))
        }.getParameterSpec(ECParameterSpec::class.java)
        val point = ECPoint(BigInteger(1, raw.copyOfRange(1, 33)), BigInteger(1, raw.copyOfRange(33, 65)))
        return KeyFactory.getInstance("EC").generatePublic(ECPublicKeySpec(point, parameters))
    }

    private fun fixed(value: BigInteger): ByteArray {
        val raw = value.toByteArray()
        return when {
            raw.size == 32 -> raw
            raw.size > 32 -> raw.copyOfRange(raw.size - 32, raw.size)
            else -> ByteArray(32 - raw.size) + raw
        }
    }
}

private class AndroidIdentity(context: Context) {
    private val alias = "bridgey.identity.p256.v1"
    private val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    init {
        if (!store.containsAlias(alias)) {
            KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, "AndroidKeyStore").apply {
                initialize(
                    KeyGenParameterSpec.Builder(
                        alias,
                        KeyProperties.PURPOSE_SIGN or KeyProperties.PURPOSE_VERIFY,
                    )
                        .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
                        .setDigests(KeyProperties.DIGEST_SHA256)
                        .build(),
                )
            }.generateKeyPair()
        }
    }

    fun publicKey(): String {
        val public = store.getCertificate(alias).publicKey as java.security.interfaces.ECPublicKey
        val raw = byteArrayOf(4) + fixed(public.w.affineX) + fixed(public.w.affineY)
        return Base64.encodeToString(raw, Base64.NO_WRAP)
    }

    fun sign(data: ByteArray): String {
        val privateKey = store.getKey(alias, null) as java.security.PrivateKey
        val signature = Signature.getInstance("SHA256withECDSA").apply {
            initSign(privateKey)
            update(data)
        }.sign()
        return Base64.encodeToString(signature, Base64.NO_WRAP)
    }

    private fun fixed(value: BigInteger): ByteArray {
        val raw = value.toByteArray()
        return when {
            raw.size == 32 -> raw
            raw.size > 32 -> raw.copyOfRange(raw.size - 32, raw.size)
            else -> ByteArray(32 - raw.size) + raw
        }
    }
}

/** What a pairing with a code writes with the key: a guest (null: permanent), restricted by its invite, or one's own device. */
private class CodePairing(val guest: GuestRecord?, val invited: Boolean = false, val own: Boolean = false)

/** ACCOUNT_ONLY: known from the account list alone. Its session goes on for account.*, and no record is made. */
private enum class TrustWrite { SAVED, ACCOUNT_ONLY, REFUSED }

private class AndroidTrustRegistry(context: Context) {
    private val preferences = context.getSharedPreferences("bridgey.trust", Context.MODE_PRIVATE)

    /** Guests deleted at this start: their time ran out while Bridgey was off, or the clock moved back. */
    val endedAtStart: List<String> = dropEndedGuests(System.currentTimeMillis())
    val guestClock = GuestClock(System::currentTimeMillis, SystemClock::elapsedRealtime, seenAt = guestIds().maxOfOrNull { guest(it)?.seenAt ?: 0L } ?: 0L)
    private val mutableIds = MutableStateFlow(loadIds())
    val trustedDeviceIds: StateFlow<Set<String>> = mutableIds.asStateFlow()
    private val mutableDevices = MutableStateFlow(loadDevices())
    val trustedDevices: StateFlow<List<TrustedDevice>> = mutableDevices.asStateFlow()

    /** Held for each check with its write, never while the flows change (their collectors may run inline). */
    private val lock = Any()

    /**
     * Saves the device only when [allowed] agrees, given the key its record has now (null: no record, or a guest whose time
     * is up). The check and the write are one step, so a record that [remove] deleted is not written back. A key that only
     * the account list names counts for a session without a code, and is never saved.
     *
     * [platform] when known at pairing: the agent platform for a device paired by invite (never the invite's own `p`);
     * a later save without it keeps the stored one. [pairing]: what a pairing with a code writes with the key, in the same
     * write, so a crash never leaves a guest or a restricted device with more than it was given. Null, without a code,
     * leaves all of that as it is stored.
     */
    fun saveIf(
        deviceId: String, name: String, identityKey: String, platform: String?, pairing: CodePairing?, allowed: (savedKey: String?) -> Boolean,
    ): TrustWrite {
        synchronized(lock) {
            if (pairing == null) accountPin(deviceId)?.let { return if (allowed(it)) TrustWrite.ACCOUNT_ONLY else TrustWrite.REFUSED }
            if (!allowed(savedKey(deviceId))) return TrustWrite.REFUSED
            preferences.edit().apply {
                if (pairing != null) {
                    putGuest(deviceId, pairing.guest)
                    // People compared a code for it here, so it stays paired when it leaves the list.
                    remove("peer.$deviceId.fromList")
                    if (pairing.invited) putString("peer.$deviceId.pairedBy", "invite").putBoolean("peer.$deviceId.inviteRestricted", true)
                    if (pairing.own) {
                        // One's own device, whatever way it was first paired: nothing of an earlier restriction is left.
                        if (pairedOverTailnet(deviceId)) putString("peer.$deviceId.platform", "device")
                        remove("peer.$deviceId.tailnet").remove("peer.$deviceId.inviteRestricted")
                    }
                }
                putString("peer.$deviceId.name", name)
                putString("peer.$deviceId.identityKey", identityKey)
                platform?.let { putString("peer.$deviceId.platform", it) }
            }.apply()
        }
        refresh()
        return TrustWrite.SAVED
    }

    private fun refresh() {
        mutableIds.update { loadIds() }
        mutableDevices.update { loadDevices() }
    }

    // Accounts (account/AccountTrustPlan.kt). `account`: on the list. `fromList`: the list made the record.

    @Volatile private var accountPins: Map<String, dev.bridgey.android.account.AccountWaiting> = emptyMap()

    /** Devices to take account.* from and nothing else. In memory: the core names them again at every start. */
    fun setAccountPins(pins: List<dev.bridgey.android.account.AccountWaiting>) {
        synchronized(lock) { accountPins = pins.associateBy { it.pin.deviceId } }
    }

    /** The key of a device that is not paired here and may only talk about the list (WaitingWhy). */
    fun accountPin(deviceId: String): String? = accountPins[deviceId]?.takeIf { recordKey(deviceId) == null }?.pin?.key

    /** What this phone connects to by itself: paired devices, and one it has to reach about a new list. Never a removed one. */
    fun dialled(): Set<String> = trustedDeviceIds.value +
        accountPins.values.filter { it.why == dev.bridgey.android.account.WaitingWhy.AGAIN }.map { it.pin.deviceId }.filter { accountPin(it) != null }

    /** The key in the pairing record itself, whatever became of it. */
    fun recordKey(deviceId: String): String? = preferences.getString("peer.$deviceId.identityKey", null)

    /** The key of a device paired here. A guest past its end time is a stranger, also before the ticker deletes it. */
    fun savedKey(deviceId: String): String? =
        recordKey(deviceId).takeIf { guestPhase(deviceId).let { it == null || it == GuestPhase.OPEN } }

    fun accountRecords(): List<dev.bridgey.android.account.AccountRecord> = loadIds().map { id ->
        dev.bridgey.android.account.AccountRecord(
            id, recordKey(id).orEmpty(), guest = preferences.getBoolean("peer.$id.guest", false),
            marked = preferences.getBoolean("peer.$id.account", false), fromList = preferences.getBoolean("peer.$id.fromList", false),
        )
    }

    fun saveFromList(member: dev.bridgey.android.account.AccountMember) {
        synchronized(lock) {
            // Paired here since the list was read: a key people confirmed is never replaced by the list's.
            if (recordKey(member.deviceId) != null) return
            preferences.edit().putBoolean("peer.${member.deviceId}.account", true).putBoolean("peer.${member.deviceId}.fromList", true)
                .putString("peer.${member.deviceId}.name", member.name)
                .putString("peer.${member.deviceId}.platform", member.platform)
                .putString("peer.${member.deviceId}.identityKey", member.key)
                .apply()
        }
        refresh()
    }

    fun markAccount(deviceId: String, on: Boolean) {
        preferences.edit().apply { if (on) putBoolean("peer.$deviceId.account", true) else remove("peer.$deviceId.account") }.apply()
    }

    /** Paired over the tailnet: restricted (an agent, every grant off) until the person trusts it as their device. */
    fun markTailnet(deviceId: String) {
        preferences.edit().putBoolean("peer.$deviceId.tailnet", true).apply()
    }

    /** Paired by an invite `v: 2` ([CodePairing.invited]): everything stays off until [liftInvite]. */
    fun restrictedInvite(deviceId: String): Boolean = preferences.getBoolean("peer.$deviceId.inviteRestricted", false)

    fun liftInvite(deviceId: String) {
        preferences.edit().remove("peer.$deviceId.inviteRestricted").apply()
        mutableDevices.value = loadDevices()
    }

    fun mayForward(deviceId: String): Boolean = preferences.getBoolean("peer.$deviceId.mayForward", false)

    fun setMayForward(deviceId: String, on: Boolean) {
        preferences.edit().putBoolean("peer.$deviceId.mayForward", on).apply()
    }

    fun pairedOverTailnet(deviceId: String): Boolean = preferences.getBoolean("peer.$deviceId.tailnet", false)

    /** Trust as my device: no longer an agent here; the next session is an ordinary paired device. */
    fun promote(deviceId: String) {
        preferences.edit().putString("peer.$deviceId.platform", "device").remove("peer.$deviceId.tailnet").apply()
        mutableDevices.update { loadDevices() }
    }

    fun remove(deviceId: String) {
        synchronized(lock) {
            preferences.edit()
                .remove("peer.$deviceId.tailnet")
                .remove("peer.$deviceId.pairedBy")
                .remove("peer.$deviceId.inviteRestricted")
                .remove("peer.$deviceId.mayForward")
                .remove("peer.$deviceId.name")
                .remove("peer.$deviceId.identityKey")
                .remove("peer.$deviceId.protocol")
                .remove("peer.$deviceId.platform")
                .remove("peer.$deviceId.lanFirst")
                .remove("peer.$deviceId.account")
                .remove("peer.$deviceId.fromList")
                .putGuest(deviceId, null)
                // On disk before this returns: a crash right after End now or Forget must not bring the device back.
                .commit()
        }
        refresh()
    }

    fun clear() {
        synchronized(lock) {
            accountPins = emptyMap()
            preferences.edit().clear().apply()
        }
        refresh()
    }

    /** The pinned key ([savedKey]). A computer that may check this phone is pinned too, and its session carries account.* only. */
    fun identityKey(deviceId: String): String? = accountPin(deviceId) ?: savedKey(deviceId)

    /** The guest record of [deviceId], or null for a permanent device (a record without `guest`). */
    fun guest(deviceId: String): GuestRecord? {
        if (!preferences.getBoolean("peer.$deviceId.guest", false)) return null
        fun time(key: String): Long? = preferences.getLong("peer.$deviceId.$key", 0L).takeIf { it > 0 }
        // Without an end time the record is damaged: over since 1970.
        return GuestRecord(time("expiresAt") ?: 0L, time("ownEndsAt"), time("peerEndsAt"), time("guestSeenAt") ?: 0L)
    }

    fun guestPhase(deviceId: String): GuestPhase? = guest(deviceId)?.let { GuestRules.phase(guestClock.now(), it.expiresAt) }

    fun guestIds(): List<String> = loadIds().filter { preferences.getBoolean("peer.$it.guest", false) }

    fun setGuest(deviceId: String, guest: GuestRecord) {
        synchronized(lock) {
            if (recordKey(deviceId) == null) return
            preferences.edit().putGuest(deviceId, guest).apply()
        }
        mutableDevices.update { loadDevices() }
    }

    /** The time this phone has seen, once a minute, so a clock moved back while Bridgey is off ends a guest. */
    fun guestsSeen(now: Long) {
        synchronized(lock) {
            val stale = guestIds().filter { now - (guest(it)?.seenAt ?: 0L) >= 60_000L }
            if (stale.isEmpty()) return
            preferences.edit().apply { stale.forEach { putLong("peer.$it.guestSeenAt", now) } }.apply()
        }
    }

    private fun android.content.SharedPreferences.Editor.putGuest(deviceId: String, guest: GuestRecord?): android.content.SharedPreferences.Editor {
        fun put(key: String, value: Long?) = if (value == null) remove("peer.$deviceId.$key") else putLong("peer.$deviceId.$key", value)
        if (guest == null) remove("peer.$deviceId.guest") else putBoolean("peer.$deviceId.guest", true)
        put("expiresAt", guest?.expiresAt)
        put("ownEndsAt", guest?.ownEndsAt)
        put("peerEndsAt", guest?.peerEndsAt)
        put("guestSeenAt", guest?.seenAt)
        return this
    }

    private fun dropEndedGuests(wall: Long): List<String> {
        val ended = guestIds().filter { id -> guest(id)!!.let { GuestRules.overAtStart(wall, it.expiresAt, it.seenAt) } }
        if (ended.isEmpty()) return ended
        val prefixes = ended.map { "peer.$it." }
        preferences.edit().apply { preferences.all.keys.filter { key -> prefixes.any(key::startsWith) }.forEach { remove(it) } }.commit()
        return ended
    }

    /** `cli` for an agent device; null for Macs and phones paired on the local network. */
    fun platform(deviceId: String): String? = preferences.getString("peer.$deviceId.platform", null)

    /** The protocol version this device last authenticated with; later sessions may not go below it. */
    fun pinnedProtocol(deviceId: String): Long = preferences.getLong("peer.$deviceId.protocol", 1L)

    fun pinProtocol(deviceId: String, version: Long) {
        synchronized(lock) {
            if (recordKey(deviceId) != null && version > pinnedProtocol(deviceId)) preferences.edit().putLong("peer.$deviceId.protocol", version).apply()
        }
    }

    /** The device advertised lan_first_draft2 in the last features.update this phone had from it (LanFirst.kt). */
    fun lanFirstRemembered(deviceId: String): Boolean = preferences.getBoolean("peer.$deviceId.lanFirst", false)

    /** Every features.update: a build that dropped the key (an older one) is forgotten at once. */
    fun rememberLanFirst(deviceId: String, advertised: Boolean) {
        if (advertised == lanFirstRemembered(deviceId)) return
        preferences.edit().apply { if (advertised) putBoolean("peer.$deviceId.lanFirst", true) else remove("peer.$deviceId.lanFirst") }.apply()
    }

    private fun loadIds(): Set<String> = preferences.all.keys
        .asSequence()
        .filter { it.startsWith("peer.") && it.endsWith(".identityKey") }
        .map { it.removePrefix("peer.").removeSuffix(".identityKey") }
        .toSet()

    private fun loadDevices(): List<TrustedDevice> = loadIds().map { id ->
        TrustedDevice(
            id, preferences.getString("peer.$id.name", null) ?: "Unknown device", preferences.getString("peer.$id.platform", null),
            byInvite = preferences.getString("peer.$id.pairedBy", null) == "invite", restricted = restrictedInvite(id),
            guestEndsAt = guest(id)?.expiresAt,
        )
    }.sortedBy { it.name.lowercase() }
}

/**
 * The encrypted files.offer payload; a camera photo adds `cameraRequestId` (draft camera_draft1), and a file the
 * receiver may resume adds `resumable` (draft files_resume_draft1).
 */
internal fun fileOfferPayload(
    transferId: String, name: String, mimeType: String, size: Long, sha256: String, cameraRequestId: String? = null, resumable: Boolean = false,
): JSONObject =
    JSONObject()
        .put("transferId", transferId)
        .put("name", name)
        .put("mimeType", mimeType)
        .put("size", size)
        .put("sha256", sha256)
        .apply { cameraRequestId?.let { put("cameraRequestId", it) } }
        .apply { if (resumable) put("resumable", true) }

/** A single file this phone offered resumable (files_resume_draft1): its hashes, the answer, and the wait's end. */
private class OutgoingResume(val size: Long, val sha256: ByteArray, val blocks: BlockHashes, waitMillis: Long) {
    /** Monotonic ms ([nowMonotonicMillis]); every files.resume.wait moves it. */
    @Volatile var waitUntil: Long = nowMonotonicMillis() + waitMillis
    /** The files.resume answer: the offset to send from and, for 0, why. Null until a files.resume came. */
    @Volatile var answer: Pair<Long, String?>? = null
}

/** A single file a disconnect interrupted, to send again when its device reconnects within the 24 hours. */
private class InterruptedFile(val deviceId: String, val atMillis: Long)

/** Monotonic milliseconds that also move under Robolectric's paused clock (System.nanoTime, not SystemClock). */
private fun nowMonotonicMillis(): Long = System.nanoTime() / 1_000_000

/** A clip send waiting for [deviceId]'s answer. */
private class PendingClipSend(val deviceId: String, val callback: (ClipboardSendResult) -> Unit)

private object ShareReceiveKinds {
    const val TEXT = "clipboard.share"
}
