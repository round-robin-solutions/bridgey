package dev.bridgey.android.setup

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PermissionAskTest {
    private val slow = PermissionAskRules.NO_DIALOG_MILLIS

    @Test
    fun androidStopsAskingAfterARefusalForGoodAndNotAfterAClosedDialog() {
        // Refused before this version, or on another screen: Android answers at once, with no dialog.
        assertTrue(PermissionAskRules.blocked(granted = false, rationaleBefore = false, rationaleAfter = false, tookMillis = 40))
        // The second Don't allow.
        assertTrue(PermissionAskRules.blocked(granted = false, rationaleBefore = true, rationaleAfter = false, tookMillis = slow))
        // The first Don't allow, and a dialog closed without an answer: Android asks again.
        assertFalse(PermissionAskRules.blocked(granted = false, rationaleBefore = false, rationaleAfter = true, tookMillis = slow))
        assertFalse(PermissionAskRules.blocked(granted = false, rationaleBefore = false, rationaleAfter = false, tookMillis = slow))
        assertFalse(PermissionAskRules.blocked(granted = true, rationaleBefore = true, rationaleAfter = false, tookMillis = 40))
    }
}
