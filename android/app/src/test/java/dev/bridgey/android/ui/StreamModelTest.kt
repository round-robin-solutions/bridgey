package dev.bridgey.android.ui

import dev.bridgey.android.FileTransferState
import dev.bridgey.android.PairingState
import dev.bridgey.android.TrustedDevice
import dev.bridgey.android.activity.ActivityCategory
import dev.bridgey.android.activity.ActivityItem
import dev.bridgey.android.activity.ActivityKind
import dev.bridgey.android.activity.ActivityPeer
import dev.bridgey.android.activity.ActivityPeerState
import dev.bridgey.android.activity.TransferOutcome
import dev.bridgey.android.activity.transferOutcome
import dev.bridgey.android.ui.motion.MotionMode
import dev.bridgey.android.ui.motion.resolveMotion
import dev.bridgey.core.discovery.DiscoveredPeer
import java.util.Calendar
import java.util.TimeZone
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class StreamModelTest {
    private val zone = TimeZone.getTimeZone("Asia/Kolkata")
    private val now = Calendar.getInstance(zone).apply {
        set(2026, Calendar.OCTOBER, 25, 9, 41, 0)
        set(Calendar.MILLISECOND, 0)
    }.timeInMillis

    private fun peer(id: String?, name: String) = DiscoveredPeer("svc-$name", id, name, "macos", 1, "10.0.0.2", 42_458)

    private fun item(id: Long, kind: ActivityKind, device: String, minutesAgo: Long) =
        ActivityItem(id, kind, device, device, if (kind.carriesFileName) "f.pdf" else null, null, null, false, false, 1, now - minutesAgo * 60_000)

    @Test
    fun ringsShowEveryTrustedDeviceAndNearbyOnesInReadingOrder() {
        val trusted = listOf(TrustedDevice("a", "Mac mini"), TrustedDevice("b", "Work MacBook"), TrustedDevice("c", "Personal Mac"))
        val peers = listOf(peer("c", "Personal Mac"), peer("z", "Studio"), peer(null, "Unknown"))
        val rings = deviceRings(trusted, peers, PairingState.Connected("b", "Work MacBook"))
        assertEquals(listOf("Work MacBook", "Personal Mac", "Mac mini", "Studio", "Unknown"), rings.map { it.name })
        assertEquals(listOf(RingState.CONNECTED, RingState.NEARBY, RingState.OFFLINE, RingState.NEARBY, RingState.NEARBY), rings.map { it.state })
        assertEquals(listOf(true, true, true, false, false), rings.map { it.trusted })
    }

    @Test
    fun aConnectedDeviceNotYetInTheTrustListStillShows() {
        val rings = deviceRings(emptyList(), emptyList(), PairingState.Connected("x", "New Mac"))
        assertEquals(RingState.CONNECTED, rings.single().state)
        assertTrue(rings.single().trusted)
    }

    @Test
    fun aDroppedMacSaysReconnectingRatherThanLookingIdle() {
        val trusted = listOf(TrustedDevice("a", "Work Mac"))
        val fresh = deviceRings(trusted, emptyList(), emptyList(), PairingState.Idle, mapOf("a" to dev.bridgey.android.ReconnectDisplay(now, struggling = false)))
        assertEquals(RingState.CONNECTING, fresh.single().state)
        assertTrue(fresh.single().canRetry)
        val struggling = deviceRings(trusted, emptyList(), emptyList(), PairingState.Idle, mapOf("a" to dev.bridgey.android.ReconnectDisplay(now, struggling = true)))
        assertEquals(RingState.OFFLINE, struggling.single().state)
        assertTrue(struggling.single().canRetry)
        val nearby = deviceRings(trusted, listOf(peer("a", "Work Mac")), emptyList(), PairingState.Idle, mapOf("a" to dev.bridgey.android.ReconnectDisplay(now, struggling = true)))
        assertEquals(RingState.NEARBY, nearby.single().state)
        // Connected devices and devices without a reconnect show as before.
        val connected = deviceRings(
            trusted, emptyList(), listOf(dev.bridgey.android.DeviceConnection("a", "Work Mac", dev.bridgey.android.DeviceLinkState())), PairingState.Idle,
            mapOf("a" to dev.bridgey.android.ReconnectDisplay(now, struggling = true)),
        )
        assertEquals(RingState.CONNECTED, connected.single().state)
        assertFalse(connected.single().canRetry)
        assertEquals(RingState.OFFLINE, deviceRings(trusted, emptyList(), emptyList(), PairingState.Idle).single().state)
    }

    @Test
    fun lastSeenIsATimeTodayADayThisWeekElseADate() {
        val zoneId = zone.toZoneId()
        val locale = java.util.Locale.UK
        val seen = Calendar.getInstance(zone).apply {
            set(2026, Calendar.OCTOBER, 25, 2, 56, 0)
            set(Calendar.MILLISECOND, 0)
        }.timeInMillis
        assertEquals("02:56", lastSeenText(seen, now, zoneId, locale, is24Hour = true))
        assertEquals("2:56 am", lastSeenText(seen, now, zoneId, locale, is24Hour = false).lowercase())
        assertEquals("Fri 02:56", lastSeenText(seen - 2 * 86_400_000L, now, zoneId, locale, is24Hour = true))
        assertEquals("15 Oct", lastSeenText(seen - 10 * 86_400_000L, now, zoneId, locale, is24Hour = true))
    }

    @Test
    fun connectingIsShownOnTheMatchingRing() {
        val rings = deviceRings(listOf(TrustedDevice("a", "Mac mini")), listOf(peer("a", "Mac mini")), PairingState.Connecting("Mac mini"))
        assertEquals(RingState.CONNECTING, rings.single().state)
    }

    @Test
    fun sendTargetPrefersThePickThenTheConnectedDevice() {
        val rings = deviceRings(
            listOf(TrustedDevice("a", "Mac mini"), TrustedDevice("b", "Work MacBook")),
            emptyList(),
            PairingState.Connected("b", "Work MacBook"),
        )
        assertEquals("b", sendTarget(rings, null)?.deviceId)
        assertEquals("a", sendTarget(rings, "a")?.deviceId)
        assertEquals("b", sendTarget(rings, "gone")?.deviceId)
        assertNull(sendTarget(emptyList(), null))
    }

    @Test
    fun streamGroupsByDayFiltersAndMarksRailEnds() {
        val items = listOf(
            item(5, ActivityKind.PING_SENT, "b", 1),
            item(4, ActivityKind.CALL_SHOWN, "b", 30),
            item(3, ActivityKind.FILE_RECEIVED, "c", 60),
            item(2, ActivityKind.NOTIFICATIONS_SHOWN, "b", 60 * 24),
            item(1, ActivityKind.PING_SENT, "a", 60 * 24 * 3),
        )
        val rows = streamRows(items, StreamFilter.ALL, null, now, zone)
        assertEquals(
            listOf("header:TODAY", "item:5", "item:4", "item:3", "header:YESTERDAY", "item:2", "header:EARLIER", "item:1"),
            rows.map { it.key },
        )
        val today = rows.filterIsInstance<StreamRow.Item>().filter { it.section == DaySection.TODAY }
        assertEquals(listOf(true, false, false), today.map { it.first })
        assertEquals(listOf(false, false, true), today.map { it.last })

        assertEquals(listOf("header:TODAY", "item:3"), streamRows(items, StreamFilter.FILES, null, now, zone).map { it.key })
        assertEquals(listOf("header:TODAY", "item:4"), streamRows(items, StreamFilter.CALLS, null, now, zone).map { it.key })
        assertEquals(listOf("header:YESTERDAY", "item:2"), streamRows(items, StreamFilter.ALERTS, null, now, zone).map { it.key })
        assertEquals(
            listOf("header:TODAY", "item:5", "item:4", "header:YESTERDAY", "item:2"),
            streamRows(items, StreamFilter.ALL, "b", now, zone).map { it.key },
        )
    }

    /** Report 1, bug 2: a copy or alert for several devices was on one device's page only. */
    @Test
    fun anItemForSeveralDevicesIsOnEachOfTheirPages() {
        val shared = item(1, ActivityKind.NOTIFICATIONS_SHOWN, "a", 1).copy(
            peers = listOf(ActivityPeer("a", "A", ActivityPeerState.DELIVERED), ActivityPeer("b", "B", ActivityPeerState.QUIET)),
        )
        fun onPage(id: String) = streamRows(listOf(shared), StreamFilter.ALL, id, now, zone).any { it.key == "item:1" }
        assertTrue(onPage("a"))
        assertTrue(onPage("b"))
        assertFalse(onPage("c"))
    }

    /** Clips recorded by earlier versions: they have their own screen now. */
    @Test
    fun streamLeavesClipsOut() {
        val clips = ActivityKind.entries.filter { it.category == ActivityCategory.CLIPBOARD }
        val items = (clips + ActivityKind.FILE_RECEIVED).mapIndexed { index, kind -> item(index.toLong(), kind, "a", index.toLong()) }
        val shown = streamRows(items, StreamFilter.ALL, null, now, zone).filterIsInstance<StreamRow.Item>().map { it.item.kind }
        assertEquals(listOf(ActivityKind.FILE_RECEIVED), shown)
        assertFalse(StreamFilter.CLIPBOARD in StreamFilter.chips)
    }

    @Test
    fun streamDropsItemsPastSevenDays() {
        val items = listOf(item(1, ActivityKind.PING_SENT, "a", 60 * 24 * 8))
        assertTrue(streamRows(items, StreamFilter.ALL, null, now, zone).isEmpty())
    }

    @Test
    fun liveTransfersAreRunningOrRetryable() {
        val transfers = listOf(
            FileTransferState("1", "a.pdf", "Sending a.pdf: 40%", active = true, progressPercent = 40, startedAtMillis = 1),
            FileTransferState("2", "b.pdf", "b.pdf saved on Mac", active = false, progressPercent = null, startedAtMillis = 2),
            FileTransferState("3", "c.pdf", "File transfer failed", active = false, progressPercent = null, startedAtMillis = 3, retryable = true),
        ).associateBy { it.id }
        assertEquals(listOf("3", "1"), liveTransfers(transfers).map { it.id })
    }

    @Test
    fun filesSentTogetherShareOneCard() {
        val batch = dev.bridgey.android.TransferBatch("p1", total = 30, photos = true)
        fun photo(id: String, at: Long, active: Boolean, queued: Boolean = false, percent: Int? = null) = FileTransferState(
            id, "$id.jpg", "status", active, percent, startedAtMillis = at, retryable = !active,
            deviceId = "a", deviceName = "Work Mac", queued = queued, outgoing = true, batch = batch,
        )
        val single = FileTransferState("z", "z.pdf", "Receiving z.pdf: 10%", active = true, progressPercent = 10, startedAtMillis = 1, outgoing = false)
        val rows = listOf(photo("p5", 5, active = true, percent = 50), photo("p2", 2, active = false), photo("p6", 6, active = true, queued = true), single)
        val cards = transferCards(rows.associateBy { it.id })
        val card = cards[0] as LiveCard.Batch
        assertEquals("transfer:p1", card.key)
        assertEquals(listOf("p5", "p2", "p6"), card.rows.map { it.id })
        assertEquals(27, card.done)
        assertEquals(1, card.failed)
        assertEquals("p5", card.current?.id)
        assertEquals(27.5f / 30f, card.progress!!, 0.0001f)
        assertTrue(card.cancelAll)
        assertEquals(LiveCard.Transfer(single), cards[1])

        // Only one is left to retry: its own card names it.
        assertEquals(listOf(LiveCard.Transfer(rows[1])), transferCards(mapOf("p2" to rows[1])))
    }

    @Test
    fun aTransferCardSaysNothingTwice() {
        fun t(status: String, active: Boolean = true) = FileTransferState("1", "a: b.pdf", status, active, null)
        assertEquals("12 MB of 40 MB \u00B7 3 MB/s", compactTransferStatus(t("Sending a: b.pdf: 30% \u00B7 12 MB of 40 MB \u00B7 3 MB/s"), "Preparing"))
        assertEquals("12 MB из 40 MB", compactTransferStatus(t("Отправка a: b.pdf: 30% \u00B7 12 MB из 40 MB"), "Preparing"))
        assertEquals("Queued", compactTransferStatus(t("Queued"), "Preparing"))
        // Why it ended stays whole.
        assertEquals("Transfer stalled: no data", compactTransferStatus(t("Transfer stalled: no data", active = false), "Preparing"))
    }

    @Test
    fun homeShowsTheTargetFirstAndServersAfterComputers() {
        val trusted = listOf(TrustedDevice("s", "OVH", platform = "cli"), TrustedDevice("p", "Personal Mac"), TrustedDevice("w", "Work Mac"))
        val rings = deviceRings(trusted, listOf(peer("z", "Studio")), PairingState.Connected("s", "OVH"))
        assertEquals(listOf("w", "p", "s", "z"), homeRings(rings, "w").map { it.deviceId })
        assertEquals(listOf("p", "w", "s", "z"), homeRings(rings, null).map { it.deviceId })
    }

    @Test
    fun iPhonesAndIPadsAreNotLaptops() {
        assertEquals("ios", devicePlatform(null, "ios", "Anna's phone"))
        assertEquals("ipados", devicePlatform(null, "ios", "Anna's iPad"))
        // Away, or trusted as a device again: only the name is left.
        assertEquals("ipados", devicePlatform("device", null, "Anna's iPad"))
        assertEquals("ios", devicePlatform(null, null, "Anna's iPhone"))
        assertEquals("cli", devicePlatform("cli", null, "iPad backup server"))
        assertEquals("macos", devicePlatform(null, "macos", "Work Mac"))
        // A Mac that is away says nothing either; a name that tells nothing stays unknown.
        assertEquals("macos", devicePlatform("device", null, "Work Mac"))
        assertEquals("macos", devicePlatform(null, null, "Anna's MacBook Pro"))
        assertEquals("windows", devicePlatform(null, "windows", "Mac replacement"))
        assertNull(devicePlatform("device", null, "Office"))
    }

    @Test
    fun homeKeepsTheMediaCardForAMomentAfterAPause() {
        assertTrue(showsHomeMedia(playing = true, lastPlayedAt = 0, now = now))
        assertTrue(showsHomeMedia(playing = false, lastPlayedAt = now - 60_000, now = now))
        assertFalse(showsHomeMedia(playing = false, lastPlayedAt = now - HOME_MEDIA_LINGER_MILLIS, now = now))
        assertFalse(showsHomeMedia(playing = false, lastPlayedAt = 0, now = now))
    }

    @Test
    fun finishedTransfersMapToStreamEvents() {
        // The outcome is set where a transfer ends (FolderActivityTest covers folders); the status is only text.
        fun t(outcome: dev.bridgey.android.TransferEnd?, active: Boolean = false, retryable: Boolean = false) =
            FileTransferState("1", "a.pdf", "status", active, null, retryable = retryable, outcome = outcome)
        assertNull(transferOutcome(t(null, active = true)))
        assertEquals(TransferOutcome.SENT, transferOutcome(t(dev.bridgey.android.TransferEnd.SENT)))
        assertEquals(TransferOutcome.RECEIVED, transferOutcome(t(dev.bridgey.android.TransferEnd.RECEIVED)))
        assertNull(transferOutcome(t(dev.bridgey.android.TransferEnd.CANCELLED)))
        assertNull(transferOutcome(t(dev.bridgey.android.TransferEnd.FAILED, retryable = true)))
        assertEquals(TransferOutcome.FAILED, transferOutcome(t(dev.bridgey.android.TransferEnd.FAILED)))
    }

    @Test
    fun onlyKeysAddedAfterTheFirstShowArrive() {
        val tracker = ArrivalTracker()
        tracker.update(listOf("item:2", "item:1"))
        assertFalse(tracker.consume("item:2"))
        tracker.update(listOf("item:3", "item:2", "item:1"))
        tracker.update(listOf("item:3", "item:2", "item:1"))
        assertTrue(tracker.consume("item:3"))
        assertFalse(tracker.consume("item:3"))
        // A key that was shown, removed and shown again is not new.
        tracker.update(listOf("item:3"))
        tracker.update(listOf("item:3", "item:1"))
        assertFalse(tracker.consume("item:1"))
    }

    @Test
    fun motionStillsWhenAndroidRemovesAnimations() {
        assertEquals(MotionMode.Full, resolveMotion(1f).mode)
        assertEquals(MotionMode.Instant, resolveMotion(0f).mode)
        val full = resolveMotion(1f)
        assertEquals(0.5f, full.pop.dampingRatio)
        assertEquals(600f, full.pop.stiffness)
        assertEquals(0.6f, full.small.dampingRatio)
        assertEquals(800f, full.small.stiffness)
        assertEquals(1600f, full.effects.stiffness)
        assertEquals(380f, full.page.stiffness)
        assertEquals(0.15f, full.pageSlideFraction)
        assertEquals(0.92f, full.pressScaleButton)
    }

    @Test
    fun notificationAppCountsExcludeDisabled() {
        assertEquals(2 to 3, notificationAppCounts(mapOf("a" to "A", "b" to "B", "c" to "C"), setOf("b")))
    }
}
