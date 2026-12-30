package dev.bridgey.android.migrations

import android.app.Application
import android.content.Context
import androidx.test.core.app.ApplicationProvider
import dev.bridgey.android.migrations.MigrationFixtures.MAC_A
import dev.bridgey.android.migrations.MigrationFixtures.MAC_B
import dev.bridgey.android.migrations.MigrationFixtures.MAC_C
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** The trust record's guest fields (1.2): older devices stay permanent, and a guest never outlives its time across a start. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class GuestTrustMigrationTest {
    private val context: Context get() = ApplicationProvider.getApplicationContext<Application>()
    private val guest = "33333333-3333-4333-8333-333333333333"

    private fun preferences() = context.getSharedPreferences("bridgey.trust", Context.MODE_PRIVATE)

    @Test
    fun nobodyBecomesAGuestByUpdatingAndAnEndedGuestIsDeleted() {
        MigrationFixtures.installSharedPrefs(context, "guest")
        val trust = TrustRegistryProbe(context)
        assertEquals(setOf(MAC_A, MAC_B, MAC_C), trust.ids())
        assertTrue(trust.devices().none { it.isGuest })
        assertNull(trust.identityKey(guest))
        assertTrue("its key is gone from the disk", preferences().all.keys.none { guest in it })
    }

    @Test
    fun aGuestWithTimeLeftStaysOneAndAClockMovedBackEndsIt() {
        MigrationFixtures.installSharedPrefs(context, "guest")
        val now = System.currentTimeMillis()
        preferences().edit().putLong("peer.$guest.expiresAt", now + 1_800_000).putLong("peer.$guest.guestSeenAt", now).commit()
        assertTrue(TrustRegistryProbe(context).devices().single { it.id == guest }.isGuest)
        // Other code finds guests by this name (invites, Update all, settings sync): a rename would let them through.
        assertTrue(preferences().getBoolean("peer.$guest.guest", false))
        // Last seen an hour from now: the clock went back while Bridgey was off.
        preferences().edit().putLong("peer.$guest.guestSeenAt", now + 3_600_000).commit()
        assertFalse(guest in TrustRegistryProbe(context).ids())
    }
}
