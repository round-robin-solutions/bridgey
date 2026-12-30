package dev.bridgey.android.ui

import dev.bridgey.android.DeviceConnection
import dev.bridgey.android.DeviceLinkState
import dev.bridgey.android.FileTransferState
import dev.bridgey.android.PairingState
import dev.bridgey.android.ReconnectDisplay
import dev.bridgey.android.TrustedDevice
import dev.bridgey.android.activity.ActivityCategory
import dev.bridgey.android.activity.ActivityHistory
import dev.bridgey.android.activity.ActivityItem
import dev.bridgey.core.discovery.DiscoveredPeer
import java.util.Calendar
import java.util.TimeZone

/*
 * Pure UI-state mapping for the Stream screens, unit tested without Android.
 */

/** How a device is reached right now. Each has its own ring style. */
enum class RingState {
    /** Connected over the local network (same Wi-Fi): the aurora gradient ring. */
    CONNECTED,

    /** Pairing or reconnecting. */
    CONNECTING,

    /** Seen on the network but not connected: dashed ring. */
    NEARBY,

    /** Paired but not seen: plain outline ring. */
    OFFLINE,
}

data class DeviceRing(
    /** Stable key for lists; the device id when known. */
    val key: String,
    val deviceId: String?,
    val name: String,
    val state: RingState,
    val trusted: Boolean,
    /** Platform from discovery ("macos", "windows", "linux", "android", "ios"; "ipados" for an iPad, by its name); null when unknown. */
    val platform: String?,
    /** Where to connect to pair or reconnect; null when not on the network. */
    val peer: DiscoveredPeer?,
    /** Set while a trusted, disconnected device is being retried. */
    val reconnect: ReconnectDisplay? = null,
    /** Connect anywhere: how a connected device is reached when it is not plain LAN (relay, direct, VPN). */
    val route: dev.bridgey.android.connect.ConnectRoute? = null,
    /** Paired for a while only: the time left. */
    val guest: GuestLeft? = null,
) {
    /** Offers "Retry now". */
    val canRetry: Boolean get() = trusted && reconnect != null && state != RingState.CONNECTED

    /** An agent device (the bridgey command, platform `cli`). */
    val isAgent: Boolean get() = platform == dev.bridgey.android.agents.AGENT_PLATFORM
}

/**
 * Every trusted device plus every device on the network, in reading order: connected, then
 * connecting, nearby paired, offline paired, and new devices last.
 */
fun deviceRings(
    trusted: List<TrustedDevice>,
    peers: List<DiscoveredPeer>,
    state: PairingState,
): List<DeviceRing> {
    val connected = (state as? PairingState.Connected)?.let { listOf(DeviceConnection(it.deviceId, it.peerName, DeviceLinkState())) }.orEmpty()
    return deviceRings(trusted, peers, connected, state)
}

/**
 * Multi-device: every connected device shows as connected at once; [pairing] (the pairing flow)
 * marks the device being paired as connecting.
 */
fun deviceRings(
    trusted: List<TrustedDevice>,
    peers: List<DiscoveredPeer>,
    connections: List<DeviceConnection>,
    pairing: PairingState,
    reconnecting: Map<String, ReconnectDisplay> = emptyMap(),
): List<DeviceRing> {
    val connectedIds = connections.mapTo(HashSet()) { it.deviceId }
    val connectingName = when (pairing) {
        is PairingState.Connecting -> pairing.peerName
        is PairingState.WaitingForAllow -> pairing.peerName
        is PairingState.Verification -> pairing.peerName
        else -> null
    }
    val trustedIds = trusted.mapTo(HashSet()) { it.id }
    val rings = trusted.map { device ->
        val peer = peers.firstOrNull { it.deviceIdHint == device.id }
        val retry = reconnecting[device.id]?.takeIf { device.id !in connectedIds }
        val ringState = when {
            device.id in connectedIds -> RingState.CONNECTED
            connectingName != null && (connectingName == device.name || connectingName == peer?.deviceNameHint) -> RingState.CONNECTING
            // Retrying: the connecting ring while it is fresh; after several misses the ring shows
            // how it is reached (nearby or offline) and the label says it is still retrying.
            retry != null && !retry.struggling && !retry.disconnectedByUser -> RingState.CONNECTING
            peer != null -> RingState.NEARBY
            else -> RingState.OFFLINE
        }
        val route = connections.firstOrNull { it.deviceId == device.id }?.state?.connectRoute
        DeviceRing(device.id, device.id, device.name, ringState, trusted = true, platform = if (device.isAgent) dev.bridgey.android.agents.AGENT_PLATFORM else devicePlatform(device.platform, peer?.platformHint, device.name), peer = peer, reconnect = retry, route = route)
    }.toMutableList()
    connections.filter { it.deviceId !in trustedIds }.forEach { connected ->
        val peer = peers.firstOrNull { it.deviceIdHint == connected.deviceId }
        rings += DeviceRing(connected.deviceId, connected.deviceId, connected.peerName, RingState.CONNECTED, trusted = true, platform = devicePlatform(null, peer?.platformHint, connected.peerName), peer = peer, route = connected.state.connectRoute)
    }
    peers
        .filter { peer -> peer.deviceIdHint == null || (peer.deviceIdHint !in trustedIds && peer.deviceIdHint !in connectedIds) }
        .forEach { peer ->
            val ringState = if (connectingName != null && connectingName == peer.deviceNameHint) RingState.CONNECTING else RingState.NEARBY
            rings += DeviceRing("peer:${peer.key}", peer.deviceIdHint, peer.deviceNameHint, ringState, trusted = false, platform = devicePlatform(null, peer.platformHint, peer.deviceNameHint), peer = peer)
        }
    return rings.withIndex()
        .sortedWith(compareBy({ order(it.value) }, { it.index }))
        .map { it.value }
}

/**
 * What a device is. An iPad announces the same "ios" as an iPhone, and a paired one says nothing while it is away, so
 * its name fills in ("Anna's iPad", "Work Mac"). [stored] "device" only means it is no longer an agent.
 */
internal fun devicePlatform(stored: String?, hint: String?, name: String): String? {
    val known = stored?.takeUnless { it == "device" } ?: hint
    return when {
        known != null && known != "ios" -> known
        name.contains("iPad", ignoreCase = true) -> "ipados"
        known == "ios" || name.contains("iPhone", ignoreCase = true) -> "ios"
        MacName.containsMatchIn(name) -> "macos"
        else -> null
    }
}

private val MacName = Regex("""\b(i?Mac|MacBook)\b""")

/** Home's strip: the send bar's device first, then computers and phones, then servers, then new devices to pair. */
fun homeRings(rings: List<DeviceRing>, targetId: String?): List<DeviceRing> = rings.sortedBy { ring ->
    when {
        ring.trusted && ring.deviceId != null && ring.deviceId == targetId -> 0
        ring.trusted && !ring.isAgent -> 1
        ring.trusted -> 2
        else -> 3
    }
}

private fun order(ring: DeviceRing): Int = when {
    ring.state == RingState.CONNECTED -> 0
    ring.state == RingState.CONNECTING -> 1
    ring.trusted && ring.state == RingState.NEARBY -> 2
    ring.trusted -> 3
    else -> 4
}

/** The device the send bar aims at: the user's pick when it still exists, else the connected one, else the first paired. */
fun sendTarget(rings: List<DeviceRing>, pickedId: String?): DeviceRing? {
    // Agents (the bridgey command) only receive answers: the send bar never aims at one.
    val targets = rings.filterNot { it.isAgent }
    return targets.firstOrNull { it.trusted && it.deviceId != null && it.deviceId == pickedId }
        ?: targets.firstOrNull { it.state == RingState.CONNECTED }
        ?: targets.firstOrNull { it.trusted }
}

/** The filter chips on Home ([chips]). */
enum class StreamFilter(val category: ActivityCategory?) {
    ALL(null),

    /**
     * Not a chip any more: clips have their own screen (ClipboardHistoryScreen.kt). Kept because Android saves the chosen
     * chip by name, and a name that is gone would crash the first start after an update.
     */
    CLIPBOARD(null),
    FILES(ActivityCategory.FILES),
    ALERTS(ActivityCategory.ALERTS),
    CALLS(ActivityCategory.CALLS),
    ;

    companion object {
        val chips: List<StreamFilter> = entries - CLIPBOARD
    }
}

enum class DaySection { TODAY, YESTERDAY, EARLIER }

sealed interface StreamRow {
    val key: String

    data class Header(val section: DaySection) : StreamRow {
        override val key: String get() = "header:${section.name}"
    }

    /** [first] and [last] are within the item's day section; they shape the timeline rail. */
    data class Item(val item: ActivityItem, val section: DaySection, val first: Boolean, val last: Boolean) : StreamRow {
        override val key: String get() = "item:${item.id}"
    }
}

fun daySection(atMillis: Long, now: Long, zone: TimeZone): DaySection {
    val today = startOfDay(now, zone)
    return when {
        atMillis >= today -> DaySection.TODAY
        atMillis >= startOfDay(today - 1, zone) -> DaySection.YESTERDAY
        else -> DaySection.EARLIER
    }
}

internal fun startOfDay(millis: Long, zone: TimeZone): Long = Calendar.getInstance(zone).run {
    timeInMillis = millis
    set(Calendar.HOUR_OF_DAY, 0)
    set(Calendar.MINUTE, 0)
    set(Calendar.SECOND, 0)
    set(Calendar.MILLISECOND, 0)
    timeInMillis
}

/**
 * The stream as list rows: newest first, filtered by category and (on a device page) by device,
 * grouped under Today, Yesterday and Earlier. Items past the seven day limit are dropped even
 * before the log prunes them. Clips recorded by earlier versions stay out: they have their own screen.
 */
fun streamRows(
    items: List<ActivityItem>,
    filter: StreamFilter,
    deviceId: String?,
    now: Long,
    zone: TimeZone,
): List<StreamRow> {
    val visible = ActivityHistory.prune(items, now)
        .filter { it.kind.category != ActivityCategory.CLIPBOARD }
        .filter { filter.category == null || it.kind.category == filter.category }
        // One copy or alert for several devices is on each of their pages.
        .filter { deviceId == null || it.deviceId == deviceId || it.peers.orEmpty().any { peer -> peer.deviceId == deviceId } }
    val rows = mutableListOf<StreamRow>()
    visible.groupBy { daySection(it.atMillis, now, zone) }
        .toSortedMap()
        .forEach { (section, sectionItems) ->
            rows += StreamRow.Header(section)
            sectionItems.forEachIndexed { index, item ->
                rows += StreamRow.Item(item, section, first = index == 0, last = index == sectionItems.lastIndex)
            }
        }
    return rows
}

/**
 * Transfers that need a card with an action: running ones (Cancel) and failed ones that can be retried,
 * newest first, then the queued files in the order they will be sent.
 */
fun liveTransfers(transfers: Map<String, FileTransferState>): List<FileTransferState> {
    val (queued, others) = transfers.values.filter { it.active || it.retryable }.partition { it.queued }
    return others.sortedByDescending { it.startedAtMillis } + queued.sortedBy { it.startedAtMillis }
}

/**
 * [liveTransfers] as cards: files that move together share one, a folder or a single file has its own. Cancel all
 * appears on the first running card once more than one is running.
 */
fun transferCards(transfers: Map<String, FileTransferState>): List<LiveCard> {
    val groups = liveTransfers(transfers).groupBy { it.batch?.id ?: it.id }.values
    val firstActive = groups.firstOrNull { rows -> rows.any { it.active } }?.takeIf { groups.count { rows -> rows.any { it.active } } > 1 }
    return groups.map { rows ->
        val first = rows.first()
        val batch = first.batch
        // One file, or the only one of its batch that is left to retry: its own card names it.
        if (batch == null || (rows.size == 1 && (batch.total <= 1 || !first.active))) {
            LiveCard.Transfer(first, cancelAll = rows === firstActive)
        } else {
            LiveCard.Batch(batch, rows, cancelAll = rows === firstActive)
        }
    }
}

/** How long Home keeps the media card after the music stops, so a pause there can be undone there. */
internal const val HOME_MEDIA_LINGER_MILLIS = 120_000L

/** Home shows the media card while the target plays, and for a little while after ([lastPlayedAt], 0 for never). */
internal fun showsHomeMedia(playing: Boolean, lastPlayedAt: Long, now: Long): Boolean =
    playing || (lastPlayedAt > 0 && now - lastPlayedAt < HOME_MEDIA_LINGER_MILLIS)

/** Notification apps that may forward, out of all seen. */
fun notificationAppCounts(applications: Map<String, String>, disabled: Set<String>): Pair<Int, Int> =
    applications.keys.count { it !in disabled } to applications.size

/**
 * Remembers which list keys were added after the list was first shown, so only those animate
 * in. Keys that come back into view by scrolling never count as new.
 */
class ArrivalTracker {
    private var known: Set<String>? = null
    private val arrived = LinkedHashSet<String>()

    /** Call with the current keys, in composition; idempotent for the same keys. */
    fun update(keys: List<String>) {
        val previous = known
        if (previous != null) keys.filter { it !in previous }.forEach { arrived += it }
        known = previous.orEmpty() + keys
        while (arrived.size > 64) arrived.remove(arrived.first())
    }

    /** True once for a key that arrived after the first update. */
    fun consume(key: String): Boolean = arrived.remove(key)
}

/** "02:56" today, "Mon 02:56" this week, else "26 Oct". */
fun lastSeenText(atMillis: Long, now: Long, zone: java.time.ZoneId, locale: java.util.Locale, is24Hour: Boolean): String {
    val at = java.time.Instant.ofEpochMilli(atMillis).atZone(zone)
    val today = java.time.Instant.ofEpochMilli(now).atZone(zone).toLocalDate()
    val time = if (is24Hour) "HH:mm" else "h:mm a"
    val pattern = when {
        at.toLocalDate() == today -> time
        now - atMillis < 6 * 86_400_000L -> "EEE $time"
        else -> "d MMM"
    }
    return java.time.format.DateTimeFormatter.ofPattern(pattern, locale).format(at)
}
