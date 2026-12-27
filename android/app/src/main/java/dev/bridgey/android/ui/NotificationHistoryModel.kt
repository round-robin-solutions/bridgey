package dev.bridgey.android.ui

import dev.bridgey.android.history.HistoryEntry
import dev.bridgey.android.history.HistoryView
import java.text.Collator
import java.util.TimeZone

/*
 * What the Notification history page lists: pure, worked out off the main thread, unit tested without Android.
 */

/** What the person asked to see. */
internal data class HistoryQuery(
    val view: HistoryView,
    val text: String = "",
    /** Only this app's package. */
    val app: String? = null,
    /** Groups opened by hand while browsing, and closed by hand while a search or [app] has them all open. */
    val opened: Set<String> = emptySet(),
    val closed: Set<String> = emptySet(),
) {
    val narrowed: Boolean get() = text.isNotBlank() || app != null

    fun isOpen(packageName: String): Boolean = if (narrowed) packageName !in closed else packageName in opened
}

internal sealed interface HistoryRow {
    /** Stable while the list changes around it. */
    val key: String

    data class Day(val start: Long) : HistoryRow {
        override val key get() = "day:$start"
    }

    data class App(val newest: HistoryEntry, val count: Int, val open: Boolean) : HistoryRow {
        override val key get() = "app:${newest.packageName}"
    }

    data class Item(val entry: HistoryEntry, /** Under its app's group. */ val grouped: Boolean) : HistoryRow {
        override val key get() = "entry:${entry.id}"
    }
}

/** [entries] newest first. [codeText] is what a hidden code's entry says, so a search finds it by what is on screen. */
internal fun historyRows(entries: List<HistoryEntry>, query: HistoryQuery, codeText: String, zone: TimeZone, collator: Collator = Collator.getInstance()): List<HistoryRow> {
    val words = query.text.split(' ', '\n').filter { it.isNotBlank() }
    val matching = entries.filter { entry ->
        (query.app == null || entry.packageName == query.app) && words.all { word ->
            entry.title.contains(word, ignoreCase = true) || entry.text.contains(word, ignoreCase = true) ||
                entry.appName.contains(word, ignoreCase = true) || (entry.code && codeText.contains(word, ignoreCase = true))
        }
    }
    if (query.view == HistoryView.LATEST) {
        val rows = ArrayList<HistoryRow>(matching.size + 8)
        var day = Long.MAX_VALUE
        matching.forEach { entry ->
            if (entry.at < day) {
                day = startOfDay(entry.at, zone)
                rows += HistoryRow.Day(day)
            }
            rows += HistoryRow.Item(entry, grouped = false)
        }
        return rows
    }
    // Grouping keeps the order of first sight, so the app that posted last leads.
    val groups = matching.groupBy { it.packageName }.values.toList()
    val ordered = if (query.view == HistoryView.NAMES) {
        groups.sortedWith(Comparator<List<HistoryEntry>> { a, b -> collator.compare(a.first().appName, b.first().appName) }.thenBy { it.first().packageName })
    } else {
        groups
    }
    return ordered.flatMap { group ->
        val open = query.isOpen(group.first().packageName)
        listOf<HistoryRow>(HistoryRow.App(group.first(), group.size, open)) + if (open) group.map { HistoryRow.Item(it, grouped = true) } else emptyList()
    }
}
