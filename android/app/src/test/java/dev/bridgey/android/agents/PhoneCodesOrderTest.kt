package dev.bridgey.android.agents

import android.app.Application
import androidx.test.core.app.ApplicationProvider
import dev.bridgey.android.codes.CodeRelay
import dev.bridgey.android.codes.PhoneRead
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Who reads a code message: this phone, then a Mac, then a server, then the cloud, each only when the one before could not. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class PhoneCodesOrderTest {
    private val mac = ReaderLink(agent = false, smsCodes = true, notifiedHere = true, mirror = true)
    private val unread = PhoneRead.Unread(PhoneRead.Reason.NO_MODEL)

    private class Transport(private val detector: Boolean) : AgentTransport {
        val sent = mutableListOf<String>()
        override fun send(deviceId: String, kind: String, payload: ByteArray): Boolean { sent += kind; return true }
        override fun currentSessionToken(deviceId: String): String? = "session"
        override fun sendIfCurrent(deviceId: String, sessionToken: String, kind: String, payload: ByteArray) = send(deviceId, kind, payload)
        override fun connectedAgents() = listOf("agent")
        override fun mirrorMacs() = emptyList<String>()
        override fun readerLinks() = emptyList<ReaderLink>()
        override fun canDetect(deviceId: String) = detector
        override fun deviceName(deviceId: String) = "Test agent"
        override fun agentIds() = listOf("agent")
        override fun route(deviceId: String): String? = "lan"
        override fun refreshFeatures(deviceId: String) = Unit
        override fun stopRing(deviceId: String) = Unit
    }

    /** What left the phone for one text message: "server", "cloud" or nothing. */
    private fun leaves(phone: PhoneRead?, macs: List<ReaderLink> = emptyList(), server: Boolean, cloudOn: Boolean = true,
        agentReads: Boolean = true, shownHere: Boolean = false, text: String = "Your code 927403 links the TV."): String? {
        var out: String? = null
        runTest {
            val scope = CoroutineScope(SupervisorJob() + StandardTestDispatcher(testScheduler))
            try {
                val transport = Transport(server)
                val asked = CompletableDeferred<Unit>()
                val hub = AgentHub(ApplicationProvider.getApplicationContext<Application>(), scope, transport, clock = { 1_000_000 }, freshnessClock = { 1_000_000 })
                if (agentReads) hub.grants.set("agent", AgentGrant.CODES, true, GrantWindow.FOREVER)
                hub.codesShownHere = { shownHere }
                if (server) hub.grants.set("agent", AgentGrant.CODES_DETECT, true, GrantWindow.FOREVER)
                hub.cloud = CloudCodes({ cloudOn }, { _, _ -> asked.complete(Unit); CodeRelay.Answer.NoCode }, { 1_000_000 })
                hub.smsCandidate("n1", "ACME", "Messages", text, 1_000_000, phone?.let { CompletableDeferred(it) }) { macs }
                runCurrent()
                // The cloud read runs on a real IO thread: long enough where one is due, a moment where none is.
                val due = phone is PhoneRead.Unread && macs.isEmpty() && !server && cloudOn && (agentReads || shownHere)
                val cloud = withContext(Dispatchers.Default) { withTimeoutOrNull(if (due) 5_000L else 200L) { asked.await() } } != null
                val toServer = AgentKinds.CODES_CANDIDATE in transport.sent
                assertFalse("both asked", cloud && toServer)
                out = if (toServer) "server" else if (cloud) "cloud" else null
            } finally {
                scope.cancel()
            }
        }
        return out
    }

    @Test fun nothingLeavesOnceThePhoneHasReadIt() {
        for (read in listOf(PhoneRead.Found("927403", byModel = true), PhoneRead.NoCode)) {
            assertEquals(null, leaves(read, server = true))
            assertEquals(null, leaves(read, server = false))
        }
    }

    @Test fun aServerIsAskedWhenThePhoneCouldNotReadAndNoMacDoes() {
        assertEquals("server", leaves(unread, server = true))
        assertEquals(null, leaves(unread, macs = listOf(mac), server = true))
        // A phone that does not read here behaves as before.
        assertEquals("server", leaves(null, server = true))
    }

    @Test fun theCloudIsLastAndOnlyWhenTurnedOn() {
        assertEquals("cloud", leaves(unread, server = false))
        assertEquals(null, leaves(unread, server = false, cloudOn = false))
        assertEquals(null, leaves(unread, macs = listOf(mac), server = false))
        // Codes shown on this phone need no server; with neither, nobody wants the code.
        assertEquals("cloud", leaves(unread, server = false, agentReads = false, shownHere = true))
        assertEquals(null, leaves(unread, server = false, agentReads = false))
        // A number is not enough: the message must look like it carries a code.
        assertEquals(null, leaves(unread, server = false, shownHere = true, text = "Meet at 1300, platform 4821"))
    }
}
