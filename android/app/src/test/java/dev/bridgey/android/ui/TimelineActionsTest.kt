package dev.bridgey.android.ui

import android.app.Application
import androidx.test.ext.junit.runners.AndroidJUnit4
import dev.bridgey.android.activity.ActivityItem
import dev.bridgey.android.activity.ActivityKind
import dev.bridgey.android.activity.CALL_FROM_APP
import dev.bridgey.android.activity.CALL_FROM_PHONE
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config

/** What each row offers: never an action that cannot work now. */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = Application::class)
class TimelineActionsTest {
    private fun item(kind: ActivityKind, id: Long = 1, appName: String? = null) =
        ActivityItem(id, kind, "mac", "Mac", if (kind.carriesFileName) "a.apk" else null, null, appName, false, false, 1, 1_000)

    private fun tap(item: ActivityItem, facts: RowFacts = RowFacts()) = rowActions(item, facts).tap

    @Test
    fun alertsOpenTheNotificationThenTheApp() {
        val alert = item(ActivityKind.NOTIFICATIONS_SHOWN, appName = "X")
        val live = RowFacts(packageName = "x", opens = "x", showing = listOf("1"), clearable = setOf("1"), forwarding = true)
        assertEquals(RowActions(RowTap.NOTIFICATION, listOf(RowMenu.CLEAR_NOTIFICATION, RowMenu.STOP_FORWARDING, RowMenu.NOTIFICATION_APPS)), rowActions(alert, live))
        assertEquals(RowTap.APP, tap(alert, live.copy(showing = emptyList(), clearable = emptySet())))
        // Gone, and the history on this phone may still have its words.
        val gone = RowFacts(packageName = "x", opens = "x", history = true)
        assertEquals(listOf(RowMenu.SHOW_IN_HISTORY, RowMenu.NOTIFICATION_APPS), rowActions(alert, gone).menu)
        assertEquals("a tap stays as it was", RowTap.APP, tap(alert, gone))
        assertTrue(RowMenu.SHOW_IN_HISTORY !in rowActions(alert, live.copy(history = true)).menu)
        // Uninstalled, or previews off: nothing names or opens the app.
        assertEquals(RowActions(null, listOf(RowMenu.NOTIFICATION_APPS)), rowActions(alert, RowFacts()))
    }

    @Test
    fun receivedFilesOpenUntilTheyAreGone() {
        val file = item(ActivityKind.FILE_RECEIVED)
        val here = RowFacts(saved = SavedPlace("content://a", SavedState.HERE))
        assertEquals(RowActions(RowTap.FILE, listOf(RowMenu.SHOW_IN_FOLDER, RowMenu.SHARE, RowMenu.SEND_TO)), rowActions(file, here))
        assertEquals(RowActions(null), rowActions(file, RowFacts(saved = SavedPlace("content://a", SavedState.GONE))))
        assertEquals("an old row without an address", RowTap.DOWNLOADS, tap(file))
        assertNull(tap(item(ActivityKind.FOLDER_RECEIVED).copy(destination = "Pictures/Trip")))
        assertEquals(RowTap.DOWNLOADS, tap(item(ActivityKind.FOLDER_RECEIVED).copy(destination = "Download/Bridgey/Trip")))
    }

    @Test
    fun callsLinksAndDevices() {
        val call = item(ActivityKind.CALL_SHOWN)
        assertEquals(RowTap.CALL_HISTORY, tap(call.copy(content = CALL_FROM_PHONE)))
        assertNull("an app's call never opens the phone's call history", tap(call.copy(content = CALL_FROM_APP)))
        assertEquals(RowTap.APP, tap(call.copy(content = CALL_FROM_APP), RowFacts(opens = "com.whatsapp")))
        val link = item(ActivityKind.LINK_RECEIVED).copy(url = "https://example.com")
        assertEquals(RowActions(RowTap.LINK, listOf(RowMenu.COPY_LINK)), rowActions(link, RowFacts()))
        assertNull(tap(link, RowFacts(previews = false)))
        assertEquals(RowTap.DEVICE, tap(item(ActivityKind.PAIRED), RowFacts(devicePage = true)))
        assertNull("no link to the page you are on", tap(item(ActivityKind.PAIRED)))
    }

    @Test
    fun anOldRowFindsItsAppOnlyWhenTheNameIsUnique() {
        val alert = item(ActivityKind.NOTIFICATIONS_SHOWN, appName = "Messages")
        assertEquals("a", packageOf(alert, mapOf("a" to "Messages", "b" to "X"), previews = true))
        assertNull(packageOf(alert, mapOf("a" to "Messages", "b" to "Messages"), previews = true))
        assertNull(packageOf(alert.copy(packageName = "a"), emptyMap(), previews = false))
    }

    @Test
    fun linkTitlesLeaveOutWhatCouldHoldAToken() {
        assertEquals("roundrobin.in/bridgey", linkTitle("https://www.roundrobin.in/bridgey/?token=secret#code"))
        assertEquals("example.com", linkTitle("http://example.com"))
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun oneUndoBringsBackEveryRowRemovedWhileItShowed() = runTest {
        val undo = TimelineUndo<ActivityItem>(backgroundScope)
        val restored = mutableListOf<ActivityItem>()
        listOf(1L, 2L).forEach { id ->
            undo.removed(item(ActivityKind.PAIRED, id), { "$it" }, "Undo") { restored += it }
            runCurrent()
        }
        assertEquals("2", undo.host.currentSnackbarData!!.visuals.message)
        assertTrue(restored.isEmpty())
        undo.host.currentSnackbarData!!.performAction()
        runCurrent()
        assertEquals(listOf(1L, 2L), restored.map { it.id })
    }
}
