package dev.bridgey.android.guest

import android.app.KeyguardManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import android.text.format.Formatter
import dev.bridgey.android.AppNotifications
import dev.bridgey.android.BridgeyApplication
import dev.bridgey.android.MainActivity
import dev.bridgey.android.NotificationUrgency
import dev.bridgey.android.R
import dev.bridgey.android.agents.AgentNotifier
import java.util.concurrent.ConcurrentHashMap

/**
 * A guest's files waiting for an answer and the text it sent, while Bridgey is not in front (its own cards say it there).
 * The person's answer is wanted here, so the file name is shown to them; it is never logged. A guest is often in the same
 * room: on a locked phone the file name and the text stay out of it, and taking a file or copying the text needs an unlock.
 */
class GuestNotifier(private val context: Context) {
    /** Set by the coordinator: an activity of Bridgey is started. */
    @Volatile var inFront: () -> Boolean = { false }
    private val shown = ConcurrentHashMap.newKeySet<String>()

    private fun channel() = context.getSystemService(NotificationManager::class.java).createNotificationChannel(
        NotificationChannel(CHANNEL, context.getString(R.string.guest_channel), NotificationManager.IMPORTANCE_HIGH),
    )

    private fun base(deviceId: String, code: Int): Notification.Builder {
        val open = Intent(context, MainActivity::class.java).setAction(AgentNotifier.ACTION_OPEN_AGENT)
            .putExtra(AgentNotifier.EXTRA_DEVICE_ID, deviceId)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        return Notification.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_bridgey_notification)
            .setContentIntent(PendingIntent.getActivity(context, code, open, FLAGS))
            .setOnlyAlertOnce(true)
            .setAutoCancel(true)
    }

    /**
     * [unlock]: only on an unlocked phone (Android 12 and later). Before that there is no such button: the tap opens
     * Bridgey, which needs the unlock and asks the same.
     */
    private fun Notification.Builder.button(label: Int, action: String, id: String, deviceId: String, unlock: Boolean = true): Notification.Builder {
        val intent = Intent(context, GuestActionReceiver::class.java).setAction(action).putExtra(EXTRA_ID, id).putExtra(EXTRA_DEVICE_ID, deviceId)
        val button = Notification.Action.Builder(null, context.getString(label), PendingIntent.getBroadcast(context, "$action/$id".hashCode(), intent, FLAGS))
        if (unlock) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return this
            button.setAuthenticationRequired(true)
        }
        return addAction(button.build())
    }

    private fun locked() = context.getSystemService(KeyguardManager::class.java)?.isDeviceLocked == true

    internal fun fileNotification(ask: GuestAsk): Notification {
        val code = ask.transferId.hashCode()
        val title = context.getString(R.string.guest_file_title, ask.deviceName)
        val notification = base(ask.deviceId, code)
            .setContentTitle(title)
            .setTimeoutAfter(GuestRules.ASK_WINDOW_MILLIS)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setPublicVersion(base(ask.deviceId, code).setContentTitle(title).build())
            .button(R.string.guest_accept, ACTION_ACCEPT, ask.transferId, ask.deviceId)
            .button(R.string.guest_decline, ACTION_DECLINE, ask.transferId, ask.deviceId, unlock = false)
            .button(R.string.guest_accept_all, ACTION_ACCEPT_ALL, ask.transferId, ask.deviceId)
        // A phone set to show everything on its lock screen shows this version there, not the public one.
        if (!locked()) notification.setContentText(context.getString(R.string.guest_file_detail, ask.name, Formatter.formatShortFileSize(context, ask.size)))
        return notification.build()
    }

    internal fun textNotification(text: GuestText): Notification {
        val code = text.id.hashCode()
        val title = context.getString(R.string.stream_guest_text, text.deviceName)
        val notification = base(text.deviceId, code)
            .setContentTitle(title)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setPublicVersion(base(text.deviceId, code).setContentTitle(title).build())
            .button(R.string.action_copy, ACTION_COPY, text.id, text.deviceId)
        if (!locked()) notification.setContentText(text.text).setStyle(Notification.BigTextStyle().bigText(text.text.take(600)))
        return notification.build()
    }

    /** One notification per waiting file; those answered or gone leave. */
    fun asks(asks: List<GuestAsk>) {
        val waiting = asks.mapTo(HashSet()) { it.transferId }
        shown.filterNot(waiting::contains).forEach {
            shown.remove(it)
            AppNotifications.cancel(context, FILE_ID, FILE_TAG + it)
        }
        if (inFront()) return
        asks.filter { shown.add(it.transferId) }.forEach { ask ->
            channel()
            AppNotifications.post(context, FILE_ID, fileNotification(ask), tag = FILE_TAG + ask.transferId, urgency = NotificationUrgency.IMMEDIATE)
        }
    }

    fun text(text: GuestText) {
        if (inFront()) return
        channel()
        AppNotifications.post(context, TEXT_ID, textNotification(text), urgency = NotificationUrgency.IMMEDIATE)
    }

    fun cancelText() = AppNotifications.cancel(context, TEXT_ID)

    companion object {
        const val ACTION_ACCEPT = "dev.bridgey.android.guest.ACCEPT"
        const val ACTION_DECLINE = "dev.bridgey.android.guest.DECLINE"
        const val ACTION_ACCEPT_ALL = "dev.bridgey.android.guest.ACCEPT_ALL"
        const val ACTION_COPY = "dev.bridgey.android.guest.COPY"
        const val EXTRA_ID = "id"
        const val EXTRA_DEVICE_ID = "device"
        private const val CHANNEL = "bridgey_guests_v1"
        private const val FILE_TAG = "bridgey.guest:"
        private const val FILE_ID = 7_301
        private const val TEXT_ID = 7_302
        private const val FLAGS = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
    }
}

/** The buttons on those notifications. Not exported. */
class GuestActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val app = context.applicationContext as? BridgeyApplication ?: return
        if (!app.isPrimaryUser) return
        val id = intent.getStringExtra(GuestNotifier.EXTRA_ID) ?: return
        when (intent.action) {
            GuestNotifier.ACTION_ACCEPT -> app.pairing.answerGuestFile(id, accept = true)
            GuestNotifier.ACTION_DECLINE -> app.pairing.answerGuestFile(id, accept = false)
            GuestNotifier.ACTION_ACCEPT_ALL -> intent.getStringExtra(GuestNotifier.EXTRA_DEVICE_ID)?.let { app.pairing.acceptAllFromGuest(it, on = true) }
            GuestNotifier.ACTION_COPY -> app.pairing.guestTextDone(id, copy = true)
        }
    }
}
