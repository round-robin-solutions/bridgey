package dev.bridgey.android.phonebook

import dev.bridgey.android.dialer.Access
import dev.bridgey.android.dialer.DialerNumber
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Who may ask, what an answer reads, and when a computer hears about a change. */
class PhonebookServerTest {
    private class FakeSource : PhonebookSource {
        val access = Book.entries.associateWithTo(HashMap()) { Access.ON }
        var read = 0
        var deleted = emptyList<Long>()
        val observers = HashMap<Book, () -> Unit>()
        override fun access(book: Book) = access.getValue(book)
        override fun contactsBook() = 5L
        override fun changedContacts(time: Long, id: Long, limit: Int): Pair<List<ContactChange>, Boolean> {
            read++
            return listOf(ContactChange(10, 7, PhonebookContact(7, "Anna Kapoor", numbers = listOf(DialerNumber("100200"))))).filter { it.time > time } to false
        }
        override fun deletedContacts(time: Long, limit: Int) = deleted
        override fun photos(ids: List<Long>): List<ContactPhoto> { read++; return emptyList() }
        override fun calls(limit: Int): List<KeptCall> { read++; return emptyList() }
        override fun observe(book: Book, onChange: (() -> Unit)?) { if (onChange == null) observers.remove(book) else observers[book] = onChange }
    }

    private val source = FakeSource()
    private val allowed = hashSetOf("mac" to Book.CONTACTS)
    private val sent = mutableListOf<Triple<String, String, JSONObject>>()
    private var now = 0L
    private val server = PhonebookServer(
        source, CoroutineScope(Dispatchers.Unconfined),
        localEnabled = { id, book -> (id to book) in allowed },
        peers = { book -> allowed.filter { it.second == book }.map { it.first } },
        send = { id, _, kind, payload -> sent.add(Triple(id, kind, payload)) },
        clock = { now }, wallClock = { 50_000 },
        later = object : PhonebookServer.Later {
            override fun post(book: Book, delayMillis: Long, work: () -> Unit) = work()
            override fun cancel(book: Book) = Unit
        },
    )

    private fun sync(book: Book, since: String? = null, device: String = "mac"): JSONObject {
        server.handle(device, PhonebookRequest.Sync("r", book, since, 200))
        return sent.last().third
    }

    /** Each switch and each computer on its own: contacts for one Mac give nothing else to it, or to another. */
    @Test fun onlyWhatThatComputerIsAllowed() {
        assertEquals(1, sync(Book.CONTACTS).getJSONArray("contacts").length())
        val reads = source.read
        assertEquals("disabled", sync(Book.CALLS).getString("error"))
        assertEquals("disabled", sync(Book.CONTACTS, device = "other").getString("error"))
        server.handle("other", PhonebookRequest.Photos("r", listOf(7)))
        assertEquals("disabled", sent.last().third.getString("error"))
        assertEquals("nothing was read for them", reads, source.read)
    }

    @Test fun withoutAccessNothingIsReadAndTheComputerHearsIt() {
        source.access[Book.CONTACTS] = Access.OFF
        server.peerReady("mac", Book.CONTACTS)
        assertEquals("off", sent.single().third.getString("access"))
        assertEquals("permission", sync(Book.CONTACTS).getString("error"))
        assertEquals(0, source.read)
        assertTrue(source.observers.isEmpty())
        // Allowed in Android's settings: the computer hears that once, and changes are watched.
        source.access[Book.CONTACTS] = Access.ON
        sent.clear()
        server.refresh()
        server.refresh()
        assertEquals(listOf("contacts.status"), sent.map { it.second })
        source.observers.getValue(Book.CONTACTS)()
        assertEquals("contacts.changed", sent.last().second)
    }

    @Test fun nobodyListeningStopsTheObserver() {
        server.peerReady("mac", Book.CONTACTS)
        assertTrue(Book.CONTACTS in source.observers)
        assertFalse(Book.CALLS in source.observers)
        allowed.clear()
        server.peerGone("mac", Book.CONTACTS)
        assertTrue(source.observers.isEmpty())
    }

    @Test fun aCursorThisPhoneDoesNotKnowAndTooManyDeletionsStartAgain() {
        val cursor = sync(Book.CONTACTS).getString("cursor")
        assertFalse(sync(Book.CONTACTS, cursor).getBoolean("reset"))
        assertTrue(sync(Book.CONTACTS, "1.6.0.10.7.40000").getBoolean("reset"))
        assertTrue(sync(Book.CONTACTS, "garbage").getBoolean("reset"))
        source.deleted = (1L..PhonebookLimits.DELETIONS_MAX + 1L).toList()
        assertTrue(sync(Book.CONTACTS, cursor).getBoolean("reset"))
    }

    @Test fun sixtyRequestsInTenSeconds() {
        repeat(60) { assertFalse(sync(Book.CONTACTS).has("error")) }
        assertEquals("rate_limited", sync(Book.CONTACTS).getString("error"))
        now += 10_000
        assertFalse(sync(Book.CONTACTS).has("error"))
    }
}
