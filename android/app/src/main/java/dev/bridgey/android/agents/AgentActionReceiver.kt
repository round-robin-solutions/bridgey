package dev.bridgey.android.agents

import android.app.Activity
import android.app.RemoteInput
import android.content.BroadcastReceiver
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import dev.bridgey.android.BridgeyApplication
import dev.bridgey.android.R

/** Bridgey's own notification actions for agents (answers, swipes, Deny) and the grant expiry alarm. Not exported. */
class AgentActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val app = context.applicationContext as? BridgeyApplication ?: return
        if (!app.isPrimaryUser) return
        val hub = app.pairing.agents
        val deviceId = intent.getStringExtra(AgentNotifier.EXTRA_DEVICE_ID)
        val id = intent.getStringExtra(AgentNotifier.EXTRA_ID)
        val pending = goAsync()
        Thread {
            try {
                when (intent.action) {
                    AgentNotifier.ACTION_EXPIRY -> hub.checkExpiry()
                    AgentNotifier.ACTION_ASK_ANSWER -> if (deviceId != null && id != null) {
                        hub.answer(deviceId, id, intent.getStringExtra(AgentNotifier.EXTRA_OPTION), null)
                    }
                    AgentNotifier.ACTION_ASK_REPLY -> if (deviceId != null && id != null) {
                        val text = RemoteInput.getResultsFromIntent(intent)?.getCharSequence(AgentNotifier.REMOTE_INPUT_KEY)?.toString()
                        hub.answer(deviceId, id, null, text)
                    }
                    AgentNotifier.ACTION_ASK_DISMISSED -> if (deviceId != null && id != null) hub.dismissed(deviceId, id)
                    AgentNotifier.ACTION_CLIP_DENY -> if (deviceId != null && id != null) hub.clipboardDeny(deviceId, id)
                }
            } finally {
                pending.finish()
            }
        }.start()
    }
}

/**
 * Send on "<device> wants your clipboard": Android lets an app read the clipboard only while it is in front, so this
 * invisible activity opens for a moment, reads it once it has focus, answers the request and closes.
 */
class AgentClipboardActivity : Activity() {
    private var done = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Without content OxygenOS never gives this window focus, and it would stay over the app below.
        setContentView(R.layout.clipboard_capture)
        findViewById<android.view.View>(R.id.clipboard_capture_focus).requestFocus()
        window.setDimAmount(0f)
        Handler(Looper.getMainLooper()).postDelayed({
            if (!done && !isFinishing) {
                // Android never let this window read the clipboard. The request's notification stays, so a second tap can work.
                Toast.makeText(applicationContext, R.string.ux_agent_clipboard_unread, Toast.LENGTH_LONG).show()
                finish()
            }
        }, 2_000)
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus || done) return
        done = true
        val deviceId = intent.getStringExtra(AgentNotifier.EXTRA_DEVICE_ID)
        val requestId = intent.getStringExtra(AgentNotifier.EXTRA_ID)
        val app = application as? BridgeyApplication
        if (deviceId == null || requestId == null || app == null || !app.isPrimaryUser) return finish()
        // The owner may have revoked the grant or replaced the connection while this action was waiting.
        // Validate before reading, then the Hub revalidates before sending on its IO scope.
        app.pairing.agents.clipboardReadAndSend(deviceId, requestId) {
            val clip = runCatching { getSystemService(ClipboardManager::class.java).primaryClip }.getOrNull()
            val item = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)
            item?.coerceToText(this)?.toString().orEmpty() to item?.htmlText
        }
        Handler(Looper.getMainLooper()).post { finish() }
    }

    override fun finish() {
        super.finish()
        @Suppress("DEPRECATION")
        overridePendingTransition(0, 0)
    }
}
