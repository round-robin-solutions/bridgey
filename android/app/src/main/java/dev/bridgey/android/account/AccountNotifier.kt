package dev.bridgey.android.account

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.text.format.DateUtils
import dev.bridgey.android.AppNotifications
import dev.bridgey.android.MainActivity
import dev.bridgey.android.NotificationUrgency
import dev.bridgey.android.R
import dev.bridgey.android.ui.SettingsDeepLink

/** Changes to the person's list of devices. Every one opens the account page, where the answer is given. */
class AccountNotifier(private val context: Context) : AccountNotices {
    private fun post(id: Int, title: String, text: String? = null) {
        context.getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, context.getString(R.string.account_channel), NotificationManager.IMPORTANCE_HIGH),
        )
        val open = Intent(context, MainActivity::class.java).putExtra(SettingsDeepLink.EXTRA_SECTION, SettingsDeepLink.ACCOUNT)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        val notification = Notification.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_bridgey_notification)
            .setContentTitle(title)
            .setContentIntent(PendingIntent.getActivity(context, id, open, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE))
            .setAutoCancel(true)
            // Names of devices are for the person, not for a locked screen.
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .apply { text?.let(::setContentText) }
            .build()
        AppNotifications.post(context, id, notification, urgency = NotificationUrgency.IMMEDIATE)
    }

    override fun request(platform: String?) = post(REQUEST, context.getString(requestTitle(platform)))
    override fun requestOver() = AppNotifications.cancel(context, REQUEST)
    override fun invited(name: String) = post(INVITED, context.getString(R.string.account_invited_title, name))

    /** An unexpected one is how somebody notices a device that is not theirs. */
    override fun added(name: String, by: String?) = post(
        "added:$name".hashCode(), context.getString(R.string.account_added_title, name), by?.let { context.getString(R.string.account_added_by, it) },
    )

    override fun removed() = post(REMOVED, context.getString(R.string.account_removed_notice))

    override fun recoveryChanged(by: String, endsAt: Long) =
        post(RECOVERY, recoveryTitle(context, by), context.getString(R.string.account_recovery_ends, accountDay(context, endsAt)))

    companion object {
        private const val CHANNEL = "bridgey_account_v1"
        private const val REQUEST = 7_401
        private const val INVITED = 7_402
        private const val REMOVED = 7_403
        private const val RECOVERY = 7_404
    }
}

/** "Add a Mac to your devices?" */
internal fun requestTitle(platform: String?): Int = when (platform) {
    "android", "ios" -> R.string.account_request_phone
    "macos" -> R.string.account_request_mac
    "windows" -> R.string.account_request_windows
    "linux" -> R.string.account_request_linux
    else -> R.string.account_request_device
}

internal fun recoveryTitle(context: Context, by: String): String =
    if (by.isEmpty()) context.getString(R.string.account_recovery_changed) else context.getString(R.string.account_recovery_changed_by, by)

internal fun accountDay(context: Context, at: Long): String = DateUtils.formatDateTime(context, at, DateUtils.FORMAT_SHOW_DATE)
