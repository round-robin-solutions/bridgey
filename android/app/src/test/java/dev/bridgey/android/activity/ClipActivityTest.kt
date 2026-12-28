package dev.bridgey.android.activity

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Test

/** The devices an item names, and how each went. */
class ClipActivityTest {
    private val now = 1_800_000_000_000L

    @Test
    fun peersAreBoundedAndOnlyOnClipboardKinds() {
        val many = (0 until 40).map { ActivityPeer("d$it", "Device $it", ActivityPeerState.DELIVERED) }
        assertEquals(ActivityHistory.MAX_PEERS, ActivityHistory.cleanPeers(ActivityKind.CLIPBOARD_SENT, many)!!.size)
        assertNull(ActivityHistory.cleanPeers(ActivityKind.PING_SENT, many))
        val json = """[{"id":1,"kind":"clipboard_sent","deviceId":"a","deviceName":"A","count":1,"at":$now,
            "peers":[{"deviceId":"a","deviceName":"A","state":"delivered"},{"deviceName":"B","state":"teleported"}]}]"""
        assertEquals(listOf("A"), ActivityHistory.decode(json, now).single().peers!!.map { it.deviceName })
        assertFalse(ActivityHistory.encode(listOf(ActivityHistory.decode(json, now).single().copy(peers = null))).contains("peers"))
    }

    @Test
    fun namesJoinPlainly() {
        assertEquals("A", joinDeviceNames(listOf("A")))
        assertEquals("A and B", joinDeviceNames(listOf("A", "B")))
        assertEquals("A, B and C", joinDeviceNames(listOf("A", "B", "C")))
    }
}
