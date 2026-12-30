package dev.bridgey.android.setup

/**
 * Every optional permission Bridgey may ask for on Android, in the Settings > Privacy > Permissions
 * order. The copy (name, why, without it) lives in strings_setup.xml under `perm_<key>_*`.
 */
enum class PermissionKind(val key: String) {
    NOTIFICATION_ACCESS("notification_access"),
    POST_NOTIFICATIONS("post_notifications"),
    PHONE_CALLS("phone_calls"),
    PHOTOS("photos"),
    /** v0.9 automation: Take photos for the Mac. */
    CAMERA("camera"),
    COMPANION_LINK("companion_link"),
    /** v0.9 automation: Do Not Disturb access, for Follow the Mac's Focus. */
    DO_NOT_DISTURB("do_not_disturb"),
    BATTERY("battery"),
    INSTALL_PACKAGES("install_packages"),
    /** Text messages (READ_SMS and SEND_SMS); the lab Code reader test reads the inbox with it too. */
    SMS("sms"),
    /** Text messages and the Calls window: names for numbers and contact search (READ_CONTACTS). Optional. */
    CONTACTS("contacts"),
    /** Calls window: recent calls on the Mac (READ_CALL_LOG). Optional. */
    CALL_LOG("call_log"),
    LOGS("logs"),
}

/** The chip on a Permissions row. */
enum class PermissionState { ALLOWED, NOT_ALLOWED, NOT_NEEDED_YET, NOT_ON_THIS_DEVICE }

/** What the phone says right now, read when the app comes to the front. */
data class PermissionFacts(
    val sdkInt: Int,
    /** Betas, nightlies and local builds carry the hidden Code reader test. */
    val labBuild: Boolean,
    val granted: Set<PermissionKind>,
    val notificationsOn: Boolean = true,
    val callsOn: Boolean = true,
    /** Send last screenshot or recording: its button comes with Send copied item (Clipboard on). */
    val lastShotOn: Boolean = true,
    val backgroundClipboardOn: Boolean = false,
    /** Files 2.0: the attach sheet's Photos and videos tab and Macs browsing this phone's media (Files on). */
    val mediaOn: Boolean = false,
    /** Take photos for the Mac (on by default; Android asks the first time a Mac asks for a photo). */
    val cameraOn: Boolean = true,
    /** Notifications > Focus > Follow the Mac's Focus (off by default). */
    val focusFollowOn: Boolean = false,
    /** Text messages (off by default). */
    val smsOn: Boolean = false,
    /** Two SIM slots: Text messages lists the SIMs (Phone and calls) so the Mac can pick one. */
    val dualSim: Boolean = false,
    /** Calls window (off by default): Phone and calls, contacts and call history. */
    val dialerOn: Boolean = false,
    /** Contacts, and call history, on computers (both off by default). */
    val contactsSyncOn: Boolean = false,
    val callHistorySyncOn: Boolean = false,
)

data class PermissionEntry(val kind: PermissionKind, val state: PermissionState) {
    /** Manage opens the system screen or, when not allowed, the explainer then the request. */
    val offersRequest: Boolean get() = state == PermissionState.NOT_ALLOWED || state == PermissionState.NOT_NEEDED_YET
}

object PermissionCatalog {
    /** Android 15: one-time codes are hidden from apps that are not linked to a nearby device. */
    const val COMPANION_LINK_SDK = 35

    fun entries(facts: PermissionFacts): List<PermissionEntry> =
        PermissionKind.entries.filter { built(it) }.map { PermissionEntry(it, state(it, facts)) }

    /** A build cannot request permissions removed from its manifest. */
    fun built(kind: PermissionKind): Boolean = when (kind) {
        PermissionKind.SMS -> dev.bridgey.android.BuildGates.sms
        PermissionKind.CONTACTS -> dev.bridgey.android.BuildGates.sms || dev.bridgey.android.BuildGates.contacts
        PermissionKind.CALL_LOG -> dev.bridgey.android.BuildGates.callLog
        PermissionKind.INSTALL_PACKAGES -> dev.bridgey.android.BuildGates.selfUpdate
        else -> true
    }

    fun state(kind: PermissionKind, facts: PermissionFacts): PermissionState {
        if (kind == PermissionKind.COMPANION_LINK && facts.sdkInt < COMPANION_LINK_SDK) return PermissionState.NOT_ON_THIS_DEVICE
        if (kind in facts.granted) return PermissionState.ALLOWED
        val needed = when (kind) {
            PermissionKind.NOTIFICATION_ACCESS, PermissionKind.COMPANION_LINK -> facts.notificationsOn
            PermissionKind.PHONE_CALLS -> facts.callsOn || (facts.smsOn && facts.dualSim) || facts.dialerOn
            PermissionKind.PHOTOS -> facts.lastShotOn || facts.mediaOn
            PermissionKind.CAMERA -> facts.cameraOn
            PermissionKind.DO_NOT_DISTURB -> facts.focusFollowOn
            PermissionKind.LOGS -> facts.backgroundClipboardOn
            // Text messages; the lab Code reader test also asks, when it starts.
            PermissionKind.SMS -> facts.smsOn
            PermissionKind.CONTACTS -> facts.smsOn || facts.dialerOn || facts.contactsSyncOn
            PermissionKind.CALL_LOG -> facts.dialerOn || facts.callHistorySyncOn
            PermissionKind.POST_NOTIFICATIONS, PermissionKind.BATTERY, PermissionKind.INSTALL_PACKAGES -> true
        }
        return if (needed) PermissionState.NOT_ALLOWED else PermissionState.NOT_NEEDED_YET
    }

    /** The permission a quick step asks for, so a skipped step shows up on the Permissions page. */
    fun forStep(step: QuickStep): PermissionKind? = when (step) {
        QuickStep.PAIR -> null
        QuickStep.NOTIFICATIONS -> PermissionKind.POST_NOTIFICATIONS
        QuickStep.NOTIFICATION_ACCESS -> PermissionKind.NOTIFICATION_ACCESS
        QuickStep.BATTERY -> PermissionKind.BATTERY
    }
}
