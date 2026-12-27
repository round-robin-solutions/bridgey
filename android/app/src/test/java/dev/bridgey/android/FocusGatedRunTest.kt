package dev.bridgey.android

import android.app.Application
import android.os.Handler
import android.os.Looper
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import java.util.concurrent.TimeUnit

// A plain Application: this tests only the Handler gate, and BridgeyApplication would create the pairing identity
// in the Android keystore, which passed only when an earlier test in the same JVM had installed the fake one.
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class)
class FocusGatedRunTest {
    private val looper = Looper.getMainLooper()
    private fun advance(ms: Long) = shadowOf(looper).idleFor(ms, TimeUnit.MILLISECONDS)

    @Test
    fun doesNotRunAt150msWithoutFocus() {
        var runs = 0
        FocusGatedRun(Handler(looper)) { runs++ }.arm()
        advance(200)
        assertEquals(0, runs)
    }

    @Test
    fun runsOnceShortlyAfterFocusEvenIfShadeIsSlow() {
        var runs = 0
        val gate = FocusGatedRun(Handler(looper)) { runs++ }
        gate.arm()
        advance(900)
        gate.onWindowFocusChanged(true)
        advance(100)
        assertEquals(1, runs)
        gate.onWindowFocusChanged(true)
        advance(2_000)
        assertEquals(1, runs)
    }

    @Test
    fun givesUpWithoutReadingWhenFocusNeverArrives() {
        var runs = 0
        var gaveUp = 0
        val gate = FocusGatedRun(Handler(looper), onTimeout = { gaveUp++ }) { runs++ }
        gate.arm()
        advance(1_900)
        assertEquals(0, gaveUp)
        advance(200)
        gate.onWindowFocusChanged(true)
        advance(200)
        assertEquals(0, runs)
        assertEquals(1, gaveUp)
    }

    @Test
    fun focusLostWithinTheSettleTimeReadsNothing() {
        var runs = 0
        val gate = FocusGatedRun(Handler(looper)) { runs++ }
        gate.arm()
        gate.onWindowFocusChanged(true)
        gate.onWindowFocusChanged(false)
        advance(500)
        assertEquals(0, runs)
        gate.onWindowFocusChanged(true)
        advance(100)
        assertEquals(1, runs)
    }

    @Test
    fun focusLossAndCancelDoNothing() {
        var runs = 0
        val gate = FocusGatedRun(Handler(looper)) { runs++ }
        gate.arm()
        gate.onWindowFocusChanged(false)
        gate.cancel()
        advance(3_000)
        assertEquals(0, runs)
    }

    @Test
    fun focusBeforeArmIsIgnored() {
        var runs = 0
        val gate = FocusGatedRun(Handler(looper)) { runs++ }
        gate.onWindowFocusChanged(true)
        advance(100)
        assertEquals(0, runs)
    }
}
