package dev.bridgey.android.ui

import androidx.compose.ui.unit.dp
import dev.bridgey.android.PairingState
import dev.bridgey.android.TrustedDevice
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SendBarTest {
    private val target = deviceRings(listOf(TrustedDevice("w", "Work Mac")), emptyList(), PairingState.Idle).single()

    @Test fun aGreyedButtonKnowsWhy() {
        assertEquals(SendBlock.NO_DEVICE, sendBlock(null, connected = false, here = true, there = true))
        assertEquals(SendBlock.OFFLINE, sendBlock(target, connected = false, here = false, there = true))
        assertEquals(SendBlock.OFF_HERE, sendBlock(target, connected = true, here = false, there = false))
        assertEquals(SendBlock.OFF_THERE, sendBlock(target, connected = true, here = true, there = false))
        assertNull(sendBlock(target, connected = true, here = true, there = true))
    }

    /** The bar leaves 260 dp for the picker and the button on a phone 360 dp wide. */
    @Test fun theButtonNeverCutsItsTextOrTheDeviceName() {
        assertEquals(SendLabel.SHORT, chooseSendLabel(260.dp, pickerText = 62.dp, longText = 102.dp, shortText = 36.dp))
        assertEquals(SendLabel.LONG, chooseSendLabel(312.dp, pickerText = 62.dp, longText = 102.dp, shortText = 36.dp))
        // A long name may be shortened, but not to nothing: the icon alone then.
        assertEquals(SendLabel.SHORT, chooseSendLabel(260.dp, pickerText = 200.dp, longText = 102.dp, shortText = 36.dp))
        assertEquals(SendLabel.ICON, chooseSendLabel(260.dp, pickerText = 200.dp, longText = 120.dp, shortText = 74.dp))
    }
}
