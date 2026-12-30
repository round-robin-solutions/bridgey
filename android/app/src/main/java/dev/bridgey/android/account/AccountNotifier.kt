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

    override fun sameId(name: String, by: String?) = post("same:$name".hashCode(), doubleTitle(context, name, by))

    override fun left(name: String, brought: List<String>) =
        post("left:$name".hashCode(), context.getString(R.string.account_left, name, brought.joinToString(", ")))

    override fun removed() = post(REMOVED, context.getString(R.string.account_removed_notice))

    override fun startedAgain(name: String) = post(INVITED, context.getString(R.string.account_again_title, name))

    override fun restarted(by: String) = post(RESTARTED, restartedTitle(context, by), context.getString(R.string.account_restarted_detail))

    override fun saveKey() = post(SAVE_KEY, context.getString(R.string.account_key_title))
    override fun keySaved() = AppNotifications.cancel(context, SAVE_KEY)
    override fun copyDeleted() = post(DELETED, context.getString(R.string.account_deleted_notice))

    companion object {
        private const val CHANNEL = "bridgey_account_v1"
        private const val REQUEST = 7_401
        private const val INVITED = 7_402
        private const val REMOVED = 7_403
        private const val RESTARTED = 7_404
        private const val SAVE_KEY = 7_405
        private const val DELETED = 7_406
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

/** "A second Study Mac, added by Phone. Not trusted." */
internal fun doubleTitle(context: Context, name: String, by: String?): String =
    if (by == null) context.getString(R.string.account_double, name) else context.getString(R.string.account_double_by, name, by)

internal fun restartedTitle(context: Context, by: String): String =
    if (by.isEmpty()) context.getString(R.string.account_restarted) else context.getString(R.string.account_restarted_by, by)

/** With the time, which tells a device added twice from itself. */
internal fun accountTime(context: Context, at: Long): String = DateUtils.formatDateTime(context, at, DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_TIME)

internal fun accountDay(context: Context, at: Long): String = DateUtils.formatDateTime(context, at, DateUtils.FORMAT_SHOW_DATE)
