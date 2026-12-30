package dev.bridgey.android.account

import org.json.JSONArray
import org.json.JSONObject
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

    @Test fun aRemovedDeviceLosesItsPairingAndMayStillHearThatItIsOff() {
        val pin = AccountPin("a", "key-a")
        val plan = trustPlan(listOf(record("a")), AccountTrust(waiting = listOf(AccountWaiting(pin, WaitingWhy.REMOVED)), removed = listOf(pin)))
        assertEquals(listOf(pin), plan.remove)
        assertEquals(listOf(AccountWaiting(pin, WaitingWhy.REMOVED)), plan.pins)
        assertTrue(plan.add.isEmpty())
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
        val plan = trustPlan(listOf(record("paired")), AccountTrust(waiting = listOf("helper", "paired").map { AccountWaiting(AccountPin(it, "key-$it"), WaitingWhy.HELPER) }))
        assertEquals(listOf("helper"), plan.pins.map { it.pin.deviceId })
        assertTrue(plan.add.isEmpty())
    }

    @Test fun aSecondDeviceUnderOneIdChangesNothing() {
        val trust = AccountTrust(members = listOf(member("mac")), doubles = listOf(member("mac", key = "other"), member("new", key = "other")))
        assertEquals(trustPlan(listOf(record("mac")), trust.copy(doubles = emptyList())), trustPlan(listOf(record("mac")), trust))
        assertTrue(trustPlan(listOf(record("mac")), trust).let { it.add.isEmpty() && it.pins.isEmpty() && it.clashes.isEmpty() })
    }

    @Test fun aReasonThisPhoneDoesNotKnowOpensNothing() {
        fun waiting(why: String) = JSONObject().put("deviceId", why).put("key", "k").put("why", why)
        val trust = AccountTrust.read(JSONObject().put("waiting", JSONArray(listOf("helper", "again", "removed", "check", "later").map(::waiting))))
        assertEquals(listOf(WaitingWhy.HELPER, WaitingWhy.AGAIN, WaitingWhy.REMOVED), trust.waiting.map { it.why })
    }
}
