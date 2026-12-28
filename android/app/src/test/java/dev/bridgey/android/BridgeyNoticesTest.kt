package dev.bridgey.android

import dev.bridgey.android.folders.FolderEnd
import dev.bridgey.android.folders.FolderSnapshot
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class BridgeyNoticesTest {
    private fun file(outcome: TransferEnd?, active: Boolean = false, retryable: Boolean = true) =
        FileTransferState("id", "Photo.jpg", "", active, null, retryable = retryable, deviceId = "work", deviceName = "Work Mac", outcome = outcome)

    private fun folder(end: FolderEnd, outcome: TransferEnd, outgoing: Boolean, download: Boolean = false) = file(outcome, retryable = false).copy(
        kind = TransferKind.FOLDER,
        folder = FolderSnapshot("id", "work", "Work Mac", "Trip", 3, 30, end = end, outgoing = outgoing, download = download),
    )

    @Test fun requestsToPairAlertOncePerDeviceAndOnlyAFewTimesInAll() {
        val alerts = PairingAlerts()
        assertTrue(alerts.admit("a", 0))
        assertFalse("it asks again every few seconds", alerts.admit("a", 5_000))
        assertTrue(alerts.admit("b", 6_000))
        assertFalse("two taking turns", alerts.admit("a", 7_000))
        // A device that changes its ID each time.
        assertEquals(1, (0 until 50).count { alerts.admit("new$it", 8_000L + it) })
        assertTrue("two minutes later", alerts.admit("a", 2 * 60_000L))
    }

    @Test fun onlyAFailureNobodyChoseIsTold() {
        assertTrue(failureToTell(file(TransferEnd.FAILED), resumesByItself = false))
        assertFalse(failureToTell(file(TransferEnd.CANCELLED), resumesByItself = false))
        assertFalse(failureToTell(file(TransferEnd.SENT), resumesByItself = false))
        assertFalse(failureToTell(file(null, active = true), resumesByItself = false))
    }

    @Test fun anInterruptionIsQuietWhileItResumesByItself() {
        assertFalse(failureToTell(file(TransferEnd.INTERRUPTED), resumesByItself = true))
        assertTrue(failureToTell(file(TransferEnd.INTERRUPTED), resumesByItself = false))
    }

    @Test fun aReceivedFolderWithMissingFilesHasItsOwnNotification() {
        assertFalse(failureToTell(folder(FolderEnd.INCOMPLETE, TransferEnd.FAILED, outgoing = false), resumesByItself = false))
        assertTrue(failureToTell(folder(FolderEnd.TIMED_OUT, TransferEnd.FAILED, outgoing = false), resumesByItself = false))
        assertTrue(failureToTell(folder(FolderEnd.INCOMPLETE, TransferEnd.FAILED, outgoing = true), resumesByItself = false))
        assertFalse(failureToTell(folder(FolderEnd.INCOMPLETE, TransferEnd.FAILED, outgoing = true, download = true), resumesByItself = false))
    }

    /** A file whose source is gone cannot be retried, and is still one this phone could not send. */
    @Test fun aFailedSendIsNeverCalledAReceive() {
        assertTrue(sentFromHere(file(TransferEnd.FAILED, retryable = false).copy(outgoing = true)))
        assertFalse(sentFromHere(file(TransferEnd.FAILED, retryable = false).copy(outgoing = false)))
        assertTrue("a row that does not say", sentFromHere(file(TransferEnd.FAILED, retryable = true)))
    }

    @Test fun retryIsForDevicesTheseHandsDidNotDisconnect() {
        val states = mapOf("home" to ReconnectDisplay(null, struggling = false, disconnectedByUser = true), "work" to ReconnectDisplay(null, struggling = true))
        assertEquals(listOf("work"), retryableDevices(listOf("home", "work"), emptyList(), states))
        assertEquals("nothing to retry while a device is connected", emptyList<String>(), retryableDevices(listOf("home", "work"), listOf("work"), states))
        assertEquals(emptyList<String>(), retryableDevices(listOf("home"), emptyList(), states))
    }
}
