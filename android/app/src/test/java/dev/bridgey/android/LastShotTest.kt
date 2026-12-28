package dev.bridgey.android

import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class LastShotTest {
    private val now = 1_790_000_000_000L

    private fun screenshot(
        id: Long,
        ageMillis: Long,
        relativePath: String? = "DCIM/Screenshots/",
        bucket: String? = "Screenshots",
        size: Long = 420_000,
        pending: Boolean = false,
        dateTakenMillis: Long = 0,
    ) = ShotRow(
        kind = ShotKind.SCREENSHOT,
        id = id,
        relativePath = relativePath,
        bucket = bucket,
        dataPath = null,
        dateAddedSeconds = (now - ageMillis) / 1000,
        dateModifiedSeconds = (now - ageMillis) / 1000,
        dateTakenMillis = dateTakenMillis,
        size = size,
        pending = pending,
        mime = "image/png",
        name = "Screenshot_$id.png",
    )

    private fun recording(id: Long, ageMillis: Long, stoppedAgoMillis: Long = ageMillis, size: Long = 9_000_000, pending: Boolean = false) =
        screenshot(id, ageMillis, "Movies/Screen Recordings/", "Screen Recordings", size, pending).copy(
            kind = ShotKind.RECORDING, dateModifiedSeconds = (now - stoppedAgoMillis) / 1000, mime = "video/mp4", name = "Record_$id.mp4",
        )

    private fun pick(vararg rows: ShotRow) = pickLastShot(rows.toList(), now)

    @Test
    fun screenshotsFolderMatchesOxygenOsPathsCaseInsensitively() {
        assertTrue(isScreenshot("DCIM/Screenshots/", null, null))
        assertTrue(isScreenshot("pictures/SCREENSHOTS", null, null))
        assertTrue(isScreenshot(null, "screenshots", null))
        assertTrue(isScreenshot(null, null, "/storage/emulated/0/Pictures/Screenshots/Screenshot_1.png"))
        assertFalse(isScreenshot("DCIM/Camera/", "Camera", null))
        assertFalse(isScreenshot("Pictures/WhatsApp/", "WhatsApp", "/storage/emulated/0/Pictures/Screenshots.png"))
        assertFalse(isScreenshot("Pictures/Screenshots-old/", "Screenshots-old", null))
        // A folder another device sent.
        assertFalse(isScreenshot("Download/Bridgey/Screenshots/", "Screenshots", null))
    }

    @Test
    fun recordingsMatchEveryMakersFolderAndName() {
        fun inFolder(path: String, name: String = "Record_2026-12-27-10-15-00.mp4") = isScreenRecording(path, null, null, name)
        listOf(
            "Movies/Screen recorder/", "Movies/Screen Recordings/", "DCIM/Screen recordings/", "DCIM/ScreenRecorder/", "Movies/screen_record",
            "Movies/Screen-Recording/", "Movies/Screencast/", "DCIM/Screenshots/", "Pictures/Screenshots/",
        ).forEach { assertTrue(it, inFolder(it)) }
        assertTrue(isScreenRecording(null, "Screen recordings", null, "a.mp4"))
        assertTrue(isScreenRecording(null, null, "/storage/emulated/0/DCIM/ScreenRecorder/a.mp4", "a.mp4"))
        // Straight into Movies, by name.
        listOf("Screen_Recording_20261227_101500_One UI Home.mp4", "screen-20261227-101500.mp4", "Screenrecorder-2026-12-27-10-15-00-123.mp4")
            .forEach { assertTrue(it, inFolder("Movies/", it)) }
    }

    /** The query used to leave out OnePlus's Record_... files in Movies, so an older screenshot went instead. */
    @Test
    fun theQueryReturnsEveryNameThatCountsAsARecording() {
        val names = listOf(
            "Record_2026-12-27-10-15-00.mp4", "Screen_Recording_20261227_101500_One UI Home.mp4", "screen-20261227-101500.mp4",
            "Screenrecorder-2026-12-27-10-15-00-123.mp4",
        )
        fun asked(name: String) = shotTerms(ShotKind.RECORDING, "relative_path").any { (column, pattern) ->
            val like = pattern.split('%').joinToString(".*") { part -> part.split('_').joinToString(".") { Regex.escape(it) } }
            column == "_display_name" && Regex(like, RegexOption.IGNORE_CASE).matches(name)
        }
        names.forEach { name ->
            assertTrue(name, isScreenRecording("Movies/", "Movies", null, name))
            assertTrue(name, asked(name))
        }
        assertFalse(asked("VID_20261227_101500.mp4"))
    }

    @Test
    fun otherVideosAreNotRecordings() {
        assertFalse(isScreenRecording("DCIM/Camera/", "Camera", null, "VID_20261227_101500.mp4"))
        assertFalse(isScreenRecording("Download/", "Download", null, "Screen.Time.2026.1080p.mkv"))
        assertFalse(isScreenRecording("Movies/", "Movies", null, "The.Big.Screen.2026.mp4"))
        // Record_ alone says too little without the folder.
        assertFalse(isScreenRecording("Movies/", "Movies", null, "Record_1.mp4"))
        assertTrue(isScreenRecording("Movies/", "Movies", null, "Record_2026-12-27-10-15-00.mp4"))
        // Another device's recording, received by Bridgey.
        assertFalse(isScreenRecording("Download/Bridgey/", "Bridgey", null, "Screen_Recording_20261227_101500.mp4"))
    }

    @Test
    fun theNewerOfTheTwoGoesAtAnyAge() {
        val day = 24 * 60 * 60_000L
        val oldShot = screenshot(1, ageMillis = 40 * day)
        val oldRecording = recording(2, ageMillis = 30 * day)
        val camera = screenshot(9, ageMillis = 2_000, relativePath = "DCIM/Camera/", bucket = "Camera")
        assertEquals(ShotPick.Ready(oldRecording), pick(oldShot, oldRecording, camera))
        assertEquals(ShotPick.Ready(oldShot), pick(oldShot, camera))
        val newShot = screenshot(3, ageMillis = 10_000)
        assertEquals(ShotPick.Ready(newShot), pick(oldShot, newShot, oldRecording))
        assertEquals(ShotPick.None, pick(camera))
        assertEquals(ShotPick.None, pick())
    }

    @Test
    fun aRecordingCountsFromWhenItStopped() {
        // Started ten minutes ago, stopped a minute ago, with a screenshot in between.
        val shot = screenshot(2, ageMillis = 5 * 60_000L)
        val recording = recording(1, ageMillis = 10 * 60_000L, stoppedAgoMillis = 60_000L)
        assertEquals(ShotPick.Ready(recording), pick(shot, recording))
        // A date in the future says nothing about when.
        assertEquals(ShotPick.Ready(shot), pick(shot, recording.copy(dateModifiedSeconds = now / 1000 + 86_400)))
    }

    @Test
    fun dateTakenGivesMillisecondsOnlyWhenItAgreesWithDateAdded() {
        val added = screenshot(1, ageMillis = 20_000)
        val seconds = added.dateAddedSeconds * 1000
        assertEquals(seconds + 700, added.copy(dateTakenMillis = seconds + 700).addedMillis)
        // EXIF in the wrong time zone: ignore it.
        assertEquals(seconds, added.copy(dateTakenMillis = seconds + 5L * 60 * 60 * 1000).addedMillis)
    }

    @Test
    fun oneStillBeingWrittenIsWaitedForUntilItIsAbandoned() {
        val older = screenshot(1, ageMillis = 500_000)
        val pending = screenshot(3, ageMillis = 500, pending = true)
        assertEquals(ShotPick.Writing(pending), pick(older, pending))
        val empty = recording(4, ageMillis = 60 * 60_000L, stoppedAgoMillis = 400, size = 0)
        assertEquals(ShotPick.Writing(empty), pick(older, empty))
        // Left behind by a crash: it does not block the button for good.
        assertEquals(ShotPick.Ready(older), pick(older, screenshot(5, ageMillis = 120_000, size = 0)))
        val day = 24 * 60 * 60_000L
        val evenOlder = screenshot(6, ageMillis = 3 * day)
        assertEquals(ShotPick.Ready(evenOlder), pick(evenOlder, recording(7, ageMillis = 2 * day, pending = true)))
    }

    /** What MediaStore answers, one list for each time it is asked; the last one stays. */
    private class FakeSource(private vararg val answers: List<ShotRow>) : ShotSource {
        private var asked = 0
        override fun newest(kind: ShotKind): List<ShotRow> {
            val rows = answers[minOf(asked / ShotKind.entries.size, answers.lastIndex)]
            asked++
            return rows.filter { it.kind == kind }
        }
    }

    private val slept = mutableListOf<Long>()
    private val waits = mutableListOf<ShotKind>()
    private fun find(source: ShotSource) = runBlocking { LastShotFinder(source, now = { now }, sleep = { slept += it }).find { waits += it } }

    @Test
    fun aFinishedOneIsFoundWithoutWaiting() {
        val ready = screenshot(1, ageMillis = 3_000)
        assertEquals(ShotPick.Ready(ready), find(FakeSource(listOf(ready))))
        assertTrue(slept.isEmpty() && waits.isEmpty())
    }

    @Test
    fun aRecordingBeingSavedIsWaitedForAndMayComeBackAsAnotherRow() {
        val writing = recording(2, ageMillis = 200, pending = true, size = 0)
        val finished = recording(3, ageMillis = 100)
        assertEquals(ShotPick.Ready(finished), find(FakeSource(listOf(writing), listOf(writing), listOf(finished))))
        assertEquals(2, slept.size)
        assertEquals(listOf(ShotKind.RECORDING), waits)
    }

    @Test
    fun theWaitEndsSoonerForAScreenshotThanForARecording() {
        val shot = screenshot(2, ageMillis = 200, pending = true)
        assertEquals(ShotPick.Writing(shot), find(FakeSource(listOf(shot))))
        assertEquals(1_000L, slept.sum())
        slept.clear()
        val recording = recording(2, ageMillis = 200, pending = true)
        assertEquals(ShotPick.Writing(recording), find(FakeSource(listOf(recording))))
        assertEquals(10_000L, slept.sum())
    }

    @Test
    fun noAccessIsNothingFound() {
        assertEquals(ShotPick.None, find { throw SecurityException("no access") })
    }
}
