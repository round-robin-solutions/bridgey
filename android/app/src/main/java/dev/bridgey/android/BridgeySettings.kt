package dev.bridgey.android

import android.content.Context
import dev.bridgey.android.folders.ConflictPolicy
import dev.bridgey.android.folders.DEFAULT_PLACE_ID
import dev.bridgey.android.folders.DestinationMode
import dev.bridgey.android.folders.FolderDestination
import dev.bridgey.android.folders.FolderReceiveSettings
import dev.bridgey.android.folders.isPlaceId
import dev.bridgey.android.folders.recentDestinations
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

enum class BridgeyFeature(val key: String, val title: String) {
    CLIPBOARD("clipboard", "Clipboard"),
    FILES("files", "File transfer"),
    NOTIFICATIONS("notifications", "Notification forwarding"),
    BATTERY("battery", "Battery status"),
    FIND_DEVICE("find_device", "Find Device"),
    PING("ping", "Ping"),
    LINKS("links", "Web links"),
    MEDIA("media", "Mac media controls"),
    CALLS("calls", "Calls from Mac"),

    /** Draft, edition only until accepted upstream: this phone may control the Mac. Off by default. */
    REMOTE_INPUT("remote_input_draft1", "Remote control"),

    /**
     * Draft, edition only: this phone may run the actions a Mac allows it (lock, sleep, volume, apps,
     * Shortcuts). On by default here; the Mac is the gate (off by default and granted per phone).
     */
    MAC_ACTIONS("mac_actions_draft1", "Mac actions"),

    /** Draft, edition only: a Mac may ask this phone for a photo; the person takes it. On by default. */
    CAMERA("camera_draft1", "Take photos for the Mac"),

    /**
     * Draft, edition only (v0.9 prototype, view only): a Mac may see this phone's screen. The person confirms in
     * Android's dialog every time; off by default on every install.
     */
    SCREEN("screen_draft1", "Share screen with other devices"),

    /**
     * Draft, edition only: the Mac shows this phone's SMS conversations, sends texts and answers SMS
     * notifications. Off by default on every install, including ones from before off-until-chosen.
     */
    SMS("sms_draft1", "Text messages"),

    /** Optional, per-device call state and local media quieting. Never enabled for old peers. */
    CALL_QUIET("call_quiet_draft1", "Quiet media during calls"),

    /**
     * Draft, edition only: the Mac's Calls window (keypad, contact search, recent calls, calls through this
     * phone and its WhatsApp). Off by default, and each Mac needs its own permission.
     */
    DIALER("dialer_draft1", "Calls window"),

    /**
     * Draft, edition only: see a Mac's screen on this phone, and control it when the Mac allows that
     * (screen_control_draft1). On by default here: the Mac is the gate (off by default, granted per phone there).
     */
    SCREEN_CONTROL("screen_control_draft1", "See Mac screens"),

    /**
     * Draft, edition only: this phone's contacts (names, numbers, small photos, starred) kept on the computers allowed.
     * Off by default, and each computer needs its own permission. Not in the Play build.
     */
    CONTACTS_SYNC("contacts_sync_draft1", "Contacts on computers"),

    /** Draft, edition only: this phone's newest calls kept on the computers allowed, as [CONTACTS_SYNC]. */
    CALL_HISTORY_SYNC("call_history_sync_draft1", "Call history on computers"),
}

/** Off for a device until it is allowed there: the global switch alone allows nothing. */
val BridgeyFeature.needsDeviceGrant: Boolean get() = this == BridgeyFeature.CALL_QUIET || this == BridgeyFeature.DIALER || forComputersOnly

/** Never offered to another phone (nor, like every feature here, to a server). */
val BridgeyFeature.forComputersOnly: Boolean get() = this == BridgeyFeature.CONTACTS_SYNC || this == BridgeyFeature.CALL_HISTORY_SYNC

internal fun featureEnabledByLegacyPeer(feature: BridgeyFeature): Boolean =
    feature !in setOf(
        BridgeyFeature.CALLS, BridgeyFeature.PING, BridgeyFeature.LINKS, BridgeyFeature.MEDIA,
        BridgeyFeature.REMOTE_INPUT, BridgeyFeature.MAC_ACTIONS, BridgeyFeature.CAMERA, BridgeyFeature.SCREEN, BridgeyFeature.SMS, BridgeyFeature.CALL_QUIET,
        BridgeyFeature.DIALER, BridgeyFeature.SCREEN_CONTROL, BridgeyFeature.CONTACTS_SYNC, BridgeyFeature.CALL_HISTORY_SYNC,
    )

/** Features that start off until the person turns them on. */
/** Connect away from home while nobody chose: on (Rahul, 2026-10-30). */
const val CONNECT_AWAY_DEFAULT = true

internal fun featureOnByDefault(feature: BridgeyFeature): Boolean =
    feature !in setOf(
        BridgeyFeature.REMOTE_INPUT, BridgeyFeature.SCREEN, BridgeyFeature.SMS, BridgeyFeature.CALL_QUIET, BridgeyFeature.DIALER,
        BridgeyFeature.CONTACTS_SYNC, BridgeyFeature.CALL_HISTORY_SYNC,
    )

data class BridgeySettingsState(
    val deviceName: String,
    val globalFeatures: Map<BridgeyFeature, Boolean>,
    val deviceFeatures: Map<String, Map<BridgeyFeature, Boolean>>,
    val notificationApplications: Map<String, String>,
    val disabledNotificationPackages: Set<String>,
    val directCallsEnabled: Boolean,
    /** Automatic clipboard: send on copy, paste on the other device. On by default. */
    val autoClipboardGlobal: Boolean,
    /** Per-device automatic clipboard; absent means it follows [autoClipboardGlobal]. */
    val autoClipboardDevices: Map<String, Boolean>,
    /** Optional background clipboard via READ_LOGS (off by default; advanced, needs ADB setup). */
    val backgroundClipboardEnabled: Boolean,
    /**
     * Images, files and long text go with Clipboard. Off only where the person turned them off while that was its own
     * switch, here or on a synced device; turning Clipboard on here turns them on ([BridgeySettings.setGlobal]).
     */
    val clipboardFilesEnabled: Boolean = true,
    /**
     * Copies up to this many bytes move at once, larger ones when pasted. 25 MB, or the smaller limit (0: nothing at
     * once) someone chose while this was a setting, until they turn Clipboard on again.
     */
    val clipboardEagerLimit: Long = ClipLimits.DEFAULT_EAGER_LIMIT,
    /** This phone > Keep Wi-Fi awake: a Wi-Fi lock while connected (Android 13 and older; off by default). */
    val keepWifiAwake: Boolean = false,
    /** Files > Folders sent to this phone (3.2). Synced later with settings sync; per phone for now. */
    val folderMode: DestinationMode = DestinationMode.SENDER_PICKS,
    /** Where [DestinationMode.FIXED] saves: a place ID, `default` for Download/Bridgey. Never synced. */
    val folderDefaultPlace: String = DEFAULT_PLACE_ID,
    /**
     * Files > Allow other devices to change files here: phone only, off by default (Rahul, 2026-10-25; widened
     * from "replace" in Files 2.0). Off: a Replace chosen on the other device asks here first, and uploads into
     * places from the Mac's Phone files window are refused (`read_only`). Browsing and downloading need only
     * [allowBrowseFromOtherDevices].
     */
    val allowReplaceFromOtherDevices: Boolean = false,
    /**
     * Files > Let other devices browse this phone: paired devices with File transfer on can list granted
     * places, recent documents and (with photo access) photos and videos, see thumbnails and download.
     * On by default (Rahul, 2026-10-27: "browsing allowed, writing needs the switch"). Advertised as
     * files_browse_draft1.
     */
    val allowBrowseFromOtherDevices: Boolean = true,
    /**
     * Single files a disconnect interrupted go again when their device reconnects within 24 hours, from what it kept
     * (files_resume_draft1), as folders resume. Off only where the person turned it off while it was a setting, until
     * they turn Files on again.
     */
    val autoResumeFiles: Boolean = true,
    /** The Save to… sheet's recent destinations, newest first. On this phone only. */
    val recentFolderDestinations: List<FolderDestination> = emptyList(),
    /** Privacy > Logging: what reaches Logcat and exported diagnostics. On this phone only. */
    val logging: LoggingPolicy = LoggingPolicy(),
    /** Where alerts go when no Mac is in use; never synced as another device's identity. */
    val preferredNotificationDeviceId: String? = null,
    /** Notifications > Share Do Not Disturb with Macs (focus_sync_draft1). Off by default. */
    val focusShare: Boolean = false,
    /** Notifications > Follow the Mac's Focus: Do Not Disturb follows the Macs. Off by default. */
    val focusFollow: Boolean = false,
    /**
     * Updates > Let paired devices start updates on this phone (updates_draft1). On by default: it only
     * starts Bridgey's own update from this phone's channel, with its own checks (docs/rr-edition.md).
     */
    val updatesRemoteStart: Boolean = true,
    /**
     * Updates > Update all devices automatically, as the person set it, or null when they never did:
     * then it follows the release channel (on for Beta and Nightly, off for Stable, see
     * [dev.bridgey.android.updates.AutoUpdateRules.enabled]). A choice they made sticks across channel changes.
     */
    val updatesAutoAll: Boolean? = null,
    /** Text messages > Send replies as SMS: answers to SMS notifications skip the messaging app's own reply. Off by default. */
    val smsReplyAsSms: Boolean = false,
    /** Calls > Calls window > Ask on this phone first: every call from a Mac waits for a tap here. Off by default. */
    val dialerAskFirst: Boolean = false,
    /** Calls > Start calls on speaker: calls started from a computer, unless a headset is connected. Off by default. */
    val callsOnSpeaker: Boolean = false,
    /**
     * Connect away from home (draft connect_draft1): reach paired devices off the local network
     * through the QUIC tunnel, directly or through a Round Robin relay. The person's choice (or a
     * synced one), or null when nobody chose: then it is on ([connectAway]), an exception to
     * off until chosen (Rahul, 2026-10-30). An explicit off stays off.
     */
    val connectAwayChoice: Boolean? = null,
    /**
     * Notifications > Codes > Also read codes in email (email_codes_draft1, docs/codes-from-email.md): forward the
     * preview of mail-app notifications to Macs that read codes. The person's choice (or a synced one), or null when
     * nobody chose: then it is on ([emailCodes]). Synced as `codes.email`.
     */
    val emailCodesChoice: Boolean? = null,
    /**
     * Notifications > Codes > Use Cloudflare for codes (docs/mesh-and-codes.md): the person's choice, or null when nobody
     * chose: then it follows [phoneCodes] ([cloudCodes]). Never synced. Text messages only; email previews never go there.
     */
    val cloudCodesChoice: Boolean? = null,
    /**
     * Notifications > Codes > Show codes on this phone (docs/mesh-and-codes.md, "The phone as a reader"): off until
     * chosen, never synced. Finds codes in the text messages and mail this phone mirrors, on the phone.
     */
    val phoneCodes: Boolean = false,
    val shareAlwaysAsk: Boolean = false,
    val lastSharedMac: String? = null,
) {
    /** What Connect away from home does now: the choice, or on while there is none. */
    val connectAway: Boolean get() = connectAwayChoice ?: CONNECT_AWAY_DEFAULT

    /** What Use Cloudflare for codes does now: the choice, or on once codes on this phone are. Nothing is sent before that. */
    val cloudCodes: Boolean get() = cloudCodesChoice ?: phoneCodes

    /** What Also read codes in email does now: the choice, or on while there is none. */
    val emailCodes: Boolean get() = emailCodesChoice ?: dev.bridgey.android.codes.EMAIL_CODES_DEFAULT

    /** What a folder transfer to this phone reads when it decides. */
    val folderReceiveSettings: FolderReceiveSettings
        get() = FolderReceiveSettings(folderMode, ConflictPolicy.ASK, folderDefaultPlace, allowReplaceFromOtherDevices)
}

/** Automatic clipboard is on for a device when global and the per-device switch both allow it. */
internal fun effectiveAutoClipboardEnabled(
    globalEnabled: Boolean,
    deviceEnabled: Boolean?,
): Boolean = globalEnabled && deviceEnabled != false

internal fun effectiveFeatureEnabled(
    globalEnabled: Boolean,
    deviceEnabled: Boolean?,
): Boolean = globalEnabled && deviceEnabled != false

internal fun effectiveFeatureAvailable(localEnabled: Boolean, remoteEnabled: Boolean): Boolean =
    localEnabled && remoteEnabled

/**
 * [defaultsGeneration]: which defaults a feature without a stored value takes
 * ([dev.bridgey.android.setup.DefaultsGeneration]); stored values always win.
 */
class BridgeySettings(context: Context, defaultDeviceName: String, private val defaultsGeneration: Int = dev.bridgey.android.setup.DefaultsGeneration.FEATURES_ON) {
    private val preferences = context.getSharedPreferences("bridgey.settings", Context.MODE_PRIVATE)
    private val mutableState = MutableStateFlow(load(defaultDeviceName))
    val state: StateFlow<BridgeySettingsState> = mutableState.asStateFlow()

    /** Set by the coordinator: null for a permanent device, else whether that guest's link is open ([dev.bridgey.android.guest.GuestRules]). */
    @Volatile var guestOpen: (deviceId: String) -> Boolean? = { null }

    init {
        BridgeyLogging.policy = mutableState.value.logging
    }

    fun setLogging(policy: LoggingPolicy) {
        preferences.edit().apply {
            loggingPreferenceValues(policy).forEach { (key, value) -> putBoolean(key, value) }
        }.apply()
        BridgeyLogging.policy = policy
        mutableState.value = mutableState.value.copy(logging = policy)
    }

    fun setDeviceName(value: String) {
        val name = value.trim().take(64).ifBlank { "Android device" }
        preferences.edit().putString(KEY_DEVICE_NAME, name).apply()
        mutableState.value = mutableState.value.copy(deviceName = name)
    }

    /**
     * A switch turned on or off here. Share screen with other devices cannot be turned on while a Mac controls this phone: with
     * Unattended access it would let a Mac on Default see the phone without asking (raisingBlocked).
     */
    fun setGlobal(feature: BridgeyFeature, enabled: Boolean) {
        val wasOn = mutableState.value.globalFeatures[feature] == true
        if (!applyGlobal(feature, enabled)) return
        if (enabled && !wasOn) startAfresh(feature)
        if (feature == BridgeyFeature.SCREEN) preferences.edit().remove(KEY_SCREEN_ON_BY_SYNC).apply()
    }

    /**
     * The same switch, set by settings sync from another device. Share screen with other devices turned on this way never allows
     * unattended viewing ([screenOnBySync]): a Mac's Show phone screens is not this phone's consent.
     */
    fun setGlobalFromSync(feature: BridgeyFeature, enabled: Boolean) {
        val wasOn = mutableState.value.globalFeatures[feature] == true
        if (!applyGlobal(feature, enabled)) return
        if (feature != BridgeyFeature.SCREEN) return
        when {
            !enabled -> preferences.edit().remove(KEY_SCREEN_ON_BY_SYNC).apply()
            !wasOn -> preferences.edit().putBoolean(KEY_SCREEN_ON_BY_SYNC, true).apply()
        }
    }

    /**
     * Turning a feature on here is a new choice, so what this phone held back through options that are now fixed goes:
     * text only and a smaller limit for Clipboard, no automatic resend for Files. An update never does this, nor does
     * settings sync ([setGlobalFromSync]).
     */
    private fun startAfresh(feature: BridgeyFeature) {
        if (feature == BridgeyFeature.CLIPBOARD) {
            preferences.edit().remove(KEY_CLIPBOARD_EAGER_LIMIT).apply()
            mutableState.value = mutableState.value.copy(clipboardEagerLimit = ClipLimits.DEFAULT_EAGER_LIMIT)
            if (!mutableState.value.clipboardFilesEnabled) setClipboardFilesEnabled(true)
        } else if (feature == BridgeyFeature.FILES) {
            preferences.edit().remove(KEY_FILES_AUTO_RESUME).apply()
            mutableState.value = mutableState.value.copy(autoResumeFiles = true)
        }
    }

    /** Share screen with other devices is on because another device turned it on, not this phone's own choice. */
    val screenOnBySync: Boolean get() = preferences.getBoolean(KEY_SCREEN_ON_BY_SYNC, false)

    private fun applyGlobal(feature: BridgeyFeature, enabled: Boolean): Boolean {
        if (enabled && feature == BridgeyFeature.SCREEN && mutableState.value.globalFeatures[feature] != true && raisingBlocked()) return false
        val effective = enabled && BuildGates.featureBuilt(feature)
        preferences.edit().putBoolean("global.${feature.key}", effective).apply()
        mutableState.value = mutableState.value.copy(
            globalFeatures = mutableState.value.globalFeatures + (feature to effective),
        )
        return true
    }

    fun setForDevice(deviceId: String, feature: BridgeyFeature, enabled: Boolean) {
        if (enabled && feature == BridgeyFeature.SCREEN && mutableState.value.deviceFeatures[deviceId]?.get(feature) != true && raisingBlocked()) return
        val wasOff = mutableState.value.deviceFeatures[deviceId]?.get(feature) == false
        preferences.edit().putBoolean("device.$deviceId.${feature.key}", enabled).apply()
        // Clipboard turned on for a device includes Automatic clipboard, which had a switch per device before.
        if (enabled && wasOff && feature == BridgeyFeature.CLIPBOARD) forgetAutoClipboardChoices(setOf(deviceId))
        val current = mutableState.value.deviceFeatures[deviceId].orEmpty() + (feature to enabled)
        mutableState.value = mutableState.value.copy(
            deviceFeatures = mutableState.value.deviceFeatures + (deviceId to current),
        )
    }

    fun isEnabled(feature: BridgeyFeature, deviceId: String?): Boolean {
        val snapshot = mutableState.value
        if (!BuildGates.featureBuilt(feature)) return false
        // A guest has files and links, whatever the switches say, and nothing else.
        deviceId?.let(guestOpen)?.let { open -> return open && (feature == BridgeyFeature.FILES || feature == BridgeyFeature.LINKS) }
        if (feature.needsDeviceGrant && deviceId != null) {
            return snapshot.globalFeatures[feature] == true && snapshot.deviceFeatures[deviceId]?.get(feature) == true
        }
        return effectiveFeatureEnabled(
            globalEnabled = snapshot.globalFeatures[feature] != false,
            deviceEnabled = deviceId?.let { snapshot.deviceFeatures[it]?.get(feature) },
        )
    }

    /** When each app last posted, for the order of the Notification apps page. */
    internal val notificationAppTimes = NotificationAppTimes(preferences)

    /**
     * Drops uninstalled apps from the Notification apps page. An app that was off stays off should it return: only its
     * name goes, never the choice to keep its notifications on this phone.
     */
    @Synchronized
    fun forgetNotificationApplications(packages: Set<String>) {
        if (packages.isEmpty()) return
        preferences.edit().apply { packages.forEach { remove("$KEY_NOTIFICATION_APPLICATION_PREFIX$it") } }.apply()
        notificationAppTimes.forget(packages)
        mutableState.value = mutableState.value.copy(notificationApplications = mutableState.value.notificationApplications - packages)
    }

    @Synchronized
    fun observeNotificationApplication(packageName: String, applicationName: String) {
        val safePackage = packageName.take(256)
        val safeName = applicationName.take(128)
        if (safePackage.isBlank() || safeName.isBlank() || mutableState.value.notificationApplications[safePackage] == safeName) return
        preferences.edit().putString("$KEY_NOTIFICATION_APPLICATION_PREFIX$safePackage", safeName).apply()
        mutableState.value = mutableState.value.copy(
            notificationApplications = mutableState.value.notificationApplications + (safePackage to safeName),
        )
    }

    @Synchronized
    fun setNotificationApplicationEnabled(packageName: String, enabled: Boolean) {
        if (!mutableState.value.notificationApplications.containsKey(packageName)) return
        val disabled = if (enabled) {
            mutableState.value.disabledNotificationPackages - packageName
        } else {
            mutableState.value.disabledNotificationPackages + packageName
        }
        preferences.edit().putStringSet(KEY_DISABLED_NOTIFICATION_PACKAGES, disabled).apply()
        mutableState.value = mutableState.value.copy(disabledNotificationPackages = disabled)
    }

    /** Apps whose notifications the person's other phone kept to itself; also ones that have not posted here yet. */
    @Synchronized
    fun keepNotificationsHere(packages: Set<String>) {
        val disabled = mutableState.value.disabledNotificationPackages + packages
        if (disabled == mutableState.value.disabledNotificationPackages) return
        preferences.edit().putStringSet(KEY_DISABLED_NOTIFICATION_PACKAGES, disabled).apply()
        mutableState.value = mutableState.value.copy(disabledNotificationPackages = disabled)
    }

    @Synchronized
    fun isNotificationApplicationEnabled(packageName: String): Boolean =
        packageName !in mutableState.value.disabledNotificationPackages

    fun setDirectCallsEnabled(enabled: Boolean) {
        preferences.edit().putBoolean(KEY_DIRECT_CALLS_ENABLED, enabled).apply()
        mutableState.value = mutableState.value.copy(directCallsEnabled = enabled)
    }

    /**
     * Automatic clipboard turned on or off here. Turning it on covers every device: the ones it was off for, when each
     * device had its own switch, are included again.
     */
    fun setAutoClipboardGlobal(enabled: Boolean) {
        if (enabled && !mutableState.value.autoClipboardGlobal) forgetAutoClipboardChoices(mutableState.value.autoClipboardDevices.keys)
        setAutoClipboardGlobalFromSync(enabled)
    }

    /** The same switch, set by settings sync: a device it is off for here stays off. */
    fun setAutoClipboardGlobalFromSync(enabled: Boolean) {
        preferences.edit().putBoolean(KEY_AUTO_CLIPBOARD_GLOBAL, enabled).apply()
        mutableState.value = mutableState.value.copy(autoClipboardGlobal = enabled)
    }

    private fun forgetAutoClipboardChoices(deviceIds: Set<String>) {
        preferences.edit().apply { deviceIds.forEach { remove("$KEY_AUTO_CLIPBOARD_DEVICE_PREFIX$it") } }.apply()
        mutableState.value = mutableState.value.copy(autoClipboardDevices = mutableState.value.autoClipboardDevices - deviceIds)
    }

    fun setBackgroundClipboardEnabled(enabled: Boolean) {
        preferences.edit().putBoolean(KEY_BACKGROUND_CLIPBOARD, enabled).apply()
        mutableState.value = mutableState.value.copy(backgroundClipboardEnabled = enabled)
    }

    fun setClipboardFilesEnabled(enabled: Boolean) {
        preferences.edit().putBoolean(KEY_CLIPBOARD_FILES, enabled).apply()
        mutableState.value = mutableState.value.copy(clipboardFilesEnabled = enabled)
    }

    fun setShareAlwaysAsk(enabled: Boolean) {
        preferences.edit().putBoolean("share.alwaysAsk", enabled).apply()
        mutableState.value = mutableState.value.copy(shareAlwaysAsk = enabled)
    }

    fun setLastSharedMac(deviceId: String) {
        preferences.edit().putString("share.lastMac", deviceId).apply()
        mutableState.value = mutableState.value.copy(lastSharedMac = deviceId)
    }

    fun setKeepWifiAwake(enabled: Boolean) {
        preferences.edit().putBoolean(KEY_KEEP_WIFI_AWAKE, enabled).apply()
        mutableState.value = mutableState.value.copy(keepWifiAwake = enabled)
    }

    fun setPreferredNotificationDeviceId(deviceId: String?) {
        val id = deviceId?.takeIf { it.isNotBlank() && it.length <= 128 }
        preferences.edit().apply { if (id == null) remove(KEY_PREFERRED_NOTIFICATION_DEVICE) else putString(KEY_PREFERRED_NOTIFICATION_DEVICE, id) }.apply()
        mutableState.value = mutableState.value.copy(preferredNotificationDeviceId = id)
    }

    fun setFocusShare(enabled: Boolean) {
        preferences.edit().putBoolean(KEY_FOCUS_SHARE, enabled).apply()
        mutableState.value = mutableState.value.copy(focusShare = enabled)
    }

    /**
     * True while a Mac controls this phone (phone_control_draft1). The switches that let other devices in later (browse
     * this phone, change files here, start updates here) cannot be turned on meanwhile, as the phone control grants
     * cannot be raised: the controlling Mac could otherwise allow itself (security review 1.0). Turning them off works.
     */
    @Volatile var raisingBlocked: () -> Boolean = { false }

    fun setUpdatesRemoteStart(enabled: Boolean) {
        if (enabled && raisingBlocked()) return
        preferences.edit().putBoolean(KEY_UPDATES_REMOTE_START, enabled).apply()
        mutableState.value = mutableState.value.copy(updatesRemoteStart = enabled)
    }

    /** The person's own choice for Update all devices automatically: from now on it no longer follows the channel. */
    fun setUpdatesAutoAll(enabled: Boolean) {
        preferences.edit().putBoolean(KEY_UPDATES_AUTO_ALL, enabled).apply()
        mutableState.value = mutableState.value.copy(updatesAutoAll = enabled)
    }

    fun setFocusFollow(enabled: Boolean) {
        preferences.edit().putBoolean(KEY_FOCUS_FOLLOW, enabled).apply()
        mutableState.value = mutableState.value.copy(focusFollow = enabled)
    }

    fun setCallsOnSpeaker(enabled: Boolean) {
        preferences.edit().putBoolean(KEY_CALLS_ON_SPEAKER, enabled).apply()
        mutableState.value = mutableState.value.copy(callsOnSpeaker = enabled)
    }

    fun setDialerAskFirst(enabled: Boolean) {
        preferences.edit().putBoolean(KEY_DIALER_ASK_FIRST, enabled).apply()
        mutableState.value = mutableState.value.copy(dialerAskFirst = enabled)
    }

    fun setSmsReplyAsSms(enabled: Boolean) {
        preferences.edit().putBoolean(KEY_SMS_REPLY_AS_SMS, enabled).apply()
        mutableState.value = mutableState.value.copy(smsReplyAsSms = enabled)
    }

    /** Text messages is on for at least one Mac (its global switch). */
    fun smsOn(): Boolean = BuildGates.sms && mutableState.value.globalFeatures[BridgeyFeature.SMS] == true

    /** The person's own choice (or a synced one) for Connect away from home: from now on it no longer follows the default. */
    fun setConnectAway(enabled: Boolean) {
        preferences.edit().putBoolean(KEY_CONNECT_AWAY, enabled).apply()
        mutableState.value = mutableState.value.copy(connectAwayChoice = enabled)
    }

    /** Use Cloudflare for codes: only ever switched by the person on this phone. */
    fun setCloudCodes(enabled: Boolean) {
        // Turning it off also forgets the install id, so a later opt-in starts as a new install at the relay.
        preferences.edit().putBoolean(KEY_CLOUD_CODES, enabled).apply { if (!enabled) remove(KEY_CLOUD_INSTALL_ID) }.apply()
        mutableState.value = mutableState.value.copy(cloudCodesChoice = enabled)
    }

    /**
     * The same switch in setup, where codes may still be off: on goes back to following codes on this phone, so nothing is
     * sent if the answer is No.
     */
    fun setCloudCodesInSetup(enabled: Boolean) {
        if (!enabled) return setCloudCodes(false)
        preferences.edit().remove(KEY_CLOUD_CODES).apply()
        mutableState.value = mutableState.value.copy(cloudCodesChoice = null)
    }

    /**
     * Once, on the first start of a build where Cloudflare is on with codes on this phone (1.2): someone who already
     * had codes on and never turned the cloud on keeps it off, as a choice of their own.
     */
    fun settleCloudCodes(codesAlreadyOn: Boolean) {
        if (preferences.getBoolean(KEY_CLOUD_SETTLED, false)) return
        val keepOff = codesAlreadyOn && !preferences.contains(KEY_CLOUD_CODES)
        preferences.edit().putBoolean(KEY_CLOUD_SETTLED, true).apply { if (keepOff) putBoolean(KEY_CLOUD_CODES, false) }.apply()
        if (keepOff) mutableState.value = mutableState.value.copy(cloudCodesChoice = false)
    }

    fun setPhoneCodes(enabled: Boolean) {
        // Off turns a cloud nobody chose off with it, and its install id goes as in setCloudCodes.
        val forgetId = !enabled && mutableState.value.cloudCodesChoice == null
        preferences.edit().putBoolean(KEY_PHONE_CODES, enabled).apply { if (forgetId) remove(KEY_CLOUD_INSTALL_ID) }.apply()
        mutableState.value = mutableState.value.copy(phoneCodes = enabled)
    }

    /** The times of the last hour's cloud reads, so the hourly limit survives a restart. */
    val cloudHistory: dev.bridgey.android.agents.CloudHistory = object : dev.bridgey.android.agents.CloudHistory {
        override fun load(): List<Long> = preferences.getString(KEY_CLOUD_HISTORY, null).orEmpty().split(',').mapNotNull { it.toLongOrNull() }
        override fun save(times: List<Long>) {
            preferences.edit().putString(KEY_CLOUD_HISTORY, times.takeLast(64).joinToString(",")).apply()
        }
    }

    /** A random per-install id, used only as the relay's rate-limit key (as the Mac's codes install id). */
    fun cloudInstallId(): String {
        val now = System.currentTimeMillis()
        val made = preferences.getLong(KEY_CLOUD_INSTALL_ID_AT, 0L)
        val current = preferences.getString(KEY_CLOUD_INSTALL_ID, null)?.takeIf(dev.bridgey.android.codes.CodeRelay::isInstallId)
        // A new id every 30 days, so the relay cannot link reads from this phone over a long time.
        if (current != null && now - made in 0 until 30L * 86_400_000L) return current
        return dev.bridgey.android.codes.CodeRelay.newInstallId().also {
            preferences.edit().putString(KEY_CLOUD_INSTALL_ID, it).putLong(KEY_CLOUD_INSTALL_ID_AT, now).apply()
        }
    }

    /** The person's own choice (or a synced one) for Also read codes in email. */
    fun setEmailCodes(enabled: Boolean) {
        preferences.edit().putBoolean(KEY_EMAIL_CODES, enabled).apply()
        mutableState.value = mutableState.value.copy(emailCodesChoice = enabled)
    }

    /**
     * Test builds only (debuggable): a control service URL and relay-only mode, set with
     * `adb shell run-as <app> ...` or the debug intent; release builds ignore both.
     */
    val connectDebugControlUrl: String? get() = preferences.getString(KEY_CONNECT_DEBUG_URL, null)?.takeIf { it.isNotBlank() }
    val connectDebugRelayOnly: Boolean get() = preferences.getBoolean(KEY_CONNECT_DEBUG_RELAY_ONLY, false)

    fun setConnectDebug(controlUrl: String?, relayOnly: Boolean) {
        preferences.edit().putString(KEY_CONNECT_DEBUG_URL, controlUrl).putBoolean(KEY_CONNECT_DEBUG_RELAY_ONLY, relayOnly).apply()
    }

    fun setFolderMode(mode: DestinationMode) {
        preferences.edit().putString(KEY_FOLDER_MODE, mode.wire).apply()
        mutableState.value = mutableState.value.copy(folderMode = mode)
    }

    fun setFolderDefaultPlace(placeId: String) {
        val value = placeId.takeIf(::isPlaceId) ?: DEFAULT_PLACE_ID
        preferences.edit().putString(KEY_FOLDER_DEFAULT_PLACE, value).apply()
        mutableState.value = mutableState.value.copy(folderDefaultPlace = value)
    }

    fun setAllowReplaceFromOtherDevices(enabled: Boolean) {
        if (enabled && raisingBlocked()) return
        preferences.edit().putBoolean(KEY_FOLDER_ALLOW_REPLACE, enabled).apply()
        mutableState.value = mutableState.value.copy(allowReplaceFromOtherDevices = enabled)
    }

    fun setAllowBrowseFromOtherDevices(enabled: Boolean) {
        if (enabled && raisingBlocked()) return
        preferences.edit().putBoolean(KEY_FILES_ALLOW_BROWSE, enabled).apply()
        mutableState.value = mutableState.value.copy(allowBrowseFromOtherDevices = enabled)
    }

    @Synchronized
    fun addRecentFolderDestination(destination: FolderDestination) {
        val list = recentDestinations(mutableState.value.recentFolderDestinations, destination)
        preferences.edit().putString(KEY_FOLDER_RECENT, encodeDestinations(list)).apply()
        mutableState.value = mutableState.value.copy(recentFolderDestinations = list)
    }

    /** A removed place leaves the recent list. */
    @Synchronized
    fun forgetPlace(placeId: String) {
        val list = mutableState.value.recentFolderDestinations.filterNot { it.placeId == placeId }
        preferences.edit().putString(KEY_FOLDER_RECENT, encodeDestinations(list)).apply()
        mutableState.value = mutableState.value.copy(recentFolderDestinations = list)
    }

    /** Settings sync (8.4): the person stored [key] before, so the first sync stamp counts it as chosen. */
    internal fun hasStored(key: String): Boolean = preferences.contains(key)

    /** Automatic clipboard for [deviceId], falling back to the global switch when unset. */
    fun isAutoClipboardEnabled(deviceId: String?): Boolean {
        if (deviceId?.let(guestOpen) != null) return false
        val snapshot = mutableState.value
        return effectiveAutoClipboardEnabled(
            globalEnabled = snapshot.autoClipboardGlobal,
            deviceEnabled = deviceId?.let { snapshot.autoClipboardDevices[it] },
        )
    }

    fun removeDevice(deviceId: String) {
        if (mutableState.value.preferredNotificationDeviceId == deviceId) setPreferredNotificationDeviceId(null)
        val editor = preferences.edit()
        BridgeyFeature.entries.forEach { editor.remove("device.$deviceId.${it.key}") }
        editor.remove("$KEY_AUTO_CLIPBOARD_DEVICE_PREFIX$deviceId")
        editor.apply()
        mutableState.value = mutableState.value.copy(
            deviceFeatures = mutableState.value.deviceFeatures - deviceId,
            autoClipboardDevices = mutableState.value.autoClipboardDevices - deviceId,
        )
    }

    private fun load(defaultDeviceName: String): BridgeySettingsState {
        val globals = BridgeyFeature.entries.associateWith {
            BuildGates.featureBuilt(it) &&
                preferences.getBoolean("global.${it.key}", dev.bridgey.android.setup.DefaultsGeneration.featureDefault(it, defaultsGeneration))
        }
        val perDevice = mutableMapOf<String, MutableMap<BridgeyFeature, Boolean>>()
        preferences.all.forEach { (key, value) ->
            if (!key.startsWith("device.") || value !is Boolean) return@forEach
            BridgeyFeature.entries.firstOrNull { key.endsWith(".${it.key}") }?.let { feature ->
                val deviceId = key.removePrefix("device.").removeSuffix(".${feature.key}")
                if (deviceId.isNotBlank()) perDevice.getOrPut(deviceId, ::mutableMapOf)[feature] = value
            }
        }
        val notificationApplications = preferences.all.mapNotNull { (key, value) ->
            if (!key.startsWith(KEY_NOTIFICATION_APPLICATION_PREFIX) || value !is String) return@mapNotNull null
            val packageName = key.removePrefix(KEY_NOTIFICATION_APPLICATION_PREFIX)
            if (packageName.isBlank() || value.isBlank()) null else packageName to value
        }.toMap()
        val autoClipboardDevices = preferences.all.mapNotNull { (key, value) ->
            if (!key.startsWith(KEY_AUTO_CLIPBOARD_DEVICE_PREFIX) || value !is Boolean) return@mapNotNull null
            val deviceId = key.removePrefix(KEY_AUTO_CLIPBOARD_DEVICE_PREFIX)
            if (deviceId.isBlank()) null else deviceId to value
        }.toMap()
        return BridgeySettingsState(
            deviceName = preferences.getString(KEY_DEVICE_NAME, null) ?: defaultDeviceName,
            globalFeatures = globals,
            deviceFeatures = perDevice,
            notificationApplications = notificationApplications,
            disabledNotificationPackages = preferences.getStringSet(KEY_DISABLED_NOTIFICATION_PACKAGES, emptySet()).orEmpty(),
            directCallsEnabled = preferences.getBoolean(KEY_DIRECT_CALLS_ENABLED, false),
            autoClipboardGlobal = preferences.getBoolean(KEY_AUTO_CLIPBOARD_GLOBAL, true),
            autoClipboardDevices = autoClipboardDevices,
            backgroundClipboardEnabled = preferences.getBoolean(KEY_BACKGROUND_CLIPBOARD, false),
            clipboardFilesEnabled = preferences.getBoolean(KEY_CLIPBOARD_FILES, true),
            clipboardEagerLimit = preferences.getLong(KEY_CLIPBOARD_EAGER_LIMIT, ClipLimits.DEFAULT_EAGER_LIMIT)
                .takeIf { it in ClipLimits.SMALLER_EAGER_LIMITS } ?: ClipLimits.DEFAULT_EAGER_LIMIT,
            keepWifiAwake = preferences.getBoolean(KEY_KEEP_WIFI_AWAKE, false),
            folderMode = DestinationMode.fromWire(preferences.getString(KEY_FOLDER_MODE, null)) ?: DestinationMode.SENDER_PICKS,
            folderDefaultPlace = preferences.getString(KEY_FOLDER_DEFAULT_PLACE, null)?.takeIf(::isPlaceId) ?: DEFAULT_PLACE_ID,
            allowReplaceFromOtherDevices = preferences.getBoolean(KEY_FOLDER_ALLOW_REPLACE, false),
            allowBrowseFromOtherDevices = preferences.getBoolean(KEY_FILES_ALLOW_BROWSE, true),
            autoResumeFiles = preferences.getBoolean(KEY_FILES_AUTO_RESUME, true),
            recentFolderDestinations = decodeDestinations(preferences.getString(KEY_FOLDER_RECENT, null)),
            logging = loggingPolicyFrom { key, default -> preferences.getBoolean(key, default) },
            preferredNotificationDeviceId = preferences.getString(KEY_PREFERRED_NOTIFICATION_DEVICE, null)?.takeIf { it.isNotBlank() && it.length <= 128 },
            focusShare = preferences.getBoolean(KEY_FOCUS_SHARE, false),
            focusFollow = preferences.getBoolean(KEY_FOCUS_FOLLOW, false),
            updatesRemoteStart = preferences.getBoolean(KEY_UPDATES_REMOTE_START, true),
            updatesAutoAll = if (preferences.contains(KEY_UPDATES_AUTO_ALL)) preferences.getBoolean(KEY_UPDATES_AUTO_ALL, false) else null,
            smsReplyAsSms = preferences.getBoolean(KEY_SMS_REPLY_AS_SMS, false),
            dialerAskFirst = preferences.getBoolean(KEY_DIALER_ASK_FIRST, false),
            callsOnSpeaker = preferences.getBoolean(KEY_CALLS_ON_SPEAKER, false),
            connectAwayChoice = if (preferences.contains(KEY_CONNECT_AWAY)) preferences.getBoolean(KEY_CONNECT_AWAY, true) else null,
            emailCodesChoice = if (preferences.contains(KEY_EMAIL_CODES)) preferences.getBoolean(KEY_EMAIL_CODES, true) else null,
            cloudCodesChoice = if (preferences.contains(KEY_CLOUD_CODES)) preferences.getBoolean(KEY_CLOUD_CODES, false) else null,
            phoneCodes = preferences.getBoolean(KEY_PHONE_CODES, false),
            shareAlwaysAsk = preferences.getBoolean("share.alwaysAsk", false),
            lastSharedMac = preferences.getString("share.lastMac", null),
        )
    }

    companion object {
        private const val KEY_DEVICE_NAME = "device_name"
        private const val KEY_NOTIFICATION_APPLICATION_PREFIX = "notification.application."
        private const val KEY_DISABLED_NOTIFICATION_PACKAGES = "notification.disabled_packages"
        private const val KEY_DIRECT_CALLS_ENABLED = "calls.direct_enabled"
        internal const val KEY_AUTO_CLIPBOARD_GLOBAL = "clipboard.auto.global"
        private const val KEY_AUTO_CLIPBOARD_DEVICE_PREFIX = "clipboard.auto.device."
        private const val KEY_BACKGROUND_CLIPBOARD = "clipboard.background.enabled"
        internal const val KEY_CLIPBOARD_FILES = "clipboard.files.enabled"
        private const val KEY_CLIPBOARD_EAGER_LIMIT = "clipboard.files.eager_limit"
        private const val KEY_KEEP_WIFI_AWAKE = "connection.keep_wifi_awake"
        internal const val KEY_FOLDER_MODE = "files.folder_destination"
        private const val KEY_FOLDER_DEFAULT_PLACE = "files.folder_default_place"
        private const val KEY_FOLDER_ALLOW_REPLACE = "files.folder_allow_replace"
        private const val KEY_FILES_ALLOW_BROWSE = "files.allow_browse"
        private const val KEY_FILES_AUTO_RESUME = "files.auto_resume"
        private const val KEY_FOLDER_RECENT = "files.folder_recent"
        private const val KEY_PREFERRED_NOTIFICATION_DEVICE = "notifications.preferred_device"
        internal const val KEY_FOCUS_SHARE = "focus.share"
        internal const val KEY_FOCUS_FOLLOW = "focus.follow"
        private const val KEY_UPDATES_REMOTE_START = "updates.remote_start"
        internal const val KEY_SCREEN_ON_BY_SYNC = "screen.on_by_sync"
        private const val KEY_UPDATES_AUTO_ALL = "updates.auto_all"
        private const val KEY_SMS_REPLY_AS_SMS = "sms.reply_as_sms"
        private const val KEY_DIALER_ASK_FIRST = "dialer.ask_first"
        private const val KEY_CALLS_ON_SPEAKER = "calls.start_on_speaker"
        internal const val KEY_CONNECT_AWAY = "connect.away"
        internal const val KEY_EMAIL_CODES = "codes.email"
        private const val KEY_CLOUD_CODES = "codes.cloud_when_no_mac"
        private const val KEY_CLOUD_SETTLED = "codes.cloud_settled"
        private const val KEY_PHONE_CODES = "codes.on_phone"
        private const val KEY_CLOUD_INSTALL_ID = "codes.cloud_install_id"
        private const val KEY_CLOUD_HISTORY = "codes.cloud_history"
        private const val KEY_CLOUD_INSTALL_ID_AT = "codes.cloud_install_id_at"
        private const val KEY_CONNECT_DEBUG_URL = "connect.debug.controlUrl"
        private const val KEY_CONNECT_DEBUG_RELAY_ONLY = "connect.debug.relayOnly"
    }
}

internal fun encodeDestinations(list: List<FolderDestination>): String =
    org.json.JSONArray().apply { list.forEach { put(it.toJson()) } }.toString()

internal fun decodeDestinations(json: String?): List<FolderDestination> = runCatching {
    val array = org.json.JSONArray(json ?: return emptyList())
    (0 until minOf(array.length(), 5)).mapNotNull { array.optJSONObject(it)?.let(FolderDestination::parse) }
}.getOrDefault(emptyList())

/** Preference keys of [LoggingPolicy], with their values. */
internal fun loggingPreferenceValues(policy: LoggingPolicy): Map<String, Boolean> = mapOf(
    "logging.connection" to policy.connection,
    "logging.calls" to policy.calls,
    "logging.calls.numbers" to policy.callNumbers,
    "logging.notifications" to policy.notifications,
    "logging.notifications.content" to policy.notificationContent,
    "logging.clipboard" to policy.clipboard,
    "logging.clipboard.previews" to policy.clipboardPreviews,
    "logging.files.names" to policy.fileNames,
    "logging.remote_control" to policy.remoteControl,
)

internal fun loggingPolicyFrom(read: (key: String, default: Boolean) -> Boolean): LoggingPolicy {
    val defaults = loggingPreferenceValues(LoggingPolicy())
    fun value(key: String) = read(key, defaults.getValue(key))
    return LoggingPolicy(
        connection = value("logging.connection"),
        calls = value("logging.calls"),
        callNumbers = value("logging.calls.numbers"),
        notifications = value("logging.notifications"),
        notificationContent = value("logging.notifications.content"),
        clipboard = value("logging.clipboard"),
        clipboardPreviews = value("logging.clipboard.previews"),
        fileNames = value("logging.files.names"),
        remoteControl = value("logging.remote_control"),
    )
}
