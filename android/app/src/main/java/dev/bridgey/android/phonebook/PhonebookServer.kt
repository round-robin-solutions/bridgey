package dev.bridgey.android.phonebook

import android.os.Handler
import android.os.Looper
import dev.bridgey.android.dialer.Access
import dev.bridgey.android.sms.ChangeThrottle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap

/**
 * The phone's side of contacts and call history kept on a computer: tells each allowed computer whether they may be read
 * and when they change, and answers its pages. Every request is checked against this phone's switch and that computer's
 * permission again. Nothing is kept here and nothing on the phone is changed; names and numbers are never logged.
 */
class PhonebookServer(
    private val source: PhonebookSource,
    private val scope: CoroutineScope,
    /** That switch is on and this computer is allowed. */
    private val localEnabled: (deviceId: String, book: Book) -> Boolean,
    /** Connected computers where it is on at both ends. */
    private val peers: (book: Book) -> List<String>,
    private val send: (deviceId: String, book: Book, kind: String, payload: JSONObject) -> Boolean,
    clock: () -> Long = { android.os.SystemClock.elapsedRealtime() },
    private val wallClock: () -> Long = System::currentTimeMillis,
    /** Runs a piece of work after a delay on the main thread; the same [Book] again replaces what waits. */
    private val later: Later = MainLater(),
) {
    interface Later {
        fun post(book: Book, delayMillis: Long, work: () -> Unit)
        fun cancel(book: Book)
    }

    private class MainLater : Later {
        private val handler by lazy { Handler(Looper.getMainLooper()) }
        private val waiting = ConcurrentHashMap<Book, Runnable>()
        override fun post(book: Book, delayMillis: Long, work: () -> Unit) {
            cancel(book)
            val runnable = Runnable(work)
            waiting[book] = runnable
            handler.postDelayed(runnable, delayMillis)
        }
        override fun cancel(book: Book) {
            waiting.remove(book)?.let(handler::removeCallbacks)
        }
    }

    private val monotonic = clock
    private val limiter = PhonebookLimiter(clock)
    private val throttles = Book.entries.associateWith { ChangeThrottle(PhonebookLimits.CHANGED_DEBOUNCE_MILLIS, PhonebookLimits.CHANGED_SPACING_MILLIS) }
    private val lastStatus = ConcurrentHashMap<Pair<String, Book>, Access>()
    private val observing = HashSet<Book>()
    /** One request of a computer at a time, so its photos and pages keep their order. */
    private val locks = ConcurrentHashMap<String, Mutex>()

    /** A computer's latest map shows the key and this phone allows it: it hears whether they may be read. */
    fun peerReady(deviceId: String, book: Book) {
        lastStatus.remove(deviceId to book)
        scope.launch { sendStatus(deviceId, book) }
        updateObserver(book)
    }

    fun peerGone(deviceId: String, book: Book) {
        lastStatus.remove(deviceId to book)
        updateObserver(book)
    }

    fun forget(deviceId: String) {
        Book.entries.forEach { peerGone(deviceId, it) }
        limiter.forget(deviceId)
        locks.remove(deviceId)
    }

    /** Permissions or switches may have changed. */
    fun refresh() {
        Book.entries.forEach { book ->
            scope.launch { peers(book).forEach { sendStatus(it, book) } }
            updateObserver(book)
        }
    }

    private fun sendStatus(deviceId: String, book: Book) {
        val access = source.access(book)
        if (lastStatus[deviceId to book] == access) return
        if (send(deviceId, book, book.statusKind, phonebookStatusPayload(access))) lastStatus[deviceId to book] = access
    }

    /** The provider is watched only while some computer keeps a copy and it may be read. */
    @Synchronized private fun updateObserver(book: Book) {
        val wanted = source.access(book) == Access.ON && peers(book).isNotEmpty()
        if (wanted == (book in observing)) return
        if (wanted) {
            observing += book
            source.observe(book) { changed(book) }
        } else {
            observing -= book
            source.observe(book, null)
            later.cancel(book)
        }
    }

    private fun changed(book: Book) {
        val throttle = throttles.getValue(book)
        later.post(book, throttle.delayFor(monotonic())) {
            throttle.sent(monotonic())
            scope.launch { peers(book).forEach { send(it, book, book.changedKind, phonebookChangedPayload()) } }
        }
    }

    /** One decrypted contacts.* or calllog.* plaintext from [deviceId]; malformed ones are dropped. */
    fun receive(deviceId: String, kind: String, plaintext: ByteArray) {
        val request = decodePhonebookRequest(kind, plaintext) ?: return
        scope.launch { locks.getOrPut(deviceId, ::Mutex).withLock { handle(deviceId, request) } }
    }

    internal fun handle(deviceId: String, request: PhonebookRequest) {
        val book = (request as? PhonebookRequest.Sync)?.book ?: Book.CONTACTS
        val access = source.access(book)
        val error = when {
            !localEnabled(deviceId, book) -> "disabled"
            access == Access.UNAVAILABLE -> "unavailable"
            access != Access.ON -> "permission"
            !limiter.allow(deviceId, book) -> "rate_limited"
            else -> null
        }
        when (request) {
            is PhonebookRequest.Photos -> {
                val photos = if (error == null) source.photos(request.ids) else emptyList()
                send(deviceId, book, PhonebookKinds.CONTACTS_PHOTOS_RESULT, contactPhotosPayload(request.requestId, photos, error))
            }
            is PhonebookRequest.Sync -> {
                val kind = if (book == Book.CONTACTS) PhonebookKinds.CONTACTS_PAGE else PhonebookKinds.CALLS_PAGE
                val page = when {
                    error != null -> phonebookEmptyPage(book, request.requestId, error)
                    book == Book.CONTACTS -> contacts(request)
                    else -> calls(request)
                }
                send(deviceId, book, kind, page)
            }
        }
    }

    private fun contacts(request: PhonebookRequest.Sync): JSONObject {
        // Read before the rows, so a change made meanwhile is seen by the next sync.
        val now = wallClock()
        val book = source.contactsBook()
        // Android lists what was deleted by time only, so the last second is read again next time; a repeat does nothing.
        val until = now - DELETED_OVERLAP_MILLIS
        val fresh = ContactsCursor(book, since = now, time = 0, id = 0, deleted = until)
        val from = if (request.since == null) fresh else {
            ContactsCursor.parse(request.since)?.takeIf { contactsCursorUsable(it, book, now) }
                ?: return phonebookEmptyPage(Book.CONTACTS, request.requestId, resetAt = fresh.toString())
        }
        val deleted = if (request.since == null) emptyList() else source.deletedContacts(from.deleted, PhonebookLimits.DELETIONS_MAX)
        if (deleted.size > PhonebookLimits.DELETIONS_MAX) return phonebookEmptyPage(Book.CONTACTS, request.requestId, resetAt = fresh.toString())
        val (changes, full) = source.changedContacts(from.time, from.id, request.limit)
        return contactsPagePayload(request.requestId, from, changes, full, deleted, until)
    }

    private fun calls(request: PhonebookRequest.Sync): JSONObject {
        val from = request.since?.let { text ->
            // A cursor from the future: the phone's clock was put back, so newer calls would look old.
            CallsCursor.parse(text)?.takeIf { it.time <= wallClock() }
                ?: return phonebookEmptyPage(Book.CALLS, request.requestId, resetAt = CallsCursor(0, 0).toString())
        }
        return callsPagePayload(request.requestId, from, source.calls(PhonebookLimits.CALLS_MAX), request.limit)
    }

    private companion object {
        const val DELETED_OVERLAP_MILLIS = 1_000L
    }
}
