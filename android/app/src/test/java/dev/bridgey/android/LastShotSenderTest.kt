package dev.bridgey.android

import android.app.Application
import android.net.Uri
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** What the last screenshot or recording is sent as, where, and what the person reads. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class LastShotSenderTest {
    private class FakeLink(var target: String? = "work", var images: Boolean = true, var files: Boolean = true) : ShotLink {
        val sentImages = mutableListOf<Pair<LocalClip, String>>()
        val sentFiles = mutableListOf<Pair<Uri, String>>()
        override fun target() = target
        override fun name(deviceId: String) = "Work Mac".takeIf { deviceId == "work" }
        override fun takesImages(deviceId: String) = images
        override fun takesFiles(deviceId: String) = files
        override fun sendImage(clip: LocalClip, deviceId: String, onResult: (ClipboardSendResult) -> Unit) {
            sentImages += clip to deviceId
            onResult(ClipboardSendResult.DELIVERED)
        }
        override fun sendFile(uri: Uri, deviceId: String) = sentFiles.add(uri to deviceId)
    }

    private fun row(kind: ShotKind) = ShotRow(
        kind = kind, id = 7, relativePath = "Pictures/Screenshots/", bucket = "Screenshots", dataPath = null, dateAddedSeconds = 1_790_000_000,
        dateModifiedSeconds = 1_790_000_000, dateTakenMillis = 0, size = 420_000, pending = false,
        mime = if (kind == ShotKind.SCREENSHOT) "image/png" else "video/mp4", name = "fixture",
    )

    private fun tap(link: ShotLink, vararg rows: ShotRow, times: Int = 1): List<String> {
        val said = mutableListOf<String>()
        val finder = LastShotFinder(ShotSource { kind -> rows.filter { it.kind == kind } })
        repeat(times) {
            runBlocking { LastShotSender(ApplicationProvider.getApplicationContext(), link, this, finder) { said += it }.send() }
        }
        return said
    }

    @Test
    fun aScreenshotGoesAsAnImageToPasteAndAgainOnASecondTap() {
        val link = FakeLink()
        assertEquals(List(2) { "Sent screenshot to Work Mac" }, tap(link, row(ShotKind.SCREENSHOT), times = 2))
        assertEquals(2, link.sentImages.size)
        val (clip, device) = link.sentImages.first()
        assertEquals("work", device)
        assertEquals("image/png", (clip as LocalClip.Items).items.single().mime)
        assertTrue(link.sentFiles.isEmpty())
    }

    @Test
    fun aScreenshotGoesAsAFileWhereImagesAreNotTaken() {
        val link = FakeLink(images = false)
        assertEquals(listOf("Sending screenshot to Work Mac"), tap(link, row(ShotKind.SCREENSHOT)))
        assertEquals("work", link.sentFiles.single().second)
        assertTrue(link.sentImages.isEmpty())
    }

    @Test
    fun aRecordingIsAnOrdinaryFile() {
        val link = FakeLink()
        assertEquals(listOf("Sending screen recording to Work Mac"), tap(link, row(ShotKind.RECORDING)))
        assertEquals(row(ShotKind.RECORDING).uri() to "work", link.sentFiles.single())
        assertTrue(link.sentImages.isEmpty())
    }

    @Test
    fun itSaysWhenThereIsNothingToSendOrNowhereToSendIt() {
        assertEquals(listOf("No screenshots or screen recordings yet"), tap(FakeLink()))
        assertEquals(listOf("No computer is connected"), tap(FakeLink(target = null), row(ShotKind.SCREENSHOT)))
        val filesOff = FakeLink(files = false)
        assertEquals(listOf("File transfer is turned off on one of your devices"), tap(filesOff, row(ShotKind.RECORDING)))
        assertTrue(filesOff.sentFiles.isEmpty())
    }
}
