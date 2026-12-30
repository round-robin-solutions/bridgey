package dev.bridgey.android.guest

import android.app.Application
import android.content.Context
import androidx.test.core.app.ApplicationProvider
import dev.bridgey.android.BridgeyFeature
import dev.bridgey.android.BridgeySettings
import dev.bridgey.android.FakeAndroidKeyStore
import dev.bridgey.android.PairingCoordinator
import dev.bridgey.android.connect.TunnelRules
import dev.bridgey.android.migrations.MigrationFixtures
import dev.bridgey.android.migrations.MigrationFixtures.MAC_A
import java.net.InetAddress
import java.net.ServerSocket
import java.util.UUID
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.LooperMode

/** Fails if a guest gets into invites, Update all or settings sync, or gets any feature but files and links. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
@LooperMode(LooperMode.Mode.PAUSED)
class GuestMeshTest {
    private val context: Context get() = ApplicationProvider.getApplicationContext<Application>()
    private val guest = "33333333-3333-4333-8333-333333333333"

    @Before
    fun keystore() = FakeAndroidKeyStore.install()

    @Test
    fun aGuestTakesNoPartInAnythingElse() {
        MigrationFixtures.installSharedPrefs(context, "guest")
        val now = System.currentTimeMillis()
        context.getSharedPreferences("bridgey.trust", Context.MODE_PRIVATE).edit()
            .putLong("peer.$guest.expiresAt", now + 1_800_000).putLong("peer.$guest.guestSeenAt", now).commit()
        val settings = BridgeySettings(context, "Test phone")
        val port = ServerSocket(0, 1, InetAddress.getLoopbackAddress()).use { it.localPort }
        val pairing = PairingCoordinator(context, UUID.randomUUID().toString(), "Test phone", port = port, settings = settings)
        assertTrue(pairing.isGuest(guest))
        assertFalse(pairing.isGuest(MAC_A))

        // Settings sync.
        val sync = pairing.settingsSync.transport!!
        assertFalse(sync.relaysWith(guest))
        assertTrue(sync.relaysWith(MAC_A))
        // Update all: may never pass a run on.
        pairing.setMayForward(guest, true)
        assertTrue(pairing.forwardFacts(guest).let { it.guest && !it.mayForward })
        assertTrue(pairing.canForward(MAC_A))
        // No kind of either, nor of the newer features, passes the link.
        listOf(
            "updates.start", "updates.status", "settings.snapshot", "settings.update", "contacts.sync", "calllog.sync", "codes.found",
            "screen.request", "display.request", "folders.offer", "media.state", "sms.threads",
        ).forEach { assertFalse(it, GuestRules.allowed(it, GuestPhase.OPEN)) }
        // An invite's tunnel refuses a device this phone trusts already, and a guest is one while its link is open.
        assertTrue(pairing.trustedDevices.value.any { it.id == guest && it.isGuest })
        assertFalse(TunnelRules.madeInviteOfferAllowed(trusted = true, committed = true, protocolVersion = 2))

        BridgeyFeature.entries.forEach { feature ->
            settings.setGlobal(feature, true)
            settings.setForDevice(guest, feature, true)
            assertEquals(feature.key, feature == BridgeyFeature.FILES || feature == BridgeyFeature.LINKS, settings.isEnabled(feature, guest))
        }
    }
}
