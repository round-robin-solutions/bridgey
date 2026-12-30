package dev.bridgey.android

import android.app.Application
import android.content.Context
import androidx.test.core.app.ApplicationProvider
import dev.bridgey.android.account.AccountPin
import dev.bridgey.android.account.AccountTrust
import dev.bridgey.android.account.AccountWaiting
import dev.bridgey.android.account.WaitingWhy
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.security.KeyPair
import java.util.UUID
import org.json.JSONObject
import org.junit.After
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
 * A reconnect needs the saved key, from its offer until it is connected: the real PairingCoordinator and a fake Mac that
 * dials it over loopback. A pairing with a code is in LanFirstSessionTest and the PairingCoordinator tests.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
@LooperMode(LooperMode.Mode.PAUSED)
class ReconnectSavedKeyTest {
    private val loopback = InetAddress.getLoopbackAddress()
    private val macId = UUID.randomUUID().toString()
    private val phoneId = UUID.randomUUID().toString()
    private val savedIdentity = Crypto.generateKeyPair()
    private val phones = mutableListOf<PairingCoordinator>()
    private val trust by lazy {
        ApplicationProvider.getApplicationContext<Application>().getSharedPreferences("bridgey.trust", Context.MODE_PRIVATE)
    }

    @Before
    fun keystore() = FakeAndroidKeyStore.install()

    @After
    fun stop() = phones.forEach { it.stop() }

    private class Phone(val pairing: PairingCoordinator, val port: Int)

    private fun savePaired(id: String) {
        trust.edit().putString("peer.$id.name", "Fake Mac").putString("peer.$id.identityKey", Crypto.encodePublicKey(savedIdentity))
            .putLong("peer.$id.protocol", 2L).commit()
    }

    /** Makes the fake Mac's record a guest's, ending at [end]. */
    private fun saveGuest(end: Long) {
        trust.edit().putBoolean("peer.$macId.guest", true).putLong("peer.$macId.expiresAt", end).putLong("peer.$macId.ownEndsAt", end)
            .putLong("peer.$macId.guestSeenAt", System.currentTimeMillis()).commit()
    }

    private fun savedKey(): String? = trust.getString("peer.$macId.identityKey", null)

    /** A phone that is already paired with the fake Mac. */
    private fun pairedPhone(vararg others: String): Phone {
        savePaired(macId)
        others.forEach(::savePaired)
        val context = ApplicationProvider.getApplicationContext<Application>()
        val port = ServerSocket(0, 1, loopback).use { it.localPort }
        val pairing = PairingCoordinator(context, phoneId, "Test phone", port = port, settings = BridgeySettings(context, "Test phone"))
        phones += pairing
        pairing.start()
        return Phone(pairing, port)
    }

    private fun waitFor(timeoutMillis: Long, condition: () -> Boolean): Boolean {
        val end = System.currentTimeMillis() + timeoutMillis
        while (System.currentTimeMillis() < end) {
            if (condition()) return true
            Thread.sleep(50)
        }
        return condition()
    }

    /** The Mac's end of one reconnect, up to where the phone has confirmed and waits for the Mac's own confirm. */
    private inner class Reconnect(phone: Phone, private val deviceId: String = macId) {
        private val socket = connect(phone.port)
        private val frames = ProtocolStreamReader(socket.getInputStream())
        private val sessionId = UUID.randomUUID().toString()
        private val mine = Crypto.generateKeyPair()
        private val minePublic = Crypto.encodePublicKey(mine)
        private val phonePublic: String
        private val key: ByteArray

        init {
            write(
                JSONObject().put("kind", "pairing.offer").put("sessionId", sessionId).put("deviceId", deviceId).put("deviceName", "Fake Mac")
                    .put("publicKey", minePublic).put("targetDeviceId", phoneId).put("protocolVersion", 2),
            )
            val answer = read() ?: error("no answer")
            assertEquals("pairing.answer", answer.getString("kind"))
            phonePublic = answer.getString("publicKey")
            key = Crypto.pairingMaterial(mine, phonePublic, sessionId).key
            assertEquals("the phone confirms a reconnect by itself", "pairing.confirm", read()?.getString("kind"))
        }

        private fun connect(port: Int): Socket {
            val end = System.currentTimeMillis() + 10_000
            while (true) {
                val attempt = Socket()
                try {
                    attempt.connect(InetSocketAddress(loopback, port), 5_000)
                    attempt.soTimeout = 10_000
                    return attempt
                } catch (e: java.net.ConnectException) {
                    attempt.close()
                    if (System.currentTimeMillis() > end) throw e
                    Thread.sleep(50)
                }
            }
        }

        private fun write(frame: JSONObject) {
            socket.getOutputStream().write((frame.toString() + "\n").toByteArray())
            socket.getOutputStream().flush()
        }

        /** The next frame, or null once the phone closed. A wait of 10 s without either fails the test. */
        fun read(): JSONObject? = try {
            (frames.next() as? ProtocolFrame.Json)?.let { JSONObject(it.text) }
        } catch (_: java.net.SocketException) {
            null
        }

        /** Sent as far as the phone still listens: it may have closed already. */
        fun confirm(identity: KeyPair) {
            val identityKey = Crypto.encodePublicKey(identity)
            val transcript = listOf("bridgey-auth-v1", sessionId, deviceId, phoneId, minePublic, phonePublic).joinToString("\u0000").toByteArray()
            val signature = java.security.Signature.getInstance("SHA256withECDSA").apply {
                initSign(identity.private)
                update(transcript)
            }.sign()
            runCatching {
                write(
                    JSONObject().put("kind", "pairing.confirm").put("sessionId", sessionId).put("deviceId", deviceId).put("identityKey", identityKey)
                        .put("proof", Crypto.confirmationProof(key, sessionId, deviceId, identityKey))
                        .put("signature", java.util.Base64.getEncoder().encodeToString(signature)),
                )
            }
        }

        fun sendFeatures(vararg features: String) {
            val map = JSONObject().apply { features.forEach { put(it, true) } }
            BridgeyFeature.entries.forEach { map.put(it.key, true) }
            val sealed = Crypto.encrypt(key, JSONObject().put("version", 1).put("features", map).toString().toByteArray())
            val message = Message(kind = "features.update", sessionId = sessionId, messageId = UUID.randomUUID().toString(), nonce = sealed.nonce, ciphertext = sealed.ciphertext)
            write(JSONObject(message.copy(tag = SessionSecurity.tag(SessionSecurity.envelopeKey(key), deviceId, message)).encode()))
        }

        /** The kinds and cancel reasons the phone still sent, until it closed. */
        fun untilClosed(): List<JSONObject> = generateSequence { read() }.toList()

        fun close() = socket.close()
    }

    private fun assertNothingSaved(phone: Phone) {
        assertFalse("no key is saved", waitFor(1_000) { savedKey() != null })
        assertTrue("no record is left: ${trust.all.keys}", trust.all.keys.none { macId in it })
        assertTrue("not connected", phone.pairing.connections.value.isEmpty())
    }

    @Test
    fun aReconnectWithTheSavedKeyConnectsWithoutACode() {
        val phone = pairedPhone()
        val mac = Reconnect(phone)
        mac.confirm(savedIdentity)
        assertTrue(waitFor(5_000) { phone.pairing.connections.value.singleOrNull()?.deviceId == macId })
        assertEquals(Crypto.encodePublicKey(savedIdentity), savedKey())
        assertEquals(PairingState.Idle, phone.pairing.pairingFlow.value)
        mac.close()
    }

    @Test
    fun aReconnectEndsWhenItsDeviceIsForgotten() {
        val phone = pairedPhone()
        val mac = Reconnect(phone)
        phone.pairing.forget(macId)
        mac.confirm(savedIdentity)
        assertNothingSaved(phone)
        mac.untilClosed()
    }

    @Test
    fun aReconnectWithAnotherKeyEndsWhenItsDeviceIsForgotten() {
        val phone = pairedPhone()
        val mac = Reconnect(phone)
        phone.pairing.forget(macId)
        mac.confirm(Crypto.generateKeyPair())
        assertNothingSaved(phone)
        mac.untilClosed()
    }

    /** The key is gone without Forget (Reset deletes the whole file): the confirm finds none and says so. */
    @Test
    fun aReconnectNeedsTheSavedKeyWhenItConfirms() {
        for (identity in listOf(savedIdentity, Crypto.generateKeyPair())) {
            val phone = pairedPhone()
            val mac = Reconnect(phone)
            trust.edit().clear().commit()
            mac.confirm(identity)
            assertNothingSaved(phone)
            val last = mac.untilClosed().lastOrNull()
            assertEquals("pairing.cancel", last?.getString("kind"))
            assertEquals("not_trusted", last?.optString("reason"))
        }
    }

    @Test
    fun aReconnectWithAnotherKeyLeavesTheSavedOne() {
        val phone = pairedPhone()
        val mac = Reconnect(phone)
        mac.confirm(Crypto.generateKeyPair())
        mac.untilClosed()
        assertFalse("not connected", waitFor(500) { phone.pairing.connections.value.isNotEmpty() })
        assertEquals(Crypto.encodePublicKey(savedIdentity), savedKey())
    }

    @Test
    fun forgetClosesEveryWaitingReconnectOfThatDeviceOnly() {
        val otherId = UUID.randomUUID().toString()
        val phone = pairedPhone(otherId)
        val first = Reconnect(phone)
        val second = Reconnect(phone)
        val other = Reconnect(phone, otherId)
        phone.pairing.forget(macId)
        first.untilClosed()
        second.untilClosed()
        other.confirm(savedIdentity)
        assertTrue("the other device connects", waitFor(5_000) { phone.pairing.connections.value.singleOrNull()?.deviceId == otherId })
        assertNull(savedKey())
        other.close()
    }

    /** The person's own Reconnect, dialled from the phone: Forget closes it before the Mac answered. */
    @Test
    fun forgetClosesTheReconnectThePhoneDialled() {
        ServerSocket(0, 8, loopback).use { mac ->
            mac.soTimeout = 10_000
            val phone = pairedPhone()
            phone.pairing.pair(loopback.hostAddress!!, mac.localPort, "Fake Mac", macId)
            mac.accept().use { socket ->
                socket.soTimeout = 10_000
                val reader = socket.getInputStream().bufferedReader()
                val offer = JSONObject(reader.readLine())
                assertTrue("a reconnect sends its key", offer.has("publicKey"))
                phone.pairing.forget(macId)
                assertNull("closed", runCatching { reader.readLine() }.getOrElse { if (it is java.net.SocketException) null else throw it })
                assertEquals(PairingState.Idle, phone.pairing.pairingFlow.value)
                assertNothingSaved(phone)
            }
        }
    }

    @Test
    fun aReconnectEndsWithReset() {
        val phone = pairedPhone()
        val mac = Reconnect(phone)
        phone.pairing.resetPairings()
        mac.confirm(savedIdentity)
        assertNothingSaved(phone)
        mac.untilClosed()
    }

    /** A server's first features.update changes its record; it never makes one. */
    @Test
    fun aServersFeaturesNeedTheSavedKey() {
        val phone = pairedPhone()
        val server = Reconnect(phone)
        server.confirm(savedIdentity)
        assertTrue(waitFor(5_000) { phone.pairing.connections.value.singleOrNull()?.deviceId == macId })
        trust.edit().clear().commit()
        server.sendFeatures("agent_draft1", "notify_draft1", "ask_draft1")
        server.untilClosed()
        assertNull("no saved key", savedKey())
    }

    /** End now, with a reconnect waiting: neither the guest's own key nor another one brings the device back. */
    @Test
    fun aGuestsReconnectEndsWithItsLink() {
        for (identity in listOf(savedIdentity, Crypto.generateKeyPair())) {
            saveGuest(System.currentTimeMillis() + 1_800_000)
            val phone = pairedPhone()
            val mac = Reconnect(phone)
            phone.pairing.endGuest(macId)
            assertTrue("the record goes", waitFor(5_000) { savedKey() == null })
            mac.confirm(identity)
            assertNothingSaved(phone)
            mac.untilClosed()
        }
    }

    /** Its time is up and the record may still be there: the key in it counts no more. */
    @Test
    fun aGuestsReconnectNeedsTimeLeftWhenItConfirms() {
        saveGuest(System.currentTimeMillis() + 1_800_000)
        val phone = pairedPhone()
        val mac = Reconnect(phone)
        trust.edit().putLong("peer.$macId.expiresAt", System.currentTimeMillis() - 1).commit()
        mac.confirm(savedIdentity)
        mac.untilClosed()
        assertTrue("not connected", phone.pairing.connections.value.isEmpty())
        phone.pairing.endGuest(macId)
        assertTrue("the record goes", waitFor(5_000) { savedKey() == null })
        assertNothingSaved(phone)
    }

    /** Neither a reconnect nor a server's features.update makes a guest a permanent device. */
    @Test
    fun aGuestThatReconnectsStaysAGuest() {
        val end = System.currentTimeMillis() + 1_800_000
        saveGuest(end)
        val phone = pairedPhone()
        val server = Reconnect(phone)
        server.confirm(savedIdentity)
        assertTrue(waitFor(5_000) { phone.pairing.connections.value.singleOrNull()?.deviceId == macId })
        server.sendFeatures("agent_draft1", "notify_draft1", "ask_draft1")
        assertFalse("permanent", waitFor(1_000) { !phone.pairing.isGuest(macId) })
        assertEquals(end, trust.getLong("peer.$macId.expiresAt", 0L))
        assertEquals(end, trust.getLong("peer.$macId.ownEndsAt", 0L))
        server.close()
    }

    /** The record is gone and the account list still names the device: its key opens a session for the list alone, and nothing is saved. */
    @Test
    fun aDeviceOnlyTheAccountListNamesIsNotSaved() {
        for (identity in listOf(savedIdentity, Crypto.generateKeyPair())) {
            val phone = pairedPhone()
            val mac = Reconnect(phone)
            trust.edit().clear().commit()
            phone.pairing.applyAccountTrust(AccountTrust(waiting = listOf(AccountWaiting(AccountPin(macId, Crypto.encodePublicKey(savedIdentity)), WaitingWhy.HELPER))))
            mac.confirm(identity)
            val features = generateSequence { mac.read() }.firstOrNull { it.getString("kind") == "features.update" }
            assertEquals("goes on only with the key the list names", identity === savedIdentity, features != null)
            assertNothingSaved(phone)
            assertTrue(phone.pairing.trustedDevices.value.isEmpty())
            mac.close()
        }
    }
}
