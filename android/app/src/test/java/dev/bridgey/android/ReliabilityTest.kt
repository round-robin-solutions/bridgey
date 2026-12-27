package dev.bridgey.android

import java.io.ByteArrayInputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test

class ReliabilityTest {
    @Test fun boundedReaderAcceptsFramesAndEndOfStream() {
        val reader = ByteArrayInputStream("first\r\nsecond".toByteArray())

        assertEquals("first", reader.readProtocolLine())
        assertEquals("second", reader.readProtocolLine())
        assertNull(reader.readProtocolLine())
    }

    @Test fun boundedReaderRejectsOversizedFrameBeforeDispatch() {
        val reader = ByteArrayInputStream("x".repeat(9).toByteArray())

        assertThrows(ProtocolFrameTooLargeException::class.java) {
            reader.readProtocolLine(maxBytes = 8)
        }
    }

    @Test fun boundedReaderAcceptsFrameAtLimit() {
        val reader = ByteArrayInputStream(("x".repeat(8) + "\n").toByteArray())

        assertEquals("x".repeat(8), reader.readProtocolLine(maxBytes = 8))
    }

    @Test fun boundedReaderRejectsMalformedUtf8() {
        val reader = ByteArrayInputStream(byteArrayOf(0xC3.toByte(), 0x28, '\n'.code.toByte()))

        assertThrows(java.nio.charset.CharacterCodingException::class.java) {
            reader.readProtocolLine()
        }
    }

    @Test fun reconnectBackoffFollowsThePolicy() {
        // 2 s, 5 s, 15 s, 30 s, then every 60 s during the first hour; every 10 minutes after.
        assertEquals(listOf(2_000L, 5_000L, 15_000L, 30_000L, 60_000L, 60_000L, 60_000L),
            (0..6).map { ReconnectPolicy.delayMillis(it, 0) })
        assertEquals(60_000L, ReconnectPolicy.delayMillis(40, 3_599_999))
        assertEquals(600_000L, ReconnectPolicy.delayMillis(40, 3_600_000))
        assertEquals(2_000L, ReconnectPolicy.delayMillis(-1, 0))
    }

    @Test fun dropReasonsAreShortTokens() {
        assertEquals("reset_by_peer", socketDropReason(java.net.SocketException("Connection reset")))
        assertEquals("reset_by_peer", socketDropReason(java.net.SocketException("Connection reset by peer")))
        assertEquals("timed_out", socketDropReason(java.net.SocketTimeoutException("connect timed out")))
        assertEquals("refused", socketDropReason(java.net.ConnectException("failed to connect: ECONNREFUSED (Connection refused)")))
        assertEquals("host_unreachable", socketDropReason(java.net.NoRouteToHostException("Host unreachable")))
        assertEquals("protocol_error", socketDropReason(org.json.JSONException("bad")))
    }

    @Test fun heartbeatTimeoutRequiresNegotiatedSupport() {
        assertFalse(heartbeatExpired(false, lastReceivedAtMillis = 0, nowMillis = 60_000))
        assertFalse(heartbeatExpired(true, lastReceivedAtMillis = 40_000, nowMillis = 60_000))
        assertEquals(true, heartbeatExpired(true, lastReceivedAtMillis = 30_000, nowMillis = 60_000))
    }

    @Test fun interruptedTransfersBecomeRecoverableHistory() {
        val active = FileTransferState("a", "one", "Sending", true, 42, 2, true)
        val complete = FileTransferState("b", "two", "Saved", false, 100, 1, false)

        val recovered = recoverInterruptedTransfers(mapOf(active.id to active, complete.id to complete))

        assertFalse(recovered.getValue("a").active)
        assertEquals("Transfer interrupted. Reconnect to retry.", recovered.getValue("a").status)
        assertNull(recovered.getValue("a").progressPercent)
        assertEquals("Saved", recovered.getValue("b").status)
    }

    @Test fun filesWaitingForAComputerAreNotInterruptedOrPruned() {
        val waiting = (1..MAX_TRANSFER_HISTORY + 5).associate {
            "w$it" to FileTransferState("w$it", "f", "Waiting", true, null, it.toLong(), queued = true, waiting = true)
        }
        assertEquals(waiting, recoverInterruptedTransfers(waiting))
    }
}
