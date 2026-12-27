package dev.bridgey.android.sharing

import dev.bridgey.android.FileTransferState
import dev.bridgey.android.TransferEnd
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Send when it reconnects: once, for at most a day, across a restart. */
class WaitingLedgerTest {
    private val day = WaitingLedger.LIFETIME_MILLIS
    private fun file(id: String, device: String = "mac", at: Long = 0, stage: WaitingFile.Stage = WaitingFile.Stage.WAITING) =
        WaitingFile(id, device, "Work Mac", "content://photos/$id", "$id.jpg", at, stage, ownsRead = id == "a")
    private fun row(id: String, active: Boolean, outcome: TransferEnd? = null, retryable: Boolean = false) =
        FileTransferState(id, id, "", active, null, retryable = retryable, outcome = outcome)

    @Test fun filesGoInOrderToTheirOwnComputerAndOnlyOnce() {
        val ledger = WaitingLedger().add(listOf(file("a"), file("b", "other"), file("c")))!!
        assertEquals(listOf("a", "c"), ledger.due("mac", 1).map { it.id })
        val sending = ledger.moved(setOf("a", "c"), WaitingFile.Stage.SENDING)
        assertTrue("a second reconnect finds nothing to send", sending.due("mac", 2).isEmpty())
        assertEquals(listOf("b"), sending.due("other", 2).map { it.id })
    }

    @Test fun afterADayAFileIsNotSentButOneOnItsWayIsLeftAlone() {
        val ledger = WaitingLedger(listOf(file("a"), file("b", at = 10), file("c", stage = WaitingFile.Stage.SENDING)))
        assertEquals(day, ledger.nextExpiry())
        assertEquals(listOf("a"), ledger.expired(day).map { it.id })
        assertEquals(listOf("b"), ledger.due("mac", day).map { it.id })
    }

    @Test fun aRestartSendsAgainOnlyWhatCannotHaveArrived() {
        val before = WaitingLedger(listOf(
            file("a"), file("b", stage = WaitingFile.Stage.SENDING), file("c", stage = WaitingFile.Stage.CONFIRMING),
            file("d", stage = WaitingFile.Stage.FAILED), file("e", at = 9_000),
        ))
        val after = WaitingLedger.decode(before.encode()).restarted(now = 5_000) { "new" }
        assertEquals(listOf("a", "new", "e"), after.ledger.files.map { it.id })
        assertTrue(after.ledger.files.all { it.stage == WaitingFile.Stage.WAITING })
        assertEquals("a clock set back", 5_000L, after.ledger.files.last().createdAtMillis)
        assertEquals(listOf("c"), after.unsure.map { it.id })
        assertEquals(listOf("c", "d"), after.dropped.map { it.id })
    }

    /** What was left of a send after a dropped connection used to be in memory only, and a restart lost it. */
    @Test fun aSendADroppedConnectionStoppedGoesAgainAfterARestartUnlessItMayHaveArrived() {
        val sending = WaitingFile.Stage.SENDING
        val full = WaitingLedger((0 until WaitingLedger.MAX_FILES).map { file("waiting$it") })
        val held = WaitingLedger(listOf(file("a", stage = WaitingFile.Stage.CONFIRMING)))
            .interrupted(listOf(file("a", stage = sending), file("b", stage = sending), file("c", stage = WaitingFile.Stage.CONFIRMING)))
        assertEquals("one that waited is here already", listOf("a", "b", "c"), held.files.map { it.id })
        val restart = WaitingLedger.decode(held.encode()).restarted(now = 1) { "again" }
        assertEquals(listOf("again"), restart.ledger.files.map { it.id })
        assertEquals(listOf("a", "c"), restart.unsure.map { it.id })
        val over = full.interrupted(listOf(file("more", stage = sending)))
        assertEquals("never refused, also when read back", WaitingLedger.MAX_FILES + 1, WaitingLedger.decode(over.encode()).files.size)
    }

    @Test fun rowsDecideWhenAFileIsDone() {
        val ids = listOf("waiting", "sent", "cancelled", "interrupted", "failed", "refused", "gone")
        val ledger = WaitingLedger(ids.map { file(it) })
        val settled = ledger.settled(listOf(
            row("waiting", true), row("sent", false, TransferEnd.SENT), row("cancelled", false, TransferEnd.CANCELLED, retryable = true),
            row("interrupted", false, TransferEnd.INTERRUPTED, retryable = true), row("failed", false, TransferEnd.FAILED, retryable = true),
            row("refused", false, TransferEnd.FAILED),
        ).associateBy { it.id })
        assertEquals(listOf("waiting", "interrupted", "failed"), settled.files.map { it.id })
        assertEquals(WaitingFile.Stage.FAILED, settled.files.last().stage)
        assertEquals(listOf("waiting", "retry", "failed"), settled.replaced("interrupted", "retry").files.map { it.id })
    }

    @Test fun aDamagedFileLoadsWhatItCanAndTheQueueIsBounded() {
        assertEquals(WaitingLedger(), WaitingLedger.decode(null))
        assertEquals(WaitingLedger(), WaitingLedger.decode("{".toByteArray()))
        val text = String(WaitingLedger(listOf(file("a"), file("b"))).encode()).replaceFirst("\"WAITING\"", "\"LATER\"")
        assertEquals(listOf(file("b")), WaitingLedger.decode(text.toByteArray()).files)
        assertNull(WaitingLedger().add((0..WaitingLedger.MAX_FILES).map { file("$it") }))
    }

    @Test fun sharedNamesStayInsideTheirFolder() {
        assertEquals("_.._etc_passwd", safeFileName("/../etc/passwd"))
        assertEquals("file", safeFileName(".."))
        val long = safeFileName("\u0444".repeat(300) + ".jpeg")
        assertTrue(long.endsWith(".jpeg") && long.toByteArray().size <= 200)
    }
}
