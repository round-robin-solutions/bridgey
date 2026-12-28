package dev.bridgey.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class TransferBatchesTest {
    private val now = 1_000_000L

    private fun row(
        id: String, active: Boolean = true, outgoing: Boolean = true, batch: TransferBatch? = null, outcome: TransferEnd? = null,
        retryable: Boolean = false, deviceId: String = "mac", name: String = "$id.jpg", startedAt: Long = now, endedAt: Long = now,
    ) = FileTransferState(
        id, name, "status", active, null, startedAtMillis = startedAt, retryable = retryable, deviceId = deviceId, outgoing = outgoing,
        batch = batch, outcome = outcome, lastProgressAtMillis = endedAt,
    )

    private fun Map<String, FileTransferState>.totals() = values.mapNotNull { it.batch?.total }.distinct()

    @Test fun aCancelledFileLeavesTheCountAndAFailedOneThatCanBeRetriedStays() {
        assertNull(outgoingBatch(listOf("a")))
        val batch = outgoingBatch(listOf("a", "b", "c"))!!
        val rows = listOf("a", "b", "c").associateWith { row(it, batch = batch) }

        val failed = batched(rows + ("a" to row("a", active = false, batch = batch, outcome = TransferEnd.FAILED, retryable = true)), "a", now)
        assertEquals(listOf(3), failed.totals())

        val cancelled = batched(failed + ("b" to row("b", active = false, batch = batch, outcome = TransferEnd.CANCELLED)), "b", now)
        assertEquals(listOf(2), cancelled.totals())
        assertNull(cancelled.getValue("b").batch)
        // A second look at the same row changes nothing more.
        assertEquals(cancelled, batched(cancelled, "b", now))
    }

    @Test fun filesArrivingOneAfterAnotherJoinOneBatchPerDevice() {
        var rows = batched(mapOf("a" to row("a", outgoing = false)), "a", now)
        assertEquals(TransferBatch("a", 1, photos = true), rows.getValue("a").batch)

        rows = rows + ("a" to rows.getValue("a").copy(active = false, outcome = TransferEnd.RECEIVED))
        rows = batched(rows + ("b" to row("b", outgoing = false, name = "notes.pdf")), "b", now + 5_000)
        assertEquals(listOf(TransferBatch("a", 2, photos = false)), rows.values.map { it.batch }.distinct())

        rows = batched(rows + ("x" to row("x", outgoing = false, deviceId = "other")), "x", now + 5_000)
        assertEquals("x", rows.getValue("x").batch?.id)

        val later = rows.filterKeys { it == "a" }
        val fresh = batched(later + ("c" to row("c", outgoing = false)), "c", now + INCOMING_BATCH_GAP_MILLIS)
        assertEquals("c", fresh.getValue("c").batch?.id)
    }

    @Test fun aDroppedConnectionKeepsEveryFileThatCanGoAgain() {
        // The share sheet takes a thousand files; none may be dropped without a word.
        val batch = TransferBatch("f0", 1_000)
        val interrupted = (0 until 1_000).associate { "f$it" to row("f$it", active = false, batch = batch, outcome = TransferEnd.INTERRUPTED, retryable = true) }
        val done = (0 until 30).associate { "d$it" to row("d$it", active = false, outcome = TransferEnd.SENT, startedAt = now + it) }
        val kept = retainedTransfers(interrupted + done)
        assertEquals(1_000, kept.values.count { it.retryable })
        assertEquals((10 until 30).map { "d$it" }.toSet(), kept.keys.filter { it.startsWith("d") }.toSet())
    }
}
