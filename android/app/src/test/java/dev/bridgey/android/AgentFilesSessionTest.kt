package dev.bridgey.android

import android.app.Application
import android.net.Uri
import androidx.test.core.app.ApplicationProvider
import dev.bridgey.android.agents.ServerFilesBlock
import dev.bridgey.android.agents.phoneMaySendToAgent
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.UUID
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.LooperMode

/**
 * The real PairingCoordinator and a fake server (an agent device) over loopback: a file the person sends it arrives,
 * and nothing else this phone could start reaches it.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
@LooperMode(LooperMode.Mode.PAUSED)
class AgentFilesSessionTest {
    private val loopback = InetAddress.getLoopbackAddress()
    private val serverId = UUID.randomUUID().toString()
    private val phoneId = UUID.randomUUID().toString()
    private val serverIdentity = java.security.KeyPairGenerator.getInstance("EC")
        .apply { initialize(java.security.spec.ECGenParameterSpec("secp256r1")) }.generateKeyPair()
    private val serverIdentityKey = Crypto.encodePublicKey(serverIdentity)

    @Before
    fun keystore() = FakeAndroidKeyStore.install()

    private class Peer(val socket: Socket) {
        /** The app's own frame reader, so the fake server can read binary frames once the session is authenticated. */
        val frames = ProtocolStreamReader(socket.getInputStream())
        val output = socket.getOutputStream()

        fun read(): JSONObject = JSONObject((frames.next() as? ProtocolFrame.Json ?: error("closed or binary")).text)

        fun write(frame: JSONObject) {
            output.write((frame.toString() + "\n").toByteArray())
            output.flush()
        }

        fun writeBinary(frame: ByteArray) {
            output.write(frame)
            output.flush()
        }
    }

    private fun waitFor(timeoutMillis: Long, condition: () -> Boolean): Boolean {
        val end = System.currentTimeMillis() + timeoutMillis
        while (System.currentTimeMillis() < end) {
            if (condition()) return true
            Thread.sleep(50)
        }
        return condition()
    }

    /** A committed first pairing with the fake server as the dialled end; the session key once both confirmed. */
    private fun pair(pairing: PairingCoordinator, server: ServerSocket): Pair<Peer, ByteArray> {
        pairing.pair(loopback.hostAddress!!, server.localPort, "Fake server")
        server.soTimeout = 10_000
        var peer: Peer
        var offer: JSONObject
        while (true) {
            peer = Peer(server.accept())
            offer = runCatching { peer.read() }.getOrNull() ?: continue
            if (offer.optString("kind") == "pairing.offer") break
        }
        val sessionId = offer.getString("sessionId")
        val mine = Crypto.generateKeyPair()
        val minePublic = Crypto.encodePublicKey(mine)
        peer.write(
            JSONObject().put("kind", "pairing.answer").put("sessionId", sessionId).put("deviceId", serverId)
                .put("deviceName", "Fake server").put("publicKey", minePublic).put("protocolVersion", 2),
        )
        val reveal = peer.read()
        val phonePublic = reveal.getString("publicKey")
        val material = Crypto.pairingMaterial(mine, phonePublic, sessionId, sasKeys = phonePublic to minePublic)
        assertTrue(waitFor(5_000) { pairing.pairingFlow.value is PairingState.Verification })
        pairing.confirm((pairing.pairingFlow.value as PairingState.Verification).token)
        assertEquals("pairing.confirm", peer.read().getString("kind"))
        val transcript = listOf("bridgey-auth-v1", sessionId, phoneId, serverId, phonePublic, minePublic).joinToString("\u0000").toByteArray()
        val signature = java.security.Signature.getInstance("SHA256withECDSA").apply {
            initSign(serverIdentity.private)
            update(transcript)
        }.sign()
        peer.write(
            JSONObject().put("kind", "pairing.confirm").put("sessionId", sessionId).put("deviceId", serverId)
                .put("identityKey", serverIdentityKey)
                .put("proof", Crypto.confirmationProof(material.key, sessionId, serverId, serverIdentityKey))
                .put("signature", java.util.Base64.getEncoder().encodeToString(signature)),
        )
        assertTrue("paired", waitFor(5_000) { pairing.connections.value.any { it.deviceId == serverId } })
        return peer to material.key
    }

    /** An encrypted, tagged message from the fake server. */
    private fun Peer.sendTagged(key: ByteArray, message: Message) {
        val tagged = message.copy(tag = SessionSecurity.tag(SessionSecurity.envelopeKey(key), serverId, message))
        write(JSONObject(tagged.encode()))
    }

    /** The phone paired with a server; [inbox]: its command saves files (it shows files_large_draft1). */
    private fun withServer(inbox: Boolean, block: (PairingCoordinator, Peer, ByteArray, String) -> Unit) {
        ServerSocket(0, 8, loopback).use { server ->
            val context = ApplicationProvider.getApplicationContext<Application>()
            val freePort = ServerSocket(0, 1, loopback).use { it.localPort }
            val pairing = PairingCoordinator(context, phoneId, "Test phone", port = freePort, settings = BridgeySettings(context, "Test phone"))
            val (peer, key) = pair(pairing, server)
            peer.frames.binaryAllowed = true
            peer.socket.soTimeout = 20_000
            var session = ""
            while (session.isEmpty()) {
                val message = peer.read()
                if (message.getString("kind") == "features.update") session = message.getString("sessionId")
            }
            val features = JSONObject().apply {
                BridgeyFeature.entries.forEach { put(it.key, true) }
                listOf("agent_draft1", "notify_draft1", "ask_draft1", FILES_FAST_FEATURE_KEY).forEach { put(it, true) }
                put(FILES_LARGE_FEATURE_KEY, inbox)
            }
            val sealed = Crypto.encrypt(key, JSONObject().put("version", 1).put("features", features).toString().toByteArray())
            peer.sendTagged(key, Message(kind = "features.update", sessionId = session, messageId = UUID.randomUUID().toString(),
                nonce = sealed.nonce, ciphertext = sealed.ciphertext))
            val expected = if (inbox) null else ServerFilesBlock.NEEDS_UPDATE
            assertTrue("an agent now", waitFor(5_000) { pairing.isAgent(serverId) && pairing.serverFilesBlock(serverId) == expected })
            block(pairing, peer, key, session)
            peer.socket.close()
        }
    }

    /** The kinds the phone sent until it answered a heartbeat, after time for anything started to leave. */
    private fun kindsSent(peer: Peer, key: ByteArray, session: String): List<String> {
        Thread.sleep(500)
        peer.sendTagged(key, Message(kind = "heartbeat.ping", sessionId = session, messageId = UUID.randomUUID().toString()))
        return generateSequence { peer.read().getString("kind") }.takeWhile { it != "heartbeat.pong" }.toList()
    }

    private fun source(bytes: ByteArray): Uri {
        FastFrameSessionTest.TestFileProvider.file = java.io.File.createTempFile("server", ".bin").apply { writeBytes(bytes); deleteOnExit() }
        FastFrameSessionTest.TestFileProvider.size = null
        org.robolectric.Robolectric.setupContentProvider(FastFrameSessionTest.TestFileProvider::class.java, "dev.bridgey.test.server")
        return Uri.parse("content://dev.bridgey.test.server/server.bin")
    }

    @Test
    fun aServerGetsAFileThePersonSendsAndNothingElse() = withServer(inbox = true) { pairing, peer, key, session ->
        val bytes = ByteArray(300_000) { (it * 31).toByte() }
        val file = source(bytes)
        assertTrue(pairing.canSendFilesTo(serverId))
        assertTrue(BridgeyFeature.entries.none { pairing.isFeatureAvailable(it, serverId) })
        assertNull("never suggested", pairing.suggestedDevice(BridgeyFeature.FILES).deviceId)
        assertFalse(pairing.canSendFolders(serverId))

        pairing.sendText("private", deviceId = serverId)
        pairing.autoSendClipboard("private", sensitive = false)
        pairing.sendPing(serverId)
        pairing.findMac(serverId)
        pairing.quickActions.request(BridgeyFeature.LINKS, "offer", "https://example.com", serverId)
        // No device named: the only connected device is the server, and it is still not a default.
        pairing.sendFile(file)
        val kinds = kindsSent(peer, key, session)
        assertTrue("only answers and the session itself: $kinds", kinds.all(::phoneMaySendToAgent))
        assertTrue(pairing.fileTransfers.value.isEmpty())

        pairing.sendFile(file, serverId)
        val received = java.io.ByteArrayOutputStream()
        var transferId: String? = null
        while (true) {
            when (val frame = peer.frames.next() ?: error("closed")) {
                is ProtocolFrame.Binary -> {
                    val payload = openFastFrameBody(frame.kind, frame.body, SessionSecurity.fastFrameKey(key), phoneId)
                    assertEquals(transferId, payload.id)
                    received.write(payload.plaintext)
                    peer.sendTagged(key, Message(kind = "files.chunk.ack", sessionId = session, transferId = payload.id, sequence = payload.sequence))
                }
                is ProtocolFrame.Json -> {
                    val message = Message.decode(frame.text)
                    if (message.kind == "files.offer") {
                        transferId = message.transferId
                        peer.sendTagged(key, Message(kind = "files.accept", sessionId = session, transferId = transferId))
                    } else if (message.kind == "files.complete") {
                        peer.sendTagged(key, Message(kind = "files.complete.ack", sessionId = session, transferId = transferId))
                        break
                    } else {
                        assertTrue(message.kind, phoneMaySendToAgent(message.kind))
                    }
                }
            }
        }
        assertArrayEquals(bytes, received.toByteArray())
        assertTrue("saved there", waitFor(5_000) { pairing.fileTransfers.value[transferId]?.outcome == TransferEnd.SENT })
    }

    /** The bridgey command released without an inbox says files is on and never answers an offer. */
    @Test
    fun aServerWithoutAnInboxIsNotOfferedAFile() = withServer(inbox = false) { pairing, peer, key, session ->
        val file = source(ByteArray(10))
        assertFalse(pairing.canSendFilesTo(serverId))
        pairing.sendFile(file, serverId)
        assertFalse("files.offer" in kindsSent(peer, key, session))
        assertTrue(pairing.fileTransfers.value.isEmpty())
    }
}
