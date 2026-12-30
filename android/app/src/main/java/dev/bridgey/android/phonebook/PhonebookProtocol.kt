package dev.bridgey.android.phonebook

import dev.bridgey.android.dialer.Access
import dev.bridgey.android.dialer.DialerNumber
import dev.bridgey.android.dialer.RecentType
import dev.bridgey.android.jsonInteger
import dev.bridgey.android.sms.fitEntries
import dev.bridgey.android.sms.pageRoom
import dev.bridgey.android.sms.smsRequestId
import dev.bridgey.android.strictJsonObject
import org.json.JSONArray
import org.json.JSONObject

/*
 * Contacts and call history kept on a computer (drafts contacts_sync_draft1 and call_history_sync_draft1,
 * docs/protocol.md "Draft: contacts and call history on a computer"): the phone's side of the wire. Pure Kotlin and
 * org.json only, tested in plain JUnit against protocol/test-vectors/contacts-sync-v1.json. One way: nothing here
 * writes to the phone's contacts or call log. Names and numbers are never logged.
 */

const val CONTACTS_SYNC_FEATURE_KEY = "contacts_sync_draft1"
const val CALL_HISTORY_SYNC_FEATURE_KEY = "call_history_sync_draft1"

/** The contacts.* and calllog.* kinds (the contract tests read this list). */
object PhonebookKinds {
    const val CONTACTS_STATUS = "contacts.status"
    const val CONTACTS_CHANGED = "contacts.changed"
    const val CONTACTS_SYNC = "contacts.sync"
    const val CONTACTS_PAGE = "contacts.page"
    const val CONTACTS_PHOTOS = "contacts.photos"
    const val CONTACTS_PHOTOS_RESULT = "contacts.photos_result"
    const val CALLS_STATUS = "calllog.status"
    const val CALLS_CHANGED = "calllog.changed"
    const val CALLS_SYNC = "calllog.sync"
    const val CALLS_PAGE = "calllog.page"

    /** What a computer may send to the phone. */
    val fromComputer = setOf(CONTACTS_SYNC, CONTACTS_PHOTOS, CALLS_SYNC)
}

object PhonebookLimits {
    const val REQUEST_MAX_BYTES = 1_024
    const val PAGE_MAX_BYTES = 40_960
    const val PAGE_MAX = 200
    const val REMOVED_MAX = 2_000
    const val CURSOR_MAX = 128
    const val NUMBERS_MAX = 8
    const val NAME_MAX = 128
    const val ADDRESS_MAX = 64
    const val LABEL_MAX = 32
    const val PHOTO_VALUE_MAX = 32
    const val SIM_LABEL_MAX = 64
    const val PHOTOS_PER_REQUEST = 8
    const val PHOTO_MAX_BYTES = 3_072
    const val PHOTO_MAX_SIDE = 96
    /** The newest calls a computer may keep. */
    const val CALLS_MAX = 1_000
    /** Deletions sent in one go; more than this and the computer starts again. */
    const val DELETIONS_MAX = 500
    const val CHANGED_DEBOUNCE_MILLIS = 1_000L
    const val CHANGED_SPACING_MILLIS = 5_000L
}

/** The two copies, each with its own switch, key and permission. */
enum class Book(val statusKind: String, val changedKind: String) {
    CONTACTS(PhonebookKinds.CONTACTS_STATUS, PhonebookKinds.CONTACTS_CHANGED),
    CALLS(PhonebookKinds.CALLS_STATUS, PhonebookKinds.CALLS_CHANGED),
}

// MARK: Requests

/** A request from a computer, decoded. */
sealed interface PhonebookRequest {
    val requestId: String

    data class Sync(override val requestId: String, val book: Book, val since: String?, val limit: Int) : PhonebookRequest
    data class Photos(override val requestId: String, val ids: List<Long>) : PhonebookRequest
}

/** contacts.sync, calllog.sync or contacts.photos, or null when malformed (the request vectors). */
fun decodePhonebookRequest(kind: String, plaintext: ByteArray): PhonebookRequest? {
    if (plaintext.size > PhonebookLimits.REQUEST_MAX_BYTES) return null
    val payload = strictJsonObject(plaintext) ?: return null
    if (jsonInteger(payload.opt("version")) != 1L) return null
    val requestId = smsRequestId(payload.opt("requestId")) ?: return null
    return when (kind) {
        PhonebookKinds.CONTACTS_SYNC, PhonebookKinds.CALLS_SYNC -> {
            val limit = jsonInteger(payload.opt("limit"))?.takeIf { it in 1..PhonebookLimits.PAGE_MAX.toLong() } ?: return null
            val since = if (!payload.has("since") || payload.isNull("since")) null else {
                (payload.opt("since") as? String)
                    ?.takeIf { it.length in 1..PhonebookLimits.CURSOR_MAX && it.all { c -> c in '\u0021'..'\u007e' } } ?: return null
            }
            PhonebookRequest.Sync(requestId, if (kind == PhonebookKinds.CALLS_SYNC) Book.CALLS else Book.CONTACTS, since, limit.toInt())
        }
        PhonebookKinds.CONTACTS_PHOTOS -> {
            val list = payload.opt("ids") as? JSONArray ?: return null
            if (list.length() !in 1..PhonebookLimits.PHOTOS_PER_REQUEST) return null
            val ids = (0 until list.length()).map { jsonInteger(list.opt(it))?.takeIf { id -> id >= 1 } ?: return null }
            if (ids.toSet().size != ids.size) return null
            PhonebookRequest.Photos(requestId, ids)
        }
        else -> null
    }
}

// MARK: Cursors

/**
 * Where a computer's contacts stand. [book] is when Android created this contacts database, so a phone that was
 * restored or had its contacts storage cleared is noticed. [since] is when this copy began: a contact without a number
 * that is older was never sent, so it is not reported as gone. [time] and [id] are the last change sent, and [deleted]
 * the time of the last deletion.
 */
data class ContactsCursor(val book: Long, val since: Long, val time: Long, val id: Long, val deleted: Long) {
    override fun toString(): String = "1.$book.$since.$time.$id.$deleted"

    companion object {
        fun parse(text: String): ContactsCursor? {
            val parts = cursorNumbers(text, 5) ?: return null
            return ContactsCursor(parts[0], parts[1], parts[2], parts[3], parts[4])
        }
    }
}

/** Where a computer's call history stands: the last change sent, by time and then ID. */
data class CallsCursor(val time: Long, val id: Long) {
    override fun toString(): String = "1.$time.$id"

    companion object {
        fun parse(text: String): CallsCursor? = cursorNumbers(text, 2)?.let { CallsCursor(it[0], it[1]) }
    }
}

/** "1." and then [count] whole numbers with dots between them; null for a cursor another version wrote. */
private fun cursorNumbers(text: String, count: Int): List<Long>? {
    val parts = text.split('.')
    if (parts.size != count + 1 || parts[0] != "1") return null
    return parts.drop(1).map { part -> part.takeIf { it.isNotEmpty() && it.all { c -> c in '0'..'9' } }?.toLongOrNull() ?: return null }
}

/** Android keeps deleted contacts for 30 days; an older cursor could miss one. */
internal const val DELETIONS_KEPT_MILLIS = 29L * 24 * 60 * 60 * 1_000

/** Whether a computer's contacts cursor still means something on this phone now. */
fun contactsCursorUsable(cursor: ContactsCursor, book: Long, now: Long): Boolean =
    cursor.book == book && cursor.time <= now && cursor.deleted in (now - DELETIONS_KEPT_MILLIS)..now

// MARK: Pages

data class PhonebookContact(
    val id: Long,
    val name: String,
    val starred: Boolean = false,
    val numbers: List<DialerNumber> = emptyList(),
    /** Changes when the photo does; null without one. */
    val photo: String? = null,
) {
    fun toJson(): JSONObject = JSONObject().apply {
        put("id", id)
        put("name", name.take(PhonebookLimits.NAME_MAX))
        if (starred) put("starred", true)
        put("numbers", JSONArray(numbers.take(PhonebookLimits.NUMBERS_MAX).map { number ->
            JSONObject().put("address", number.address.take(PhonebookLimits.ADDRESS_MAX)).apply {
                number.label?.takeIf { it.isNotEmpty() }?.let { put("label", it.take(PhonebookLimits.LABEL_MAX)) }
            }
        }))
        photo?.let { put("photo", it.take(PhonebookLimits.PHOTO_VALUE_MAX)) }
    }
}

/** A changed contact: [contact] is null when it has no number (any more). */
data class ContactChange(val time: Long, val id: Long, val contact: PhonebookContact?)

data class KeptCall(
    val id: Long,
    val address: String,
    val name: String? = null,
    val type: RecentType,
    val date: Long,
    val duration: Long,
    val sim: String? = null,
    /** When Android last wrote the row; never sent. */
    val modified: Long = 0,
) {
    fun toJson(): JSONObject = JSONObject().apply {
        put("id", id)
        put("address", address.take(PhonebookLimits.ADDRESS_MAX))
        name?.takeIf { it.isNotEmpty() }?.let { put("name", it.take(PhonebookLimits.NAME_MAX)) }
        put("type", type.wire)
        put("date", date.coerceAtLeast(0))
        put("duration", duration.coerceAtLeast(0))
        sim?.takeIf { it.isNotEmpty() }?.let { put("sim", it.take(PhonebookLimits.SIM_LABEL_MAX)) }
    }
}

fun phonebookStatusPayload(access: Access): JSONObject = JSONObject().put("version", 1).put("access", access.wire)

fun phonebookChangedPayload(): JSONObject = JSONObject().put("version", 1)

private fun base(requestId: String): JSONObject = JSONObject().put("version", 1).put("requestId", requestId)

/** An empty page: why there is nothing ([error]), or that the computer starts again from [resetAt]. */
fun phonebookEmptyPage(book: Book, requestId: String, error: String? = null, resetAt: String? = null): JSONObject = base(requestId).apply {
    if (book == Book.CONTACTS) put("contacts", JSONArray()).put("removed", JSONArray()) else put("calls", JSONArray())
    resetAt?.let { put("cursor", it) }
    put("more", false)
    put("reset", resetAt != null)
    error?.let { put("error", it) }
}

/**
 * contacts.page: as many of [changes] (oldest first, all after [from]) as fit, and the deletions. [full]: the provider
 * has more changes than these. [deleted] are the contacts deleted since the cursor, up to [deletedUntil]; they go with
 * the first page, so later pages of one sync carry none.
 */
fun contactsPagePayload(
    requestId: String, from: ContactsCursor, changes: List<ContactChange>, full: Boolean, deleted: List<Long>, deletedUntil: Long,
): JSONObject {
    fun page(contacts: List<JSONObject>, removed: List<Long>, cursor: ContactsCursor, more: Boolean) = base(requestId)
        .put("contacts", JSONArray(contacts)).put("removed", JSONArray(removed)).put("cursor", cursor.toString()).put("more", more).put("reset", false)

    // Room for the whole list of what may go, so the contacts that fit never depend on it.
    val gone = changes.filter { it.contact == null && it.time > from.since }.map { it.id }
    val longest = ContactsCursor(from.book, from.since, Long.MAX_VALUE, Long.MAX_VALUE, Long.MAX_VALUE)
    val room = pageRoom(page(emptyList(), deleted + gone, longest, true), PhonebookLimits.PAGE_MAX_BYTES)
    val present = changes.mapNotNull { it.contact?.toJson() }
    val (kept, cut) = fitEntries(present, room)
    // The page ends with the last contact that fits; contacts without a number after it wait for the next page.
    val included = if (!cut) changes else {
        var left = kept.size
        changes.takeWhile { it.contact == null || left-- > 0 }
    }
    val last = included.lastOrNull()
    val cursor = from.copy(time = last?.time ?: from.time, id = last?.id ?: from.id, deleted = maxOf(from.deleted, deletedUntil))
    val removed = deleted + included.filter { it.contact == null && it.time > from.since }.map { it.id }
    return page(kept, removed.distinct(), cursor, full || cut)
}

/** The IDs as ascending [first, last] ranges (the ranges vectors). */
fun idRanges(ids: Collection<Long>): List<Pair<Long, Long>> {
    val out = ArrayList<Pair<Long, Long>>()
    for (id in ids.toSortedSet()) {
        val last = out.lastOrNull()
        if (last != null && last.second + 1 == id) out[out.lastIndex] = last.first to id else out += id to id
    }
    return out
}

/** calllog.page: the calls of [newest] (the phone's newest 1,000) written after [from], and on the last page what is left. */
fun callsPagePayload(requestId: String, from: CallsCursor?, newest: List<KeptCall>, limit: Int): JSONObject {
    val changed = newest.filter { from == null || it.modified > from.time || (it.modified == from.time && it.id > from.id) }
        .sortedWith(compareBy(KeptCall::modified, KeptCall::id))
    fun page(calls: List<JSONObject>, present: JSONArray?, cursor: CallsCursor, more: Boolean) = base(requestId)
        .put("calls", JSONArray(calls)).apply { present?.let { put("present", it) } }.put("cursor", cursor.toString()).put("more", more).put("reset", false)

    val present = JSONArray(idRanges(newest.map { it.id }).map { (first, last) -> JSONArray(listOf(first, last)) })
    val longest = CallsCursor(Long.MAX_VALUE, Long.MAX_VALUE)
    val entries = changed.take(limit).map(KeptCall::toJson)
    // With what is left when everything fits; without it, and with more to come, when it does not.
    val (all, cut) = fitEntries(entries, pageRoom(page(emptyList(), present, longest, true), PhonebookLimits.PAGE_MAX_BYTES))
    if (!cut && changed.size <= limit) {
        val last = changed.lastOrNull()
        return page(all, present, CallsCursor(last?.modified ?: from?.time ?: 0, last?.id ?: from?.id ?: 0), false)
    }
    val (some, _) = fitEntries(entries, pageRoom(page(emptyList(), null, longest, true), PhonebookLimits.PAGE_MAX_BYTES))
    val last = changed[some.size - 1]
    return page(some, null, CallsCursor(last.modified, last.id), true)
}

/** A contact's photo as the computer keeps it. */
class ContactPhoto(val id: Long, val value: String, val base64: String)

fun contactPhotosPayload(requestId: String, photos: List<ContactPhoto>, error: String? = null): JSONObject = base(requestId)
    .put("photos", JSONArray(photos.map { JSONObject().put("id", it.id).put("photo", it.value).put("data", it.base64) }))
    .apply { error?.let { put("error", it) } }

// MARK: Rate limits

/** Per computer: 60 contact requests (pages and photos) and 60 call history pages in 10 seconds, on the monotonic clock. */
class PhonebookLimiter(private val clock: () -> Long) {
    private val windows = HashMap<Pair<String, Book>, ArrayDeque<Long>>()

    @Synchronized fun allow(deviceId: String, book: Book): Boolean {
        val now = clock()
        val window = windows.getOrPut(deviceId to book, ::ArrayDeque)
        while (window.isNotEmpty() && now - window.first() >= WINDOW_MILLIS) window.removeFirst()
        if (window.size >= PER_WINDOW) return false
        window.addLast(now)
        return true
    }

    @Synchronized fun forget(deviceId: String) {
        windows.keys.removeAll { it.first == deviceId }
    }

    companion object {
        const val WINDOW_MILLIS = 10_000L
        const val PER_WINDOW = 60
    }
}
