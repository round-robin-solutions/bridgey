package dev.bridgey.android

import android.Manifest
import android.app.NotificationManager
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.util.Base64
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.core.content.FileProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.bridgey.android.activity.ActivityItem
import dev.bridgey.android.activity.ActivityLog
import dev.bridgey.android.ui.DeviceActions
import dev.bridgey.android.ui.DeviceGlyph
import dev.bridgey.android.ui.DeviceRing
import dev.bridgey.android.ui.DeviceScreen
import dev.bridgey.android.ui.DeviceTab
import dev.bridgey.android.ui.DeviceState
import dev.bridgey.android.ui.HomeActions
import dev.bridgey.android.ui.HomeScreen
import dev.bridgey.android.ui.HomeState
import dev.bridgey.android.ui.LiveActions
import dev.bridgey.android.ui.PairingReadyCard
import dev.bridgey.android.ui.PairingSheet
import dev.bridgey.android.ui.PairingSheetActions
import dev.bridgey.android.ui.LiveCard
import dev.bridgey.android.ui.lastSeenText
import dev.bridgey.android.ui.LocalShowPreviews
import dev.bridgey.android.ui.MotionNavHost
import dev.bridgey.android.ui.NotificationAppsRoute
import dev.bridgey.android.ui.PermissionRow
import dev.bridgey.android.ui.RemoteRoute
import dev.bridgey.android.remote.RemoteInputController
import dev.bridgey.android.remote.RemoteInputPreferences
import dev.bridgey.android.remote.RemoteShortcuts
import dev.bridgey.android.remote.VolumeKeyRouter
import dev.bridgey.android.setup.PermissionAsk
import dev.bridgey.android.setup.openNotificationAccess
import dev.bridgey.android.ui.RingState
import dev.bridgey.android.ui.Route
import dev.bridgey.android.ui.SettingsActions
import dev.bridgey.android.ui.CodeTestActions
import dev.bridgey.android.ui.CodeTestScreen
import dev.bridgey.android.ui.CodesSettingsActions
import dev.bridgey.android.ui.CodesSettingsState
import dev.bridgey.android.ui.FocusSettingsActions
import dev.bridgey.android.ui.FocusSettingsState
import dev.bridgey.android.ui.PerfTestActions
import dev.bridgey.android.ui.PerfTestScreen
import dev.bridgey.android.bench.AndroidBenchProbe
import dev.bridgey.android.bench.BenchService
import dev.bridgey.android.bench.BenchState
import dev.bridgey.android.ui.SettingsScreen
import dev.bridgey.android.ui.SettingsSection
import dev.bridgey.android.ui.SettingsState
import dev.bridgey.android.ui.SettingsDeepLink
import dev.bridgey.android.ui.settingsRoute
import dev.bridgey.android.ui.UiPreferences
import dev.bridgey.android.ui.deviceIcon
import dev.bridgey.android.ui.devicePlatform
import dev.bridgey.android.ui.deviceRings
import dev.bridgey.android.ui.transferCards
import dev.bridgey.android.ui.motion.LocalMotion
import dev.bridgey.android.ui.motion.rememberAnimatorScale
import dev.bridgey.android.ui.motion.resolveMotion
import dev.bridgey.android.ui.notificationAppCounts
import dev.bridgey.android.ui.rememberBackStack
import dev.bridgey.android.ui.sendTarget
import dev.bridgey.android.ui.style
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType
import dev.bridgey.android.ui.theme.ScreenBackdrop
import dev.bridgey.core.discovery.DiscoveredPeer
import dev.bridgey.core.discovery.NsdDiscoveryService
import java.io.File
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.launch

private enum class PermissionPrompt {
    BridgeyNotifications,
    NotificationForwarding,
    DirectCalls,
}



/** Codes from messages: what the activity hands the UI (the link, code access, the Code reader test). */
/** Agent devices: a bridgey://pair link that opened the app, and an agent notification that was tapped. */
private class AgentHooks(
    val inviteLink: String?,
    val onInviteHandled: () -> Unit,
    /** An agent's page to open, and the question to answer there. */
    val open: Pair<String, String?>?,
    val onOpenHandled: () -> Unit,
    /** This phone's control service, which an invite must name. */
    val controlUrl: String,
)

private class CodesHooks(
    val linker: dev.bridgey.android.codes.CompanionLinker,
    val access: dev.bridgey.android.codes.CodeAccessMonitor,
    /** A Mac asked for the link (its notification was tapped); empty means any Mac. */
    val linkRequest: String?,
    val onLinkRequestHandled: () -> Unit,
    val smsDenied: Boolean,
    val smsGranted: Boolean,
    val startTest: (Int, Boolean) -> Unit,
    val stopTest: () -> Unit,
    val restart: () -> Unit,
    val openAppSettings: () -> Unit,
    /** The link picker's choice (empty: none). */
    val pickedTarget: String?,
    val pickTarget: (String) -> Unit,
    val linkRecord: dev.bridgey.android.codes.CodeLinkRecord,
    val model: dev.bridgey.android.codes.CodeModelStore?,
)

class MainActivity : ComponentActivity() {
    private lateinit var discovery: NsdDiscoveryService
    private lateinit var pairing: PairingCoordinator
    private lateinit var bridgeySettings: BridgeySettings
    private var notificationAccessEnabled by mutableStateOf(false)
    private var appNotificationsEnabled by mutableStateOf(false)
    private var readLogsGranted by mutableStateOf(false)
    /** A folder question notification was tapped: show that question's sheet. */
    private var folderQuestion by mutableStateOf<String?>(null)
    private var batteryExempt by mutableStateOf(true)
    /** Focus sync: Android lets Bridgey change Do Not Disturb. */
    private var dndAccess by mutableStateOf(false)
    /** The launcher's Remote control quick action asked for this Mac. */
    private var remoteTarget by mutableStateOf<String?>(null)
    /** A notification asked for a Settings page (a [SettingsSection] name), e.g. Updates. */
    private var settingsTarget by mutableStateOf<String?>(null)
    private var showOnboarding by mutableStateOf(false)
    /** v0.10 setup, Permissions, Reset and What's new. */
    private lateinit var setupHooks: SetupHooks
    /** Codes from messages: the Mac chosen in the link picker. */
    private var pickedLinkTarget by mutableStateOf<String?>(null)
    private val notificationPermission = PermissionAsk.register(this) { refreshPermissionState() }
    private val callPermission = PermissionAsk.register(this) {
        bridgeySettings.setDirectCallsEnabled(hasCallIntegrationPermissions())
        BridgeyNotificationListenerService.callPermissionsChanged()
    }

    /** Codes from messages: "Link this phone to the Mac" (a companion link), from Settings or the Mac's request. */
    private val companionLinker = dev.bridgey.android.codes.CompanionLinker(
        this,
        transport = { codeLinkTransport() },
        onLinked = ::companionLinked,
    )
    /** The Mac's link request notification was tapped: link with that Mac. */
    private var linkRequest by mutableStateOf<String?>(null)

    /** A bridgey://pair link opened Bridgey (remote pairing by invite). Never logged. */
    private var inviteLink by mutableStateOf<String?>(null)

    /** An agent notification was tapped: its page (and the question in it). */
    private var agentOpen by mutableStateOf<Pair<String, String?>?>(null)
    /** Code reader test (lab builds): READ_SMS is asked for only when Start is pressed. */
    private var pendingCodeTest: Pair<Int, Boolean>? = null
    private var smsDenied by mutableStateOf(false)
    private var smsGranted by mutableStateOf(false)
    private val smsPermissionLauncher = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        smsGranted = granted
        smsDenied = !granted
        val pending = pendingCodeTest
        pendingCodeTest = null
        if (granted && pending != null) startCodeTest(pending.first, pending.second)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        // The top of every screen is midnight (dark mode, or the light mode band): light status bar icons.
        enableEdgeToEdge(statusBarStyle = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT))
        super.onCreate(savedInstanceState)
        val bridgey = application as BridgeyApplication
        if (!bridgey.isPrimaryUser) {
            setContent { BridgeyTheme { UnsupportedProfile() } }
            return
        }
        // Old explicit share intents use the same sheet without turning Bridgey back on.
        if (intent.action == Intent.ACTION_SEND || intent.action == Intent.ACTION_SEND_MULTIPLE) {
            startActivity(Intent(intent).setClass(this, SendToMacActivity::class.java))
            finish()
            return
        }
        bridgey.enableBridgey()
        // Pre-v0.10 onboarding flag: people who finished it skip setup and get the What's new banner.
        val oldOnboardingCompleted = getSharedPreferences("bridgey_onboarding", MODE_PRIVATE)
            .getBoolean("completed", false)
        setupHooks = SetupHooks.create(this, oldOnboardingCompleted, restart = ::restartBridgey, resetHook = bridgey::runResetHook)
        showOnboarding = setupHooks.launch.showSetup
        pairing = bridgey.pairing
        discovery = bridgey.discovery
        bridgeySettings = bridgey.settings
        remoteTarget = intent.toRemoteTarget()
        if (savedInstanceState == null) settingsTarget = intent.getStringExtra(SettingsDeepLink.EXTRA_SECTION)
        if (savedInstanceState == null) dev.bridgey.android.ui.attach.AttachRequests.from(intent)
        folderQuestion = intent.getStringExtra(FolderNotifier.EXTRA_FOLDER_QUESTION)
        linkRequest = intent.toLinkRequest()
        inviteLink = intent.toInviteLink()
        agentOpen = intent.toAgentOpen()
        BridgeyConnectionService.start(this)
        if (savedInstanceState == null) bridgey.updater.checkOnAppOpen()
        setContent {
            BridgeyTheme {
                BridgeyApp(
                    discovery = discovery,
                    pairing = pairing,
                    settings = bridgey.settings,
                    updater = bridgey.updater,
                    updateAll = bridgey.updateAll,
                    activityLog = bridgey.activityLog,
                    uiPreferences = bridgey.uiPreferences,
                    remoteInput = bridgey.remoteInput,
                    remotePreferences = bridgey.remotePreferences,
                    remoteTarget = remoteTarget,
                    onRemoteTargetHandled = ::clearRemoteTarget,
                    settingsTarget = settingsTarget,
                    onSettingsTargetHandled = { settingsTarget = null },
                    folderQuestion = folderQuestion,
                    onFolderQuestionHandled = { folderQuestion = null },
                    onDeviceNameChanged = bridgey::updateDeviceName,
                    appNotificationsEnabled = appNotificationsEnabled,
                    notificationAccessEnabled = notificationAccessEnabled,
                    readLogsGranted = readLogsGranted,
                    batteryExempt = batteryExempt,
                    dndAccess = dndAccess,
                    onOpenDndAccess = ::openDndAccessSettings,
                    onRequestBatteryExemption = ::requestBatteryExemption,
                    onOpenBatterySettings = ::openBatterySettings,
                    onTurnOff = {
                        startService(Intent(this, BridgeyConnectionService::class.java).setAction(BridgeyConnectionService.ACTION_TURN_OFF))
                        finishAndRemoveTask()
                    },
                    onRequestAppNotifications = ::requestAppNotifications,
                    onOpenAppNotificationSettings = ::openAppNotificationSettings,
                    onOpenNotificationAccessSettings = { openNotificationAccess() },
                    onRequestDirectCalls = ::requestDirectCalls,
                    onExportDiagnostics = ::exportDiagnostics,
                    onAddTile = ::requestAddClipboardTile,
                    codes = CodesHooks(
                        linker = companionLinker,
                        access = bridgey.codeAccess,
                        linkRequest = linkRequest,
                        onLinkRequestHandled = { linkRequest = null },
                        smsDenied = smsDenied,
                        smsGranted = smsGranted,
                        startTest = ::requestCodeTest,
                        stopTest = ::finishCodeTest,
                        restart = ::restartForPermissionRemoval,
                        openAppSettings = ::openAppDetails,
                        pickedTarget = pickedLinkTarget,
                        pickTarget = { pickedLinkTarget = it },
                        linkRecord = dev.bridgey.android.codes.CodeLinkRecord(this),
                        model = bridgey.codeModelOrNull,
                    ),
                    setup = setupHooks,
                    agentHooks = AgentHooks(
                        inviteLink = inviteLink,
                        onInviteHandled = { inviteLink = null; setIntent(Intent(this, MainActivity::class.java)) },
                        open = agentOpen,
                        onOpenHandled = { agentOpen = null },
                        controlUrl = bridgey.controlUrl(),
                    ),
                    showOnboarding = showOnboarding,
                    onOnboardingComplete = {
                        setupHooks.store.complete()
                        showOnboarding = false
                    },
                )
            }
        }
    }

    override fun onResume() {
        super.onResume()
        refreshPermissionState()
        if (::pairing.isInitialized) (application as BridgeyApplication).codeAccess.refresh()
        // Connect anywhere: the foreground is a moment to try a better route (spec 4.6).
        dev.bridgey.android.connect.ConnectTiming.mark("app.foreground")
        if (::pairing.isInitialized) (application as BridgeyApplication).connect.takeIf { it.running }?.foreground()
        autoSendClipboardOnResume()
    }

    /**
     * Automatic clipboard, phone to Mac: on every resume, read the clipboard (allowed while
     * foreground) and offer a fresh clip (copied within the last 10 minutes) to be sent. The
     * coordinator applies the skip rules, de-duplication and loop prevention.
     */
    private fun autoSendClipboardOnResume() {
        if (!::pairing.isInitialized || !::bridgeySettings.isInitialized) return
        if (pairing.state.value !is PairingState.Connected) return
        if (!bridgeySettings.state.value.autoClipboardGlobal) return
        val clipboard = getSystemService(ClipboardManager::class.java)
        if (clipboard.primaryClip?.takeIf { it.itemCount > 0 } == null) return
        val timestamp = clipboard.primaryClipDescription?.timestamp ?: 0L
        pairing.autoSendClipOnResume(pairing.readClipForAutomaticSend(), timestamp)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        if (intent.action == Intent.ACTION_SEND || intent.action == Intent.ACTION_SEND_MULTIPLE) {
            startActivity(Intent(intent).setClass(this, SendToMacActivity::class.java))
            setIntent(Intent(this, MainActivity::class.java))
        }
        remoteTarget = intent.toRemoteTarget()
        dev.bridgey.android.ui.attach.AttachRequests.from(intent)
        intent.getStringExtra(SettingsDeepLink.EXTRA_SECTION)?.let { settingsTarget = it }
        intent.getStringExtra(FolderNotifier.EXTRA_FOLDER_QUESTION)?.let { folderQuestion = it }
        intent.toLinkRequest()?.let { linkRequest = it }
        intent.toInviteLink()?.let { inviteLink = it }
        intent.toAgentOpen()?.let { agentOpen = it }
    }

    /** bridgey://pair#<invite> (the deep link); the fragment carries the invite. */
    private fun Intent.toInviteLink(): String? =
        if (action == Intent.ACTION_VIEW && data?.scheme == "bridgey" && data?.host == "pair") data?.toString() else null

    private fun Intent.toAgentOpen(): Pair<String, String?>? =
        if (action == dev.bridgey.android.agents.AgentNotifier.ACTION_OPEN_AGENT) {
            getStringExtra(dev.bridgey.android.agents.AgentNotifier.EXTRA_DEVICE_ID)?.let { it to getStringExtra(dev.bridgey.android.agents.AgentNotifier.EXTRA_ASK_ID) }
        } else {
            null
        }

    private fun Intent.toLinkRequest(): String? =
        if (action == dev.bridgey.android.codes.CodeLinkNotifier.ACTION_LINK) {
            getStringExtra(dev.bridgey.android.codes.CodeLinkNotifier.EXTRA_DEVICE_ID).orEmpty()
        } else {
            null
        }

    private fun codeLinkTransport(): dev.bridgey.android.codes.CompanionLinkTransport = object : dev.bridgey.android.codes.CompanionLinkTransport {
        override fun linkTarget(): String? {
            val requested = linkRequest?.takeIf { it.isNotEmpty() }
            val supported = pairing.connections.value.filter { it.state.remoteSmsCodes }.map { it.deviceId }
            return requested?.takeIf { it in supported } ?: pickedLinkTarget?.takeIf { it in supported } ?: pairing.companionLinkTarget()
        }

        override fun macTooOld(): Boolean = pairing.companionLinkMacTooOld()

        override fun requestAdvertising(deviceId: String, serviceUuid: java.util.UUID, onResult: (Boolean, String?) -> Unit) =
            pairing.requestCompanionAdvertising(deviceId, serviceUuid, onResult)

        override fun stopAdvertising(deviceId: String, serviceUuid: java.util.UUID, linked: Boolean) {
            // Android's association does not say which Mac it was: remember it for "Linked to ...".
            if (linked) {
                val name = pairing.connections.value.firstOrNull { it.deviceId == deviceId }?.peerName.orEmpty()
                dev.bridgey.android.codes.CodeLinkRecord(this@MainActivity).save(dev.bridgey.android.codes.CodeLinkMac(deviceId, name))
            }
            pairing.stopCompanionAdvertising(deviceId, serviceUuid, linked)
        }
    }

    /** Android trusts a listener when it connects: reconnect it, then tell the Macs. */
    private fun companionLinked() {
        val bridgey = application as BridgeyApplication
        bridgey.codeAccess.linkChanged()
        dev.bridgey.android.codes.CodeLinkNotifier.dismiss(this)
        BridgeyNotificationListenerService.rebindForTrust(this)
        pairing.sendCodeStatus()
    }

    private fun requestCodeTest(limit: Int, useCloud: Boolean) {
        if (checkSelfPermission(Manifest.permission.READ_SMS) == PackageManager.PERMISSION_GRANTED) {
            smsGranted = true
            startCodeTest(limit, useCloud)
        } else {
            pendingCodeTest = limit to useCloud
            smsPermissionLauncher.launch(Manifest.permission.READ_SMS)
        }
    }

    private fun startCodeTest(limit: Int, useCloud: Boolean) {
        val bridgey = application as BridgeyApplication
        dev.bridgey.android.codes.CodeTestSession.start(
            this, limit, useCloud, BuildConfig.OTP_PROXY_URL, bridgey.updater.installedVersionName, bridgey.codeAccess,
        )
    }

    /** The test stopped or its run was deleted: ask Android to drop SMS access when Bridgey next restarts. */
    private fun finishCodeTest() {
        dev.bridgey.android.codes.CodeTestSession.cancel()
        releaseSmsAccess()
    }

    private fun releaseSmsAccess() {
        // Text messages keeps SMS access while it is on.
        if (::bridgeySettings.isInitialized && bridgeySettings.smsOn()) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            checkSelfPermission(Manifest.permission.READ_SMS) == PackageManager.PERMISSION_GRANTED
        ) {
            revokeSelfPermissionOnKill(Manifest.permission.READ_SMS)
        }
    }

    /** "Restart Bridgey": the revoke takes effect when the process ends; the launcher opens a fresh one. */
    private fun restartForPermissionRemoval() {
        releaseSmsAccess()
        dev.bridgey.android.codes.CodeTestSession.delete()
        val launch = packageManager.getLaunchIntentForPackage(packageName)?.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
        if (launch != null) startActivity(launch)
        finishAffinity()
        Runtime.getRuntime().exit(0)
    }

    /** Focus sync > Follow: Android's Do Not Disturb access page, where Bridgey RR is switched on. */
    private fun openDndAccessSettings() {
        runCatching { startActivity(Intent(Settings.ACTION_NOTIFICATION_POLICY_ACCESS_SETTINGS)) }
            .onFailure { openAppDetails() }
    }

    private fun openAppDetails() {
        startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null)))
    }

    /** While the presentation remote shows (and Settings allows it), the volume keys change slides. */
    override fun onKeyDown(keyCode: Int, event: android.view.KeyEvent): Boolean {
        val handler = VolumeKeyRouter.handler
        if (handler == null || !isVolumeKey(keyCode)) return super.onKeyDown(keyCode, event)
        if (event.repeatCount == 0) handler(keyCode == android.view.KeyEvent.KEYCODE_VOLUME_UP)
        return true
    }

    override fun onKeyUp(keyCode: Int, event: android.view.KeyEvent): Boolean =
        if (VolumeKeyRouter.handler != null && isVolumeKey(keyCode)) true else super.onKeyUp(keyCode, event)

    private fun isVolumeKey(keyCode: Int) =
        keyCode == android.view.KeyEvent.KEYCODE_VOLUME_UP || keyCode == android.view.KeyEvent.KEYCODE_VOLUME_DOWN

    private fun Intent.toRemoteTarget(): String? =
        if (action == RemoteShortcuts.ACTION_REMOTE_CONTROL) getStringExtra(RemoteShortcuts.EXTRA_DEVICE_ID)?.takeIf { it.isNotBlank() } else null

    private fun clearRemoteTarget() {
        remoteTarget = null
        setIntent(Intent(this, MainActivity::class.java))
    }

    private fun refreshPermissionState() {
        smsGranted = checkSelfPermission(Manifest.permission.READ_SMS) == PackageManager.PERMISSION_GRANTED
        appNotificationsEnabled = getSystemService(NotificationManager::class.java).areNotificationsEnabled()
        notificationAccessEnabled = NotificationAccess.isEnabled(this)
        readLogsGranted = checkSelfPermission(Manifest.permission.READ_LOGS) == PackageManager.PERMISSION_GRANTED
        batteryExempt = PowerFacts.ignoringBatteryOptimizations(this)
        dndAccess = getSystemService(NotificationManager::class.java).isNotificationPolicyAccessGranted
        // Text messages: a permission changed in App info reaches the Macs' status.
        if (::pairing.isInitialized) pairing.smsPermissionsChanged()
        // Calls window: the same for contacts, call history, Phone and the SIM list.
        if (::pairing.isInitialized) pairing.dialerPermissionsChanged()
        // Settings sync: a permission given just now ends "waiting for permission" on the Macs too.
        (application as? BridgeyApplication)?.syncPermissionsChanged()
        if (
            ::bridgeySettings.isInitialized && bridgeySettings.state.value.directCallsEnabled &&
            !hasCallIntegrationPermissions()
        ) {
            bridgeySettings.setDirectCallsEnabled(false)
            BridgeyNotificationListenerService.callPermissionsChanged()
        }
    }


    private fun requestAppNotifications() {
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            notificationPermission.ask(listOf(Manifest.permission.POST_NOTIFICATIONS), ::openAppNotificationSettings)
        } else {
            openAppNotificationSettings()
        }
    }

    private fun requestDirectCalls() {
        if (hasCallIntegrationPermissions()) {
            bridgeySettings.setDirectCallsEnabled(true)
            BridgeyNotificationListenerService.callPermissionsChanged()
        } else {
            callPermission.ask(CALL_INTEGRATION_PERMISSIONS.toList())
        }
    }

    private fun hasCallIntegrationPermissions(): Boolean =
        CALL_INTEGRATION_PERMISSIONS.all { checkSelfPermission(it) == PackageManager.PERMISSION_GRANTED }

    private fun openAppNotificationSettings() {
        startActivity(
            Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(Settings.EXTRA_APP_PACKAGE, packageName),
        )
    }

    /** The system's "Let Bridgey always run in the background?" dialog. */
    @android.annotation.SuppressLint("BatteryLife")
    private fun requestBatteryExemption() {
        val request = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:$packageName"))
        runCatching { startActivity(request) }.onFailure { openBatterySettings() }
    }

    /** App info, where phones such as OnePlus keep their own battery limits too. */
    private fun openBatterySettings() {
        runCatching {
            startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName")))
        }
    }

    private fun requestAddClipboardTile() {
        if (Build.VERSION.SDK_INT < 33) return
        val statusBar = getSystemService(android.app.StatusBarManager::class.java) ?: return
        statusBar.requestAddTileService(
            android.content.ComponentName(this, ClipboardTileService::class.java),
            getString(R.string.tile_label),
            android.graphics.drawable.Icon.createWithResource(this, R.drawable.ic_bridgey_notification),
            mainExecutor,
        ) { result ->
            if (
                result == android.app.StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ADDED ||
                result == android.app.StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ALREADY_ADDED
            ) {
                (application as BridgeyApplication).uiPreferences.setTileAdded(true)
            }
        }
    }

    private fun exportDiagnostics() {
        val report = pairing.diagnosticsReport()
        val diagnosticsDirectory = File(cacheDir, "diagnostics")
        val reportFile = runCatching {
            check(diagnosticsDirectory.exists() || diagnosticsDirectory.mkdirs())
            File(diagnosticsDirectory, "Bridgey-Diagnostics.json").apply {
                writeText(report, Charsets.UTF_8)
            }
        }.getOrElse {
            android.widget.Toast.makeText(this, R.string.diagnostics_export_failed, android.widget.Toast.LENGTH_LONG).show()
            return
        }
        val reportUri = FileProvider.getUriForFile(
            this,
            "$packageName.fileprovider",
            reportFile,
        )
        startActivity(Intent.createChooser(
            Intent(Intent.ACTION_SEND).apply {
                type = "application/json"
                putExtra(Intent.EXTRA_SUBJECT, getString(R.string.diagnostics_export_subject))
                putExtra(Intent.EXTRA_STREAM, reportUri)
                clipData = ClipData.newUri(contentResolver, getString(R.string.diagnostics_export_subject), reportUri)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            },
            getString(R.string.diagnostics_export_title),
        ))
    }
}

@Composable
private fun UnsupportedProfile() = ScreenBackdrop(bandHeight = 0.dp) {
    Column(Modifier.fillMaxSize().statusBarsPadding().padding(28.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(stringResource(R.string.brand_name), style = MaterialTheme.typography.headlineLarge)
        Text(stringResource(R.string.profile_duplicate_title), style = MaterialTheme.typography.titleLarge, modifier = Modifier.semantics { heading() })
        Text(stringResource(R.string.profile_duplicate_body), color = BridgeyTheme.colors.onSurfaceVariant)
    }
}

/** Status texts from the coordinator that report progress or success: the stream already shows those. */
private val QuietStatuses = listOf(
    R.string.status_delivered, R.string.status_sending, R.string.ping_status_delivered, R.string.quick_media_done, R.string.quick_link_delivered,
)

internal val PermissionOrder = listOf(
    listOf(BridgeyFeature.CLIPBOARD),
    listOf(BridgeyFeature.FILES),
    listOf(BridgeyFeature.NOTIFICATIONS),
    listOf(BridgeyFeature.SMS),
    listOf(BridgeyFeature.CALLS),
    listOf(BridgeyFeature.CALL_QUIET),
    listOf(BridgeyFeature.DIALER),
    listOf(BridgeyFeature.CONTACTS_SYNC),
    listOf(BridgeyFeature.CALL_HISTORY_SYNC),
    listOf(BridgeyFeature.MEDIA),
    listOf(BridgeyFeature.REMOTE_INPUT),
    listOf(BridgeyFeature.SCREEN_CONTROL),
    listOf(BridgeyFeature.MAC_ACTIONS),
    listOf(BridgeyFeature.CAMERA),
    listOf(BridgeyFeature.SCREEN),
    listOf(BridgeyFeature.FIND_DEVICE, BridgeyFeature.PING),
    listOf(BridgeyFeature.LINKS),
    listOf(BridgeyFeature.BATTERY),
)

@Composable
private fun BridgeyApp(
    discovery: NsdDiscoveryService,
    pairing: PairingCoordinator,
    settings: BridgeySettings,
    updater: AppUpdater,
    updateAll: dev.bridgey.android.updates.UpdateAllCoordinator,
    activityLog: ActivityLog,
    uiPreferences: UiPreferences,
    remoteInput: RemoteInputController,
    remotePreferences: RemoteInputPreferences,
    remoteTarget: String?,
    onRemoteTargetHandled: () -> Unit,
    settingsTarget: String?,
    onSettingsTargetHandled: () -> Unit,
    folderQuestion: String?,
    onFolderQuestionHandled: () -> Unit,
    onDeviceNameChanged: (String) -> Unit,
    appNotificationsEnabled: Boolean,
    notificationAccessEnabled: Boolean,
    readLogsGranted: Boolean,
    batteryExempt: Boolean,
    dndAccess: Boolean,
    onOpenDndAccess: () -> Unit,
    onRequestBatteryExemption: () -> Unit,
    onOpenBatterySettings: () -> Unit,
    onTurnOff: () -> Unit,
    onRequestAppNotifications: () -> Unit,
    onOpenAppNotificationSettings: () -> Unit,
    onOpenNotificationAccessSettings: () -> Unit,
    onRequestDirectCalls: () -> Unit,
    onExportDiagnostics: () -> Unit,
    onAddTile: () -> Unit,
    codes: CodesHooks,
    setup: SetupHooks,
    agentHooks: AgentHooks,
    showOnboarding: Boolean,
    onOnboardingComplete: () -> Unit,
) {
    val peers by discovery.peers.collectAsStateWithLifecycle()
    val pairingState by pairing.state.collectAsStateWithLifecycle()
    val pairingFlow by pairing.pairingFlow.collectAsStateWithLifecycle()
    val pairingRequest by pairing.pairingRequest.collectAsStateWithLifecycle()
    val armedSeconds by pairing.armedRemainingSeconds.collectAsStateWithLifecycle()
    val connections by pairing.connections.collectAsStateWithLifecycle()
    val fileTransfers by pairing.fileTransfers.collectAsStateWithLifecycle()
    val phoneRinging by pairing.phoneRinging.collectAsStateWithLifecycle()
    val trustedDevices by pairing.trustedDevices.collectAsStateWithLifecycle()
    val receivedLink by pairing.quickActions.receivedLink.collectAsStateWithLifecycle()
    val media by pairing.quickActions.media.collectAsStateWithLifecycle()
    val deviceMedia by pairing.deviceMedia.collectAsStateWithLifecycle()
    val macCatalogs by pairing.macActions.catalogs.collectAsStateWithLifecycle()
    val macLive by pairing.macActions.live.collectAsStateWithLifecycle()
    // Share screen with other devices: the hub lives in the application (absent in previews and tests).
    val screenHub = (LocalContext.current.applicationContext as? BridgeyApplication)?.takeIf { it.isPrimaryUser }?.screenShare
    val screenState by (screenHub?.state ?: remember { kotlinx.coroutines.flow.MutableStateFlow(dev.bridgey.android.screen.ScreenShareState()) })
        .collectAsStateWithLifecycle()
    val macRunning by pairing.macActions.running.collectAsStateWithLifecycle()
    val healthTick by pairing.health.changes.collectAsStateWithLifecycle()
    val settingsState by settings.state.collectAsStateWithLifecycle()
    val presenceRevision by pairing.presenceRevision.collectAsStateWithLifecycle()
    val updateState by updater.state.collectAsStateWithLifecycle()
    val updateRun by updateAll.state.collectAsStateWithLifecycle()
    val updateOverview by updateAll.overview.collectAsStateWithLifecycle()
    val autoUpdate by updateAll.auto.collectAsStateWithLifecycle()
    var updateAllSheet by rememberSaveable { mutableStateOf(false) }
    val activity by activityLog.items.collectAsStateWithLifecycle()
    val showPreviews by uiPreferences.showPreviews.collectAsStateWithLifecycle()
    val tileAdded by uiPreferences.tileAdded.collectAsStateWithLifecycle()
    val remotePrefs by remotePreferences.state.collectAsStateWithLifecycle()
    val reconnectStates by pairing.reconnectStates.collectAsStateWithLifecycle()
    val rediscover by pairing.rediscover.collectAsStateWithLifecycle()
    val batteryPromptShown by uiPreferences.batteryPromptShown.collectAsStateWithLifecycle()
    val codeAccessStatus by codes.access.status.collectAsStateWithLifecycle()
    val companionLink by codes.linker.state.collectAsStateWithLifecycle()
    val codeModelState = codes.model?.state?.collectAsStateWithLifecycle()?.value ?: dev.bridgey.android.codes.CodeModelState.NotBuilt
    val codeTestState by dev.bridgey.android.codes.CodeTestSession.state.collectAsStateWithLifecycle()
    val syncUi by pairing.settingsSync.ui.collectAsStateWithLifecycle()
    // Accounts: absent in tests, and hidden in a build whose library has none.
    val account = (LocalContext.current.applicationContext as? BridgeyApplication)?.accountOrNull
    val accountState by (account?.state ?: remember { kotlinx.coroutines.flow.MutableStateFlow(dev.bridgey.android.account.AccountUiState()) })
        .collectAsStateWithLifecycle()
    var permissionPrompt by remember { mutableStateOf<PermissionPrompt?>(null) }
    var pairDialog by rememberSaveable { mutableStateOf(false) }
    // Remote pairing by invite: null hidden, "" the paste field, else the link that opened Bridgey.
    var inviteDialog by rememberSaveable { mutableStateOf<String?>(null) }
    var forwardChanges by remember { mutableStateOf(0) }
    var presetsFor by rememberSaveable { mutableStateOf<String?>(null) }
    var askOpen by remember { mutableStateOf<Pair<String, String>?>(null) }
    val agentChanges by pairing.agents.changes.collectAsStateWithLifecycle()
    val agentPaired by pairing.agentPaired.collectAsStateWithLifecycle()
    var forgetting by remember { mutableStateOf<DeviceRing?>(null) }
    val targetPick = rememberSaveable(saver = dev.bridgey.android.ui.TargetPick.Saver) { dev.bridgey.android.ui.TargetPick() }
    var pickedTarget by targetPick::deviceId
    val pageActivity = androidx.activity.compose.LocalActivity.current
    androidx.lifecycle.compose.LifecycleStartEffect(targetPick) {
        targetPick.started()
        onStopOrDispose { targetPick.stopped(rotating = pageActivity?.isChangingConfigurations == true) }
    }
    val snackbar = remember { SnackbarHostState() }
    val snackbarScope = androidx.compose.runtime.rememberCoroutineScope()
    // A greyed action on a device page answers a tap with the reason.
    val explain: (String) -> Unit = { reason ->
        snackbarScope.launch {
            snackbar.currentSnackbarData?.dismiss()
            snackbar.showSnackbar(reason)
        }
    }
    val stack = rememberBackStack(if (showOnboarding) listOf(Route.Home, Route.Setup) else listOf(Route.Home))
    val uriHandler = LocalUriHandler.current
    val context = LocalContext.current
    val (tailscaleState, tailscaleActions) = dev.bridgey.android.ui.rememberTailscaleSetup()
    // Setup on screen: Update all devices automatically waits (busy "setup") while Bridgey is in front with it.
    val setupOpen = Route.Setup in stack.entries
    androidx.lifecycle.compose.LifecycleStartEffect(setupOpen) {
        val app = context.applicationContext as BridgeyApplication
        app.setupShowing.value = setupOpen
        onStopOrDispose { app.setupShowing.value = false }
    }

    // Time moves on: "Now" becomes a time, Today becomes Yesterday.
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(Unit) {
        activityLog.prune()
        while (true) {
            delay(30_000)
            now = System.currentTimeMillis()
        }
    }
    LaunchedEffect(activity) { now = System.currentTimeMillis() }

    // Problems reported by the coordinator (clipboard empty, not connected, ...) show once as a snackbar.
    LaunchedEffect(pairing) {
        merge(pairing.clipboardStatus.drop(1), pairing.pingStatus.drop(1), pairing.quickActions.status.drop(1))
            .filterNotNull()
            .collect { status ->
                if (QuietStatuses.none { context.getString(it) == status }) {
                    snackbar.currentSnackbarData?.dismiss()
                    snackbar.showSnackbar(status)
                }
            }
    }

    // Mac actions: refusals, timeouts and finished apps or Shortcuts show once as a snackbar.
    LaunchedEffect(pairing) {
        pairing.macActions.status.drop(1).filterNotNull().collect { status ->
            val catalog = pairing.macActions.catalogs.value[status.deviceId]
            val name = pairing.trustedDevices.value.firstOrNull { it.id == status.deviceId }?.name ?: "Mac"
            macActionMessage(context, status, catalog?.entry(status.actionId)?.title, name)?.let { message ->
                snackbar.currentSnackbarData?.dismiss()
                snackbar.showSnackbar(message)
            }
        }
    }

    val connected = pairingState as? PairingState.Connected
    val guests by pairing.guests.collectAsStateWithLifecycle()
    val guestAsks by pairing.guestAsks.collectAsStateWithLifecycle()
    val guestText by pairing.guestText.collectAsStateWithLifecycle()
    val rings = remember(trustedDevices, peers, connections, pairingFlow, reconnectStates, guests, now) {
        deviceRings(trustedDevices, peers, connections, pairingFlow, reconnectStates)
            .map { ring -> guests[ring.deviceId]?.let { ring.copy(guest = dev.bridgey.android.ui.guestLeft(it, now)) } ?: ring }
    }
    // "Look for devices again": "Looking for devices…", then who answered and who did not.
    LaunchedEffect(rediscover) {
        when (val result = rediscover) {
            RediscoverState.Running -> {
                snackbar.currentSnackbarData?.dismiss()
                snackbar.showSnackbar(context.getString(R.string.rediscover_looking))
            }
            is RediscoverState.Done -> {
                snackbar.currentSnackbarData?.dismiss()
                pairing.clearRediscover()
                snackbar.showSnackbar(rediscoverMessage(context, result))
            }
            null -> Unit
        }
    }
    fun reconnectCard(ring: DeviceRing?): LiveCard.Reconnecting? {
        if (ring?.canRetry != true) return null
        val retry = ring.reconnect ?: return null
        if (retry.disconnectedByUser) return null
        val seen = retry.lastSeenMillis?.let {
            lastSeenText(it, now, java.time.ZoneId.systemDefault(), java.util.Locale.getDefault(), android.text.format.DateFormat.is24HourFormat(context))
        }
        return LiveCard.Reconnecting(ring.deviceId!!, ring.name, seen, retry.struggling)
    }
    val homeSuggestion = remember(connections, trustedDevices, settingsState, presenceRevision) {
        pairing.suggestedDevice(BridgeyFeature.CLIPBOARD)
    }
    val target = sendTarget(rings, pickedTarget ?: homeSuggestion.deviceId)
    // The send bar's pick is the coordinator's target for actions without an explicit device.
    LaunchedEffect(target?.deviceId) { pairing.selectDevice(target?.deviceId) }
    fun connectionOf(deviceId: String?): DeviceConnection? = connections.firstOrNull { it.deviceId == deviceId }
    fun availableWith(deviceId: String?): Set<BridgeyFeature> {
        val connection = connectionOf(deviceId) ?: return emptySet()
        // This phone starts nothing towards an agent.
        if (trustedDevices.any { it.id == connection.deviceId && it.isAgent }) return emptySet()
        return BridgeyFeature.entries.filter { settings.isEnabled(it, connection.deviceId) && connection.state.remoteFeatures[it] != false }.toSet()
    }

    val nameFor: (ActivityItem) -> String = { item ->
        rings.firstOrNull { it.deviceId != null && it.deviceId == item.deviceId }?.name
            ?: item.deviceName.ifBlank { context.getString(R.string.stream_file_unnamed) }
    }
    val updateAllState = dev.bridgey.android.ui.UpdateAllUiState(
        plan = updateOverview.plan,
        run = updateRun.run,
        now = updateRun.now,
        devices = updateOverview.devices,
        remoteStart = settingsState.updatesRemoteStart,
        auto = autoUpdate,
    )
    val updateAllActions = dev.bridgey.android.ui.UpdateAllActions(
        open = { updateAllSheet = true },
        start = updateAll::runUpdateAll,
        retry = updateAll::retry,
        later = updateAll::later,
        dismiss = updateAll::dismiss,
        close = { updateAllSheet = false },
        setRemoteStart = settings::setUpdatesRemoteStart,
        setAuto = settings::setUpdatesAutoAll,
    )
    val homeLive = buildList<LiveCard> {
        // A Mac asked to pair while this phone was not taking pairings, or Allow pairing is counting down.
        pairingRequest?.let { add(LiveCard.PairingRequest(it)) } ?: armedSeconds.takeIf { it > 0 }?.let { add(LiveCard.PairingReady(it)) }
        if (updateAllState.offered) add(LiveCard.UpdateAll(updateAllState))
        reconnectCard(target)?.let(::add)
        // Both name the device they came from, whichever one the send bar aims at.
        if (phoneRinging) {
            val from = pairing.phoneRingingDeviceId
            add(LiveCard.Ringing(rings.firstOrNull { it.deviceId != null && it.deviceId == from }?.name ?: connected?.peerName ?: context.getString(R.string.brand_name)))
        }
        // It stays when its sender disconnects; turning Links off for that device clears it.
        guestAsks.forEach { add(LiveCard.GuestFile(it)) }
        guestText?.let { add(LiveCard.GuestText(it)) }
        receivedLink?.let { add(LiveCard.Link(it.url, it.deviceName)) }
        addAll(transferCards(fileTransfers))
    }
    // The target's media on Home while it plays. The media state belongs to the selected device, so both must agree.
    val homeMediaOn = target != null && connected?.deviceId == target.deviceId && BridgeyFeature.MEDIA in availableWith(target.deviceId)
    var mediaPlayedAt by remember(target?.deviceId) { mutableLongStateOf(0L) }
    LaunchedEffect(target?.deviceId, homeMediaOn && media.playing) {
        while (homeMediaOn && media.playing) {
            mediaPlayedAt = System.currentTimeMillis()
            delay(30_000)
        }
    }
    val homeMedia = homeMediaOn && media.ready && dev.bridgey.android.ui.showsHomeMedia(media.playing, mediaPlayedAt, now)
    val homeArtwork = remember(homeMedia, media.artwork) { if (homeMedia) decodeArtwork(media.artwork) else null }
    val homeScope = rememberCoroutineScope()
    var clipboardDeliveries by remember { mutableIntStateOf(0) }
    fun sendBlockFor(feature: BridgeyFeature): dev.bridgey.android.ui.SendBlock? {
        val connection = connectionOf(target?.deviceId)
        return dev.bridgey.android.ui.sendBlock(
            target,
            connected = connection != null,
            here = settings.isEnabled(feature, target?.deviceId),
            there = connection?.state?.remoteFeatures?.get(feature) != false,
        )
    }
    val folderUi = rememberFolderUi(pairing, settings, snackbar, { stack.push(Route.Places) }, folderQuestion, onFolderQuestionHandled)
    fun liveActionsFor(deviceId: String?) = LiveActions(
        cancelTransfer = pairing::cancelFileTransfer,
        cancelAllTransfers = { pairing.cancelFileTransfer() },
        retryTransfer = pairing::retryFileTransfer,
        cancelTransfers = pairing::cancelFileTransfers,
        dismissTransfer = pairing::dismissTransfer,
        openLink = pairing.quickActions::openLink,
        dismissLink = pairing.quickActions::dismissLink,
        stopRinging = pairing::stopFinding,
        media = { action, value -> pairing.quickActions.request(BridgeyFeature.MEDIA, action, value, deviceId) },
        retryDevice = pairing::retryNow,
        answerFolder = folderUi.showQuestion,
        allowPairing = pairing::armPairing,
        dismissPairingRequest = pairing::dismissPairingRequest,
        stopPairing = pairing::disarmPairing,
        updateAll = updateAllActions,
        answerGuestFile = pairing::answerGuestFile,
        acceptAllFromGuest = { pairing.acceptAllFromGuest(it, on = true) },
        guestTextDone = pairing::guestTextDone,
    )
    val liveActions = liveActionsFor(null)
    fun cardsOf(deviceId: String): List<LiveCard> = dev.bridgey.android.ui.deviceLiveCards(
        homeLive, deviceId, ringing = pairing.phoneRingingDeviceId == deviceId, linkFrom = receivedLink?.deviceId,
    )
    // Files 2.0: the in-app attach sheet is the main way to send; the system pickers are its Browse… fallback.
    val attach = rememberAttachUi(pairing, snackbar)
    val readClipboard = {
        val clipboard = context.getSystemService(ClipboardManager::class.java)
        clipboard.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString().orEmpty()
    }

    // A bridgey://pair link: "Pair with <name>?".
    LaunchedEffect(agentHooks.inviteLink) {
        val link = agentHooks.inviteLink ?: return@LaunchedEffect
        inviteDialog = link
        agentHooks.onInviteHandled()
    }
    // Paired by invite: straight to the agent's permissions, with the presets.
    LaunchedEffect(agentPaired) {
        val deviceId = agentPaired ?: return@LaunchedEffect
        presetsFor = deviceId
        stack.push(Route.Device(deviceId))
        pairing.agentPairedHandled()
    }
    // An agent notification: its page, and the question in a dialog when it is still open.
    LaunchedEffect(agentHooks.open, rings) {
        val open = agentHooks.open ?: return@LaunchedEffect
        val deviceId = open.first
        val askId = open.second
        if (rings.none { it.deviceId == deviceId }) return@LaunchedEffect
        stack.push(Route.Device(deviceId))
        askId?.let { askOpen = deviceId to it }
        agentHooks.onOpenHandled()
    }

    // A device page whose device was forgotten closes.
    LaunchedEffect(rings) {
        stack.removeWhere { route ->
            (route is Route.Device && rings.none { it.deviceId == route.deviceId }) ||
                (route is Route.Remote && rings.none { it.deviceId == route.deviceId })
        }
    }

    val searchHost = remember { dev.bridgey.android.ui.search.SettingsSearchHost() }

    /**
     * Opens a Settings section where it lives now: its group's page, scrolled to its card (setup's links, permission
     * prompts, notifications). [push] keeps the page below; otherwise the Settings home sits below it.
     */
    fun showSection(section: SettingsSection, push: Boolean = true) {
        val route = settingsRoute(section)
        section.anchorRes?.let { searchHost.open(route.key, context.getString(it), scope = section.card.key) }
        if (push) stack.push(route) else stack.openSettings(route)
    }

    /** Opens the card that holds a device's choice, at that device's chip or, while the chips are hidden, its switch. */
    fun showDeviceChoice(choice: dev.bridgey.android.ui.DeviceChoice, deviceId: String) {
        val route = settingsRoute(choice.card.group)
        searchHost.open(route.key, context.getString(choice.titleRes), scope = deviceId, fallback = context.getString(choice.switchRes), fallbackScope = choice.card.key)
        stack.push(route)
    }

    // The Mac's "Link this phone to the Mac" notification: Notifications and calls, at Codes from messages, and the
    // link starts. Back goes to the Settings home.
    LaunchedEffect(codes.linkRequest) {
        if (codes.linkRequest == null) return@LaunchedEffect
        val route = settingsRoute(SettingsSection.NOTIFICATIONS)
        searchHost.open(route.key, context.getString(R.string.codes_title), scope = dev.bridgey.android.ui.SettingsCard.CODES.key)
        stack.openSettings(route)
        codes.linker.start()
        codes.onLinkRequestHandled()
    }

    // The Code reader test reached its report: ask Android to drop SMS access at the next restart.
    LaunchedEffect(codeTestState is dev.bridgey.android.codes.CodeTestState.Report) {
        // Text messages keeps SMS access while it is on.
        if (codeTestState is dev.bridgey.android.codes.CodeTestState.Report && android.os.Build.VERSION.SDK_INT >= 33 &&
            context.checkSelfPermission(Manifest.permission.READ_SMS) == PackageManager.PERMISSION_GRANTED && !settings.smsOn()
        ) {
            context.revokeSelfPermissionOnKill(Manifest.permission.READ_SMS)
        }
    }

    // The launcher's Remote control quick action opens that Mac's remote.
    LaunchedEffect(remoteTarget) {
        val deviceId = remoteTarget ?: return@LaunchedEffect
        if (rings.any { it.deviceId == deviceId }) stack.push(Route.Remote(deviceId))
        onRemoteTargetHandled()
    }

    // Settings sync, first connect with a Mac: asked once, in the app.
    syncUi.questions.firstOrNull()?.let { question ->
        dev.bridgey.android.ui.FirstConnectQuestion(
            question.deviceName.takeUnless { question.forList },
            onUse = { pairing.settingsSync.answer(question.deviceId, use = true) },
            onKeep = { pairing.settingsSync.answer(question.deviceId, use = false) },
        )
    }

    // A notification opens its Settings page, e.g. the update notification opens Updates.
    LaunchedEffect(settingsTarget) {
        val target = settingsTarget ?: return@LaunchedEffect
        val section = SettingsDeepLink.section(target)
        if (target == SettingsDeepLink.PERMISSIONS) stack.openSettings(Route.Permissions)
        else if (target == SettingsDeepLink.ACCOUNT) { if (account != null && Route.Account !in stack.entries) { if (Route.Setup in stack.entries) stack.push(Route.Account) else stack.openSettings(Route.Account) } }
        else if (target == SettingsDeepLink.PLACES) stack.openSettings(Route.Places)
        else if (target == SettingsDeepLink.HOME) { if (Route.Setup !in stack.entries) while (stack.pop()) Unit }
        else if (section != null) showSection(section, push = false)
        onSettingsTargetHandled()
    }

    // A device wants to join, or offers its list: the question comes before anything else.
    val accountAsks = accountState.approval != null || accountState.invitation?.again == false
    LaunchedEffect(accountAsks) { if (accountAsks && Route.Setup !in stack.entries && Route.Account !in stack.entries) stack.push(Route.Account) }
    val accountOpen = Route.Account in stack.entries
    var accountWasOpen by remember { mutableStateOf(false) }
    LaunchedEffect(accountOpen) {
        // Only on closing: a sign-in that comes back from the browser starts before the page opens.
        if (!accountOpen && accountWasOpen) account?.left()
        accountWasOpen = accountOpen
    }

    var quietPhoneAccess by remember { mutableStateOf(context.checkSelfPermission(Manifest.permission.READ_PHONE_STATE) == PackageManager.PERMISSION_GRANTED) }
    // Quiet media also needs notification access: asked once Android's phone dialog has been answered.
    var quietAccessNext by remember { mutableStateOf(false) }
    val quietPhonePermission = PermissionAsk.remembered { _, _ ->
        quietPhoneAccess = context.checkSelfPermission(Manifest.permission.READ_PHONE_STATE) == PackageManager.PERMISSION_GRANTED
        dev.bridgey.android.media.CallQuietSources.permissionsChanged()
        if (quietAccessNext) permissionPrompt = PermissionPrompt.NotificationForwarding
        quietAccessNext = false
    }
    val quietLifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current
    androidx.compose.runtime.DisposableEffect(quietLifecycle) {
        val observer = androidx.lifecycle.LifecycleEventObserver { _, event ->
            if (event == androidx.lifecycle.Lifecycle.Event.ON_RESUME) {
                quietPhoneAccess = context.checkSelfPermission(Manifest.permission.READ_PHONE_STATE) == PackageManager.PERMISSION_GRANTED
                dev.bridgey.android.media.CallQuietSources.permissionsChanged()
            }
        }
        quietLifecycle.lifecycle.addObserver(observer)
        onDispose { quietLifecycle.lifecycle.removeObserver(observer) }
    }

    val onSetGlobalFeature: (BridgeyFeature, Boolean) -> Unit = { feature, enabled ->
        featuresBehind(feature).forEach { settings.setGlobal(it, enabled) }
        if (feature == BridgeyFeature.CALL_QUIET && enabled && !quietPhoneAccess) quietPhonePermission.ask(listOf(Manifest.permission.READ_PHONE_STATE))
        if (feature == BridgeyFeature.FIND_DEVICE && !enabled) pairing.stopFinding()
        if (feature == BridgeyFeature.CALLS && !enabled) {
            settings.setDirectCallsEnabled(false)
            BridgeyNotificationListenerService.callPermissionsChanged()
        }
    }

    // Notification history: on this phone only (ui/NotificationHistoryHost.kt). The app to show when an alert's row opens it.
    val notificationHistory = (context.applicationContext as BridgeyApplication).notificationHistory
    val historyChoices by notificationHistory.choices.collectAsStateWithLifecycle()
    var historyApp by rememberSaveable { mutableStateOf<String?>(null) }
    val openNotificationHistory: (String?) -> Unit = { app -> historyApp = app; stack.push(Route.NotificationHistory) }
    val timeline = dev.bridgey.android.ui.rememberTimelineActions(
        log = activityLog,
        settings = settings,
        settingsApplications = settingsState.notificationApplications,
        disabledApplications = settingsState.disabledNotificationPackages,
        snackbar = snackbar,
        devicePages = rings.mapNotNullTo(HashSet()) { ring -> ring.deviceId.takeIf { ring.trusted } },
        notificationAccess = notificationAccessEnabled,
        turnOnNotificationAccess = { permissionPrompt = PermissionPrompt.NotificationForwarding },
        copied = pairing::linkCopied,
        openDevice = { stack.push(Route.Device(it)) },
        openUpdates = { updateAllSheet = true },
        openCodes = {
            val route = settingsRoute(SettingsSection.NOTIFICATIONS)
            searchHost.open(route.key, context.getString(R.string.codes_title), scope = dev.bridgey.android.ui.SettingsCard.CODES.key)
            stack.push(route)
        },
        openNotificationApps = { stack.push(Route.NotificationApps) },
        historyOn = historyChoices.on,
        openHistory = openNotificationHistory,
    )

    val animatorScale = rememberAnimatorScale()
    val motion = remember(animatorScale) { resolveMotion(animatorScale) }
    CompositionLocalProvider(LocalMotion provides motion, LocalShowPreviews provides showPreviews, dev.bridgey.android.ui.search.LocalSettingsSearch provides searchHost) {
        MotionNavHost(stack) { route ->
            when (route) {
                Route.Home -> HomeScreen(
                    state = HomeState(
                        rings = rings,
                        target = target,
                        targetDetail = target?.deviceId?.let(pairing::deviceActivityShort),
                        clipboardBlock = sendBlockFor(BridgeyFeature.CLIPBOARD),
                        filesBlock = sendBlockFor(BridgeyFeature.FILES),
                        clipboardDeliveries = clipboardDeliveries,
                        activity = activity,
                        live = if (homeMedia) homeLive + LiveCard.Media(media, homeArtwork) else homeLive,
                        canSendClipboard = target != null && BridgeyFeature.CLIPBOARD in availableWith(target.deviceId),
                        canAttach = target != null && dev.bridgey.android.ui.canStart(
                            BridgeyFeature.FILES, availableWith(target.deviceId), filesWait = target.deviceId?.let(pairing::filesCanWaitFor) == true,
                        ),
                        now = now,
                        rediscovering = rediscover == RediscoverState.Running,
                    ),
                    actions = HomeActions(
                        openSettings = { stack.push(Route.Settings) },
                        openClipboard = { stack.push(Route.ClipboardHistory) },
                        openNotificationHistory = { openNotificationHistory(null) },
                        openDevice = { ring -> ring.deviceId?.let { stack.push(Route.Device(it)) } },
                        pairRing = { ring -> ring.peer?.host?.let { pairing.pair(it, ring.peer.port ?: 42_458, ring.peer.deviceNameHint, ring.peer.deviceIdHint, ring.peer.addresses) } ?: run { pairDialog = true } },
                        addDevice = { pairDialog = true },
                        pickTarget = { pickedTarget = it; pairing.selectDevice(it) },
                        sendClipboard = {
                            pairing.sendClipboard(target?.deviceId) { result ->
                                if (result == ClipboardSendResult.DELIVERED) homeScope.launch { clipboardDeliveries++ }
                            }
                        },
                        attach = { attach.open(target?.deviceId) },
                        explainBlock = { feature, block ->
                            homeScope.launch {
                                snackbar.currentSnackbarData?.dismiss()
                                snackbar.showSnackbar(dev.bridgey.android.ui.sendBlockMessage(context, feature, block, target?.name.orEmpty()))
                            }
                        },
                        lookForDevices = pairing::lookForDevices,
                        live = liveActions,
                        timeline = timeline,
                    ),
                    snackbar = snackbar,
                    deviceName = nameFor,
                )
                is Route.Device -> {
                    val ring = rings.firstOrNull { it.deviceId == route.deviceId }
                    if (ring?.isAgent == true) {
                        AgentRoute(ring, pairing, connectionOf(ring.deviceId) != null, presetsFor == ring.deviceId, now, agentChanges,
                            back = { if (presetsFor == ring.deviceId) presetsFor = null; stack.pop() },
                            forget = { forgetting = ring },
                            live = cardsOf(route.deviceId), liveActions = liveActionsFor(route.deviceId),
                            sendFile = { attach.open(route.deviceId) }, explain = explain, snackbar = snackbar)
                        return@MotionNavHost
                    }
                    // A device page aims its own actions at its device; Home's target stays as it is.
                    if (ring != null) {
                        val connection = connectionOf(ring.deviceId)
                        val isConnected = connection != null
                        val guest = guests[route.deviceId]
                        // A guest that knows guests takes text to read; the composer sends that in place of the clipboard.
                        val guestTakesText = guest?.takesText == true && isConnected && !guest.ending
                        val available = availableWith(ring.deviceId) + if (guestTakesText) setOf(BridgeyFeature.CLIPBOARD) else emptySet()
                        val media = deviceMedia[route.deviceId] ?: MacMediaState()
                        val artwork = remember(media.artwork) { decodeArtwork(media.artwork) }
                        val deviceLive = buildList<LiveCard> {
                            if (!isConnected) reconnectCard(ring)?.let(::add)
                            if (BridgeyFeature.MEDIA in available) add(LiveCard.Media(media, artwork))
                            addAll(cardsOf(route.deviceId))
                        }
                        val (enabledApps, _) = notificationAppCounts(settingsState.notificationApplications, settingsState.disabledNotificationPackages)
                        DeviceScreen(
                            state = DeviceState(
                                ring = ring,
                                battery = connection?.state?.battery,
                                connected = isConnected,
                                available = available,
                                ringing = isConnected && (connection?.state?.ringing == true || phoneRinging && pairing.phoneRingingDeviceId == route.deviceId),
                                permissions = PermissionOrder.filter { features -> features.all(BuildGates::featureBuilt) }.map { features ->
                                    val deviceId = ring.deviceId!!
                                    PermissionRow(
                                        features = features,
                                        checked = features.any { settings.isEnabled(it, deviceId) },
                                        globallyOff = features.all { settingsState.globalFeatures[it] == false },
                                        remotelyOff = isConnected && features.all { connection?.state?.remoteFeatures?.get(it) == false },
                                    )
                                },
                                notificationAccess = notificationAccessEnabled,
                                notificationAppsEnabled = enabledApps,
                                autoClipboard = settings.isAutoClipboardEnabled(ring.deviceId),
                                autoClipboardGlobalOn = settingsState.autoClipboardGlobal,
                                activity = activity,
                                live = deviceLive,
                                now = now,
                                macActions = ring.deviceId?.takeIf { it in macLive && BridgeyFeature.MAC_ACTIONS in available }?.let { macCatalogs[it] },
                                runningActions = macRunning.filter { it.first == ring.deviceId }.map { it.second }.toSet(),
                                health = remember(healthTick, now, ring.deviceId, isConnected) { ring.deviceId?.let(pairing::healthOf) },
                                screen = screenState.takeIf { it.deviceId == ring.deviceId },
                                byInvite = ring.deviceId?.let(pairing::pairedByInvite) == true,
                                mayForward = remember(ring.deviceId, forwardChanges) { ring.deviceId?.takeIf(pairing::canForward)?.let { pairing.forwardFacts(it).mayForward } },
                                sync = ring.deviceId?.let { id ->
                                    dev.bridgey.android.ui.DeviceSyncState(
                                        on = syncUi.switches.devices[id] != false,
                                        globalOn = syncUi.switches.enabled,
                                        offRemote = isConnected && id in syncUi.offOn,
                                    )
                                },
                                blocked = BridgeyFeature.entries.mapNotNull { feature ->
                                    dev.bridgey.android.ui.actionBlock(
                                        connected = isConnected,
                                        onEverywhere = settingsState.globalFeatures[feature] != false,
                                        onForDevice = settings.isEnabled(feature, route.deviceId),
                                        onThere = connection?.state?.remoteFeatures?.get(feature) != false,
                                    )?.takeUnless { guestTakesText && feature == BridgeyFeature.CLIPBOARD }?.let { feature to it }
                                }.toMap(),
                                guest = guest,
                                filesWait = pairing.filesCanWaitFor(route.deviceId),
                            ),
                            actions = DeviceActions(
                                back = { stack.pop() },
                                forget = { forgetting = ring },
                                disconnect = { ring.deviceId?.let(pairing::disconnectByUser) },
                                guest = dev.bridgey.android.ui.GuestActions(
                                    extend = { pairing.extendGuest(route.deviceId) },
                                    end = { pairing.endGuest(route.deviceId); stack.pop() },
                                    acceptAll = { pairing.acceptAllFromGuest(route.deviceId, it) },
                                ),
                                connect = { ring.deviceId?.let(pairing::retryNow) },
                                sendFile = { attach.open(ring.deviceId) },
                                ping = { pairing.sendPing(ring.deviceId) },
                                find = { pairing.findMac(ring.deviceId) },
                                stopFind = { ring.deviceId?.let(pairing::stopFinding) ?: pairing.stopFinding() },
                                setPermission = { features, enabled ->
                                    val deviceId = ring.deviceId!!
                                    features.forEach { settings.setForDevice(deviceId, it, enabled) }
                                    if (BridgeyFeature.FIND_DEVICE in features && !enabled && isConnected) pairing.stopFinding(deviceId)
                                },
                                notificationAccess = {
                                    if (notificationAccessEnabled) onOpenNotificationAccessSettings()
                                    else permissionPrompt = PermissionPrompt.NotificationForwarding
                                },
                                sendClipboard = { pairing.sendClipboard(ring.deviceId) },
                                sendText = { text, done ->
                                    pairing.sendText(text, deviceId = ring.deviceId) { done(it == ClipboardSendResult.DELIVERED) }
                                },
                                explain = explain,
                                remoteControl = { ring.deviceId?.let { stack.push(Route.Remote(it)) } },
                                seeScreen = { ring.deviceId?.let { id -> dev.bridgey.android.display.MacScreenActivity.open(context, id, ring.name) } },
                                shareScreen = { ring.deviceId?.let { id -> screenHub?.ask(context, id, ring.name, null) } },
                                stopScreen = { screenHub?.stop(dev.bridgey.android.screen.ScreenStopReason.USER) },
                                runMacAction = { id, value -> ring.deviceId?.let { pairing.macActions.run(it, id, value) } },
                                setSync = { on -> ring.deviceId?.let { pairing.settingsSync.setDeviceEnabled(it, on) } },
                                setMayForward = { on -> ring.deviceId?.let { pairing.setMayForward(it, on); forwardChanges++ } },
                                openChoice = { choice -> ring.deviceId?.let { showDeviceChoice(choice, it) } },
                                live = liveActionsFor(route.deviceId),
                                timeline = timeline.copy(devicePages = emptySet()),
                            ),
                            snackbar = snackbar,
                            deviceName = nameFor,
                            // A search result for this device opens its Permissions.
                            initialTab = if (searchHost.pending?.routeKey == route.key) DeviceTab.PERMISSIONS else DeviceTab.ACTIVITY,
                        )
                    }
                }
                is Route.Remote -> RemoteRoute(
                    deviceId = route.deviceId,
                    deviceName = rings.firstOrNull { it.deviceId == route.deviceId }?.name ?: stringResource(R.string.remote_default_name),
                    controller = remoteInput,
                    preferences = remotePrefs,
                    editKeys = connections.any { it.deviceId == route.deviceId && it.state.remoteEdit },
                    onBack = { stack.pop() },
                )
                Route.Settings, is Route.SettingsGroupPage, Route.Setup, Route.Permissions, Route.Reset, Route.SettingsSearch -> {
                    val (enabledApps, totalApps) = notificationAppCounts(settingsState.notificationApplications, settingsState.disabledNotificationPackages)
                    val bridgeyApp = context.applicationContext as BridgeyApplication
                    val bgSourceStatus by bridgeyApp.backgroundClipboardSource.status.collectAsStateWithLifecycle()
                    val connectStatus by bridgeyApp.connect.status.collectAsStateWithLifecycle()
                    val backgroundStatus = when {
                        !settingsState.backgroundClipboardEnabled -> BackgroundClipboardStatus.OFF
                        !readLogsGranted -> BackgroundClipboardStatus.WAITING_FOR_SETUP
                        bgSourceStatus == BackgroundClipboardStatus.DENIED -> BackgroundClipboardStatus.DENIED
                        else -> BackgroundClipboardStatus.READY
                    }
                    val pkg = BuildConfig.APPLICATION_ID
                    val backgroundCommand = "adb shell pm grant $pkg android.permission.READ_LOGS && " +
                        "adb shell appops set $pkg SYSTEM_ALERT_WINDOW allow && " +
                        "adb shell am force-stop $pkg"
                    val connectionStatus = when {
                        connections.size > 1 -> stringResource(R.string.settings_status_connected_many, connections.size)
                        connections.size == 1 -> stringResource(R.string.settings_status_connected, connections.single().peerName)
                        else -> when (val s = pairingFlow) {
                            is PairingState.Connecting -> stringResource(R.string.settings_status_connecting, s.peerName)
                            is PairingState.WaitingForAllow -> stringResource(R.string.settings_status_connecting, s.peerName)
                            is PairingState.Verification -> stringResource(R.string.settings_status_connecting, s.peerName)
                            else -> stringResource(R.string.settings_status_not_connected)
                        }
                    }
                    val codeTargets = connections.filter { it.state.remoteSmsCodes }.map { dev.bridgey.android.codes.CodeLinkMac(it.deviceId, it.peerName) }
                    val messagesPermissions = dev.bridgey.android.ui.rememberMessagesPermissions(
                        replyAsSms = settingsState.smsReplyAsSms,
                        dualSim = remember { dev.bridgey.android.sms.isDualSim(context) },
                        onChanged = pairing::smsPermissionsChanged,
                    )
                    val dialerPermissions = dev.bridgey.android.ui.rememberDialerPermissions(onChanged = pairing::dialerPermissionsChanged)
                    val developerMenu = remember { DeveloperMenu(context) }
                    val developerOn by developerMenu.enabled.collectAsStateWithLifecycle()
                    val transferPaths = remember(connections, developerOn) { if (developerOn) pairing.transferPaths() else emptyList() }
                    val phoneControlUi = dev.bridgey.android.ui.rememberPhoneControlSettings(
                        trustedDevices.filterNot { it.isAgent || it.isGuest }.map { it.id to it.name },
                        sharingWith = { id -> settings.isEnabled(BridgeyFeature.SCREEN, id) },
                    )
                    val (historySettings, historySettingsActions) = dev.bridgey.android.ui.rememberHistorySettings(
                        notificationHistory, notificationAccessEnabled,
                        forwarding = settingsState.globalFeatures[BridgeyFeature.NOTIFICATIONS] != false, onOpenNotificationAccessSettings,
                    ) { openNotificationHistory(null) }
                    val settingsUi =
                        SettingsState(
                            deviceName = settingsState.deviceName,
                            connectionStatus = connectionStatus,
                            connected = connected != null,
                            pairedCount = trustedDevices.size,
                            globalFeatures = settingsState.globalFeatures,
                            directCallsEnabled = settingsState.directCallsEnabled,
                            callQuiet = dev.bridgey.android.ui.CallQuietSettingsState(quietPhoneAccess, notificationAccessEnabled),
                            autoClipboardEnabled = settingsState.autoClipboardGlobal,
                            backgroundClipboardEnabled = settingsState.backgroundClipboardEnabled,
                            backgroundClipboardStatus = backgroundStatus,
                            backgroundClipboardCommand = backgroundCommand,
                            clipboardFilesEnabled = settingsState.clipboardFilesEnabled,
                            shareAlwaysAsk = settingsState.shareAlwaysAsk,
                            tileAddSupported = Build.VERSION.SDK_INT >= 33,
                            tileAdded = tileAdded,
                            notificationAppsEnabled = enabledApps,
                            notificationAppsTotal = totalApps,
                            appNotificationsEnabled = appNotificationsEnabled,
                            notificationAccessEnabled = notificationAccessEnabled,
                            smartRouting = dev.bridgey.android.ui.SmartRoutingSettingsState(
                                preferredId = settingsState.preferredNotificationDeviceId,
                                devices = trustedDevices.filterNot { it.isAgent || it.isGuest }.map { dev.bridgey.android.ui.PreferredRoutingDevice(it.id, it.name) },
                            ),
                            showPreviews = showPreviews,
                            activityCount = activity.size,
                            clipHistory = clipHistorySettingsState(pairing),
                            notificationHistory = historySettings,
                            update = updateState,
                            installedVersion = updater.installedVersionName,
                            installedBuild = updater.installedVersionCode,
                            now = now,
                            remotePointerSpeed = remotePrefs.pointerSpeed,
                            remoteVolumeKeys = remotePrefs.volumeKeysChangeSlides,
                            batteryExempt = batteryExempt,
                            keepWifiAwakeSupported = WifiKeeper.SUPPORTED,
                            keepWifiAwake = settingsState.keepWifiAwake,
                            folders = folderUi.settingsState,
                            logging = settingsState.logging,
                            codes = CodesSettingsState(
                                access = codeAccessStatus,
                                link = companionLink,
                                linkApplies = Build.VERSION.SDK_INT >= dev.bridgey.android.codes.SENSITIVE_REDACTION_SDK,
                                linked = remember(codeAccessStatus, companionLink) { codes.access.isLinked() },
                                adbCommand = dev.bridgey.android.codes.codeAccessAdbCommand(BuildConfig.APPLICATION_ID),
                                linkTargets = codeTargets,
                                linkTarget = dev.bridgey.android.codes.CodeLinkTargets.current(codeTargets, codes.pickedTarget, pairing.companionLinkTarget()),
                                linkedMac = remember(companionLink) { codes.linkRecord.linked() },
                                emailCodes = settingsState.emailCodes,
                                cloudCodes = settingsState.cloudCodes,
                                cloudRefused = settingsState.cloudCodesChoice == false,
                                phoneCodes = settingsState.phoneCodes,
                                model = codeModelState,
                            ),
                            setup = dev.bridgey.android.ui.SetupSettingsState(oem = setup.oem),
                            focus = FocusSettingsState(settingsState.focusShare, settingsState.focusFollow, dndAccess),
                            sync = syncUi,
                            updateAll = updateAllState,
                            messages = messagesPermissions.state,
                            dialer = dev.bridgey.android.ui.DialerSettingsState(
                                placeAllowed = dialerPermissions.placeAllowed,
                                contactsAllowed = dialerPermissions.contactsAllowed,
                                callLogAllowed = dialerPermissions.callLogAllowed,
                                contactsBuilt = BuildGates.contacts,
                                callLogBuilt = BuildGates.callLog,
                                askFirst = settingsState.dialerAskFirst,
                                speaker = settingsState.callsOnSpeaker,
                                notificationsAllowed = appNotificationsEnabled,
                            ),
                            connect = connectSettingsState(settingsState.connectAway, connectStatus),
                            developerMenu = developerOn,
                            transferPaths = transferPaths,
                            phoneControl = phoneControlUi.state,
                            rings = rings,
                            accountBuilt = accountState.available,
                            accountDevices = accountState.members.size,
                            rediscovering = rediscover == RediscoverState.Running,
                            devices = trustedDevices.filterNot { it.isAgent || it.isGuest }.map { device ->
                                val connection = connectionOf(device.id)
                                dev.bridgey.android.ui.settingsDevice(
                                    settings, device.id, device.name, connection?.state?.remoteFeatures,
                                    sync = syncUi.switches.devices[device.id] != false,
                                    syncOffRemote = connection != null && device.id in syncUi.offOn,
                                    phone = connection?.state?.remotePhone == true ||
                                        (rings.firstOrNull { it.deviceId == device.id }?.platform ?: devicePlatform(null, null, device.name)) in setOf("android", "ios", "ipados"),
                                )
                            },
                        )
                    val settingsUiActions =
                        SettingsActions(
                            back = { stack.pop() },
                            openSearch = { stack.push(Route.SettingsSearch) },
                            openGroup = { stack.push(settingsRoute(it)) },
                            openSection = { showSection(it) },
                            openDevice = { ring -> ring.deviceId?.let { stack.push(Route.Device(it)) } },
                            openAccount = { stack.push(Route.Account) },
                            addDevice = { pairDialog = true },
                            lookForDevices = pairing::lookForDevices,
                            // The same writes as the device page's switches did.
                            setDeviceFeature = { deviceId, features, enabled ->
                                dev.bridgey.android.ui.setDeviceChoice(settings, deviceId, features, enabled)
                                if (BridgeyFeature.FIND_DEVICE in features && !enabled && connectionOf(deviceId) != null) pairing.stopFinding(deviceId)
                            },
                            setDeviceSync = { deviceId, on -> pairing.settingsSync.setDeviceEnabled(deviceId, on) },
                            openPerfTest = { stack.push(Route.PerfTest) },
                            openSpeedTest = { stack.push(Route.SpeedTest) },
                            versionTapped = {
                                when (val tap = developerMenu.tap()) {
                                    DeveloperMenu.Tap.Counting -> Unit
                                    is DeveloperMenu.Tap.Remaining -> android.widget.Toast.makeText(
                                        context, context.resources.getQuantityString(R.plurals.developer_taps_left, tap.left, tap.left), android.widget.Toast.LENGTH_SHORT,
                                    ).show()
                                    DeveloperMenu.Tap.Unlocked -> {
                                        android.widget.Toast.makeText(context, context.getString(R.string.developer_on), android.widget.Toast.LENGTH_SHORT).show()
                                        showSection(dev.bridgey.android.ui.SettingsSection.DEVELOPER)
                                    }
                                    DeveloperMenu.Tap.Open -> showSection(dev.bridgey.android.ui.SettingsSection.DEVELOPER)
                                }
                            },
                            // The card goes; App stays open.
                            turnOffDeveloper = { developerMenu.turnOff() },
                            openNotificationApps = { stack.push(Route.NotificationApps) },
                            appNotifications = {
                                if (appNotificationsEnabled) onOpenAppNotificationSettings()
                                else permissionPrompt = PermissionPrompt.BridgeyNotifications
                            },
                            notificationAccess = {
                                if (notificationAccessEnabled) onOpenNotificationAccessSettings()
                                else permissionPrompt = PermissionPrompt.NotificationForwarding
                            },
                            rename = onDeviceNameChanged,
                            setGlobal = { feature, on ->
                                onSetGlobalFeature(feature, on)
                                // Text messages asks for SMS and contacts only now, when it is turned on.
                                if (feature == BridgeyFeature.SMS && on && BuildGates.sms) messagesPermissions.askAll()
                                // The Calls window asks for Phone, contacts and call history only now, when it is turned on.
                                if (feature == BridgeyFeature.DIALER && on) dialerPermissions.askAll()
                                // Contacts and call history on computers: each asks for its own only.
                                if (feature == BridgeyFeature.CONTACTS_SYNC && on && !dialerPermissions.contactsAllowed) dialerPermissions.askContacts()
                                if (feature == BridgeyFeature.CALL_HISTORY_SYNC && on && !dialerPermissions.callLogAllowed) dialerPermissions.askCallLog()
                                // Calls includes answering and ending them: asks for Phone, or carries on when allowed.
                                if (feature == BridgeyFeature.CALLS && on) permissionPrompt = PermissionPrompt.DirectCalls
                                if (feature == BridgeyFeature.CALL_QUIET && on && !notificationAccessEnabled) {
                                    if (quietPhoneAccess) permissionPrompt = PermissionPrompt.NotificationForwarding else quietAccessNext = true
                                }
                            },
                            smartRouting = dev.bridgey.android.ui.SmartRoutingSettingsActions(
                                setPreferred = settings::setPreferredNotificationDeviceId,
                            ),
                            allowCallControl = { permissionPrompt = PermissionPrompt.DirectCalls },
                            callQuiet = dev.bridgey.android.ui.CallQuietSettingsActions(
                                requestPhoneState = { quietPhonePermission.ask(listOf(Manifest.permission.READ_PHONE_STATE)) },
                                openNotificationAccess = onOpenNotificationAccessSettings,
                            ),
                            setAutoClipboard = settings::setAutoClipboardGlobal,
                            setBackgroundClipboard = settings::setBackgroundClipboardEnabled,
                            setShareAlwaysAsk = settings::setShareAlwaysAsk,
                            copyCommand = {
                                context.getSystemService(ClipboardManager::class.java)
                                    .setPrimaryClip(ClipData.newPlainText("Bridgey", backgroundCommand))
                                android.widget.Toast.makeText(context, context.getString(R.string.bg_clipboard_copied), android.widget.Toast.LENGTH_SHORT).show()
                            },
                            addTile = onAddTile,
                            setShowPreviews = uiPreferences::setShowPreviews,
                            notificationHistory = historySettingsActions,
                            clearActivity = {
                                activityLog.clear()
                                pairing.clearClipboardCache()
                            },
                            clipHistory = clipHistorySettingsActions(pairing) { stack.push(Route.ClipboardHistory) },
                            exportDiagnostics = onExportDiagnostics,
                            setLogging = settings::setLogging,
                            clearLogs = pairing::clearDiagnostics,
                            turnOff = onTurnOff,
                            checkNow = updater::checkNow,
                            setChannel = updater::setChannel,
                            install = updater::install,
                            laterUpdate = updater::later,
                            skipUpdate = updater::skip,
                            showUpdate = updater::showUpdate,
                            dismissUpdateError = updater::dismissError,
                            openUrl = { runCatching { uriHandler.openUri(it) } },
                            setRemotePointerSpeed = remotePreferences::setPointerSpeed,
                            setRemoteVolumeKeys = remotePreferences::setVolumeKeysChangeSlides,
                            requestBatteryExemption = onRequestBatteryExemption,
                            openBatterySettings = onOpenBatterySettings,
                            setKeepWifiAwake = settings::setKeepWifiAwake,
                            folders = folderUi.settingsActions,
                            setup = dev.bridgey.android.ui.SetupSettingsActions(
                                openPermissions = { stack.push(Route.Permissions) },
                                openReset = { stack.push(Route.Reset) },
                                runSetup = {
                                    setup.startRerun()
                                    stack.push(Route.Setup)
                                },
                                openOemStep = { dev.bridgey.android.setup.OemBattery.open(context, it) },
                            ),
                            sync = dev.bridgey.android.ui.SyncSettingsActions(
                                setEnabled = pairing.settingsSync::setEnabled,
                                applyToAll = pairing.settingsSync::applyToAll,
                                setPinned = pairing.settingsSync::setPinned,
                                allow = { stack.openSettings(Route.Permissions) },
                            ),
                            updateAll = updateAllActions,
                            connect = dev.bridgey.android.ui.ConnectSettingsActions(
                                setOn = settings::setConnectAway,
                                resetIdentity = bridgeyApp::resetConnectIdentity,
                            ),
                            focus = FocusSettingsActions(
                                setShare = settings::setFocusShare,
                                setFollow = { on ->
                                    settings.setFocusFollow(on)
                                    // Asked only now, when the person turns Follow on.
                                    if (on && !dndAccess) onOpenDndAccess()
                                },
                                openAccess = onOpenDndAccess,
                            ),
                            phoneControl = phoneControlUi.actions,
                            dialer = dev.bridgey.android.ui.DialerSettingsActions(
                                setSpeaker = settings::setCallsOnSpeaker,
                                allowPlace = dialerPermissions.askPlace,
                                allowContacts = dialerPermissions.askContacts,
                                allowCallLog = dialerPermissions.askCallLog,
                                setAskFirst = { on ->
                                    settings.setDialerAskFirst(on)
                                    pairing.dialerPermissionsChanged()
                                    // Each call then waits on a notification: ask for them now, not after a refused call.
                                    if (on && !appNotificationsEnabled) permissionPrompt = PermissionPrompt.BridgeyNotifications
                                },
                                allowNotifications = { permissionPrompt = PermissionPrompt.BridgeyNotifications },
                            ),
                            messages = dev.bridgey.android.ui.MessagesSettingsActions(
                                setReplyAsSms = settings::setSmsReplyAsSms,
                                allowSms = messagesPermissions.askSms,
                                allowContacts = messagesPermissions.askContacts,
                                allowSims = messagesPermissions.askSims,
                            ),
                            codes = CodesSettingsActions(
                                link = codes.linker::start,
                                linkTo = { deviceId ->
                                    codes.pickTarget(deviceId)
                                    codes.linker.start()
                                },
                                copyCommand = {
                                    context.getSystemService(ClipboardManager::class.java).setPrimaryClip(
                                        ClipData.newPlainText("Bridgey", dev.bridgey.android.codes.codeAccessAdbCommand(BuildConfig.APPLICATION_ID)),
                                    )
                                    android.widget.Toast.makeText(context, context.getString(R.string.codes_adb_copied), android.widget.Toast.LENGTH_SHORT).show()
                                },
                                setEmailCodes = settings::setEmailCodes,
                                setCloudCodes = settings::setCloudCodes,
                                setCloudCodesInSetup = settings::setCloudCodesInSetup,
                                setPhoneCodes = settings::setPhoneCodes,
                                downloadModel = { mobileData ->
                                    // Asking for the model is asking for codes here, so nobody downloads it and sees nothing.
                                    settings.setPhoneCodes(true)
                                    codes.model?.download(mobileData)
                                },
                                deleteModel = { codes.model?.delete() },
                                openUrl = { runCatching { uriHandler.openUri(it) } },
                            ),
                        )
                    when (route) {
                        Route.Setup -> SetupRoute(
                            hooks = setup,
                            settings = settingsUi,
                            actions = settingsUiActions,
                            pairedNames = trustedDevices.map { it.name },
                            nearby = peers.map { peer ->
                                dev.bridgey.android.ui.SetupNearbyMac(peer.key, peer.deviceNameHint, trustedDevices.any { it.id == peer.deviceIdHint },
                                    devicePlatform(null, peer.platformHint, peer.deviceNameHint))
                            },
                            onPair = { mac ->
                                peers.firstOrNull { it.key == mac.key }?.let { peer -> peer.host?.let { pairing.pair(it, peer.port ?: 42_458, peer.deviceNameHint, peer.deviceIdHint, peer.addresses) } }
                            },
                            pairingReady = SetupPairing(
                                request = pairingRequest,
                                armedSeconds = armedSeconds,
                                hold = pairing::holdPairingArmed,
                                allow = pairing::armPairing,
                                dismiss = pairing::dismissPairingRequest,
                                stop = pairing::disarmPairing,
                            ),
                            onAddDevice = { pairDialog = true },
                            onLookForDevices = pairing::lookForDevices,
                            onRequestAppNotifications = onRequestAppNotifications,
                            onOpenNotificationAccess = onOpenNotificationAccessSettings,
                            onBatteryAnswered = uiPreferences::setBatteryPromptShown,
                            onOpenSection = { showSection(it) },
                            onFinish = { openSettings ->
                                onOnboardingComplete()
                                stack.pop()
                                if (openSettings) stack.openSettings(Route.Settings)
                            },
                            onExit = { stack.pop() },
                            onRestore = account?.takeIf { accountState.available && accountState.status.phase.free }?.let { controller ->
                                {
                                    controller.openRestore()
                                    stack.push(Route.Account)
                                }
                            },
                            apply = { change ->
                                applySetupChange(change, settings, onSetGlobalFeature, uiPreferences, remotePreferences, updater, pairing.settingsSync::setEnabled)
                            },
                        )
                        Route.Permissions -> PermissionsRoute(
                            hooks = setup,
                            settings = settingsUi,
                            actions = settingsUiActions,
                            onRequestAppNotifications = onRequestAppNotifications,
                            onRequestDirectCalls = onRequestDirectCalls,
                            onOpenSection = { showSection(it) },
                        )
                        Route.Reset -> ResetRoute(setup, onBack = { stack.pop() })
                        Route.SettingsSearch -> {
                            val searchEntries = remember(settingsUi.developerMenu, settingsUi.sync, trustedDevices, androidx.compose.ui.platform.LocalConfiguration.current) {
                                dev.bridgey.android.ui.search.SettingsSearchRegistry.resolve(
                                    context, settingsUi.developerMenu, settingsUi.sync,
                                    trustedDevices.map { dev.bridgey.android.ui.search.SearchDevice(it.id, it.name, it.isAgent) },
                                )
                            }
                            dev.bridgey.android.ui.search.SettingsSearchScreen(
                                entries = searchEntries,
                                onBack = { stack.pop() },
                                onOpen = { entry ->
                                    // The page opens on top of the search, so back returns to the results.
                                    searchHost.open(entry.route.key, entry.rowTitle.orEmpty(), entry.scope, entry.fallbackTitle, entry.expand, entry.fallbackScope)
                                    if (entry.route == Route.Settings) stack.pop() else stack.push(entry.route)
                                },
                            )
                        }
                        else -> SettingsScreen(group = (route as? Route.SettingsGroupPage)?.group, state = settingsUi, actions = settingsUiActions)
                    }
                }
                Route.SpeedTest -> {
                    val speedState by pairing.speedTest.state.collectAsStateWithLifecycle()
                    dev.bridgey.android.ui.SpeedTestScreen(
                        state = speedState,
                        devices = remember(connections) { pairing.speedTestDevices() },
                        actions = dev.bridgey.android.ui.SpeedTestActions(
                            back = { stack.pop() },
                            start = pairing.speedTest::start,
                            stop = pairing.speedTest::cancel,
                            copy = { report ->
                                context.getSystemService(ClipboardManager::class.java).setPrimaryClip(
                                    ClipData.newPlainText("Bridgey speed test", report.plainText(BuildConfig.VERSION_NAME)),
                                )
                                android.widget.Toast.makeText(context, context.getString(R.string.speed_copied), android.widget.Toast.LENGTH_SHORT).show()
                            },
                        ),
                    )
                }
                Route.PerfTest -> {
                    val benchState by BenchState.state.collectAsStateWithLifecycle()
                    PerfTestScreen(
                        state = benchState,
                        pluggedIn = AndroidBenchProbe.isPluggedIn(context),
                        actions = PerfTestActions(
                            back = { stack.pop() },
                            run = { BenchService.start(context, it) },
                            cancel = { BenchService.cancel(context) },
                            copy = { report ->
                                context.getSystemService(ClipboardManager::class.java).setPrimaryClip(
                                    ClipData.newPlainText("Bridgey performance test", report.toText { mode -> mode.english }),
                                )
                                android.widget.Toast.makeText(context, context.getString(R.string.perf_copied), android.widget.Toast.LENGTH_SHORT).show()
                            },
                            share = { report ->
                                context.startActivity(
                                    Intent.createChooser(
                                        Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, report.toJson()),
                                        context.getString(R.string.perf_share),
                                    ),
                                )
                            },
                            openCodeTest = if (BuildConfig.CODE_TEST_AVAILABLE) ({ stack.push(Route.CodeTest) }) else null,
                        ),
                    )
                }
                Route.CodeTest -> CodeTestScreen(
                    state = codeTestState,
                    cloudAvailable = dev.bridgey.android.codes.CodeTestSession.cloudAvailable(BuildConfig.OTP_PROXY_URL),
                    smsDenied = codes.smsDenied,
                    smsGranted = codes.smsGranted,
                    actions = CodeTestActions(
                        back = { stack.pop() },
                        start = codes.startTest,
                        stop = codes.stopTest,
                        label = dev.bridgey.android.codes.CodeTestSession::label,
                        finishReview = dev.bridgey.android.codes.CodeTestSession::finishReview,
                        export = { report ->
                            context.startActivity(
                                Intent.createChooser(
                                    Intent(Intent.ACTION_SEND).setType("application/json").putExtra(Intent.EXTRA_TEXT, report.toJson().toString(2)),
                                    context.getString(R.string.codetest_export),
                                ),
                            )
                        },
                        delete = codes.stopTest,
                        restart = codes.restart,
                        openAppSettings = codes.openAppSettings,
                    ),
                )
                Route.Account -> if (account != null) {
                    val asked = peers.filter { peer -> peer.host != null && trustedDevices.none { it.id == peer.deviceIdHint } && peer.platformHint != dev.bridgey.android.agents.AGENT_PLATFORM }
                    dev.bridgey.android.ui.AccountRoute(
                        account,
                        nearby = asked.map { dev.bridgey.android.ui.AccountNearby(it.key, it.deviceNameHint, devicePlatform(null, it.platformHint, it.deviceNameHint)) },
                        onAskNearby = { key ->
                            asked.firstOrNull { it.key == key }?.let { pairing.pair(it.host!!, it.port ?: 42_458, it.deviceNameHint, it.deviceIdHint, it.addresses) }
                        },
                        onClose = { stack.pop() },
                    )
                }
                Route.Places -> dev.bridgey.android.ui.PlacesScreen(
                    state = folderUi.placesState,
                    actions = dev.bridgey.android.ui.PlacesScreenActions(
                        back = { stack.pop() },
                        add = folderUi.placesActions.add,
                        allowFullAccess = folderUi.placesActions.allowFullAccess,
                        grantAgain = folderUi.placesActions.grantAgain,
                        remove = folderUi.placesActions.remove,
                        rename = folderUi.placesActions.rename,
                    ),
                    snackbar = snackbar,
                )
                Route.ClipboardHistory -> ClipHistoryRoute(pairing, snackbar, now, onBack = { stack.pop() })
                Route.NotificationApps -> NotificationAppsRoute(settings, onBack = { stack.pop() })
                Route.NotificationHistory -> dev.bridgey.android.ui.NotificationHistoryRoute(
                    notificationHistory, settings, historyApp, notificationAccessEnabled, onOpenNotificationAccessSettings,
                    copied = pairing::linkCopied, now = now, snackbar = snackbar, onBack = { stack.pop() },
                )
            }
        }
    }

    UpdatePrompts(updater)
    dev.bridgey.android.ui.UpdateAllSheetHost(updateAllSheet, updateAllState, updateAllActions)
    FolderQuestionHost(folderUi)
    AttachSheetHost(attach)

    // Asked once, after the first connection, while Android may still pause Bridgey in Doze.
    if (!batteryExempt && !batteryPromptShown && !showOnboarding && connections.isNotEmpty() && pairingFlow == PairingState.Idle) {
        AlertDialog(
            onDismissRequest = uiPreferences::setBatteryPromptShown,
            title = { Text(stringResource(R.string.battery_prompt_title)) },
            text = { Text(stringResource(R.string.battery_prompt_body)) },
            confirmButton = {
                Button(onClick = {
                    uiPreferences.setBatteryPromptShown()
                    onRequestBatteryExemption()
                }) { Text(stringResource(R.string.action_allow)) }
            },
            dismissButton = { TextButton(onClick = uiPreferences::setBatteryPromptShown) { Text(stringResource(R.string.action_not_now)) } },
        )
    }

    // What's new, once after an update (the Home banner first for people who updated from before setup).
    WhatsNewHost(
        hooks = setup,
        updater = updater,
        onHome = stack.top == Route.Home,
        setupShowing = Route.Setup in stack.entries,
        onReviewSetup = {
            setup.startReview()
            stack.push(Route.Setup)
        },
        openUrl = { runCatching { uriHandler.openUri(it) } },
    )

    if (pairDialog) {
        PairDialog(
            peers = peers,
            trustedIds = trustedDevices.mapTo(HashSet()) { it.id },
            connectedIds = connections.mapTo(HashSet()) { it.deviceId },
            request = pairingRequest,
            armedSeconds = armedSeconds,
            onHold = pairing::holdPairingArmed,
            onAllow = pairing::armPairing,
            onNotNow = pairing::dismissPairingRequest,
            onStop = pairing::disarmPairing,
            onPair = { peer ->
                pairDialog = false
                peer.host?.let { pairing.pair(it, peer.port ?: 42_458, peer.deviceNameHint, peer.deviceIdHint, peer.addresses) }
            },
            onDismiss = { pairDialog = false },
            onInvite = {
                pairDialog = false
                inviteDialog = ""
            },
            onLookAgain = pairing::lookForDevices,
            onAddress = { typed ->
                val found = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                    dev.bridgey.android.agents.tailnetAddress(typed) { host -> java.net.InetAddress.getAllByName(host).map { it.hostAddress.orEmpty() } }
                }
                if (found != null) {
                    pairDialog = false
                    pairing.pair(found.address, found.port, found.name)
                }
                found != null
            },
            tailscale = tailscaleState,
            tailscaleActions = tailscaleActions,
        )
    }

    inviteDialog?.let { link ->
        dev.bridgey.android.ui.InviteDialog(
            initial = link.ifEmpty { null },
            parse = { text ->
                when (val result = dev.bridgey.android.agents.MeshInvites.read(text, agentHooks.controlUrl, System.currentTimeMillis())) {
                    is dev.bridgey.android.agents.InviteParse.Ok ->
                        if (pairing.inviteReady()) result.invite to null else null to dev.bridgey.android.ui.InviteProblem.NEEDS_CONNECT
                    dev.bridgey.android.agents.InviteParse.Expired -> null to dev.bridgey.android.ui.InviteProblem.EXPIRED
                    dev.bridgey.android.agents.InviteParse.OtherService -> null to dev.bridgey.android.ui.InviteProblem.OTHER_SERVICE
                    dev.bridgey.android.agents.InviteParse.Invalid -> null to dev.bridgey.android.ui.InviteProblem.INVALID
                }
            },
            start = pairing::startInvitePairing,
            readClipboard = readClipboard,
            onScan = {
                inviteDialog = null
                context.startActivity(android.content.Intent(context, dev.bridgey.android.agents.InviteScanActivity::class.java))
            },
            onDismiss = { inviteDialog = null },
            onMake = { pairing.makeInvite(agentHooks.controlUrl) },
        )
    }
    val madeInvite by pairing.madeInvite.collectAsStateWithLifecycle()
    // Gone as soon as a device answers; the code has its own sheet.
    madeInvite?.let { made ->
        dev.bridgey.android.ui.MadeInviteDialog(made, onShare = { dev.bridgey.android.ui.shareInvite(context, made.link) }, onCancel = pairing::cancelInvite)
    }

    askOpen?.let { open ->
        val deviceId = open.first
        val askId = open.second
        val ask = remember(deviceId, askId, agentChanges) { pairing.agents.openAsk(deviceId, askId) }
        if (ask == null) {
            LaunchedEffect(Unit) { askOpen = null }
        } else {
            dev.bridgey.android.ui.AskDialog(
                ask,
                deviceName = trustedDevices.firstOrNull { it.id == deviceId }?.name.orEmpty(),
                onAnswer = { option, text ->
                    askOpen = null
                    Thread { pairing.agents.answer(deviceId, askId, option, text) }.start()
                },
                onDismiss = { askOpen = null },
            )
        }
    }

    forgetting?.let { ring ->
        AlertDialog(
            onDismissRequest = { forgetting = null },
            title = { Text(stringResource(R.string.forget_title, ring.name)) },
            text = { Text(stringResource(R.string.forget_body)) },
            confirmButton = {
                TextButton(onClick = {
                    forgetting = null
                    ring.deviceId?.let(pairing::forget)
                }) { Text(stringResource(R.string.action_forget), color = BridgeyTheme.colors.warn) }
            },
            dismissButton = { TextButton(onClick = { forgetting = null }) { Text(stringResource(R.string.action_cancel)) } },
        )
    }

    account?.let { dev.bridgey.android.ui.AccountHostEffects(it) }

    // The pairing flow only: connected devices never hide or replace the prompt. The account pages show their own.
    if (!(accountOpen && accountState.ownsPairing)) PairingSheet(
        pairingFlow,
        PairingSheetActions(
            confirm = pairing::confirm,
            reject = pairing::reject,
            cancel = pairing::cancel,
            // The dialled end retries by finding the device nearby; when it is not there, the nearby list opens.
            retry = { if (!pairing.retryPairing()) pairDialog = true },
            dismiss = pairing::dismiss,
        ),
    )

    // The explainer the first time a feature needs the permission; straight on once explained.
    permissionPrompt?.let { prompt ->
        val kind = when (prompt) {
            PermissionPrompt.BridgeyNotifications -> dev.bridgey.android.setup.PermissionKind.POST_NOTIFICATIONS
            PermissionPrompt.NotificationForwarding -> dev.bridgey.android.setup.PermissionKind.NOTIFICATION_ACCESS
            PermissionPrompt.DirectCalls -> dev.bridgey.android.setup.PermissionKind.PHONE_CALLS
        }
        ExplainedPermission(
            setup, kind,
            onContinue = {
                permissionPrompt = null
                when (prompt) {
                    PermissionPrompt.NotificationForwarding -> onOpenNotificationAccessSettings()
                    PermissionPrompt.DirectCalls -> onRequestDirectCalls()
                    PermissionPrompt.BridgeyNotifications -> onRequestAppNotifications()
                }
            },
            onDismiss = { permissionPrompt = null },
        )
    }


}

/** An agent's page: grants and activity from the coordinator's agents, export through the system's Save dialog. */
@Composable
private fun AgentRoute(
    ring: DeviceRing,
    pairing: PairingCoordinator,
    connected: Boolean,
    showPresets: Boolean,
    now: Long,
    changes: Long,
    back: () -> Unit,
    forget: () -> Unit,
    live: List<LiveCard>,
    liveActions: LiveActions,
    sendFile: () -> Unit,
    explain: (String) -> Unit,
    snackbar: SnackbarHostState,
) {
    val deviceId = ring.deviceId ?: return
    val context = LocalContext.current
    val hub = pairing.agents
    val grants = remember(deviceId, changes, now) { hub.views(deviceId) }
    val activity = remember(deviceId, changes, now) { hub.audit.entries(deviceId) }
    val info = remember(deviceId, changes) { hub.info(deviceId) }
    val export = androidx.activity.compose.rememberLauncherForActivityResult(
        androidx.activity.result.contract.ActivityResultContracts.CreateDocument("application/json"),
    ) { uri ->
        uri ?: return@rememberLauncherForActivityResult
        val json = hub.audit.exportJson(deviceId, ring.name)
        Thread { runCatching { context.contentResolver.openOutputStream(uri)?.use { it.write(json.toByteArray()) } } }.start()
    }
    dev.bridgey.android.ui.AgentDeviceScreen(
        state = dev.bridgey.android.ui.AgentPageState(
            ring = ring,
            info = info,
            connected = connected,
            grants = grants,
            activity = activity,
            showPresets = showPresets,
            byInvite = remember(deviceId, changes) { pairing.pairedByInvite(deviceId) },
            inviteRestricted = remember(deviceId, changes) { pairing.inviteRestricted(deviceId) },
            folderName = dev.bridgey.android.agents.agentFolderName(ring.name),
            now = now,
            overTailnet = remember(deviceId, changes) { pairing.pairedOverTailnet(deviceId) },
            filesBlocked = pairing.serverFilesBlock(deviceId),
            live = live,
        ),
        actions = dev.bridgey.android.ui.AgentPageActions(
            back = back,
            forget = forget,
            disconnect = { pairing.disconnectByUser(deviceId) },
            connect = { pairing.retryNow(deviceId) },
            setGrant = { grant, on, window -> Thread { hub.setGrant(deviceId, grant, on, window) }.start() },
            applyPreset = { preset, window -> Thread { hub.applyPreset(deviceId, preset, window) }.start() },
            export = { export.launch("bridgey-activity-${dev.bridgey.android.agents.agentFolderName(ring.name)}.json") },
            clear = { Thread { hub.clearActivity(deviceId) }.start() },
            trustAsDevice = { pairing.trustAsMyDevice(deviceId); back() },
            liftInvite = { chooseEach -> pairing.liftInviteRestriction(deviceId, chooseEach) },
            sendFile = sendFile,
            explain = explain,
            live = liveActions,
        ),
        snackbar = snackbar,
    )
}

/** Add: devices on this Wi-Fi, to pair or reconnect. */
@Composable
internal fun PairDialog(
    peers: List<DiscoveredPeer>,
    trustedIds: Set<String>,
    connectedIds: Set<String>,
    onPair: (DiscoveredPeer) -> Unit,
    onDismiss: () -> Unit,
    request: PairingRequest? = null,
    armedSeconds: Int = 0,
    onHold: (Boolean) -> Unit = {},
    onAllow: () -> Unit = {},
    onNotNow: () -> Unit = {},
    onStop: () -> Unit = {},
    /** Remote pairing by invite (the bridgey command); null hides the entry. */
    onInvite: (() -> Unit)? = null,
    /** Pairing over the tailnet: a typed tailnet name or address, false when it is not on the tailnet; null hides the field. */
    onAddress: (suspend (String) -> Boolean)? = null,
    onLookAgain: () -> Unit = {},
    tailscale: dev.bridgey.android.tailscale.TailscaleSetupState? = null,
    tailscaleActions: dev.bridgey.android.tailscale.TailscaleSetupActions = dev.bridgey.android.tailscale.TailscaleSetupActions(),
    scrollState: androidx.compose.foundation.ScrollState = rememberScrollState(),
) {
    val colors = BridgeyTheme.colors
    val visible = peers.filter { it.deviceIdHint == null || it.deviceIdHint !in connectedIds }
    // While this screen is open a Mac can start pairing from its side too.
    val hold by rememberUpdatedState(onHold)
    DisposableEffect(Unit) {
        hold(true)
        onDispose { hold(false) }
    }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.pair_title)) },
        text = {
            Column(
                Modifier.heightIn(max = LocalConfiguration.current.screenHeightDp.dp * 0.55f).verticalScroll(scrollState),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(stringResource(R.string.pair_body), style = BridgeyType.bodyText, color = colors.onSurfaceVariant)
                PairingReadyCard(request, armedSeconds, onAllow, onNotNow, onStop, Modifier.padding(top = 4.dp))
                if (visible.isEmpty()) {
                    dev.bridgey.android.ui.NothingNearby(
                        stringResource(R.string.pair_searching), Modifier.padding(top = 8.dp), style = BridgeyType.bodyText, onLookAgain = onLookAgain,
                    )
                }
                visible.forEach { peer ->
                    val trusted = peer.deviceIdHint in trustedIds
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .heightIn(min = 56.dp)
                            .clip(RoundedCornerShape(16.dp))
                            .clickable(role = Role.Button) { onPair(peer) }
                            .padding(horizontal = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        DeviceGlyph(RingState.NEARBY.style(), deviceIcon(devicePlatform(null, peer.platformHint, peer.deviceNameHint)), 40.dp, iconSize = 18.dp)
                        Column(Modifier.weight(1f)) {
                            Text(peer.deviceNameHint, style = BridgeyType.itemTitle)
                            Text(
                                stringResource(if (trusted) R.string.pair_paired_suffix else R.string.pair_new_suffix),
                                style = BridgeyType.itemBody,
                                color = colors.onSurfaceVariant,
                            )
                        }
                    }
                }
                onInvite?.let { dev.bridgey.android.ui.InviteEntryRow(it, Modifier.padding(top = 8.dp)) }
                onAddress?.let { pairAddress ->
                    tailscale?.let { dev.bridgey.android.ui.TailscaleSetupGuidance(it, tailscaleActions, Modifier.padding(top = 8.dp)) }
                    dev.bridgey.android.ui.TailnetAddressRow(pairAddress)
                }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_close)) } },
    )
}

private fun decodeArtwork(encoded: String?): ImageBitmap? = runCatching {
    val bytes = Base64.decode(encoded ?: return@runCatching null, Base64.DEFAULT)
    if (bytes.size > 16384) return@runCatching null
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    if (bounds.outWidth !in 1..128 || bounds.outHeight !in 1..128) return@runCatching null
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap()
}.getOrNull()

private val CALL_INTEGRATION_PERMISSIONS = arrayOf(
    Manifest.permission.CALL_PHONE,
    Manifest.permission.READ_PHONE_STATE,
    Manifest.permission.ANSWER_PHONE_CALLS,
)

/** The feedback line after "Look for devices again". */
private fun rediscoverMessage(context: android.content.Context, result: RediscoverState.Done): String {
    fun names(list: List<String>): String =
        if (list.size > 2) context.resources.getQuantityString(R.plurals.rediscover_many, list.size, list.size) else list.joinToString(", ")
    return when {
        result.found.isNotEmpty() && result.stillMissing.isNotEmpty() ->
            context.getString(R.string.rediscover_found_missing, names(result.found), names(result.stillMissing))
        result.found.isNotEmpty() -> context.getString(R.string.rediscover_found, names(result.found))
        result.stillMissing.isNotEmpty() -> context.getString(R.string.rediscover_missing, names(result.stillMissing))
        else -> context.getString(R.string.rediscover_none)
    }
}

/** The snackbar line for a Mac action status, or null when the screen already shows it. */
/** A shared stream Bridgey may read: a content URI from another app, not a file path or one of Bridgey's own providers. */
internal fun isShareableStream(scheme: String?, authority: String?, applicationId: String): Boolean {
    if (!scheme.equals(android.content.ContentResolver.SCHEME_CONTENT, ignoreCase = true) || authority.isNullOrEmpty()) return false
    val owner = authority.substringAfterLast('@').lowercase()
    val id = applicationId.lowercase()
    return owner != id && !owner.startsWith("$id.")
}

internal fun macActionMessage(
    context: android.content.Context,
    status: dev.bridgey.android.actions.MacActionStatus,
    title: String?,
    macName: String,
): String? {
    val kind = dev.bridgey.android.actions.MacActionIds.kind(status.actionId)
    return when (status.outcome) {
        dev.bridgey.android.actions.MacActionOutcome.RUNNING -> null
        dev.bridgey.android.actions.MacActionOutcome.DONE -> when (kind) {
            dev.bridgey.android.actions.MacActionKind.APP -> context.getString(R.string.mac_action_done_app, title ?: "", macName)
            dev.bridgey.android.actions.MacActionKind.SHORTCUT -> context.getString(R.string.mac_action_done_shortcut, title ?: "", macName)
            else -> null
        }
        dev.bridgey.android.actions.MacActionOutcome.NOT_CONFIRMED -> context.getString(R.string.mac_action_not_confirmed, macName)
        dev.bridgey.android.actions.MacActionOutcome.NOT_SENT -> context.getString(R.string.mac_action_not_sent, macName)
        dev.bridgey.android.actions.MacActionOutcome.REFUSED -> when (status.reason) {
            "not_allowed" -> context.getString(R.string.mac_action_refused_not_allowed, macName)
            "invalid" -> context.getString(R.string.mac_action_refused_invalid, macName)
            "rate_limited" -> context.getString(R.string.mac_action_refused_rate_limited)
            "busy" -> context.getString(R.string.mac_action_refused_busy, macName)
            "permission_required" -> context.getString(R.string.mac_action_refused_permission, macName)
            "unavailable" -> context.getString(R.string.mac_action_refused_unavailable, macName)
            else -> context.getString(R.string.mac_action_refused_failed, macName)
        }
    }
}

/** Settings > Connect away from home, from the setting and what the core reports. */
internal fun connectSettingsState(on: Boolean, status: dev.bridgey.android.connect.ConnectStatus): dev.bridgey.android.ui.ConnectSettingsState {
    val state = when {
        !dev.bridgey.android.connect.ConnectCore.loaded || status is dev.bridgey.android.connect.ConnectStatus.Unavailable -> dev.bridgey.android.ui.ConnectState.UNAVAILABLE
        !on -> dev.bridgey.android.ui.ConnectState.OFF
        status is dev.bridgey.android.connect.ConnectStatus.Online -> dev.bridgey.android.ui.ConnectState.ONLINE
        status is dev.bridgey.android.connect.ConnectStatus.LocalOnly -> dev.bridgey.android.ui.ConnectState.LOCAL_ONLY
        status is dev.bridgey.android.connect.ConnectStatus.Unreachable -> dev.bridgey.android.ui.ConnectState.UNREACHABLE
        else -> dev.bridgey.android.ui.ConnectState.CONNECTING
    }
    val reachable = (status as? dev.bridgey.android.connect.ConnectStatus.Online)?.peersOnline?.size ?: 0
    return dev.bridgey.android.ui.ConnectSettingsState(on, state, reachable)
}
