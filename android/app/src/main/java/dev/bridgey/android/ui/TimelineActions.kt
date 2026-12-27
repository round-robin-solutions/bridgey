package dev.bridgey.android.ui

import androidx.compose.material3.SnackbarHostState
import dev.bridgey.android.activity.ActivityItem
import dev.bridgey.android.activity.ActivityKind
import dev.bridgey.android.activity.CALL_FROM_APP
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/*
 * What a tap and the ⋯ menu do on each timeline row: rules only, unit tested without Android. TimelineUi.kt runs them.
 */

/** The one obvious thing a tap does. */
enum class RowTap { NOTIFICATION, APP, FILE, DOWNLOADS, FOLDER, LINK, CALL_HISTORY, DEVICE, UPDATES, CODES }

enum class RowMenu { CLEAR_NOTIFICATION, SHOW_IN_HISTORY, STOP_FORWARDING, NOTIFICATION_APPS, SHOW_IN_FOLDER, SHARE, SEND_TO, COPY_LINK }

/** Where a received file or folder is now. */
enum class SavedState {
    /** Not looked up yet: a stored address is taken to be right until then. */
    CHECKING,
    HERE,

    /** Moved or deleted. */
    GONE,

    /** No address, or Android does not let Bridgey look any more. */
    UNKNOWN,
}

data class SavedPlace(val uri: String?, val state: SavedState)

/** What is true about a row right now. Lookups run off the main thread, so a row starts with fewer actions and gains them. */
data class RowFacts(
    /** Settings > Privacy > Show previews in activity. */
    val previews: Boolean = true,
    /** The app an alert came from; null when unknown or previews are off. */
    val packageName: String? = null,
    /** The app a tap opens, when it is installed and has a screen. */
    val opens: String? = null,
    /** This row's notifications that still show, newest first, and those of them that can be cleared. */
    val showing: List<String> = emptyList(),
    val clearable: Set<String> = emptySet(),
    /** The app is in Notification apps and on. */
    val forwarding: Boolean = false,
    /** Notification history is on: a notification that is gone can be read there. */
    val history: Boolean = false,
    val saved: SavedPlace = SavedPlace(null, SavedState.UNKNOWN),
    /** The row's device has a page to open from here. */
    val devicePage: Boolean = false,
)

data class RowActions(val tap: RowTap?, val menu: List<RowMenu> = emptyList())

/** Only actions that can work now: a row never offers one that would fail. */
fun rowActions(item: ActivityItem, facts: RowFacts): RowActions = when (item.kind) {
    ActivityKind.NOTIFICATIONS_SHOWN -> RowActions(
        tap = if (facts.showing.isNotEmpty()) RowTap.NOTIFICATION else RowTap.APP.takeIf { facts.opens != null },
        menu = listOfNotNull(
            RowMenu.CLEAR_NOTIFICATION.takeIf { facts.clearable.isNotEmpty() },
            RowMenu.SHOW_IN_HISTORY.takeIf { facts.history && facts.packageName != null && facts.showing.isEmpty() },
            RowMenu.STOP_FORWARDING.takeIf { facts.packageName != null && facts.forwarding },
            RowMenu.NOTIFICATION_APPS,
        ),
    )
    // Older rows do not say which kind of call it was: the call history is right for most.
    ActivityKind.CALL_SHOWN -> RowActions(if (item.content == CALL_FROM_APP) RowTap.APP.takeIf { facts.opens != null } else RowTap.CALL_HISTORY)
    ActivityKind.CALL_STARTED -> RowActions(RowTap.CALL_HISTORY)
    ActivityKind.WHATSAPP_CALL_STARTED -> RowActions(RowTap.APP.takeIf { facts.opens != null })
    ActivityKind.FILE_RECEIVED -> when {
        facts.saved.state == SavedState.GONE -> RowActions(null)
        facts.saved.uri != null -> RowActions(RowTap.FILE, listOf(RowMenu.SHOW_IN_FOLDER, RowMenu.SHARE, RowMenu.SEND_TO))
        else -> RowActions(RowTap.DOWNLOADS.takeIf { facts.saved.state == SavedState.UNKNOWN })
    }
    ActivityKind.FOLDER_RECEIVED, ActivityKind.FOLDER_INCOMPLETE -> RowActions(
        when {
            facts.saved.state == SavedState.GONE -> null
            facts.saved.uri != null && facts.saved.state != SavedState.UNKNOWN -> RowTap.FOLDER
            else -> RowTap.DOWNLOADS.takeIf { item.destination?.startsWith(DOWNLOADS_FOLDER) == true }
        },
    )
    ActivityKind.LINK_SENT, ActivityKind.LINK_RECEIVED ->
        if (facts.previews && item.url != null) RowActions(RowTap.LINK, listOf(RowMenu.COPY_LINK)) else RowActions(null)
    ActivityKind.PAIRED, ActivityKind.PING_SENT, ActivityKind.PING_RECEIVED, ActivityKind.FIND_MAC, ActivityKind.FIND_PHONE,
    ActivityKind.SETTINGS_SYNCED -> RowActions(RowTap.DEVICE.takeIf { facts.devicePage })
    ActivityKind.UPDATE_AUTO_WAITING, ActivityKind.UPDATE_AUTO_SKIPPED, ActivityKind.UPDATE_AUTO_FAILED -> RowActions(RowTap.UPDATES)
    ActivityKind.CODE_CLOUD_READ -> RowActions(RowTap.CODES)
    else -> RowActions(null)
}

private const val DOWNLOADS_FOLDER = "Download/Bridgey"

/**
 * The app behind an alert or an app's call. Rows from before the package was stored: the one app with that name in
 * Notification apps. Null with previews off, because an icon or a menu line would name the app.
 */
internal fun packageOf(item: ActivityItem, applications: Map<String, String>, previews: Boolean): String? = when {
    !previews || !item.kind.isAlert -> null
    item.packageName != null -> item.packageName
    item.appName != null -> applications.filterValues { it == item.appName }.keys.singleOrNull()
    else -> null
}

/** "roundrobin.in/bridgey": the site and page. Never the query or fragment, which can hold sign-in tokens. */
internal fun linkTitle(url: String): String =
    url.substringAfter("://").substringBefore('?').substringBefore('#').removePrefix("www.").trimEnd('/').ifEmpty { url }

/** A received file that has a picture to show, by its name. */
internal fun isPicture(name: String?): Boolean = name?.substringAfterLast('.', "")?.lowercase() in PictureExtensions

private val PictureExtensions = setOf("jpg", "jpeg", "png", "webp", "gif", "heic", "heif", "avif", "bmp")

/** The timeline's data and callbacks. The defaults suit previews and tests: rows without actions. */
data class TimelineActions(
    /** Notifications showing on this phone, by hashed ID, and whether each can be cleared. */
    val shown: StateFlow<Map<String, Boolean>> = MutableStateFlow(emptyMap()),
    /** Apps whose notifications Bridgey has seen, package to name, and those turned off. */
    val applications: Map<String, String> = emptyMap(),
    val disabledApplications: Set<String> = emptySet(),
    /** Devices with a page to open; empty on a device's own page. */
    val devicePages: Set<String> = emptySet(),
    val notificationAccess: Boolean = true,
    val turnOnNotificationAccess: () -> Unit = {},
    /** Notification history on this phone is on. */
    val historyOn: Boolean = false,
    val tap: (ActivityItem, RowTap, RowFacts) -> Unit = { _, _, _ -> },
    val menu: (ActivityItem, RowMenu, RowFacts) -> Unit = { _, _, _ -> },
    val remove: (ActivityItem) -> Unit = {},
    /** Undo has its own bar: a status message in the usual one must not take it away. */
    val undo: SnackbarHostState? = null,
)
