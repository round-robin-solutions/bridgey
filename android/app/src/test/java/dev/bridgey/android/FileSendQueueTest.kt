package dev.bridgey.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class FileSendQueueTest {
    @Test fun filesStartOneAfterAnotherInSelectionOrder() {
        val queue = FileSendQueue<String>()
        queue.enqueue("a", "first.txt")
        queue.enqueue("b", "second.txt")

        assertEquals("a" to "first.txt", queue.startNext())
        assertNull(queue.startNext())
        assertEquals(listOf("b"), queue.pendingIds())

        assertTrue(queue.finish("a"))
        assertEquals("b" to "second.txt", queue.startNext())
        assertTrue(queue.finish("b"))
        assertNull(queue.startNext())
        assertTrue(queue.isEmpty())
    }

    @Test fun finishingAnotherTransferDoesNotAdvanceTheQueue() {
        val queue = FileSendQueue<String>()
        queue.enqueue("a", "first.txt")
        queue.enqueue("b", "second.txt")
        queue.startNext()

        assertFalse(queue.finish("incoming"))
        assertFalse(queue.finish("b"))
        assertEquals(listOf("a"), queue.currentIds())
        assertTrue(queue.finish("a"))
        assertFalse(queue.finish("a"))
    }

    @Test fun cancellingAWaitingFileKeepsTheRest() {
        val queue = FileSendQueue<String>()
        listOf("a", "b", "c").forEach { queue.enqueue(it, "$it.txt") }
        queue.startNext()

        assertTrue(queue.removePending("b"))
        assertFalse(queue.removePending("a"))
        assertEquals(listOf("a"), queue.currentIds())
        assertEquals(listOf("c"), queue.pendingIds())
    }

    @Test fun cancellingTheRemainingQueueLeavesTheCurrentFile() {
        val queue = FileSendQueue<String>()
        listOf("a", "b", "c").forEach { queue.enqueue(it, "$it.txt") }
        queue.startNext()

        assertEquals(listOf("b", "c"), queue.removeAllPending())
        assertEquals(listOf("a"), queue.currentIds())
        assertTrue(queue.finish("a"))
        assertNull(queue.startNext())
    }

    @Test fun interruptionForgetsCurrentAndWaitingFiles() {
        val queue = FileSendQueue<String>()
        listOf("a", "b").forEach { queue.enqueue(it, "$it.txt") }
        queue.startNext()

        assertEquals(listOf("a", "b"), queue.removeAll())
        assertTrue(queue.isEmpty())
        assertFalse(queue.finish("a"))
    }

    @Test fun duplicateIdsAreIgnored() {
        val queue = FileSendQueue<String>()
        queue.enqueue("a", "first.txt")
        queue.enqueue("a", "again.txt")
        queue.startNext()
        queue.enqueue("a", "again.txt")

        assertEquals(emptyList<String>(), queue.pendingIds())
    }

    @Test fun parallelFilesKeepUpToFourInProgressInQueueOrder() {
        val queue = FileSendQueue<String>(capacity = PARALLEL_FILES)
        (1..6).forEach { queue.enqueue("f$it", "f$it.txt") }

        val started = generateSequence { queue.startNext()?.first }.toList()
        assertEquals(listOf("f1", "f2", "f3", "f4"), started)
        assertEquals(listOf("f5", "f6"), queue.pendingIds())

        assertTrue(queue.finish("f3"))
        assertEquals("f5" to "f5.txt", queue.startNext())
        assertNull(queue.startNext())
        assertEquals(listOf("f1", "f2", "f4", "f5"), queue.currentIds())
    }

    @Test fun queuedFilesPostNoNotificationUntilTheyStart() {
        val transfers = (1..50).associate { index ->
            "q$index" to FileTransferState("q$index", "file$index.txt", "Queued", active = true, progressPercent = null, queued = true)
        } + ("running" to FileTransferState("running", "now.txt", "Sending now.txt: 10%", active = true, progressPercent = 10)) +
            ("done" to FileTransferState("done", "old.txt", "old.txt saved on Mac", active = false, progressPercent = null))

        assertEquals(listOf("running"), notifiableTransfers(transfers).map { it.id })
    }

    @Test fun liveCardsShowRunningFirstThenTheQueueInOrder() {
        val transfers = listOf(
            FileTransferState("b", "b", "Queued", active = true, progressPercent = null, startedAtMillis = 2, queued = true),
            FileTransferState("a", "a", "Sending a: 5%", active = true, progressPercent = 5, startedAtMillis = 1),
            FileTransferState("c", "c", "Queued", active = true, progressPercent = null, startedAtMillis = 3, queued = true),
        ).associateBy { it.id }

        assertEquals(listOf("a", "b", "c"), dev.bridgey.android.ui.liveTransfers(transfers).map { it.id })
        fun cancelAll(rows: Map<String, FileTransferState>) =
            dev.bridgey.android.ui.transferCards(rows).map { (it as dev.bridgey.android.ui.LiveCard.Transfer).cancelAll }
        assertEquals(listOf(true, false, false), cancelAll(transfers))
        assertEquals(listOf(false), cancelAll(transfers.filterKeys { it == "a" }))
    }
}
