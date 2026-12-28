package dev.bridgey.android

import android.os.Handler

/**
 * Runs [action] once, as soon as the window has input focus, or [onTimeout] when focus has not arrived after
 * [timeoutMs]. Android 10+ lets only the focused app read the clipboard, and from the Quick Settings tile the shade's
 * collapse animation can keep focus away for well over 150 ms. Without focus Android answers as if the clipboard were
 * empty, so nothing may be read or sent then.
 */
internal class FocusGatedRun(
    private val handler: Handler,
    private val timeoutMs: Long = DEFAULT_TIMEOUT_MS,
    private val settleMs: Long = SETTLE_MS,
    private val onTimeout: () -> Unit = {},
    private val action: () -> Unit,
) {
    private var armed = false
    private var done = false
    private val fire = Runnable { finish(action) }
    private val giveUp = Runnable { finish(onTimeout) }

    private fun finish(run: () -> Unit) {
        if (done) return
        cancel()
        run()
    }

    /** Starts the timer. Safe to call again: only the first call counts. */
    fun arm() {
        if (armed) return
        armed = true
        handler.postDelayed(giveUp, timeoutMs)
    }

    /** Call from Activity.onWindowFocusChanged. Ignored until [arm] has been called. Focus lost again takes the run back. */
    fun onWindowFocusChanged(hasFocus: Boolean) {
        if (!armed || done) return
        handler.removeCallbacks(fire)
        if (hasFocus) handler.postDelayed(fire, settleMs)
    }

    fun cancel() {
        done = true
        handler.removeCallbacks(fire)
        handler.removeCallbacks(giveUp)
    }

    companion object {
        const val DEFAULT_TIMEOUT_MS = 2_000L
        const val SETTLE_MS = 30L
    }
}
