package dev.bridgey.android.setup

import android.app.Activity
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.ActivityResultLauncher
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import dev.bridgey.android.BridgeyNotificationListenerService

/** When Android has stopped showing its permission dialog, which it does without saying so. */
internal object PermissionAskRules {
    /** An answer this fast came without a dialog: nobody reads one and taps in this time. */
    const val NO_DIALOG_MILLIS = 700L

    /**
     * Android will not ask for this permission again. A dialog the person only closed leaves the rationale as it
     * was, so it does not count: Android still asks the next time.
     */
    fun blocked(granted: Boolean, rationaleBefore: Boolean, rationaleAfter: Boolean, tookMillis: Long): Boolean =
        !granted && !rationaleAfter && (rationaleBefore || tookMillis < NO_DIALOG_MILLIS)
}

/**
 * The one way Bridgey asks for a runtime permission from an Allow button or an access row: Android's own dialog
 * while Android still shows it, otherwise the settings page where the permission can be changed. A tap always
 * leads somewhere.
 */
internal class PermissionAsk private constructor(private val context: Context) {
    private lateinit var launcher: ActivityResultLauncher<Array<String>>
    private var asked: Map<String, Boolean> = emptyMap()
    private var askedAt = 0L
    private var openSettings: () -> Unit = {}

    private fun granted(permission: String) = context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED

    private fun rationale(permission: String) = (context as? Activity)?.shouldShowRequestPermissionRationale(permission) == true

    private val preferences get() = context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE)

    fun allowed(permissions: List<String>): Boolean = permissions.all(::granted)

    /**
     * Asks for [permissions], or runs [openSettings] (App info) when they are already allowed or Android no longer
     * shows its dialog for the missing ones.
     */
    fun ask(permissions: List<String>, openSettings: () -> Unit = { context.openAppInfo() }) {
        val missing = permissions.filterNot(::granted)
        if (missing.isEmpty() || missing.all { preferences.getBoolean(KEY_BLOCKED + it, false) && !rationale(it) }) return openSettings()
        this.openSettings = openSettings
        asked = missing.associateWith(::rationale)
        askedAt = SystemClock.elapsedRealtime()
        // All of them: Android 14 expects the photo permissions, the selected photos one included, in one request.
        launcher.launch(permissions.toTypedArray())
    }

    /** Android answered: true when it showed nothing and the settings page was opened instead. */
    private fun answered(result: Map<String, Boolean>): Boolean {
        val answers = asked.filterKeys(result::containsKey)
        asked = emptyMap()
        if (answers.isEmpty()) return false
        val took = SystemClock.elapsedRealtime() - askedAt
        // A closed dialog, or a phone so slow that no dialog looks like one: twice in a row counts as blocked.
        val silent = answers.filter { (permission, before) -> result[permission] != true && !before && !rationale(permission) }.keys
        val blocked = answers.filter { (permission, before) ->
            PermissionAskRules.blocked(result[permission] == true, before, rationale(permission), took) ||
                permission in silent && preferences.getBoolean(KEY_SILENT + permission, false)
        }.keys
        preferences.edit().apply {
            answers.keys.forEach {
                if (it in blocked) putBoolean(KEY_BLOCKED + it, true) else remove(KEY_BLOCKED + it)
                if (it in silent) putBoolean(KEY_SILENT + it, true) else remove(KEY_SILENT + it)
            }
        }.apply()
        // A refusal just given in the dialog is an answer, not a dead button.
        if (took >= PermissionAskRules.NO_DIALOG_MILLIS || blocked.size < answers.size) return false
        openSettings()
        return true
    }

    companion object {
        /** Named for Text messages, which had it first; Reset clears it by this name. */
        private const val PREFERENCES = "bridgey.sms.asked"
        private const val KEY_BLOCKED = "blocked."
        private const val KEY_SILENT = "silent."

        /** For an activity, as a property (before it starts). [onAnswer] runs after every answer. */
        fun register(activity: ComponentActivity, onAnswer: () -> Unit): PermissionAsk {
            val ask = PermissionAsk(activity)
            ask.launcher = activity.registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { result ->
                onAnswer()
                ask.answered(result)
            }
            return ask
        }

        /**
         * For a screen. [onAnswer] runs after every answer, with what Android said and whether the settings page
         * was opened because Android showed nothing.
         */
        @Composable
        fun remembered(onAnswer: (result: Map<String, Boolean>, openedSettings: Boolean) -> Unit): PermissionAsk {
            val context = LocalContext.current
            val ask = remember(context) { PermissionAsk(context) }
            ask.launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { result ->
                onAnswer(result, ask.answered(result))
            }
            return ask
        }
    }
}

/** A settings page above Bridgey, so Back returns to it; outside an activity Android needs a new task. */
private fun Context.openSettingsPage(intent: Intent) {
    startActivity(if (this is Activity) intent else intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
}

/** Bridgey's App info, where Android keeps every permission. */
internal fun Context.openAppInfo() {
    runCatching { openSettingsPage(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null))) }
}

/** Notification access: Bridgey's own page from Android 11; the list of every app before, or when a phone has no such page. */
internal fun Context.openNotificationAccess() {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
        val component = ComponentName(this, BridgeyNotificationListenerService::class.java)
        val own = Intent(Settings.ACTION_NOTIFICATION_LISTENER_DETAIL_SETTINGS)
            .putExtra(Settings.EXTRA_NOTIFICATION_LISTENER_COMPONENT_NAME, component.flattenToString())
        if (runCatching { openSettingsPage(own) }.isSuccess) return
    }
    runCatching { openSettingsPage(Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS)) }.onFailure { openAppInfo() }
}
