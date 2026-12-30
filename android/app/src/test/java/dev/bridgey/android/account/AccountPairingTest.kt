package dev.bridgey.android.account

import android.app.Application
import android.content.Context
import androidx.test.core.app.ApplicationProvider
import dev.bridgey.android.BridgeyFeature
import dev.bridgey.android.BridgeySettings
import dev.bridgey.android.FakeAndroidKeyStore
import dev.bridgey.android.PairingCoordinator
import java.net.InetAddress
import java.net.ServerSocket
import java.util.UUID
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

/** The real pairing records under the list: what a listed device starts with, and what is left of a removed one. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
@LooperMode(LooperMode.Mode.PAUSED)
class AccountPairingTest {
    private val context: Context get() = ApplicationProvider.getApplicationContext<Application>()
    private val mac = "11111111-1111-4111-8111-111111111111"
    private val helper = "22222222-2222-4222-8222-222222222222"
    private lateinit var settings: BridgeySettings
    private lateinit var pairing: PairingCoordinator

    @Before
    fun coordinator() {
        FakeAndroidKeyStore.install()
        settings = BridgeySettings(context, "Test phone")
        val port = ServerSocket(0, 1, InetAddress.getLoopbackAddress()).use { it.localPort }
        pairing = PairingCoordinator(context, UUID.randomUUID().toString(), "Test phone", port = port, settings = settings)
    }

    private fun waiting(id: String, why: WaitingWhy) = AccountWaiting(AccountPin(id, "key-$id"), why)

    private fun listed(vararg ids: String) = AccountTrust(members = ids.map { AccountMember(it, "key-$it", "Work Mac", "macos") })

    @Test fun aListedDeviceStartsWithoutScreensAndControl() {
        BridgeyFeature.entries.forEach { settings.setGlobal(it, true) }
        pairing.applyAccountTrust(listed(mac))
        assertEquals("key-$mac", pairing.pinnedIdentityKey(mac))
        ACCOUNT_HELD_FEATURES.forEach { assertFalse(it.key, settings.isEnabled(it, mac)) }
        assertTrue(settings.isEnabled(BridgeyFeature.FILES, mac))
        // A synced setting turns none of them on for it.
        settings.setGlobalFromSync(BridgeyFeature.SCREEN, false)
        settings.setGlobalFromSync(BridgeyFeature.SCREEN, true)
        assertFalse(settings.isEnabled(BridgeyFeature.SCREEN, mac))
        // The same picture again changes nothing a person chose since.
        settings.setForDevice(mac, BridgeyFeature.SCREEN, true)
        pairing.applyAccountTrust(listed(mac))
        assertTrue(settings.isEnabled(BridgeyFeature.SCREEN, mac))
    }

    @Test fun aRemovedDeviceIsAStrangerAtOnce() {
        pairing.applyAccountTrust(listed(mac))
        pairing.applyAccountTrust(AccountTrust(removed = listOf(AccountPin(mac, "key-$mac"))))
        assertNull(pairing.pinnedIdentityKey(mac))
        assertTrue(pairing.trustedDevices.value.isEmpty())
    }

    @Test fun aRemovedDeviceMayComeToHearThatItIsOffAndNothingElse() {
        pairing.applyAccountTrust(listed(mac))
        pairing.applyAccountTrust(AccountTrust(waiting = listOf(waiting(mac, WaitingWhy.REMOVED)), removed = listOf(AccountPin(mac, "key-$mac"))))
        assertEquals("key-$mac", pairing.pinnedIdentityKey(mac))
        assertTrue(pairing.trustedDevices.value.isEmpty() && pairing.accountPaired().isEmpty())
        assertTrue(pairing.isAgent(mac))
        pairing.applyAccountTrust(AccountTrust(removed = listOf(AccountPin(mac, "key-$mac"))))
        assertNull(pairing.pinnedIdentityKey(mac))
    }

    @Test fun aDeviceAskedToANewListIsNotPairedEither() {
        pairing.applyAccountTrust(AccountTrust(waiting = listOf(waiting(mac, WaitingWhy.AGAIN))))
        assertEquals("key-$mac", pairing.pinnedIdentityKey(mac))
        assertTrue(pairing.trustedDevices.value.isEmpty() && pairing.accountPaired().isEmpty())
        assertTrue(pairing.isAgent(mac))
    }

    @Test fun aComputerThatMayCheckThisPhoneIsNotPaired() {
        pairing.applyAccountTrust(AccountTrust(waiting = listOf(waiting(helper, WaitingWhy.HELPER))))
        // Known well enough to open a session, and for nothing else.
        assertEquals("key-$helper", pairing.pinnedIdentityKey(helper))
        assertTrue(pairing.trustedDevices.value.isEmpty() && pairing.accountPaired().isEmpty())
        assertTrue(pairing.isAgent(helper))
        listOf("files.offer", "clipboard.update", "settings.snapshot", "sms.threads", "screen.request").forEach { assertFalse(it, it in ACCOUNT_ONLY_KINDS) }
        pairing.applyAccountTrust(AccountTrust())
        assertNull(pairing.pinnedIdentityKey(helper))
    }
}
