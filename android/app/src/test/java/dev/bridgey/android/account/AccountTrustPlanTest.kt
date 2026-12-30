package dev.bridgey.android.account

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** Section A9 of the accounts contract: what the list may do to pairing records, and what it never does. */
class AccountTrustPlanTest {
    private fun member(id: String, key: String = "key-$id", platform: String = "macos", self: Boolean = false) = AccountMember(id, key, id, platform, self = self)
    private fun record(id: String, key: String = "key-$id", guest: Boolean = false, marked: Boolean = false, fromList: Boolean = false) =
        AccountRecord(id, key, guest, marked, fromList)

    @Test fun aRemovedDeviceGoesWhateverMadeItsRecord() {
        val records = listOf(record("code"), record("list", marked = true, fromList = true), record("other-key", key = "new"), record("kept"))
        val plan = trustPlan(records, AccountTrust(removed = listOf(AccountPin("code", "key-code"), AccountPin("list", "key-list"), AccountPin("other-key", "old"))))
        assertEquals(setOf("code", "list"), plan.remove.map { it.deviceId }.toSet())
    }

    @Test fun aRemovalBeatsAMemberWithTheSameKey() {
        val plan = trustPlan(emptyList(), AccountTrust(members = listOf(member("a")), waiting = listOf(AccountPin("a", "key-a")), removed = listOf(AccountPin("a", "key-a"))))
        assertTrue(plan.add.isEmpty() && plan.pins.isEmpty())
    }

    @Test fun aListNeverReplacesAKeyAPersonConfirmed() {
        val plan = trustPlan(listOf(record("mac", key = "confirmed")), AccountTrust(members = listOf(member("mac", key = "listed"))))
        assertEquals(listOf("mac"), plan.clashes.map { it.deviceId })
        assertTrue(plan.add.isEmpty() && plan.mark.isEmpty() && plan.remove.isEmpty())
    }

    @Test fun thisPhoneServersAndGuestsAreLeftAlone() {
        val trust = AccountTrust(members = listOf(member("me", self = true), member("server", platform = "cli"), member("guest"), member("new")))
        val plan = trustPlan(listOf(record("guest", guest = true)), trust)
        assertEquals(listOf("new"), plan.add.map { it.deviceId })
        assertTrue(plan.mark.isEmpty())
    }

    @Test fun offTheListACodeKeepsADevicePairedAndTheListAloneDoesNot() {
        val records = listOf(record("list", marked = true, fromList = true), record("code", marked = true), record("never"))
        val plan = trustPlan(records, AccountTrust())
        assertEquals(listOf("list"), plan.remove.map { it.deviceId })
        assertEquals(listOf("code"), plan.unmark)
    }

    @Test fun aDeviceThatMayOnlyCheckIsNeverAdded() {
        val plan = trustPlan(listOf(record("paired")), AccountTrust(waiting = listOf(AccountPin("helper", "key-helper"), AccountPin("paired", "key-paired"))))
        assertEquals(listOf("helper"), plan.pins.map { it.deviceId })
        assertTrue(plan.add.isEmpty())
    }
}
