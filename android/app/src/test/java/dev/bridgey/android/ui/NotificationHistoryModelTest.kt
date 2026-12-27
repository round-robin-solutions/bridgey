package dev.bridgey.android.ui

import androidx.compose.ui.unit.dp
import dev.bridgey.android.history.HistoryEntry
import dev.bridgey.android.history.HistoryView
import java.text.Collator
import java.util.Locale
import java.util.TimeZone
import org.junit.Assert.assertEquals
import org.junit.Test

/** The page's three views, search and the filter to one app; and Home's bar, which holds the way in. */
class NotificationHistoryModelTest {
    private val zone = TimeZone.getTimeZone("Asia/Kolkata")
    private val hour = 60 * 60_000L

    /** 24 December 2026, 12:00 in India. */
    private val noon = 1_798_093_800_000L

    /** Settings used to open Android's page at once, and allowing access there also started forwarding, unsaid. */
    @Test fun turningItOnInSettingsShowsThePageThatSaysForwardingStartsToo() {
        fun asked(access: Boolean, forwarding: Boolean): String? {
            var went: String? = null
            askForHistoryAccess(access, forwarding, allowAccess = { went = "android" }, openPage = { went = "page" })
            return went
        }
        assertEquals("page", asked(access = false, forwarding = true))
        assertEquals("nothing more to say", "android", asked(access = false, forwarding = false))
        assertEquals(null, asked(access = true, forwarding = true))
    }

    private fun entry(id: Long, at: Long, app: String, name: String, title: String = "T$id", text: String = "text", code: Boolean = false) =
        HistoryEntry(id, at, app, name, title, text, code)

    private val entries = listOf(
        entry(5, noon, "wa", "WhatsApp", "Mum", "Dinner at eight"),
        entry(4, noon - hour, "bank", "bank of X", "Bank", "Rs 500 credited"),
        entry(3, noon - 2 * hour, "wa", "WhatsApp", "Dad", "On my way"),
        entry(2, noon - 13 * hour, "zed", "Zed", "", "", code = true),
        entry(1, noon - 40 * hour, "wa", "WhatsApp", "Mum", "Dinner tomorrow"),
    )

    private fun rows(query: HistoryQuery) = historyRows(entries, query, "Sent a one-time code", zone, Collator.getInstance(Locale.UK))

    private fun ids(query: HistoryQuery) = rows(query).filterIsInstance<HistoryRow.Item>().map { it.entry.id }

    private fun apps(query: HistoryQuery) = rows(query).filterIsInstance<HistoryRow.App>().map { "${it.newest.appName} ${it.count}" }

    @Test
    fun latestIsByDay() {
        val rows = rows(HistoryQuery(HistoryView.LATEST))
        assertEquals(
            listOf("day", "entry:5", "entry:4", "entry:3", "day", "entry:2", "day", "entry:1"),
            rows.map { if (it is HistoryRow.Day) "day" else it.key },
        )
        assertEquals("keys stay unique", rows.size, rows.map { it.key }.toSet().size)
    }

    @Test
    fun appsAreOrderedByTheirNewestOrByName() {
        assertEquals(listOf("WhatsApp 3", "bank of X 1", "Zed 1"), apps(HistoryQuery(HistoryView.APPS)))
        assertEquals("case does not matter", listOf("bank of X 1", "WhatsApp 3", "Zed 1"), apps(HistoryQuery(HistoryView.NAMES)))
        assertEquals("closed until tapped", emptyList<Long>(), ids(HistoryQuery(HistoryView.APPS)))
        assertEquals(listOf(5L, 3L, 1L), ids(HistoryQuery(HistoryView.APPS, opened = setOf("wa"))))
    }

    @Test
    fun searchWorksInEveryView() {
        assertEquals(listOf(5L, 1L), ids(HistoryQuery(HistoryView.LATEST, "mum DINNER")))
        assertEquals("by the app's name", listOf(4L), ids(HistoryQuery(HistoryView.LATEST, "bank of")))
        assertEquals("groups open while searching", listOf(5L, 1L), ids(HistoryQuery(HistoryView.APPS, "dinner")))
        assertEquals(listOf("WhatsApp 2"), apps(HistoryQuery(HistoryView.NAMES, "dinner", closed = setOf("wa"))))
        assertEquals("a hidden code, by what its row says", listOf(2L), ids(HistoryQuery(HistoryView.LATEST, "one-time")))
        assertEquals(emptyList<HistoryRow>(), rows(HistoryQuery(HistoryView.LATEST, "nothing like it")))
    }

    @Test
    fun oneAppOnly() {
        assertEquals(listOf(5L, 3L, 1L), ids(HistoryQuery(HistoryView.LATEST, app = "wa")))
        assertEquals(listOf(3L), ids(HistoryQuery(HistoryView.APPS, "way", app = "wa")))
    }

    @Test
    fun homesBarGivesUpRefreshThenItsName() {
        assertEquals(HomeBarFit(refresh = true, name = true), homeBarFit(360.dp, 90.dp))
        assertEquals("large text", HomeBarFit(refresh = false, name = true), homeBarFit(360.dp, 140.dp))
        assertEquals(HomeBarFit(refresh = false, name = false), homeBarFit(320.dp, 150.dp))
    }
}
