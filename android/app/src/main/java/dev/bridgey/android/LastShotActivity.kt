package dev.bridgey.android

import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import dev.bridgey.android.browse.MediaAccess
import dev.bridgey.android.browse.MediaAccessRules
import dev.bridgey.android.setup.PermissionAsk
import dev.bridgey.android.setup.openAppInfo
import dev.bridgey.android.ui.theme.BridgeyTheme

/**
 * The invisible step behind Send last screenshot or recording: asks for photos and videos the first time, then hands
 * over to [LastShotSender] and closes. An activity, so Android asks to unlock first and can show its dialog. It is not
 * noHistory in the manifest, which would lose the answer.
 */
class LastShotActivity : ComponentActivity() {
    private val ask = PermissionAsk.register(this) { answered() }

    /** onResume runs again when a dialog closes. */
    private var started = false

    /** Android's dialog is open, also across a rotation. */
    private var asking = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        asking = savedInstanceState?.getBoolean(STATE_ASKING) == true
        // Some phones never bring a window without content to the front.
        setContentView(R.layout.clipboard_capture)
        window.setDimAmount(0f)
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putBoolean(STATE_ASKING, asking)
    }

    override fun onResume() {
        super.onResume()
        if (started || asking) return
        started = true
        val app = application as BridgeyApplication
        when {
            !app.isPrimaryUser || !app.isBridgeyEnabled || app.pairing.copiedItemTarget() == null -> {
                say(R.string.ux_shot_no_computer)
                close()
            }
            allowed() -> send()
            onlyChosenPhotos() -> explainChosenPhotos()
            else -> {
                asking = true
                ask.ask(MediaAccessRules.request(Build.VERSION.SDK_INT).toList(), ::openSettings)
            }
        }
    }

    override fun onStop() {
        super.onStop()
        // Left with the explanation still open: nothing of this window stays behind.
        if (!asking && !isChangingConfigurations) close()
    }

    private fun granted(permission: String) = checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED

    private fun allowed() = MediaAccessRules.complete(Build.VERSION.SDK_INT, ::granted)

    /** Android 14 and later: only the photos picked in its dialog, never a new one. */
    private fun onlyChosenPhotos() = MediaAccessRules.access(Build.VERSION.SDK_INT, ::granted) == MediaAccess.PARTIAL

    private fun answered() {
        asking = false
        started = true
        when {
            allowed() -> send()
            onlyChosenPhotos() -> explainChosenPhotos()
            else -> refused()
        }
    }

    /** [PermissionAsk] opens the settings when Android shows no dialog: before asking at all, or after [answered]. */
    private fun openSettings() {
        applicationContext.openAppInfo()
        if (asking) {
            asking = false
            refused()
        }
    }

    private fun refused() {
        say(R.string.ux_shot_needs_access)
        // After PermissionAsk has had its turn: it may still open the settings from here.
        Handler(Looper.getMainLooper()).post(::close)
    }

    private fun send() {
        (application as BridgeyApplication).lastShots.send()
        close()
    }

    private fun explainChosenPhotos() {
        setContent {
            BridgeyTheme {
                LastShotAccessDialog(openSettings = { applicationContext.openAppInfo(); close() }, dismiss = ::close)
            }
        }
    }

    private fun say(message: Int) = Toast.makeText(applicationContext, message, Toast.LENGTH_LONG).show()

    private fun close() {
        if (isFinishing) return
        finishAndRemoveTask()
        @Suppress("DEPRECATION")
        overridePendingTransition(0, 0)
    }

    companion object {
        private const val STATE_ASKING = "asking"

        fun intent(context: Context): Intent = Intent(context, LastShotActivity::class.java).addFlags(
            Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NEW_DOCUMENT or
                Intent.FLAG_ACTIVITY_MULTIPLE_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION,
        )
    }
}

@Composable
private fun LastShotAccessDialog(openSettings: () -> Unit, dismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = dismiss,
        title = { Text(stringResource(R.string.ux_shot_access_title)) },
        text = { Text(stringResource(R.string.ux_shot_access_chosen)) },
        confirmButton = { Button(onClick = openSettings) { Text(stringResource(R.string.setup_open_settings)) } },
        dismissButton = { TextButton(onClick = dismiss) { Text(stringResource(R.string.action_not_now)) } },
    )
}
