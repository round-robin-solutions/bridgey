package dev.bridgey.android

import dev.bridgey.android.files.parentDocumentId
import dev.bridgey.android.files.receivedFileOpenType
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ReceivedFileNotifierTest {
    private val types = mapOf(
        "pdf" to "application/pdf",
        "jpg" to "image/jpeg",
        "apk" to "application/vnd.android.package-archive",
        "weird" to "application/vnd.android.package-archive",
    )
    private fun typeOf(name: String) = receivedFileOpenType(name) { types[it] }

    @Test fun theTypeComesFromTheStoredNameNotTheSender() {
        assertEquals("application/pdf", typeOf("Invoice.PDF"))
        assertEquals("image/jpeg", typeOf("photo.final.jpg"))
    }

    @Test fun aLargeBatchKeepsOnlyTheNewestNotifications() {
        // 60 files: Android would refuse Bridgey's notifications past 50; the oldest are cancelled instead.
        val shown = (1..60).map { it to 1_000L + it }.shuffled()
        val retired = receivedToRetire(shown, keep = 8)
        assertEquals((1..53).toList(), retired.sorted())
        assertEquals("seven stay, with room for the new one", 7, shown.size - retired.size)
        assertEquals(emptyList<Int>(), receivedToRetire(listOf(1 to 1L, 2 to 2L), keep = 8))
    }

    @Test fun aBurstOfFilesSharesOneNotification() {
        // The 28 Nov soak's small-file batch: a file every 0.1 to 1.3 s. The first stands alone, the rest are counted.
        val burst = ReceivedBurst(windowMs = 10_000)
        val arrivals = listOf(0L, 68, 272, 623, 753, 1_949, 2_380, 3_270, 3_767, 4_532)
        assertEquals((1..10).toList(), arrivals.map { burst.arrived(it).count })
        // A file after a quiet spell starts again on its own.
        assertEquals(1, burst.arrived(4_532 + 10_000).count)
        assertEquals(2, burst.arrived(4_532 + 10_500).count)
        // A clock that went back (it should not) never counts as the same burst.
        assertEquals(1, burst.arrived(100).count)
    }

    @Test fun aBurstNamesItsDeviceOnlyWhenThereIsOne() {
        val burst = ReceivedBurst(windowMs = 10_000)
        assertEquals(ReceivedBurst.Arrival(1, "Work Mac"), burst.arrived(0, "Work Mac"))
        assertEquals(ReceivedBurst.Arrival(2, "Work Mac"), burst.arrived(100, "Work Mac"))
        assertEquals(ReceivedBurst.Arrival(3, null), burst.arrived(200, "Home PC"))
        assertEquals("mixed stays mixed", ReceivedBurst.Arrival(4, null), burst.arrived(300, "Home PC"))
        assertEquals(ReceivedBurst.Arrival(1, "Home PC"), burst.arrived(20_000, "Home PC"))
    }

    @Test fun theFolderOfAFileOnThePhone() {
        assertEquals("primary:Pictures/Trip", parentDocumentId("primary:Pictures/Trip/a.jpg"))
        assertEquals("primary:", parentDocumentId("primary:a.jpg"))
        assertNull(parentDocumentId("primary:"))
    }

    @Test fun onlyAFileNamedApkOpensTheInstaller() {
        assertEquals("application/vnd.android.package-archive", typeOf("update.apk"))
        assertEquals("application/vnd.android.package-archive", typeOf("update.APK"))
        assertNull("another name mapped to the installer type is refused", typeOf("file.weird"))
        assertNull(typeOf("no-extension"))
        assertNull(typeOf("file.unknownext"))
    }
}
