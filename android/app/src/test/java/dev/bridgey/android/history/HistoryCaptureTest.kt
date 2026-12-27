package dev.bridgey.android.history

import android.app.Notification
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Which notifications become entries, and that each is kept once. */
class HistoryCaptureTest {
    private val now = 1_800_000_000_000L
    private var last = 0L
    private val capture = HistoryCapture { ++last }

    private fun posted(text: String, title: String = "Bank", at: Long = now, key: String = "0|bank|1", quiet: Boolean = false) =
        PostedNotification(key, "bank", at, at, quiet, title, text)

    private fun chat(vararg messages: PostedMessage, group: String = "") =
        PostedNotification("0|chat|1", "chat", now, now, false, "Mum", messages.last().text, conversation = group, messages = messages.toList())

    private fun take(posted: PostedNotification, at: Long = now, since: Long = 0) = capture.take(posted, posted.packageName, at, since, "Contenu masqué")

    @Test
    fun statesSummariesAndSecretsAreSkipped() {
        assertTrue(keptInHistory(HistoryFacts()))
        assertTrue("a missed call", keptInHistory(HistoryFacts(category = Notification.CATEGORY_CALL)))
        listOf(
            HistoryFacts(flags = Notification.FLAG_ONGOING_EVENT),
            HistoryFacts(flags = Notification.FLAG_FOREGROUND_SERVICE),
            HistoryFacts(flags = Notification.FLAG_GROUP_SUMMARY),
            HistoryFacts(visibility = Notification.VISIBILITY_SECRET),
            HistoryFacts(mediaSession = true),
            HistoryFacts(category = Notification.CATEGORY_TRANSPORT),
            HistoryFacts(progressMax = 100),
            HistoryFacts(indeterminate = true),
            HistoryFacts(callType = 1),
        ).forEach { assertFalse("$it", keptInHistory(it)) }
    }

    @Test
    fun theSameTextIsKeptOnceUntilTheNotificationHasBeenGoneAWhile() {
        assertEquals(1, take(posted("Rs 500 credited")).size)
        assertEquals(0, take(posted("Rs 500 credited", at = now + 1)).size)
        // Taken away and posted again by a refresh.
        capture.removed("0|bank|1", now)
        assertEquals(0, take(posted("Rs 500 credited"), at = now + 60_000).size)
        capture.removed("0|bank|1", now)
        assertEquals(1, take(posted("Rs 500 credited"), at = now + 11 * 60_000).size)
    }

    @Test
    fun aQuietCountdownChangesItsEntryAndAnotherAlertIsItsOwn() {
        val first = take(posted("Arriving in 5 min", quiet = true)).single()
        val second = take(posted("Arriving in 4 min", quiet = true)).single()
        assertEquals(first.id, second.id)
        assertEquals("Arriving in 4 min", second.text)
        assertTrue(take(posted("Your order is here", quiet = true)).single().id != second.id)
        // The same shape without the quiet flag is news: two payments.
        val paid = take(posted("Rs 500 credited")).single()
        assertTrue(take(posted("Rs 700 credited")).single().id != paid.id)
    }

    @Test
    fun oneNotificationCannotFillTheHistory() {
        val ids = (1..200).flatMap { take(posted("Step ${"x".repeat(it)}")) }.map { it.id }.toSet()
        assertEquals(20, ids.size)
    }

    @Test
    fun eachMessageIsKeptOnceAndTheOwnersRepliesAreNot() {
        val hi = PostedMessage(now - 3_000, "Mum", "Hi", own = false)
        val reply = PostedMessage(now - 2_000, "", "Hello", own = true)
        val dinner = PostedMessage(now - 1_000, "Mum", "Dinner?", own = false)
        assertEquals(listOf("Hi"), take(chat(hi)).map { it.text })
        assertEquals(listOf("Dinner?"), take(chat(hi, reply, dinner)).map { it.text })
        // The conversation goes and comes back with the same messages.
        capture.removed("0|chat|1", now)
        assertEquals(0, take(chat(hi, reply, dinner), at = now + 60 * 60_000).size)
        val family = take(chat(PostedMessage(now, "Dad", "On my way", own = false), group = "Family")).single()
        assertEquals("Family" to "Dad: On my way", family.title to family.text)
    }

    @Test
    fun messagesFromBeforeTheHistoryWasOnStayOut() {
        val old = PostedMessage(now - 60_000, "Mum", "Old", own = false)
        val new = PostedMessage(now, "Mum", "New", own = false)
        assertEquals(listOf("New"), take(chat(old, new), since = now - 1_000).map { it.text })
    }

    @Test
    fun codesAreNeverKept() {
        listOf(
            "482913 is your verification code", "Your OTP is 4 8 2 9 1 3", "G-482913 is your Google code", "Ваш код: 482913",
            "Use 482 913 to sign in", "https://example.com/login?code=482913", "Contenu masqué",
        ).forEach { text ->
            val entry = take(posted(text, key = text)).single()
            assertTrue(text, entry.code)
            assertEquals("", entry.text)
        }
        // The code in the title, the words in the text.
        val split = take(posted("is your login code", title = "482913", key = "split")).single()
        assertEquals("" to "", split.title to split.text)
        val message = take(chat(PostedMessage(now, "AX-BANK", "Your OTP is 482913", own = false))).single()
        assertEquals("AX-BANK", message.title)
        assertTrue(message.code)
        listOf("Order 48291 has shipped", "Rs 5,000 debited on 24 Dec 2026", "New sign-in from Delhi, 2026", "Meeting at 10:45").forEach {
            assertFalse(it, take(posted(it, key = it)).single().code)
        }
    }

    @Test
    fun aNumberAsTheSenderIsNotACode() {
        val entry = take(posted("What is the wifi password?", title = "+91 98765 43210")).single()
        assertEquals("+91 98765 43210" to "What is the wifi password?", entry.title to entry.text)
        // A number to call beside the code does not make the title harmless.
        assertEquals("", take(posted("Call us", title = "482913 is your code, +91 98765 43210", key = "both")).single().title)
    }

    @Test
    fun aRestartRemembersWhatIsStored() {
        val stored = take(posted("Rs 500 credited")) + take(chat(PostedMessage(now, "Mum", "Hi", own = false))) + take(posted("OTP 482913", key = "otp"))
        val restarted = HistoryCapture { ++last }
        restarted.seed(stored)
        listOf(posted("Rs 500 credited"), chat(PostedMessage(now, "Mum", "Hi", own = false)), posted("OTP 482913", key = "otp")).forEach {
            assertEquals(it.text, 0, restarted.take(it, "app", now + 1_000, 0, null).size)
        }
    }

    @Test
    fun theLongestTextIsKept() {
        val posted = posted("Subject")
        assertEquals("Subject\nThe whole mail", fullText(posted.copy(bigText = "The whole mail")))
        assertEquals("Subject and the rest", fullText(posted.copy(bigText = "Subject and the rest")))
        assertEquals("Subject\nOne\nTwo", fullText(posted.copy(lines = listOf("One", "Two"))))
    }
}
