package dev.bridgey.android.activity

import dev.bridgey.android.validatedWebLink
import java.io.File
import java.util.concurrent.Executor
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONArray
import org.json.JSONObject

/** The filter chips on Home. */
enum class ActivityCategory { CLIPBOARD, FILES, ALERTS, CALLS, OTHER }

/**
 * What happened. Clipboard events keep a one-line preview (or "hidden" for sensitive clips),
 * alerts keep the app's name and package, incoming calls keep the caller when the call notification
 * shows one, links keep their address: all of these only while previews are on. Never notification
 * titles or text, or phone numbers. [mergeWindowMillis] folds a burst of the same event (same app and
 * caller for alerts, whichever device showed them) into one item with a count.
 */
enum class ActivityKind(val key: String, val category: ActivityCategory, val mergeWindowMillis: Long = 0) {
    CLIPBOARD_SENT("clipboard_sent", ActivityCategory.CLIPBOARD),
    CLIPBOARD_RECEIVED("clipboard_received", ActivityCategory.CLIPBOARD),
    CLIPBOARD_RECEIVE_FAILED("clipboard_receive_failed", ActivityCategory.CLIPBOARD),
    FILE_SENT("file_sent", ActivityCategory.FILES),
    FILE_RECEIVED("file_received", ActivityCategory.FILES),
    FILE_FAILED("file_failed", ActivityCategory.FILES),
    LINK_SENT("link_sent", ActivityCategory.OTHER),
    LINK_RECEIVED("link_received", ActivityCategory.OTHER),
    NOTIFICATIONS_SHOWN("notifications_shown", ActivityCategory.ALERTS, mergeWindowMillis = 15 * 60_000L),
    CALL_SHOWN("call_shown", ActivityCategory.CALLS, mergeWindowMillis = 60_000L),
    CALL_STARTED("call_started", ActivityCategory.CALLS),
    /** Calls window: a WhatsApp call a Mac started through this phone's WhatsApp. */
    WHATSAPP_CALL_STARTED("whatsapp_call_started", ActivityCategory.CALLS),
    /** Calls window: a call from a Mac waits for a tap on the phone's notification. */
    CALL_WAITING("call_waiting", ActivityCategory.CALLS),
    PING_SENT("ping_sent", ActivityCategory.OTHER),
    PING_RECEIVED("ping_received", ActivityCategory.OTHER),
    FIND_MAC("find_mac", ActivityCategory.OTHER),
    FIND_PHONE("find_phone", ActivityCategory.OTHER),
    PAIRED("paired", ActivityCategory.OTHER),

    /** A copy on this phone, offered to the other device (images, files, long text). */
    CLIP_OFFER_SENT("clip_offer_sent", ActivityCategory.CLIPBOARD),

    /** A copy on the other device, ready to paste here. */
    CLIP_OFFER_RECEIVED("clip_offer_received", ActivityCategory.CLIPBOARD),

    /** An item moved when it was pasted here. A burst from one paste folds into one item. */
    CLIP_PASTED("clip_pasted", ActivityCategory.CLIPBOARD, mergeWindowMillis = 60_000L),
    CLIP_PASTE_FAILED("clip_paste_failed", ActivityCategory.CLIPBOARD, mergeWindowMillis = 60_000L),

    /** A whole folder: name in fileName, plus file count, bytes, destination and a detail line (3.5). */
    FOLDER_SENT("folder_sent", ActivityCategory.FILES),
    FOLDER_RECEIVED("folder_received", ActivityCategory.FILES),
    FOLDER_INCOMPLETE("folder_incomplete", ActivityCategory.FILES),

    /**
     * Update all devices automatically (keys shared with the Mac; older readers drop unknown kinds). The
     * content is a short token: the version for done, the busy key for waiting, the skip reason for
     * skipped, the run failure for failed. deviceId null means this phone.
     */
    UPDATE_AUTO_DONE("update_auto_done", ActivityCategory.OTHER),
    UPDATE_AUTO_WAITING("update_auto_waiting", ActivityCategory.OTHER),
    UPDATE_AUTO_SKIPPED("update_auto_skipped", ActivityCategory.OTHER),
    UPDATE_AUTO_STARTED_BY("update_auto_started_by", ActivityCategory.OTHER),
    UPDATE_AUTO_FAILED("update_auto_failed", ActivityCategory.OTHER),
    /** Settings sync: a paired device changed settings here. The changes are tokens in detail ([SyncDetail]). */
    SETTINGS_SYNCED("settings_synced", ActivityCategory.OTHER),
    /** Codes over cloud: this phone asked the relay for the code in one text message. Content: the outcome word. */
    CODE_CLOUD_READ("code_cloud_read", ActivityCategory.OTHER),
    /** A guest link with a device began, brought text, or ended (docs/protocol.md "Guests"). Never the text. */
    GUEST_STARTED("guest_started", ActivityCategory.OTHER),
    GUEST_TEXT("guest_text", ActivityCategory.OTHER),
    GUEST_ENDED("guest_ended", ActivityCategory.OTHER),
    ;

    val isFolder: Boolean get() = this == FOLDER_SENT || this == FOLDER_RECEIVED || this == FOLDER_INCOMPLETE

    /** Update all devices automatically: a version, a busy key, a skip reason or a failure in [ActivityItem.content]. */
    val isAutoUpdate: Boolean
        get() = this == UPDATE_AUTO_DONE || this == UPDATE_AUTO_WAITING || this == UPDATE_AUTO_SKIPPED || this == UPDATE_AUTO_STARTED_BY || this == UPDATE_AUTO_FAILED

    /** Clipboard offers: what moved (text, image or file), how many and how big. */
    val isClipOffer: Boolean get() = this == CLIP_OFFER_SENT || this == CLIP_OFFER_RECEIVED || this == CLIP_PASTED || this == CLIP_PASTE_FAILED

    /** File events carry the file's name; clipboard offers the name of a single file, when previews are on. */
    val carriesFileName: Boolean get() = category == ActivityCategory.FILES || isClipOffer

    /** Clipboard events carry a text preview; incoming calls the caller. */
    val carriesPreview: Boolean get() = this == CLIPBOARD_SENT || this == CLIPBOARD_RECEIVED || this == CALL_SHOWN

    val carriesAppName: Boolean get() = this == NOTIFICATIONS_SHOWN || this == CODE_CLOUD_READ

    /** Forwarded to computers: one item, whichever of them showed it. */
    val isAlert: Boolean get() = this == NOTIFICATIONS_SHOWN || this == CALL_SHOWN

    /** One copy to several devices, one clip that came through several, or one alert: each device and how it went. */
    val carriesPeers: Boolean get() = this == CLIPBOARD_SENT || this == CLIPBOARD_RECEIVED || this == CLIP_OFFER_SENT || this == CLIP_OFFER_RECEIVED || isAlert

    /** What was received can be opened: the saved file's or folder's address. */
    val carriesTarget: Boolean get() = this == FILE_RECEIVED || this == FOLDER_RECEIVED || this == FOLDER_INCOMPLETE

    val carriesUrl: Boolean get() = this == LINK_SENT || this == LINK_RECEIVED

    /** The detail field: folder tokens, or settings sync tokens. */
    fun cleanDetail(value: String?): String? = when {
        isFolder -> FolderDetail.clean(value)
        this == SETTINGS_SYNCED -> dev.bridgey.android.sync.SyncDetail.clean(value)
        else -> null
    }

    companion object {
        fun fromKey(key: String?): ActivityKind? = entries.firstOrNull { it.key == key }
    }
}

/**
 * One stream item. These fields are the whole record, in memory and on disk; a unit test keeps
 * it that way. Kept out of diagnostics and logs.
 */
data class ActivityItem(
    val id: Long,
    val kind: ActivityKind,
    val deviceId: String?,
    val deviceName: String,
    val fileName: String?,
    /** Clipboard preview (at most 80 characters, one line) or caller. */
    val preview: String?,
    /** Forwarded notifications: the app's name. */
    val appName: String?,
    /** A clip marked sensitive: shown as "Hidden", no text kept. */
    val sensitive: Boolean,
    /** Automatic clipboard moved this item, rather than a manual Send. */
    val automatic: Boolean,
    val count: Int,
    val atMillis: Long,
    /** Clipboard offers: total size in bytes. */
    val bytes: Long? = null,
    /**
     * Clipboard offers: "text", "image" or "file". Automatic updates: a version or a short key ([ActivityKind.isAutoUpdate]).
     * Calls: [CALL_FROM_PHONE] or [CALL_FROM_APP].
     */
    val content: String? = null,
    /** Folders: how many files were saved (or sent). */
    val fileCount: Int? = null,
    /** Folders: display path of where it landed ("Pictures/Trip"), at most 128 characters. */
    val destination: String? = null,
    /**
     * Folders: what the detail line says, as tokens without names ("merged=12,links=3,failed=2", "timeout").
     * See [FolderDetail]. Settings synced: the changes as tokens ("calls=1,reduce_motion=0"), see SyncDetail.
     */
    val detail: String? = null,
    /**
     * Clipboard: every device one copy went to (or one clip came through), with how each one went. Alerts and
     * calls: every device that received it, and whether it alerted there. Names and states only. Null for items
     * from before, and for other kinds.
     */
    val peers: List<ActivityPeer>? = null,
    /** Alerts, and calls in an app: the app's package. Only with previews on. */
    val packageName: String? = null,
    /** Alerts: Bridgey's own hashed notification IDs, newest first. Never Android's key, which can hold a tag or number. */
    val notificationIds: List<String>? = null,
    /** Received files and folders: the content address they were saved at. */
    val target: String? = null,
    /** Links: the address. Only with previews on. */
    val url: String? = null,
)

/** [ActivityItem.content] of a call: from the phone's own dialler, or from an app such as WhatsApp. */
const val CALL_FROM_PHONE = "phone"
const val CALL_FROM_APP = "app"

/** How a copy or an alert went for one device. Keys are shared with the Mac, except [QUIET]. */
enum class ActivityPeerState(val key: String) {
    PENDING("pending"),
    DELIVERED("delivered"),
    FAILED("failed"),

    /** Clipboard (or Copy images and files) is off there. */
    OFF("off"),

    /** Alerts: it is in that device's history, without an alert, because another one alerted. */
    QUIET("quiet"),
    ;

    companion object {
        fun fromKey(key: String?): ActivityPeerState? = entries.firstOrNull { it.key == key }
    }
}

data class ActivityPeer(val deviceId: String?, val deviceName: String, val state: ActivityPeerState)

/** The folder detail tokens (3.5): counts and states only, never names. */
object FolderDetail {
    const val MERGED = "merged"
    const val REPLACED = "replaced"
    const val SAVED_AS_COPY = "saved_as_copy"
    const val LINKS = "links"
    const val HIDDEN = "hidden"
    const val SYSTEM = "system"
    const val OTHER_SKIPPED = "skipped"
    const val FAILED = "failed"
    const val EMPTY_SKIPPED = "empty_skipped"
    const val CANCELLED = "cancelled"
    const val CONNECTION_LOST = "connection_lost"
    const val TIMEOUT = "timeout"
    const val LOST_ACCESS = "lost_access"
    const val NO_SPACE = "no_space"

    private val pattern = Regex("^[a-z_]{1,24}(=[0-9]{1,7})?(,[a-z_]{1,24}(=[0-9]{1,7})?){0,15}$")

    fun encode(tokens: List<Pair<String, Int?>>): String? =
        tokens.joinToString(",") { (key, count) -> if (count == null) key else "$key=$count" }.takeIf { it.isNotEmpty() && pattern.matches(it) }

    fun decode(value: String?): List<Pair<String, Int?>> {
        if (value == null || !pattern.matches(value)) return emptyList()
        return value.split(',').map { token -> token.substringBefore('=') to token.substringAfter('=', "").toIntOrNull() }
    }

    fun clean(value: String?): String? = value?.takeIf { pattern.matches(it) }
}

/** The content kinds a clipboard offer item can record. */
internal val ClipContents = setOf("text", "image", "file")

/** An automatic update's token: a version name ("0.10.0-rr.1-beta.11") or a key ("call", "remote_off"). Never free text. */
private val AutoUpdateContent = Regex("^[A-Za-z0-9._+-]{1,64}$")

/** The content an item of [kind] may keep. */
internal fun cleanContent(kind: ActivityKind, content: String?): String? = when {
    kind.isClipOffer -> content?.takeIf { it in ClipContents }
    kind.isAutoUpdate -> content?.takeIf { AutoUpdateContent.matches(it) }
    kind == ActivityKind.CALL_SHOWN -> content?.takeIf { it == CALL_FROM_PHONE || it == CALL_FROM_APP }
    kind == ActivityKind.CODE_CLOUD_READ -> content?.takeIf { word -> dev.bridgey.android.agents.CloudRead.entries.any { it.word == word } }
    else -> null
}

/** One line, whitespace collapsed, at most [ActivityHistory.MAX_PREVIEW_LENGTH] characters ending with an ellipsis when cut. */
fun clipboardPreview(text: String?): String? {
    val line = text?.replace(Regex("\\s+"), " ")?.trim()?.takeIf { it.isNotEmpty() } ?: return null
    if (line.length <= ActivityHistory.MAX_PREVIEW_LENGTH) return line
    var end = ActivityHistory.MAX_PREVIEW_LENGTH - 1
    if (Character.isHighSurrogate(line[end - 1])) end -= 1
    return line.substring(0, end).trimEnd() + "\u2026"
}

/** Bounds and merging, kept pure so they are unit tested. */
object ActivityHistory {
    const val MAX_ITEMS = 200
    const val MAX_AGE_MILLIS = 7L * 24 * 60 * 60 * 1000
    const val MAX_PREVIEW_LENGTH = 80

    /** A clock set back should not leave items stuck on top for days. */
    private const val FUTURE_TOLERANCE_MILLIS = 5L * 60 * 1000
    private const val MAX_NAME_LENGTH = 128
    private const val MAX_FILE_NAME_LENGTH = 255
    private const val MAX_DESTINATION_LENGTH = 128
    const val MAX_PEERS = 16
    const val MAX_NOTIFICATION_IDS = 20
    private const val MAX_TARGET_LENGTH = 4_096

    /** One alert's rows for several devices were written together, a few milliseconds apart. */
    private const val FOLD_WINDOW_MILLIS = 2_000L

    private val packagePattern = Regex("^[A-Za-z][A-Za-z0-9_]*(\\.[A-Za-z0-9_]+)*$")
    private val notificationIdPattern = Regex("^[0-9a-f]{64}$")

    private fun cleanPackage(kind: ActivityKind, value: String?): String? =
        value?.takeIf { kind.isAlert && it.length <= 256 && packagePattern.matches(it) }

    private fun cleanNotificationIds(kind: ActivityKind, values: List<String>?): List<String>? =
        values?.takeIf { kind == ActivityKind.NOTIFICATIONS_SHOWN }?.filter(notificationIdPattern::matches)
            ?.distinct()?.take(MAX_NOTIFICATION_IDS)?.ifEmpty { null }

    private fun cleanTarget(kind: ActivityKind, value: String?): String? =
        value?.takeIf { kind.carriesTarget && it.startsWith("content://") && it.length <= MAX_TARGET_LENGTH }

    private fun cleanUrl(kind: ActivityKind, value: String?): String? =
        value?.takeIf { kind.carriesUrl }?.let(::validatedWebLink)

    private fun ActivityItem.devices(): List<ActivityPeer> = peers ?: listOf(ActivityPeer(deviceId, deviceName, ActivityPeerState.DELIVERED))

    /** Every device of two alerts that became one row, newest first. A device that alerted once counts as alerted. */
    private fun joinPeers(kind: ActivityKind, newer: List<ActivityPeer>, older: List<ActivityPeer>): List<ActivityPeer>? {
        val joined = (newer + older).groupBy { it.deviceId ?: it.deviceName }.values.map { same ->
            same.first().copy(state = if (same.any { it.state == ActivityPeerState.DELIVERED }) ActivityPeerState.DELIVERED else same.first().state)
        }
        return cleanPeers(kind, joined.sortedBy { if (it.state == ActivityPeerState.DELIVERED) 0 else 1 })
    }

    /**
     * Up to 1.1 Beta 2 one alert wrote one row per computer. Those rows (they have no peers) become one, with the
     * highest count, because each row counted the same alerts.
     */
    internal fun foldAlerts(items: List<ActivityItem>): List<ActivityItem> {
        val folded = ArrayList<ActivityItem>(items.size)
        val open = HashSet<Long>()
        items.forEach { item ->
            if (!item.kind.isAlert || item.peers != null || item.deviceId == null) {
                folded += item
                return@forEach
            }
            val index = folded.indexOfFirst { kept ->
                kept.id in open && kept.kind == item.kind && kept.appName == item.appName && kept.preview == item.preview &&
                    kotlin.math.abs(kept.atMillis - item.atMillis) <= FOLD_WINDOW_MILLIS && kept.devices().none { it.deviceId == item.deviceId }
            }
            if (index < 0) {
                open += item.id
                folded += item
            } else {
                val kept = folded[index]
                folded[index] = kept.copy(
                    count = maxOf(kept.count, item.count),
                    atMillis = maxOf(kept.atMillis, item.atMillis),
                    peers = joinPeers(item.kind, kept.devices(), item.devices()),
                )
            }
        }
        return folded
    }

    /** The peers an item of [kind] may keep: bounded, names trimmed, at most one entry per device. */
    fun cleanPeers(kind: ActivityKind, peers: List<ActivityPeer>?): List<ActivityPeer>? {
        if (!kind.carriesPeers || peers.isNullOrEmpty()) return null
        val seen = HashSet<String>()
        return peers.asSequence()
            .map { it.copy(deviceId = it.deviceId?.take(64), deviceName = cleanName(it.deviceName)) }
            .filter { it.deviceName.isNotEmpty() && (it.deviceId == null || seen.add(it.deviceId)) }
            .take(MAX_PEERS)
            .toList()
            .ifEmpty { null }
    }

    fun prune(items: List<ActivityItem>, now: Long): List<ActivityItem> =
        items.asSequence()
            .filter { it.atMillis >= now - MAX_AGE_MILLIS && it.atMillis <= now + FUTURE_TOLERANCE_MILLIS }
            .sortedByDescending { it.atMillis }
            .take(MAX_ITEMS)
            .toList()

    /** Newest first. Returns the new list; [nextId] is used only when a new item is created. */
    fun add(
        items: List<ActivityItem>,
        kind: ActivityKind,
        deviceId: String?,
        deviceName: String,
        fileName: String?,
        now: Long,
        nextId: Long,
        preview: String? = null,
        appName: String? = null,
        sensitive: Boolean = false,
        automatic: Boolean = false,
        bytes: Long? = null,
        content: String? = null,
        itemCount: Int = 1,
        fileCount: Int? = null,
        destination: String? = null,
        detail: String? = null,
        peers: List<ActivityPeer>? = null,
        packageName: String? = null,
        notificationIds: List<String>? = null,
        target: String? = null,
        url: String? = null,
    ): List<ActivityItem> {
        val cleanPeers = cleanPeers(kind, peers)
        val isSensitive = sensitive && kind.carriesPreview
        val cleanPreview = if (kind.carriesPreview && !isSensitive) clipboardPreview(preview) else null
        val cleanApp = if (kind.carriesAppName) appName?.trim()?.take(MAX_NAME_LENGTH)?.ifBlank { null } else null
        val cleanBytes = if (kind.isClipOffer || kind.isFolder) bytes?.coerceAtLeast(0) else null
        val cleanContent = cleanContent(kind, content)
        val cleanCount = if (kind.isClipOffer) itemCount.coerceIn(1, 9_999) else 1
        val cleanPackage = cleanPackage(kind, packageName)
        val cleanIds = cleanNotificationIds(kind, notificationIds)
        if (kind.isClipOffer && kind.mergeWindowMillis > 0) {
            val newest = items.firstOrNull()
            if (newest != null && newest.kind == kind && newest.deviceId == deviceId &&
                newest.peers?.map { it.deviceId } == cleanPeers?.map { it.deviceId } &&
                now >= newest.atMillis && now - newest.atMillis <= kind.mergeWindowMillis
            ) {
                val merged = newest.copy(
                    count = (newest.count + cleanCount).coerceAtMost(9_999),
                    bytes = if (newest.bytes == null || cleanBytes == null) null else newest.bytes + cleanBytes,
                    content = if (newest.content == cleanContent) cleanContent else "file",
                    fileName = null,
                    atMillis = now,
                    deviceName = cleanName(deviceName),
                )
                return prune(listOf(merged) + items.drop(1), now)
            }
        } else if (kind.mergeWindowMillis > 0) {
            // Alerts and calls: the device does not matter, or each computer would get its own row.
            val match = items.firstOrNull {
                it.kind == kind && it.appName == cleanApp && it.preview == cleanPreview && it.content == cleanContent &&
                    (it.packageName == null || cleanPackage == null || it.packageName == cleanPackage) &&
                    now >= it.atMillis && now - it.atMillis <= kind.mergeWindowMillis
            }
            if (match != null) {
                val sameDevice = cleanPeers == null && match.peers == null && match.deviceId == deviceId
                val newest = cleanPeers ?: listOf(ActivityPeer(deviceId, deviceName, ActivityPeerState.DELIVERED))
                val merged = match.copy(
                    count = (match.count + 1).coerceAtMost(9_999),
                    atMillis = now,
                    deviceId = deviceId?.take(64),
                    deviceName = cleanName(deviceName),
                    peers = if (sameDevice) null else joinPeers(kind, newest, match.devices()),
                    packageName = cleanPackage ?: match.packageName,
                    notificationIds = cleanNotificationIds(kind, cleanIds.orEmpty() + match.notificationIds.orEmpty()),
                )
                return prune(listOf(merged) + items.filter { it.id != match.id }, now)
            }
        }
        val item = ActivityItem(
            id = nextId,
            kind = kind,
            deviceId = deviceId?.take(64),
            deviceName = cleanName(deviceName),
            fileName = if (kind.carriesFileName) fileName?.trim()?.take(MAX_FILE_NAME_LENGTH)?.ifBlank { null } else null,
            preview = cleanPreview,
            appName = cleanApp,
            sensitive = isSensitive,
            automatic = automatic && kind.category == ActivityCategory.CLIPBOARD,
            count = cleanCount,
            atMillis = now,
            bytes = cleanBytes,
            content = cleanContent,
            fileCount = if (kind.isFolder) fileCount?.coerceIn(0, 1_000_000) else null,
            destination = if (kind.isFolder) destination?.trim()?.take(MAX_DESTINATION_LENGTH)?.ifBlank { null } else null,
            detail = kind.cleanDetail(detail),
            peers = cleanPeers,
            packageName = cleanPackage,
            notificationIds = cleanIds,
            target = cleanTarget(kind, target),
            url = cleanUrl(kind, url),
        )
        return prune(listOf(item) + items, now)
    }

    private fun cleanName(value: String): String = value.trim().take(MAX_NAME_LENGTH)

    fun encode(items: List<ActivityItem>): String = JSONArray().apply {
        items.forEach { item ->
            put(
                JSONObject()
                    .put("id", item.id)
                    .put("kind", item.kind.key)
                    .put("deviceId", item.deviceId ?: JSONObject.NULL)
                    .put("deviceName", item.deviceName)
                    .put("fileName", item.fileName ?: JSONObject.NULL)
                    .put("preview", item.preview ?: JSONObject.NULL)
                    .put("appName", item.appName ?: JSONObject.NULL)
                    .put("sensitive", item.sensitive)
                    .put("automatic", item.automatic)
                    .put("count", item.count)
                    .put("at", item.atMillis)
                    .put("bytes", item.bytes ?: JSONObject.NULL)
                    .put("content", item.content ?: JSONObject.NULL)
                    .put("fileCount", item.fileCount ?: JSONObject.NULL)
                    .put("destination", item.destination ?: JSONObject.NULL)
                    .put("detail", item.detail ?: JSONObject.NULL)
                    .apply {
                        item.packageName?.let { put("packageName", it) }
                        item.notificationIds?.let { put("notificationIds", JSONArray(it)) }
                        item.target?.let { put("target", it) }
                        item.url?.let { put("url", it) }
                        item.peers?.let { peers ->
                            put(
                                "peers",
                                JSONArray().apply {
                                    peers.forEach { peer ->
                                        put(
                                            JSONObject()
                                                .put("deviceId", peer.deviceId ?: JSONObject.NULL)
                                                .put("deviceName", peer.deviceName)
                                                .put("state", peer.state.key),
                                        )
                                    }
                                },
                            )
                        }
                    },
            )
        }
    }.toString()

    /** [encode], without the oldest items when all of them would not fit [maxBytes] (a longer file is not read back). */
    fun encodeWithin(items: List<ActivityItem>, maxBytes: Long): String {
        var kept = items
        while (true) {
            val json = encode(kept)
            if (kept.isEmpty() || json.toByteArray(Charsets.UTF_8).size <= maxBytes) return json
            kept = kept.take(kept.size * 3 / 4)
        }
    }

    /** An optional text field: absent, null and empty are all null. */
    private fun JSONObject.text(key: String): String? = if (isNull(key)) null else optString(key).ifEmpty { null }

    private fun decodePeers(kind: ActivityKind, array: JSONArray?): List<ActivityPeer>? {
        if (array == null || !kind.carriesPeers) return null
        val peers = (0 until minOf(array.length(), MAX_PEERS)).mapNotNull { index ->
            val value = array.optJSONObject(index) ?: return@mapNotNull null
            val state = ActivityPeerState.fromKey(value.optString("state")) ?: return@mapNotNull null
            ActivityPeer(value.optString("deviceId").takeIf { !value.isNull("deviceId") && it.isNotEmpty() }, value.optString("deviceName"), state)
        }
        return cleanPeers(kind, peers)
    }

    fun decode(json: String, now: Long): List<ActivityItem> {
        val array = runCatching { JSONArray(json) }.getOrNull() ?: return emptyList()
        val items = (0 until minOf(array.length(), MAX_ITEMS * 2)).mapNotNull { index ->
            val value = array.optJSONObject(index) ?: return@mapNotNull null
            val kind = ActivityKind.fromKey(value.optString("kind")) ?: return@mapNotNull null
            ActivityItem(
                id = value.optLong("id", -1L).takeIf { it >= 0 } ?: return@mapNotNull null,
                kind = kind,
                deviceId = value.optString("deviceId").takeIf { !value.isNull("deviceId") && it.isNotEmpty() }?.take(64),
                deviceName = cleanName(value.optString("deviceName")),
                fileName = if (kind.carriesFileName && !value.isNull("fileName")) {
                    value.optString("fileName").take(MAX_FILE_NAME_LENGTH).ifBlank { null }
                } else {
                    null
                },
                preview = if (kind.carriesPreview && !value.isNull("preview")) clipboardPreview(value.optString("preview")) else null,
                appName = if (kind.carriesAppName && !value.isNull("appName")) value.optString("appName").take(MAX_NAME_LENGTH).ifBlank { null } else null,
                sensitive = kind.carriesPreview && value.optBoolean("sensitive", false),
                automatic = kind.category == ActivityCategory.CLIPBOARD && value.optBoolean("automatic", false),
                count = value.optInt("count", 1).coerceIn(1, 9_999),
                atMillis = value.optLong("at", 0L),
                bytes = if ((kind.isClipOffer || kind.isFolder) && !value.isNull("bytes") && value.has("bytes")) value.optLong("bytes", -1L).takeIf { it >= 0 } else null,
                content = if (!value.isNull("content") && value.has("content")) cleanContent(kind, value.optString("content")) else null,
                fileCount = if (kind.isFolder && value.has("fileCount") && !value.isNull("fileCount")) value.optInt("fileCount", -1).takeIf { it >= 0 } else null,
                destination = if (kind.isFolder && value.has("destination") && !value.isNull("destination")) {
                    value.optString("destination").take(MAX_DESTINATION_LENGTH).ifBlank { null }
                } else {
                    null
                },
                detail = if (value.has("detail") && !value.isNull("detail")) kind.cleanDetail(value.optString("detail")) else null,
                peers = decodePeers(kind, value.optJSONArray("peers")),
                packageName = cleanPackage(kind, value.text("packageName")),
                notificationIds = value.optJSONArray("notificationIds")?.let { ids ->
                    cleanNotificationIds(kind, (0 until minOf(ids.length(), MAX_NOTIFICATION_IDS)).map { ids.optString(it) })
                },
                target = cleanTarget(kind, value.text("target")),
                url = cleanUrl(kind, value.text("url")),
            )
        }
        return prune(foldAlerts(items), now)
    }
}

/**
 * The local activity stream: in memory, plus a bounded copy in an owner-only file in the app's
 * no-backup directory (like the Mac app's notification history). Newest first, at most
 * [ActivityHistory.MAX_ITEMS] items, none older than seven days. Cleared from Settings.
 */
class ActivityLog(
    private val file: File?,
    private val io: Executor,
    private val clock: () -> Long = System::currentTimeMillis,
) {
    private val mutableItems = MutableStateFlow(load())
    val items: StateFlow<List<ActivityItem>> = mutableItems.asStateFlow()
    private var nextId = (mutableItems.value.maxOfOrNull { it.id } ?: 0L) + 1

    /** Taken out with [remove] since the last [clear]: Undo never brings back what was erased. */
    private val removedIds = HashSet<Long>()

    @Synchronized
    fun record(
        kind: ActivityKind,
        deviceId: String?,
        deviceName: String,
        fileName: String? = null,
        preview: String? = null,
        appName: String? = null,
        sensitive: Boolean = false,
        automatic: Boolean = false,
        bytes: Long? = null,
        content: String? = null,
        itemCount: Int = 1,
        fileCount: Int? = null,
        destination: String? = null,
        detail: String? = null,
        peers: List<ActivityPeer>? = null,
        packageName: String? = null,
        notificationIds: List<String>? = null,
        target: String? = null,
        url: String? = null,
    ): Long? {
        val now = clock()
        val newId = nextId
        val updated = ActivityHistory.add(
            mutableItems.value, kind, deviceId, deviceName, fileName, now, newId, preview, appName, sensitive, automatic,
            bytes, content, itemCount, fileCount, destination, detail, peers,
            packageName, notificationIds, target, url,
        )
        val created = updated.any { it.id == newId }
        if (created) nextId += 1
        mutableItems.value = updated
        persist(updated)
        // The new item, or the one it merged into (stamped now).
        return if (created) newId else updated.firstOrNull { it.kind == kind && it.atMillis == now }?.id
    }

    /** Takes one item out of the timeline. The file, link or notification it is about stays. Null when it is gone already. */
    @Synchronized
    fun remove(id: Long): ActivityItem? {
        val item = mutableItems.value.firstOrNull { it.id == id } ?: return null
        val updated = mutableItems.value.filter { it.id != id }
        removedIds += id
        mutableItems.value = updated
        persist(updated)
        return item
    }

    /** Undo of [remove]: the same items, back in their places. */
    @Synchronized
    fun restore(items: List<ActivityItem>) {
        val missing = items.filter { removedIds.remove(it.id) }
        if (missing.isEmpty()) return
        val updated = ActivityHistory.prune(mutableItems.value + missing, clock())
        mutableItems.value = updated
        persist(updated)
    }

    /** Drops expired items; called when the stream is shown. */
    @Synchronized
    fun prune() {
        val pruned = ActivityHistory.prune(mutableItems.value, clock())
        if (pruned != mutableItems.value) {
            mutableItems.value = pruned
            persist(pruned)
        }
    }

    /** Previews were turned off: what they kept goes now, not when the items are seven days old. */
    @Synchronized
    fun forgetDetails() {
        val updated = mutableItems.value.map {
            // The app a code was read from is a record of that access, kept with previews off too.
            it.copy(preview = null, packageName = null, url = null, appName = it.appName.takeIf { _ -> it.kind == ActivityKind.CODE_CLOUD_READ })
        }
        if (updated == mutableItems.value) return
        mutableItems.value = updated
        persist(updated)
    }

    @Synchronized
    fun clear() {
        removedIds.clear()
        mutableItems.value = emptyList()
        val target = file ?: return
        io.execute { synchronized(fileLock) { target.delete() } }
    }

    private val fileLock = Any()

    private fun load(): List<ActivityItem> {
        val target = file ?: return emptyList()
        return runCatching {
            if (!target.isFile || target.length() > MAX_FILE_BYTES) return emptyList()
            ActivityHistory.decode(target.readText(Charsets.UTF_8), clock())
        }.getOrDefault(emptyList())
    }

    private fun persist(items: List<ActivityItem>) {
        val target = file ?: return
        val json = ActivityHistory.encodeWithin(items, MAX_FILE_BYTES)
        io.execute {
            synchronized(fileLock) {
                runCatching {
                    target.parentFile?.mkdirs()
                    val temporary = File(target.parentFile, "${target.name}.tmp")
                    temporary.writeText(json, Charsets.UTF_8)
                    ownerOnly(temporary)
                    if (!temporary.renameTo(target)) {
                        target.delete()
                        temporary.renameTo(target)
                    }
                    ownerOnly(target)
                }
            }
        }
    }

    private fun ownerOnly(target: File) {
        target.setReadable(false, false)
        target.setReadable(true, true)
        target.setWritable(false, false)
        target.setWritable(true, true)
        target.setExecutable(false, false)
    }

    companion object {
        const val FILE_NAME = "activity-stream.json"
        private const val MAX_FILE_BYTES = 512L * 1024
    }
}
