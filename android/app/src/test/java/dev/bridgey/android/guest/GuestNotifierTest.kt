package dev.bridgey.android.guest

import android.app.Application
import android.app.KeyguardManager
import android.app.Notification
import android.content.Context
import android.os.Build
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import dev.bridgey.android.R
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/** Taking a guest's file or reading its text needs an unlocked phone (security review 1.2, G2). */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [30, 35], application = Application::class)
class GuestNotifierTest {
    private val context: Context get() = ApplicationProvider.getApplicationContext()
    private val ask = GuestAsk("t1", "guest", "Sam's phone", "Holiday plan.pdf", 1_000)
    private val text = GuestText("m1", "guest", "Sam's phone", "The door code is blue")

    private fun shown(notification: Notification) =
        listOf(Notification.EXTRA_TITLE, Notification.EXTRA_TEXT, Notification.EXTRA_BIG_TEXT).mapNotNull { notification.extras.getCharSequence(it) }.joinToString("\n")

    @Test fun aLockedPhoneShowsNoNameOrTextAndTakesNothing() {
        val notifier = GuestNotifier(context)
        for (locked in listOf(false, true)) {
            shadowOf(context.getSystemService(KeyguardManager::class.java)).setIsDeviceLocked(locked)
            for ((notification, secret) in listOf(notifier.fileNotification(ask) to ask.name, notifier.textNotification(text) to text.text)) {
                assertEquals(!locked, secret in shown(notification))
                assertFalse(secret in shown(notification.publicVersion))
                assertTrue(notification.publicVersion.actions.isNullOrEmpty())
                val open = notification.actions.orEmpty().filter { Build.VERSION.SDK_INT < Build.VERSION_CODES.S || !it.isAuthenticationRequired }
                assertTrue("only Decline works on a locked phone", open.all { it.title == context.getString(R.string.guest_decline) })
            }
        }
    }
}
