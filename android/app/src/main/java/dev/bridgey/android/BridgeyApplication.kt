package dev.bridgey.android

import android.Manifest
import android.app.Activity
import android.app.Application
import android.content.BroadcastReceiver
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.os.BatteryManager
import android.os.Bundle
import android.os.UserManager
import android.provider.Settings
import dev.bridgey.android.activity.ActivityLog
import dev.bridgey.android.activity.ActivityRecorder
import dev.bridgey.android.remote.RemoteInputController
import dev.bridgey.android.remote.RemoteInputPreferences
import dev.bridgey.android.remote.RemoteInputTransport
import dev.bridgey.android.remote.remoteShortcutTargets
import dev.bridgey.android.ui.UiPreferences
import dev.bridgey.core.discovery.LocalDiscoveryIdentity
import dev.bridgey.core.discovery.NsdDiscoveryService
import java.io.File
import java.util.UUID
import java.util.concurrent.Executors
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.debounce
import kotlinx.coroutines.launch

class BridgeyApplication : Application() {
    var isPrimaryUser: Boolean = true
        private set
    lateinit var pairing: PairingCoordinator
        private set
    lateinit var discovery: NsdDiscoveryService
        private set
    lateinit var settings: BridgeySettings
        private set
    lateinit var updater: AppUpdater
        private set

    /** Update all (draft updates_draft1): this phone's status to the Macs, their requests, and runs from here. */
    lateinit var updateAll: dev.bridgey.android.updates.UpdateAllCoordinator
        private set

    /** What the person is doing on this phone (a call, screen sharing, transfers, setup), so automatic updates wait. */
    lateinit var busyMonitor: dev.bridgey.android.updates.BusyMonitor
        private set

    /** The setup screens are open (set by the setup route while Bridgey is in front). */
    val setupShowing = kotlinx.coroutines.flow.MutableStateFlow(false)

    /** The phone charges (from the battery broadcast while Bridgey is on). */
    private val charging = kotlinx.coroutines.flow.MutableStateFlow(false)
    lateinit var activityLog: ActivityLog
        private set
    lateinit var activity: ActivityRecorder
        private set
    lateinit var uiPreferences: UiPreferences
        private set

    /** Every app's notifications for 7 days, on this phone only. Off until turned on. */
    lateinit var notificationHistory: dev.bridgey.android.history.NotificationHistory
        private set
    lateinit var backgroundClipboardSource: ClipboardChangeSource
        private set

    /** Remote control of a Mac (draft remote_input_draft1). */
    lateinit var remoteInput: RemoteInputController
        private set
    lateinit var remotePreferences: RemoteInputPreferences
        private set

    /** Share screen with other devices (draft screen_draft1): consent, the stream and its state. */
    lateinit var screenShare: dev.bridgey.android.screen.ScreenShareHub

    /** The Mac controls the phone (phone_control_draft1): grants, the accessibility service and control sessions. */
    lateinit var phoneControl: dev.bridgey.android.control.PhoneControlHub
        private set

    /** [phoneControl] in builds that have it, once it exists. */
    val phoneControlOrNull: dev.bridgey.android.control.PhoneControlHub?
        get() = if (BuildGates.phoneControl && ::phoneControl.isInitialized) phoneControl else null

    /** See Mac screens (draft screen_control_draft1): the viewer's stream, decoding and control. */
    lateinit var display: dev.bridgey.android.display.DisplayViewerHub
        private set

    /** Codes from messages: whether Android shows Bridgey the text of code SMS (companion link). */
    lateinit var codeAccess: dev.bridgey.android.codes.CodeAccessMonitor
        private set

    /** The code model on this phone (Read codes on this phone), and the reader that uses it. */
    private lateinit var codeModel: dev.bridgey.android.codes.CodeModelStore
    private lateinit var phoneCodes: dev.bridgey.android.codes.PhoneCodes
    val codeModelOrNull: dev.bridgey.android.codes.CodeModelStore? get() = if (::codeModel.isInitialized) codeModel else null
    val phoneCodesOrNull: dev.bridgey.android.codes.PhoneCodes? get() = if (::phoneCodes.isInitialized) phoneCodes else null
    var isBridgeyEnabled: Boolean = false
        private set

    /** Optional accounts and Continue with Tailscale (account/AccountController.kt). */
    private lateinit var account: dev.bridgey.android.account.AccountController
    internal lateinit var accountStore: dev.bridgey.android.account.KeystoreAccountStore
        private set
    val accountOrNull: dev.bridgey.android.account.AccountController? get() = if (::account.isInitialized) account else null
    private lateinit var networkWatcher: NetworkWatcher

    /** Connect anywhere's core, running while "Connect away from home" and Bridgey are both on. */
    lateinit var connect: dev.bridgey.android.connect.ConnectAnywhere
    private val applicationScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    // Automatic clipboard, phone to Mac: while any Bridgey activity is in the foreground we may read
    // the clipboard (Android 10+ forbids it in the background), so a foreground clip change is sent
    // automatically. The coordinator applies the skip rules, de-duplication and loop prevention.
    private var startedActivityCount = 0

    /** The share sheet, a computer's screen and the camera show no cards, so they do not count here. */
    private var startedMainActivities = 0
    private var clipListenerRegistered = false
    internal val clipboardContext = ClipboardContextActions()
    /** Send last screenshot or recording, on the connection notification. */
    internal val lastShots by lazy { LastShotSender(this, PairingShotLink(pairing), applicationScope) }
    private val clipboardFocusListeners = mutableMapOf<Activity, android.view.ViewTreeObserver.OnWindowFocusChangeListener>()
    private val localClipboardActionActivities = mutableSetOf<Activity>()
    private val clipboardChangeListener = ClipboardManager.OnPrimaryClipChangedListener { readAndAutoSendClipboard() }
    private var lastBatteryIntent: Intent? = null
    private var batteryReceiverRegistered = false
    private val batteryReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            intent ?: return
            lastBatteryIntent = intent
            publishBattery(intent)
            chargingFrom(intent)
        }
    }

    /** Focus sync: Android's Do Not Disturb changed. */
    private val interruptionFilterReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            if (intent?.action == android.app.NotificationManager.ACTION_INTERRUPTION_FILTER_CHANGED) pairing.interruptionFilterChanged()
        }
    }
    private var interruptionFilterReceiverRegistered = false

    override fun onCreate() {
        super.onCreate()
        dev.bridgey.android.connect.ConnectTiming.mark("app.create")
        isPrimaryUser = getSystemService(UserManager::class.java).isSystemUser
        if (!isPrimaryUser) return
        val preferences = getSharedPreferences("bridgey", MODE_PRIVATE)
        // Before the device ID is written: an install that ran before keeps its feature defaults.
        val defaultsGeneration = dev.bridgey.android.setup.DefaultsGeneration.settle(this, priorInstall = preferences.contains("device_id"))
        val deviceId = preferences.getString("device_id", null) ?: UUID.randomUUID().toString().also {
            preferences.edit().putString("device_id", it).apply()
        }
        val systemDeviceName = Settings.Global.getString(contentResolver, "device_name") ?: "Android device"
        settings = BridgeySettings(this, systemDeviceName, defaultsGeneration)
        updater = AppUpdater(this, applicationScope)
        val deviceName = settings.state.value.deviceName
        pairing = PairingCoordinator(this, deviceId, deviceName, settings = settings)
        // Files 2.0: photos and videos, and recent documents over the granted places, for the attach sheet and the Mac.
        pairing.mediaLibrary = dev.bridgey.android.browse.MediaStoreLibrary(this)
        val documentIndex = dev.bridgey.android.browse.TreeDocumentIndex.create(this, pairing.placesStore)
        pairing.documentIndex = documentIndex
        applicationScope.launch {
            kotlinx.coroutines.flow.combine(pairing.placesStore.places, pairing.placesStore.defaultTree) { places, tree -> places to tree }
                .drop(1)
                .collect { documentIndex.placesChanged() }
        }
        discovery = NsdDiscoveryService(this, LocalDiscoveryIdentity(deviceId, deviceName))
        uiPreferences = UiPreferences(this)
        activityLog = ActivityLog(File(noBackupFilesDir, ActivityLog.FILE_NAME), Executors.newSingleThreadExecutor())
        activity = ActivityRecorder(activityLog, pairing, applicationScope) { uiPreferences.showPreviews.value }.also { it.start() }
        applicationScope.launch { uiPreferences.showPreviews.collect { on -> if (!on) activityLog.forgetDetails() } }
        startSettingsSync()
        backgroundClipboardSource = LogcatClipboardSource(
            this,
            packageName,
            hasLogPermission = { checkSelfPermission(Manifest.permission.READ_LOGS) == PackageManager.PERMISSION_GRANTED },
            onClipboardChangeDenied = ::launchBackgroundClipboardCapture,
        )
        // Reconnects: NSD sightings, network, Doze and screen events go to the coordinator, which
        // keeps dialling every trusted device that is not connected at its known addresses.
        networkWatcher = NetworkWatcher(
            this,
            onRecoveryEvent = { reason ->
                pairing.linkEvent(reason)
                // On a network again: a new device may be asking to join (account/AccountController.kt).
                if (reason in setOf("network_available", "local_network_available", "link_change")) accountOrNull?.awake()
            },
            onObservation = pairing::observe,
            // Update all devices automatically checks on waking up and on a network change, and looks again when the screen goes off.
            onUpdateEvent = { event -> if (::updateAll.isInitialized) updateAll.deviceEvent(event) },
        )
        pairing.restartDiscovery = discovery::restart
        connect = dev.bridgey.android.connect.ConnectAnywhere(
            dev.bridgey.android.connect.ConnectNodeKey(),
            BuildConfig.VERSION_NAME,
            stateFile = File(noBackupFilesDir, "connect-core-state.json"),
            metered = { getSystemService(android.net.ConnectivityManager::class.java).isActiveNetworkMetered },
        )
        pairing.attachConnect(connect)
        // See battery turned on for an agent: it hears the battery now, not at the next change.
        pairing.agentGrantsChanged = { lastBatteryIntent?.let(::publishBattery) }
        applicationScope.launch {
            settings.state.map { it.connectAway }.distinctUntilChanged().collect { updateConnect() }
        }
        if (BuildConfig.DEBUG) registerConnectDebugReceiver()
        pairing.localNetworks = networkWatcher::localNetworks
        discovery.onEvent = pairing::discoveryEvent
        applicationScope.launch {
            discovery.peers.collect { peers -> if (isBridgeyEnabled) pairing.discoveryChanged(peers) }
        }
        applicationScope.launch {
            // A newly connected device gets the battery straight away.
            pairing.connections.map { list -> list.map { it.deviceId }.toSet() }.distinctUntilChanged().collect { ids ->
                if (ids.isNotEmpty()) lastBatteryIntent?.let(::publishBattery)
            }
        }
        applicationScope.launch {
            settings.state.collect { lastBatteryIntent?.let(::publishBattery) }
        }
        applicationScope.launch {
            pairing.connections.map { list -> list.map { it.state.remoteFeatures[BridgeyFeature.BATTERY] } }.distinctUntilChanged().collect {
                lastBatteryIntent?.let(::publishBattery)
            }
        }
        applicationScope.launch {
            // Home-screen widgets redraw when a Mac connects, drops or sends its list (at most twice a second).
            @OptIn(kotlinx.coroutines.FlowPreview::class)
            dev.bridgey.android.controls.controlChanges(this@BridgeyApplication)
                .debounce(500)
                .collect {
                    if (dev.bridgey.android.widget.hasWidgets(this@BridgeyApplication)) {
                        runCatching { dev.bridgey.android.widget.MacWidget.refresh(this@BridgeyApplication) }
                    }
                }
        }
        startRemoteInput()
        startCodeAccess()
        notificationHistory = dev.bridgey.android.history.NotificationHistory.create(this) { codeAccess.redactedPlaceholder }.also { it.start() }
        pairing.keptOutOfHistory = { it in notificationHistory.choices.value.excluded }
        startUpdateAll()
        startCamera()
        startBlockedNumbers()
        startPhoneControl()
        screenShare = dev.bridgey.android.screen.ScreenShareHub(this, pairing, { startedActivityCount > 0 }, phoneControl = { phoneControlOrNull })
        pairing.screenListener = screenShare
        startDisplay()
        startSharing()
        busyMonitor.start()
        registerForegroundClipboardWatcher()
        BridgeyNotices(this, pairing, applicationScope) { startedMainActivities > 0 }.start()
        if (preferences.getBoolean(PREFERENCE_ENABLED, true)) enableBridgey()
    }

    /**
     * Settings sync (settings_sync_draft1): this phone's settings and feature switches, kept the same as on the Macs
     * that sync. Every change a Mac makes here is an activity item; a feature it turns on that needs a permission here
     * also posts a notification.
     */
    private fun startSettingsSync() {
        val sync = pairing.settingsSync
        val synced = dev.bridgey.android.sync.phoneSyncedSettings(
            settings, uiPreferences, dev.bridgey.android.sync.AndroidSyncPermissions(this),
            // Update all devices automatically follows the channel until chosen (here or on a synced device).
            autoUpdateDefault = {
                dev.bridgey.android.updates.AutoUpdateRules.defaultOn(
                    dev.bridgey.android.updates.WireChannel.fromWire(updater.state.value.channel.key) ?: dev.bridgey.android.updates.WireChannel.STABLE,
                )
            },
        )
        sync.attach(synced)
        startAccount(synced)
        sync.onSynced = { deviceId, deviceName, changes ->
            activityLog.record(
                dev.bridgey.android.activity.ActivityKind.SETTINGS_SYNCED, deviceId, deviceName,
                detail = dev.bridgey.android.sync.SyncDetail.encode(changes),
            )
        }
        settings.settleCloudCodes(settings.state.value.phoneCodes || pairing.agents.codesWanted())
        // Codes over cloud (docs/mesh-and-codes.md): only while its switch is on and with a relay in this build.
        if (BuildConfig.OTP_PROXY_URL.startsWith("https://")) {
            pairing.agents.cloud = dev.bridgey.android.agents.CloudCodes(
                enabled = { settings.state.value.cloudCodes },
                extractor = dev.bridgey.android.agents.HttpCloudExtractor(BuildConfig.OTP_PROXY_URL) { settings.cloudInstallId() },
                history = settings.cloudHistory,
            )
        }
        pairing.agents.onCloudRead = { outcome, appName ->
            activityLog.record(dev.bridgey.android.activity.ActivityKind.CODE_CLOUD_READ, null, "", appName = appName, content = outcome)
        }
        // A Mac's change is an activity item; it notifies only when this phone must give a permission (Rahul, 2026-10-27).
        sync.onNeedsPermission = { _, deviceName, key -> dev.bridgey.android.sync.SyncNotifier.needsPermission(this, deviceName, key) }
        applicationScope.launch {
            // Any synced setting changed here (Settings, setup, shortcuts, a Mac's change being applied): the
            // controller stamps only what differs from its record, so applied changes are never sent back.
            combine(settings.state, uiPreferences.showPreviews) { _, _ -> }.collect { sync.localChanged() }
        }
    }

    /**
     * Accounts: off until the person turns one on. Google and email need the services' addresses, which are empty in
     * rr-edition.properties for now; Continue with Tailscale needs nothing of ours.
     */
    private fun startAccount(synced: Map<dev.bridgey.android.sync.SyncKey, dev.bridgey.android.sync.SyncedSetting>) {
        val store = dev.bridgey.android.account.KeystoreAccountStore(File(noBackupFilesDir, dev.bridgey.android.account.KeystoreAccountStore.DIRECTORY))
        accountStore = store
        val authAddress = dev.bridgey.android.account.accountAddress(BuildConfig.ACCOUNTS_SIGN_IN_URL)
        val boxAddress = dev.bridgey.android.account.accountAddress(BuildConfig.ACCOUNTS_BOX_URL)
        val signIn = if (authAddress != null && boxAddress != null) dev.bridgey.android.account.AccountSignIn(authAddress, boxAddress, store) else null
        val power = getSystemService(android.os.PowerManager::class.java)
        account = dev.bridgey.android.account.AccountController(
            host = pairing,
            core = dev.bridgey.android.account.AccountCore(store, pairing::self, pairing::sign),
            signIn = signIn,
            box = signIn?.let { dev.bridgey.android.account.AccountBox(boxAddress!!, it) },
            settings = dev.bridgey.android.account.AccountSettings(settings, synced) { pairing.settingsSync.switches.value.enabled },
            settingsChanged = combine(settings.state, uiPreferences.showPreviews) { _, _ -> },
            notices = dev.bridgey.android.account.AccountNotifier(this),
            tailscale = { dev.bridgey.android.tailscale.TailscaleNetwork.reach(this) },
            controlUrl = ::controlUrl,
            resting = { !isBridgeyEnabled || power.isDeviceIdleMode },
            scope = applicationScope,
        )
        pairing.account = account
        account.start()
        applicationScope.launch { combine(pairing.trustedDevices, pairing.connections) { _, _ -> }.collect { account.refresh() } }
    }

    /** The app came to the front: a permission may have changed, so the Macs hear the new waiting list. */
    fun syncPermissionsChanged() {
        if (::pairing.isInitialized) pairing.settingsSync.permissionsChanged()
    }

    /** The accessibility service connected or went away, or a display came or went: control re-checks itself. */
    fun phoneControlChanged() {
        phoneControlOrNull?.policyChanged()
    }

    private fun startPhoneControl() {
        val worker = java.util.concurrent.Executors.newSingleThreadScheduledExecutor { Thread(it, "bridgey-control").apply { isDaemon = true } }
        val keyguard = getSystemService(android.app.KeyguardManager::class.java)
        val displays = getSystemService(android.hardware.display.DisplayManager::class.java)
        val environment = object : dev.bridgey.android.control.PhoneControlEnvironment {
            override val sdkInt: Int = android.os.Build.VERSION.SDK_INT
            override val built: Boolean get() = BuildGates.phoneControl
            override fun identityKey(deviceId: String): String? = pairing.pinnedIdentityKey(deviceId)
            override fun isAgent(deviceId: String): Boolean = pairing.isAgent(deviceId)
            override fun trusted(deviceId: String): Boolean = pairing.trustedDevices.value.any { it.id == deviceId }
            override fun viewGrant(deviceId: String): Boolean = settings.isEnabled(BridgeyFeature.SCREEN, deviceId)
            override fun unattendedViewGrant(deviceId: String): Boolean = viewGrant(deviceId) &&
                (settings.state.value.deviceFeatures[deviceId]?.get(BridgeyFeature.SCREEN) == true || !settings.screenOnBySync)
            override fun macAdvertises(deviceId: String): Boolean = pairing.macShowsPhoneControl(deviceId)
            override fun unlocked(): Boolean = keyguard?.isKeyguardLocked != true
            override fun otherDisplayActive(): Boolean = dev.bridgey.android.control.otherDisplayActive(displays)
            override fun service(): dev.bridgey.android.control.ControlService? = dev.bridgey.android.control.BridgeyControlService.current
            override fun serviceEnabled(): Boolean = dev.bridgey.android.control.BridgeyControlService.enabled(this@BridgeyApplication)
            override fun showPrompt(deviceId: String, macName: String, promptId: Long) =
                dev.bridgey.android.control.PhoneControlNotifier.showAsk(this@BridgeyApplication, macName, promptId)
            override fun dismissPrompt() = dev.bridgey.android.control.PhoneControlNotifier.dismissAsk(this@BridgeyApplication)
            override fun controlling(macName: String?) {
                val share = screenShare.state.value
                if (share.phase != dev.bridgey.android.screen.ScreenShareState.Phase.SHARING) return
                dev.bridgey.android.screen.ScreenNotifier.updateSharing(
                    this@BridgeyApplication, share.macName.orEmpty(), sharing = true, controlling = macName != null,
                    screenshotsFor = share.deviceId.takeIf { share.mode == dev.bridgey.android.screen.ScreenMode.SCREENSHOTS },
                )
            }
            override fun grantsChanged(deviceId: String) {
                pairing.refreshFeatureState(deviceId)
                screenShare.accessChanged()
            }
            override fun unattendedChanged() {
                pairing.refreshFeatureStateForAll()
                screenShare.accessChanged()
            }
            override fun record(event: String, deviceId: String, detail: String) = pairing.recordRemoteControlEvent(event, deviceId, detail)
            override fun log(message: String) = BridgeyLogging.i(LogCategory.REMOTE_CONTROL, message)
        }
        phoneControl = dev.bridgey.android.control.PhoneControlHub(
            environment,
            dev.bridgey.android.control.PhoneControlGrants(java.io.File(noBackupFilesDir, dev.bridgey.android.control.PhoneControlGrants.FILE_NAME)),
            executor = worker,
            timers = { delay, task ->
                val future = worker.schedule({ runCatching(task) }, delay, java.util.concurrent.TimeUnit.MILLISECONDS)
                ({ future.cancel(false); Unit })
            },
            clock = android.os.SystemClock::elapsedRealtime,
            touchSlop = android.view.ViewConfiguration.get(this).scaledTouchSlop.toDouble(),
        )
        settings.raisingBlocked = { phoneControlOrNull?.controllingNow == true }
        pairing.phoneControlAdvertised = { id -> phoneControlOrNull?.advertised(id) == true }
        pairing.phoneControlForget = { id -> phoneControlOrNull?.forget(id) }
        pairing.phoneControlPolicy = ::phoneControlChanged
        displays?.registerDisplayListener(object : android.hardware.display.DisplayManager.DisplayListener {
            override fun onDisplayAdded(displayId: Int) = phoneControlChanged()
            override fun onDisplayRemoved(displayId: Int) = phoneControlChanged()
            override fun onDisplayChanged(displayId: Int) = Unit
        }, null)
    }

    private fun startDisplay() {
        val hub = dev.bridgey.android.display.DisplayViewerHub(pairing.displayHost(), clock = android.os.SystemClock::elapsedRealtime)
        display = hub
        pairing.displayListener = object : PairingCoordinator.DisplayListener {
            override fun status(deviceId: String, plaintext: ByteArray) = hub.onStatus(deviceId, plaintext)
            override fun start(deviceId: String, plaintext: ByteArray, link: dev.bridgey.android.display.DisplayLink) = hub.onStart(deviceId, plaintext, link)
            override fun stream(deviceId: String, kind: String, plaintext: ByteArray) = hub.onStreamMessage(deviceId, kind, plaintext)
            override fun frame(deviceId: String, plaintext: ByteArray) = hub.onFrame(deviceId, plaintext)
            override fun disconnected(deviceId: String) = hub.disconnected(deviceId)
            override fun policy(deviceId: String) = hub.policy(deviceId)
        }
    }

    private fun startRemoteInput() {
        remotePreferences = RemoteInputPreferences(this)
        remoteInput = RemoteInputController(
            applicationScope,
            object : RemoteInputTransport {
                override fun send(deviceId: String, kind: String, payload: ByteArray) = pairing.sendRemoteInput(deviceId, kind, payload)
                override fun isAvailable(deviceId: String) = pairing.isFeatureAvailable(BridgeyFeature.REMOTE_INPUT, deviceId)
                override fun allowsEdit(deviceId: String) = pairing.remoteEditAvailable(deviceId)
            },
            clock = android.os.SystemClock::elapsedRealtime,
        )
        pairing.remoteInputListener = remoteInput::onHostMessage
        applicationScope.launch {
            // Settings > Privacy > Logging > Remote control sessions: start and end only, never input.
            remoteInput.state.collect { state ->
                when (state) {
                    is dev.bridgey.android.remote.RemoteSessionState.Active ->
                        pairing.recordRemoteControlEvent("session_active", state.deviceId, state.mode.wire)
                    is dev.bridgey.android.remote.RemoteSessionState.Ended ->
                        pairing.recordRemoteControlEvent("session_ended", state.deviceId, state.reason.wire)
                    else -> Unit
                }
            }
        }
        applicationScope.launch {
            // A session ends when its Mac disconnects or stops allowing it.
            combine(pairing.connections, settings.state) { connections, _ -> connections }.collect { connections ->
                remoteInput.connectionsChanged(connections.mapTo(HashSet()) { it.deviceId })
            }
        }
    }

    /** The launcher's quick actions, computers in Android's share sheet, and a word about waiting files that were not sent. */
    private fun startSharing() {
        pairing.waitingFiles.onEnded = { end ->
            end.names.forEach { name ->
                activityLog.record(dev.bridgey.android.activity.ActivityKind.FILE_FAILED, end.deviceId, end.deviceName, fileName = name)
            }
            dev.bridgey.android.sharing.WaitingFilesNotifier.show(this, end, uiPreferences.showPreviews.value)
        }
        val shortcuts = dev.bridgey.android.sharing.AppShortcuts(this)
        applicationScope.launch {
            // Remote control is offered only while both sides allow it.
            combine(pairing.connections, pairing.trustedDevices, settings.state) { connections, paired, state ->
                dev.bridgey.android.sharing.appShortcuts(
                    paired, remoteShortcutTargets(connections) { settings.isEnabled(BridgeyFeature.REMOTE_INPUT, it) },
                    state.lastSharedMac, shortcuts.max,
                )
            }.distinctUntilChanged().collect(shortcuts::publish)
        }
    }

    /**
     * Phone camera to Mac: a locked phone says "Unlock your phone to take the photo"; with Bridgey
     * in front the camera opens at once; otherwise a notification waits for a tap (Android does not
     * let an app open a screen from the background, and a person must take the photo anyway).
     */
    private fun startCamera() {
        pairing.cameraRequested = { request ->
            val locked = getSystemService(android.app.KeyguardManager::class.java).isKeyguardLocked
            when (dev.bridgey.android.camera.cameraRoute(locked, startedActivityCount > 0)) {
                dev.bridgey.android.camera.CameraRoute.LOCKED_NOTIFICATION -> {
                    pairing.sendCameraStatus(request.deviceId, request.requestId, dev.bridgey.android.camera.CameraStatus.LOCKED)
                    dev.bridgey.android.camera.CameraNotifier.showLocked(this, request)
                }
                dev.bridgey.android.camera.CameraRoute.OPEN_NOW ->
                    runCatching { startActivity(dev.bridgey.android.camera.CameraActivity.intent(this, request)) }
                        .onFailure { dev.bridgey.android.camera.CameraNotifier.showAsk(this, request) }
                dev.bridgey.android.camera.CameraRoute.NOTIFICATION -> dev.bridgey.android.camera.CameraNotifier.showAsk(this, request)
            }
        }
        pairing.cameraEnded = { request -> dev.bridgey.android.camera.CameraNotifier.dismiss(this, request.deviceId) }
    }

    /** Block on phone, from a Mac's Messages window (sms.blocked_numbers). */
    private fun startBlockedNumbers() {
        pairing.openBlockedNumbers = { address -> dev.bridgey.android.sms.BlockedNumbers.open(this, address, startedActivityCount > 0) }
        pairing.dialerInFront = { startedActivityCount > 0 }
    }

    private fun startUpdateAll() {
        updater.isForeground = { startedActivityCount > 0 }
        busyMonitor = dev.bridgey.android.updates.BusyMonitor(
            this,
            applicationScope,
            dev.bridgey.android.updates.BusySources(
                transfers = pairing.fileTransfers,
                clipFetches = pairing.clipboardInbox.progress,
                pairing = pairing.pairingFlow,
                pairingArmed = pairing.pairingArmed,
                setupShowing = setupShowing,
                // Built after Update all; read when the monitor starts.
                screen = { if (::screenShare.isInitialized) screenShare.state else null },
                remote = { remoteInput.state },
                callCards = BridgeyNotificationListenerService::callCardsShowing,
            ),
        )
        val power = getSystemService(android.os.PowerManager::class.java)
        updateAll = dev.bridgey.android.updates.UpdateAllCoordinator(
            this, applicationScope, pairing, updater, settings,
            busy = busyMonitor.busy,
            refreshBusy = busyMonitor::refreshCalls,
            idle = { !power.isInteractive && charging.value },
            record = { kind, deviceId, deviceName, content -> activityLog.record(kind, deviceId, deviceName, content = content) },
            notifier = dev.bridgey.android.updates.AutoUpdateNotifier(this),
        )
        pairing.updates = updateAll
        updateAll.start()
    }

    private fun chargingFrom(intent: Intent) {
        val status = intent.getIntExtra(BatteryManager.EXTRA_STATUS, BatteryManager.BATTERY_STATUS_UNKNOWN)
        val plugged = intent.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) != 0
        val now = plugged || status == BatteryManager.BATTERY_STATUS_CHARGING || status == BatteryManager.BATTERY_STATUS_FULL
        if (charging.value == now) return
        charging.value = now
        if (::updateAll.isInitialized) updateAll.idleChanged()
    }

    private fun startCodeAccess() {
        codeAccess = dev.bridgey.android.codes.CodeAccessMonitor(this)
        pairing.codeAccessStatus = { codeAccess.status.value }
        pairing.codeLinkRequested = { deviceId, name -> dev.bridgey.android.codes.CodeLinkNotifier.show(this, deviceId, name) }
        applicationScope.launch {
            // Every Mac that reads codes hears when Android starts or stops hiding them.
            codeAccess.status.drop(1).collect { pairing.sendCodeStatus() }
        }
        startPhoneCodes()
    }

    /** Codes read on this phone (docs/mesh-and-codes.md, "The phone as a reader"): for Copy code here, and for servers that may read codes. */
    private fun startPhoneCodes() {
        val model = dev.bridgey.android.codes.CodeModelStore(this)
        val background = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        val showHere = { settings.state.value.phoneCodes && settings.state.value.globalFeatures[BridgeyFeature.NOTIFICATIONS] != false }
        val show = { found: dev.bridgey.android.agents.CodeFound ->
            if (showHere()) dev.bridgey.android.codes.CodeCopyNotifier.show(this, found)
        }
        codeModel = model
        phoneCodes = dev.bridgey.android.codes.PhoneCodes(
            background,
            dev.bridgey.android.codes.PhoneCodeReader(dev.bridgey.android.codes.RustCodes, model::path, model::memory, model),
            wanted = { showHere() || pairing.agents.codesWanted() },
        ) { found ->
            show(found)
            pairing.agents.codeReadHere(found)
        }
        pairing.agents.onCodeFound = show
        pairing.agents.codesShownHere = showHere
        // Text Android hides cannot be read here either, so the phone counts as a reader only while it is shown.
        pairing.agents.phoneReads = {
            dev.bridgey.android.codes.RustCodes.isLoaded && codeAccess.status.value == dev.bridgey.android.codes.CodeAccessStatus.ALLOWED
        }
        background.launch { model.start() }
    }

    private fun registerForegroundClipboardWatcher() {
        registerActivityLifecycleCallbacks(object : ActivityLifecycleCallbacks {
            override fun onActivityStarted(activity: Activity) {
                // The last screenshot window too: a copy made earlier must not go now and take the screenshot's place.
                if (activity is LastShotActivity ||
                    activity is ClipboardCaptureActivity && activity.intent?.action == ClipboardCaptureActivity.ACTION_OPEN_CONTEXT) {
                    localClipboardActionActivities.add(activity)
                }
                if (activity is MainActivity) {
                    startedMainActivities++
                    accountOrNull?.awake()
                }
                if (startedActivityCount++ == 0 && !clipListenerRegistered) {
                    getSystemService(ClipboardManager::class.java).addPrimaryClipChangedListener(clipboardChangeListener)
                    clipListenerRegistered = true
                }
            }

            override fun onActivityStopped(activity: Activity) {
                localClipboardActionActivities.remove(activity)
                startedActivityCount = (startedActivityCount - 1).coerceAtLeast(0)
                if (activity is MainActivity) startedMainActivities = (startedMainActivities - 1).coerceAtLeast(0)
                if (startedActivityCount == 0 && clipListenerRegistered) {
                    getSystemService(ClipboardManager::class.java).removePrimaryClipChangedListener(clipboardChangeListener)
                    clipListenerRegistered = false
                }
                if (startedActivityCount == 0) clipboardContext.clear()
            }

            override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) = Unit
            override fun onActivityResumed(activity: Activity) {
                // It has no use for the clipboard, and Android tells the person whenever an app reads it.
                if (activity is LastShotActivity) return
                val listener = android.view.ViewTreeObserver.OnWindowFocusChangeListener { focused ->
                    if (focused) observeClipboardContext()
                    // Multi-resume can keep us started/resumed while another app edits the
                    // clipboard. In that mode, lost focus means the current type is unknown.
                    else if (activity.isInMultiWindowMode) clipboardContext.clear()
                }
                clipboardFocusListeners.put(activity, listener)?.let {
                    activity.window.decorView.viewTreeObserver.removeOnWindowFocusChangeListener(it)
                }
                activity.window.decorView.viewTreeObserver.addOnWindowFocusChangeListener(listener)
                if (activity.hasWindowFocus()) observeClipboardContext()
            }
            override fun onActivityPaused(activity: Activity) {
                removeClipboardFocusListener(activity)
                // A normal notification-shade overlay only loses window focus; it does not
                // pause the activity. Keep its known action usable, but clear when another
                // activity takes over clipboard access.
                clipboardContext.clear()
            }
            override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = Unit
            override fun onActivityDestroyed(activity: Activity) {
                localClipboardActionActivities.remove(activity)
                removeClipboardFocusListener(activity)
            }
        })
    }

    private fun removeClipboardFocusListener(activity: Activity) {
        clipboardFocusListeners.remove(activity)?.let { listener ->
            activity.window.decorView.viewTreeObserver.takeIf { it.isAlive }?.removeOnWindowFocusChangeListener(listener)
        }
    }

    private fun observeClipboardContext() {
        if (isBridgeyEnabled) clipboardContext.observe(readClipboardContext(this)) else clipboardContext.clear()
    }

    /**
     * Optional background clipboard: a transparent, excluded-from-recents activity reads the
     * clipboard once it has window focus and auto-sends it. Starting it from the background needs
     * SYSTEM_ALERT_WINDOW, which the one-time ADB setup grants.
     */
    private fun launchBackgroundClipboardCapture() {
        val intent = Intent(this, ClipboardCaptureActivity::class.java)
            .putExtra(ClipboardCaptureActivity.EXTRA_AUTOMATIC, true)
            .addFlags(
                Intent.FLAG_ACTIVITY_NEW_TASK or
                    Intent.FLAG_ACTIVITY_NEW_DOCUMENT or
                    Intent.FLAG_ACTIVITY_MULTIPLE_TASK or
                    Intent.FLAG_ACTIVITY_NO_ANIMATION,
            )
        runCatching { startActivity(intent) }
    }

    /** Reads the current clipboard (allowed while foreground) and offers it to automatic clipboard. */
    private fun readAndAutoSendClipboard() {
        if (!isBridgeyEnabled) return
        observeClipboardContext()
        // A delayed clipboard callback when our local reader gains focus must not turn
        // Open link/Call/Email into a peer send. Classification can still refresh above.
        if (localClipboardActionActivities.isNotEmpty()) return
        if (pairing.state.value !is PairingState.Connected) return
        if (!settings.state.value.autoClipboardGlobal) return
        pairing.autoSendClip(pairing.readClipForAutomaticSend())
    }

    fun enableBridgey() {
        if (!isPrimaryUser) return
        getSharedPreferences("bridgey", MODE_PRIVATE).edit().putBoolean(PREFERENCE_ENABLED, true).apply()
        if (isBridgeyEnabled) return
        isBridgeyEnabled = true
        OffNotice.cancel(this)
        networkWatcher.start()
        pairing.start()
        discovery.start()
        updateConnect()
        if (!batteryReceiverRegistered) {
            lastBatteryIntent = registerReceiver(batteryReceiver, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
            batteryReceiverRegistered = true
        }
        accountOrNull?.awake()
        lastBatteryIntent?.let(::publishBattery)
        lastBatteryIntent?.let(::chargingFrom)
        if (!interruptionFilterReceiverRegistered) {
            val filter = IntentFilter(android.app.NotificationManager.ACTION_INTERRUPTION_FILTER_CHANGED)
            if (android.os.Build.VERSION.SDK_INT >= 33) registerReceiver(interruptionFilterReceiver, filter, RECEIVER_NOT_EXPORTED)
            else registerReceiver(interruptionFilterReceiver, filter)
            interruptionFilterReceiverRegistered = true
        }
    }

    fun disableBridgey() {
        if (!isPrimaryUser) return
        getSharedPreferences("bridgey", MODE_PRIVATE).edit().putBoolean(PREFERENCE_ENABLED, false).commit()
        if (!isBridgeyEnabled) return
        isBridgeyEnabled = false
        clipboardContext.clear()
        if (batteryReceiverRegistered) {
            runCatching { unregisterReceiver(batteryReceiver) }
            batteryReceiverRegistered = false
        }
        if (interruptionFilterReceiverRegistered) {
            runCatching { unregisterReceiver(interruptionFilterReceiver) }
            interruptionFilterReceiverRegistered = false
        }
        discovery.stop()
        remoteInput.stop()
        networkWatcher.stop()
        pairing.pause()
        updateConnect()
    }

    /** The control service this phone uses (debuggable builds may point it elsewhere); an invite must name it. */
    fun controlUrl(): String = (if (BuildConfig.DEBUG) settings.connectDebugControlUrl else null) ?: BuildConfig.CONNECT_CONTROL_URL

    /** Starts or stops Connect anywhere to match the setting and Bridgey's own switch. */
    @Synchronized fun updateConnect() {
        if (!::connect.isInitialized) return
        val wanted = isBridgeyEnabled && settings.state.value.connectAway
        if (wanted && !connect.running) {
            val url = controlUrl()
            connect.start(url, relayOnly = BuildConfig.DEBUG && settings.connectDebugRelayOnly)
            pairing.connectChanged()
        } else if (!wanted && connect.running) {
            connect.stop()
            pairing.connectChanged()
        }
    }

    /** Settings > Connect away from home > Reset away-from-home identity: a new node key and new pair secrets. */
    fun resetConnectIdentity() {
        val wasRunning = connect.running
        connect.stop()
        connect.forgetState()
        dev.bridgey.android.connect.ConnectNodeKey().reset()
        if (wasRunning) updateConnect()
        pairing.resetConnectIdentity()
    }

    /**
     * Debuggable builds only, for tests: `adb shell am broadcast -a <app id>.CONNECT_DEBUG
     * --es url ws://... --ez relayOnly true --ez away true`. Only the shell (it holds DUMP) can send it.
     */
    private fun registerConnectDebugReceiver() {
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context?, intent: Intent?) {
                intent ?: return
                val url = intent.getStringExtra("url") ?: settings.connectDebugControlUrl
                val relayOnly = intent.getBooleanExtra("relayOnly", settings.connectDebugRelayOnly)
                val urlChanged = url != settings.connectDebugControlUrl
                settings.setConnectDebug(url, relayOnly)
                if (intent.hasExtra("away")) settings.setConnectAway(intent.getBooleanExtra("away", false))
                if (urlChanged && connect.running) {
                    connect.stop()
                    updateConnect()
                } else if (connect.running) {
                    connect.setRelayOnly(relayOnly)
                    // As if the network changed: sessions that no longer answer are dropped at once.
                    pairing.linkEvent("debug_relay_only")
                }
                BridgeyLogging.i(LogCategory.CONNECTION, "CONNECT debug url=${url != null} relayOnly=$relayOnly running=${connect.running}")
            }
        }
        val filter = IntentFilter("$packageName.CONNECT_DEBUG")
        if (android.os.Build.VERSION.SDK_INT >= 33) {
            registerReceiver(receiver, filter, android.Manifest.permission.DUMP, null, RECEIVER_EXPORTED)
        } else {
            registerReceiver(receiver, filter, android.Manifest.permission.DUMP, null)
        }
    }

    fun updateDeviceName(value: String) {
        settings.setDeviceName(value)
        val name = settings.state.value.deviceName
        pairing.updateDeviceName(name)
        discovery.updateDeviceName(name)
    }

    private fun publishBattery(intent: Intent) {
        val level = intent.getIntExtra(BatteryManager.EXTRA_LEVEL, -1)
        val scale = intent.getIntExtra(BatteryManager.EXTRA_SCALE, 100)
        if (level < 0 || scale <= 0) return
        val status = intent.getIntExtra(BatteryManager.EXTRA_STATUS, BatteryManager.BATTERY_STATUS_UNKNOWN)
        val percent = (level * 100 / scale).coerceIn(0, 100)
        val charging = status == BatteryManager.BATTERY_STATUS_CHARGING ||
            status == BatteryManager.BATTERY_STATUS_FULL
        pairing.sendBattery(percent, charging)
    }

    companion object {
        private const val PREFERENCE_ENABLED = "bridgey_enabled"
    }
}
