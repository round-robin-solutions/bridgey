package dev.bridgey.android

import android.app.Application
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config

@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = Application::class)
class NotificationAppsTest {
    private val names = listOf("Signal", "banking", "Mail", "Maps", "Clock", "Photos", "Chat")
    private val apps = names.mapIndexed { index, name -> NotificationApp("app.$index", name, lastPosted = if (index < 6) index + 1L else null) }

    @Test
    fun appsThatPostedLastComeFirstAndSearchLooksAtEveryApp() {
        val groups = groupNotificationApps(apps)
        assertEquals(listOf("Photos", "Clock", "Maps", "Mail", "banking"), groups.recent.map { it.name })
        assertEquals(listOf("Chat", "Signal"), groups.others.map { it.name })

        val found = groupNotificationApps(apps, " MA ")
        assertEquals(emptyList<NotificationApp>(), found.recent)
        assertEquals(listOf("Mail", "Maps"), found.others.map { it.name })
        // A list this short needs no groups.
        assertEquals(listOf("banking", "Clock", "Mail", "Maps", "Signal"), groupNotificationApps(apps.take(5)).others.map { it.name })
    }

    @Test
    fun uninstalledAppsGoAndAppsBridgeyCannotSeeStay() {
        val day = 24L * 60 * 60_000
        val now = 100 * day
        val known = mapOf("a.chat" to "Chat", "a.gone" to "Gone", "a.work" to "a.work", "a.oldwork" to "a.oldwork")
        val posted = mapOf("a.gone" to now, "a.work" to now - day, "a.oldwork" to now - 40 * day)
        assertEquals(setOf("a.gone", "a.oldwork"), goneNotificationApps(known, setOf("a.chat"), posted, now))
        // Nothing found at all is a failed lookup, not an empty phone.
        assertEquals(emptySet<String>(), goneNotificationApps(known, emptySet(), posted, now))
    }

    @Test
    fun anUninstalledAppThatWasOffStaysOffWhenItReturns() {
        val context = ApplicationProvider.getApplicationContext<Application>()
        val settings = BridgeySettings(context, "Phone")
        settings.observeNotificationApplication("a.chat", "Chat")
        settings.notificationAppTimes.posted("a.chat", 1_000_000)
        settings.setNotificationApplicationEnabled("a.chat", false)

        settings.forgetNotificationApplications(setOf("a.chat"))
        val reloaded = BridgeySettings(context, "Phone")
        assertEquals(emptyMap<String, String>(), reloaded.state.value.notificationApplications)
        assertEquals(emptyMap<String, Long>(), reloaded.notificationAppTimes.snapshot())
        assertFalse(reloaded.isNotificationApplicationEnabled("a.chat"))
    }
}
