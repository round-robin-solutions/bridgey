package dev.bridgey.android.history

import dev.bridgey.android.codes.PatternBaseline
import dev.bridgey.android.codes.isRedactedNotificationText
import dev.bridgey.android.codes.joinCodeDigitBoxes
import dev.bridgey.android.notificationToken

/**
 * Turns posted notifications into entries to keep, each one once. Plain logic with a bounded memory of what each
 * notification has shown; used on the history's own thread only.
 */
internal class HistoryCapture(private val nextId: () -> Long) {
    private class Seen {
        /** What was kept from this notification, by content, oldest first. */
        val messages = LinkedHashSet<String>()
        val texts = LinkedHashSet<String>()
        var last: HistoryEntry? = null
        var goneAt: Long? = null
        var hour = 0L
        var keptThisHour = 0
    }

    private val seen = object : LinkedHashMap<String, Seen>(64, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Seen>?): Boolean = size > MAX_NOTIFICATIONS
    }

    /** After a restart: what the newest stored [entries] already hold, so a repost adds nothing. */
    fun seed(entries: List<HistoryEntry>) = entries.sortedBy { it.at }.forEach { entry ->
        val known = seen.getOrPut(entry.notificationId) { Seen() }
        known.remember(entry, contentOf(entry.title, entry.text, entry.stamp, entry.message).takeUnless { entry.code })
        known.goneAt = entry.at
    }

    /** The app or the person took the notification away: the same words later are news again. */
    fun removed(systemKey: String, now: Long) {
        seen[notificationToken(systemKey)]?.goneAt = now
    }

    fun forget() = seen.clear()

    /** New entries, or an entry already kept with its newer text. [since] is when the history was turned on. */
    fun take(posted: PostedNotification, appName: String, now: Long, since: Long, hiddenText: String?): List<HistoryEntry> {
        val token = notificationToken(posted.systemKey)
        val known = seen.getOrPut(token) { Seen() }
        val fromOthers = posted.messages.filterNot { it.own }
        if (fromOthers.isNotEmpty()) {
            // A conversation's notification repeats its last messages, some from before the history was turned on.
            val oldest = maxOf(since, now - HistoryLimits.MAX_AGE_MILLIS)
            return fromOthers.filter { it.text.isNotEmpty() && (it.at <= 0 || it.at >= oldest) }.mapNotNull { message ->
                val title = posted.conversation.ifEmpty { message.sender }.ifEmpty { posted.title }
                val text = if (posted.conversation.isEmpty() || message.sender.isEmpty() || message.sender == posted.conversation) message.text
                else "${message.sender}: ${message.text}"
                val at = if (message.at > 0) minOf(message.at, now) else posted.postedAt
                keep(known, draft(posted, token, appName, title, text, at, message.at, message = true, hiddenText))
            }
        }
        if (known.goneAt?.let { now - it > SAME_AGAIN_MILLIS } == true) {
            known.texts.clear()
            known.last = null
        }
        known.goneAt = null
        val text = fullText(posted)
        if (posted.title.isEmpty() && text.isEmpty()) return emptyList()
        val draft = draft(posted, token, appName, posted.title, text, posted.postedAt, posted.stamp, message = false, hiddenText)
        return listOfNotNull(keepUpdate(known, draft, posted.quietUpdates, now))
    }

    /** An entry that may still hold the words a code hides, and those words' fingerprint. */
    private class Draft(val entry: HistoryEntry, val content: String)

    private fun draft(
        posted: PostedNotification, token: String, appName: String, title: String, text: String, at: Long, stamp: Long, message: Boolean, hiddenText: String?,
    ): Draft {
        val shownTitle = cut(title, HistoryLimits.MAX_TITLE)
        val shownText = cut(text, HistoryLimits.MAX_TEXT)
        // A code has 8 digits at most: a longer number in the title is the sender's, and says nothing about the rest.
        val titleWords = TitleNumber.replace(shownTitle) { if (it.value.count(Char::isDigit) > 8) " " else it.value }
        val code = isRedactedNotificationText(posted.text, hiddenText) || isRedactedNotificationText(shownText, hiddenText) ||
            holdsCode("$titleWords $shownText")
        val entry = HistoryEntry(
            id = 0, at = at, packageName = posted.packageName, appName = cut(appName, HistoryLimits.MAX_TITLE),
            // Some apps put the code in the title ("482913 is your code").
            title = if (code && titleWords.any(Char::isDigit)) "" else shownTitle,
            text = if (code) "" else shownText,
            code = code, notificationId = token, stamp = stamp, message = message,
        )
        return Draft(entry, contentOf(shownTitle, shownText, stamp, message))
    }

    private fun keep(known: Seen, draft: Draft): HistoryEntry? {
        if (known.has(draft)) return null
        return draft.entry.copy(id = nextId()).also { known.remember(it, draft.content) }
    }

    /**
     * Outside conversations: an app that quietly counts ("4 min away", "3 min away") changes its entry in place, and so
     * does one that has already filled its share of the hour. Anything else is an entry of its own.
     */
    private fun keepUpdate(known: Seen, draft: Draft, quiet: Boolean, now: Long): HistoryEntry? {
        if (known.has(draft)) return null
        if (now - known.hour >= HOUR_MILLIS) {
            known.hour = now
            known.keptThisHour = 0
        }
        val replaced = known.last?.takeIf { last ->
            !last.message && !last.code && !draft.entry.code &&
                (known.keptThisHour >= MAX_PER_HOUR || (quiet && shape(last) == shape(draft.entry)))
        }
        if (replaced == null) known.keptThisHour++
        val entry = draft.entry.copy(id = replaced?.id ?: nextId())
        known.remember(entry, draft.content)
        return entry
    }

    private fun Seen.has(draft: Draft): Boolean {
        val known = if (draft.entry.message) messages else texts
        return draft.content in known || (draft.entry.code && draft.entry.stamp > 0 && codeMark(draft.entry.stamp) in known)
    }

    private fun Seen.remember(entry: HistoryEntry, content: String?) {
        val known = if (entry.message) messages else texts
        content?.let(known::add)
        if (entry.code && entry.stamp > 0) known += codeMark(entry.stamp)
        while (known.size > MAX_CONTENTS) known.remove(known.first())
        last = entry
    }

    /**
     * A fingerprint, not the words: this memory must not hold a code either. A message is known by its time and text;
     * a group's title can change with every one ("Family (3 messages)").
     */
    private fun contentOf(title: String, text: String, stamp: Long, message: Boolean): String {
        val words = "${text.hashCode()}:${text.length}"
        return if (message && stamp > 0) "$words@$stamp" else "$words:${title.hashCode()}"
    }

    private fun codeMark(stamp: Long) = "code:$stamp"

    private fun shape(entry: HistoryEntry): String = "${entry.title}\n${entry.text}".replace(Digits, "0")

    private companion object {
        const val MAX_NOTIFICATIONS = 500
        const val MAX_CONTENTS = 64
        const val HOUR_MILLIS = 60 * 60_000L

        /** Entries one notification may add in an hour, outside conversations. */
        const val MAX_PER_HOUR = 20

        /** Some apps take a notification away and post it again at every refresh. */
        const val SAME_AGAIN_MILLIS = 10 * 60_000L
        val Digits = Regex("[0-9]+")

        /** A number as people write it: +91 98765 43210, (022) 2345-6789. */
        val TitleNumber = Regex("[+(]*[0-9][0-9 ().-]*[0-9]")
    }
}

/** The longest form the notification has: big text, an inbox's lines, or the text. */
internal fun fullText(posted: PostedNotification): String {
    val long = posted.bigText.ifEmpty { posted.lines.joinToString("\n") }
    return when {
        long.isEmpty() -> posted.text
        posted.text.isEmpty() || posted.text in long -> long
        else -> "${posted.text}\n$long"
    }
}

/** Words around a code that the shared pattern ([PatternBaseline], English and Hindi) does not know. */
private val SignInWords = Regex(
    "код|парол|sign(?:ing)?[ -]?in|log(?:ging)?[ -]?in|one[ -]time|2fa|two[ -]factor|authenticat|verify|c[oó]digo|clave|codice|kode|şifre|认证|验证|認証|認證|驗證",
    RegexOption.IGNORE_CASE,
)
private val CodeNumber = Regex("(?<![0-9A-Za-z.,:/+-])(?:[0-9]{4,8}|[0-9]{3}[ -][0-9]{3})(?![0-9A-Za-z]|[.,:/-][0-9])")
private val Year = Regex("(?:19|20)[0-9]{2}")
private const val CODE_REACH = 60

/**
 * Whether [text] holds a one-time code. The model that decides on the Mac is not on the phone, so this errs towards
 * hiding: an offer's "use code SAVE50" is hidden too.
 */
internal fun holdsCode(text: String): Boolean {
    val joined = joinCodeDigitBoxes(text)
    if (PatternBaseline.extract(joined) != null) return true
    return CodeNumber.findAll(joined).any { number ->
        !Year.matches(number.value) && SignInWords.containsMatchIn(
            joined.substring((number.range.first - CODE_REACH).coerceAtLeast(0), (number.range.last + 1 + CODE_REACH).coerceAtMost(joined.length)),
        )
    }
}
