package dev.bridgey.android.ui

import dev.bridgey.android.BridgeyFeature
import dev.bridgey.android.FileTransferState
import java.time.ZoneId
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class DevicePageTest {
    @Test fun theHeaderScrollsAwayFirstAndUsesNoMoreThanItsHeight() {
        val header = CollapsingHeaderState()
        header.laidOut(100)
        assertEquals(-60f, header.scroll(-60f), 0f)
        assertEquals("the rest is the list's", -40f, header.scroll(-90f), 0f)
        assertEquals(100f, header.scrolled, 0f)
        assertEquals(100f, header.scroll(250f), 0f)
        assertEquals(0f, header.scrolled, 0f)
        // A header that got shorter while it was scrolled away stays just out of sight.
        header.scroll(-100f)
        header.laidOut(40)
        assertEquals(40f, header.scrolled, 0f)
        assertEquals(10f, header.scroll(10f), 0f)
    }

    @Test fun aGreyedActionNamesTheReasonThePersonCanActOnFirst() {
        assertEquals(ActionBlock.OFFLINE, actionBlock(connected = false, onEverywhere = false, onForDevice = false, onThere = false))
        assertEquals(ActionBlock.OFF_EVERYWHERE, actionBlock(connected = true, onEverywhere = false, onForDevice = false, onThere = false))
        assertEquals(ActionBlock.OFF_HERE, actionBlock(connected = true, onEverywhere = true, onForDevice = false, onThere = false))
        assertEquals(ActionBlock.OFF_THERE, actionBlock(connected = true, onEverywhere = true, onForDevice = true, onThere = false))
        assertNull(actionBlock(connected = true, onEverywhere = true, onForDevice = true, onThere = true))
    }

    /** Home and the device page used to answer "Connect X to send", though the files could wait for X. */
    @Test fun filesForAComputerThatIsAwayCanBePicked() {
        assertTrue(canStart(BridgeyFeature.FILES, emptySet(), filesWait = true))
        assertFalse("nothing else waits", canStart(BridgeyFeature.CLIPBOARD, emptySet(), filesWait = true))
        assertFalse(canStart(BridgeyFeature.FILES, emptySet(), filesWait = false))
        assertTrue(canStart(BridgeyFeature.FILES, setOf(BridgeyFeature.FILES), filesWait = false))
    }

    @Test fun aDevicePageShowsOnlyItsOwnCards() {
        fun transfer(id: String, device: String) =
            LiveCard.Transfer(FileTransferState(id, "f.pdf", "", active = true, progressPercent = null, deviceId = device), cancelAll = true)
        val cards = listOf(LiveCard.PairingReady(30), transfer("1", "work"), transfer("2", "mini"), LiveCard.Reconnecting("work", "Work Mac", null, struggling = false))
        val shown = deviceLiveCards(cards, "mini", ringing = false, linkFrom = null)
        assertEquals(listOf("transfer:2"), shown.map { it.key })
        assertFalse("Cancel all would stop the other device's file", (shown.single() as LiveCard.Transfer).cancelAll)
    }

    @Test fun aPickOnHomeLastsThroughRotationAndLapsesWhenBridgeyIsNextOpened() {
        val pick = TargetPick()
        pick.started()
        pick.deviceId = "work"
        pick.stopped(rotating = true)
        pick.started()
        assertEquals("work", pick.deviceId)
        pick.stopped(rotating = false)
        assertEquals("actions from the notification keep it", "work", pick.deviceId)
        pick.started()
        assertNull(pick.deviceId)
    }

    @Test fun aTimeOnAnotherDayGetsItsDate() {
        val zone = ZoneId.of("Asia/Kolkata")
        val now = java.time.LocalDateTime.of(2026, 12, 27, 9, 0).atZone(zone).toInstant().toEpochMilli()
        assertTrue(sameDay(now - 9 * 3_600_000L, now, zone))
        assertFalse(sameDay(now - 9 * 3_600_000L - 1, now, zone))
    }
}
