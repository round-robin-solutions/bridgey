package dev.bridgey.android.phonebook

import android.annotation.SuppressLint
import android.content.ContentResolver
import android.content.ContentUris
import android.content.Context
import android.database.Cursor
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.provider.CallLog
import android.provider.ContactsContract
import android.util.Base64
import dev.bridgey.android.dialer.Access
import dev.bridgey.android.dialer.DialerNumber
import dev.bridgey.android.dialer.DialerProvider
import dev.bridgey.android.dialer.RecentType
import dev.bridgey.android.normalizedPhoneNumber
import java.io.ByteArrayOutputStream

/** What [PhonebookServer] reads; [PhonebookProvider] is the real one, tests use a fake. */
interface PhonebookSource {
    fun access(book: Book): Access

    /** When Android created this contacts database; 0 when it does not say. */
    fun contactsBook(): Long

    /** Contacts changed after ([time], [id]), oldest change first, at most [limit]; the second value: there are more. */
    fun changedContacts(time: Long, id: Long, limit: Int): Pair<List<ContactChange>, Boolean>

    /** Contacts deleted (or joined into another) after [time], at most [limit] + 1. */
    fun deletedContacts(time: Long, limit: Int): List<Long>
    fun photos(ids: List<Long>): List<ContactPhoto>

    /** The newest [limit] calls. */
    fun calls(limit: Int): List<KeptCall>

    /** Calls [onChange] on the main thread when the contacts or the call log change; null stops it. */
    fun observe(book: Book, onChange: (() -> Unit)?)
}

/**
 * Reads changes from Android's contacts and call log when a computer that keeps them asks. The contacts provider stamps
 * every change (CONTACT_LAST_UPDATED_TIMESTAMP) and lists deletions for 30 days, so a sync reads only what is new. Only
 * contacts with a number are sent. Nothing read here is kept or logged.
 */
class PhonebookProvider(private val context: Context, private val dialer: DialerProvider = DialerProvider(context)) : PhonebookSource {
    private val resolver: ContentResolver = context.contentResolver
    private val handler by lazy { android.os.Handler(android.os.Looper.getMainLooper()) }
    private val observers = HashMap<Book, android.database.ContentObserver>()

    override fun access(book: Book): Access = if (book == Book.CONTACTS) dialer.contactsAccess else dialer.recentsAccess

    override fun contactsBook(): Long =
        query(ContactsContract.ProviderStatus.CONTENT_URI, arrayOf(ContactsContract.ProviderStatus.DATABASE_CREATION_TIMESTAMP))
            ?.use { if (it.moveToFirst()) it.getLong(0).coerceAtLeast(0L) else 0L } ?: 0L

    private class Row(val time: Long, val id: Long, val name: String, val starred: Boolean, val hasNumber: Boolean, val photoId: Long)

    override fun changedContacts(time: Long, id: Long, limit: Int): Pair<List<ContactChange>, Boolean> {
        val contacts = ContactsContract.Contacts.CONTENT_URI
        val stamp = ContactsContract.Contacts.CONTACT_LAST_UPDATED_TIMESTAMP
        val rows = ArrayList<Row>()
        var full = false
        query(
            contacts,
            arrayOf(
                ContactsContract.Contacts._ID, stamp, ContactsContract.Contacts.DISPLAY_NAME_PRIMARY, ContactsContract.Contacts.STARRED,
                ContactsContract.Contacts.HAS_PHONE_NUMBER, ContactsContract.Contacts.PHOTO_ID,
            ),
            "$stamp > ? OR ($stamp = ? AND ${ContactsContract.Contacts._ID} > ?)", arrayOf(time.toString(), time.toString(), id.toString()),
            "$stamp ASC, ${ContactsContract.Contacts._ID} ASC",
        )?.use { cursor ->
            while (cursor.moveToNext()) {
                if (rows.size >= limit) {
                    full = true
                    break
                }
                rows += Row(cursor.getLong(1), cursor.getLong(0), cursor.getString(2)?.trim().orEmpty(), cursor.getInt(3) == 1, cursor.getInt(4) > 0, cursor.getLong(5))
            }
        }
        val withNumber = rows.filter { it.hasNumber }
        val numbers = numbers(withNumber.map { it.id })
        val photos = photoValues(withNumber.map { it.photoId }.filter { it > 0 })
        return rows.map { row ->
            val own = numbers[row.id].orEmpty()
            val contact = if (own.isEmpty()) null else {
                PhonebookContact(row.id, row.name.ifEmpty { own.first().address }, row.starred, own, photos[row.photoId])
            }
            ContactChange(row.time, row.id, contact)
        } to full
    }

    /** Each contact's numbers; two that differ only in spacing are one. */
    private fun numbers(ids: List<Long>): Map<Long, List<DialerNumber>> {
        val out = HashMap<Long, MutableList<DialerNumber>>()
        val seen = HashSet<Pair<Long, String>>()
        val phone = ContactsContract.CommonDataKinds.Phone.CONTENT_URI
        ids.chunked(IDS_PER_QUERY).forEach { chunk ->
            query(
                phone,
                arrayOf(
                    ContactsContract.CommonDataKinds.Phone.CONTACT_ID, ContactsContract.CommonDataKinds.Phone.NUMBER,
                    ContactsContract.CommonDataKinds.Phone.TYPE, ContactsContract.CommonDataKinds.Phone.LABEL,
                ),
                "${ContactsContract.CommonDataKinds.Phone.CONTACT_ID} IN (${chunk.joinToString(",") { "?" }})", chunk.map(Long::toString).toTypedArray(),
                "${ContactsContract.CommonDataKinds.Phone.IS_SUPER_PRIMARY} DESC, ${ContactsContract.CommonDataKinds.Phone._ID} ASC",
            )?.use { cursor ->
                while (cursor.moveToNext()) {
                    val id = cursor.getLong(0)
                    val number = cursor.getString(1)?.trim().orEmpty()
                    val list = out.getOrPut(id, ::ArrayList)
                    if (number.isEmpty() || list.size >= PhonebookLimits.NUMBERS_MAX || !seen.add(id to (normalizedPhoneNumber(number) ?: number))) continue
                    val label = runCatching {
                        ContactsContract.CommonDataKinds.Phone.getTypeLabel(context.resources, cursor.getInt(2), cursor.getString(3)).toString()
                    }.getOrNull()
                    list += DialerNumber(number, label)
                }
            }
        }
        return out
    }

    /** A value per photo row that changes when Android writes the row again, without reading the picture. */
    private fun photoValues(photoIds: List<Long>): Map<Long, String> {
        val out = HashMap<Long, String>()
        photoIds.distinct().chunked(IDS_PER_QUERY).forEach { chunk ->
            query(
                ContactsContract.Data.CONTENT_URI, arrayOf(ContactsContract.Data._ID, ContactsContract.Data.DATA_VERSION),
                "${ContactsContract.Data._ID} IN (${chunk.joinToString(",") { "?" }})", chunk.map(Long::toString).toTypedArray(),
            )?.use { while (it.moveToNext()) out[it.getLong(0)] = "${it.getLong(0)}.${it.getLong(1)}" }
        }
        return out
    }

    override fun deletedContacts(time: Long, limit: Int): List<Long> {
        val stamp = ContactsContract.DeletedContacts.CONTACT_DELETED_TIMESTAMP
        val ids = ArrayList<Long>()
        query(
            ContactsContract.DeletedContacts.CONTENT_URI, arrayOf(ContactsContract.DeletedContacts.CONTACT_ID),
            "$stamp >= ?", arrayOf(time.toString()), "$stamp ASC",
        )?.use { while (it.moveToNext() && ids.size <= limit) ids += it.getLong(0) }
        return ids
    }

    override fun photos(ids: List<Long>): List<ContactPhoto> {
        val photoIds = HashMap<Long, Long>()
        query(
            ContactsContract.Contacts.CONTENT_URI, arrayOf(ContactsContract.Contacts._ID, ContactsContract.Contacts.PHOTO_ID),
            "${ContactsContract.Contacts._ID} IN (${ids.joinToString(",") { "?" }})", ids.map(Long::toString).toTypedArray(),
        )?.use { while (it.moveToNext()) if (it.getLong(1) > 0) photoIds[it.getLong(0)] = it.getLong(1) }
        val values = photoValues(photoIds.values.toList())
        return ids.mapNotNull { id ->
            val value = photoIds[id]?.let(values::get) ?: return@mapNotNull null
            val bytes = thumbnail(id) ?: return@mapNotNull null
            ContactPhoto(id, value, Base64.encodeToString(bytes, Base64.NO_WRAP))
        }
    }

    /** The contact's small picture as a JPEG of at most 96 by 96 pixels and 3,072 bytes. */
    private fun thumbnail(id: Long): ByteArray? = runCatching {
        val uri = ContentUris.withAppendedId(ContactsContract.Contacts.CONTENT_URI, id)
        val source = ContactsContract.Contacts.openContactPhotoInputStream(resolver, uri, false)?.use(BitmapFactory::decodeStream) ?: return null
        for (side in listOf(PhonebookLimits.PHOTO_MAX_SIDE, 64, 48)) {
            val scale = minOf(1f, side.toFloat() / maxOf(source.width, source.height))
            val small = Bitmap.createScaledBitmap(source, (source.width * scale).toInt().coerceAtLeast(1), (source.height * scale).toInt().coerceAtLeast(1), true)
            for (quality in listOf(80, 60, 40)) {
                val out = ByteArrayOutputStream()
                if (small.compress(Bitmap.CompressFormat.JPEG, quality, out) && out.size() <= PhonebookLimits.PHOTO_MAX_BYTES) return out.toByteArray()
            }
        }
        null
    }.getOrNull()

    @SuppressLint("MissingPermission")
    override fun calls(limit: Int): List<KeptCall> {
        if (access(Book.CALLS) != Access.ON) return emptyList()
        // A phone maker's call log may not know LAST_MODIFIED: then calls are followed by ID alone.
        return readCalls(limit, stamped = true) ?: readCalls(limit, stamped = false).orEmpty()
    }

    private fun readCalls(limit: Int, stamped: Boolean): List<KeptCall>? {
        val labels = dialer.simLabels()
        val projection = listOf(
            CallLog.Calls._ID, CallLog.Calls.NUMBER, CallLog.Calls.CACHED_NAME, CallLog.Calls.TYPE, CallLog.Calls.DATE,
            CallLog.Calls.DURATION, CallLog.Calls.PHONE_ACCOUNT_ID, CallLog.Calls.NUMBER_PRESENTATION,
        ) + if (stamped) listOf(CallLog.Calls.LAST_MODIFIED) else emptyList()
        return query(CallLog.Calls.CONTENT_URI, projection.toTypedArray(), order = "${CallLog.Calls.DATE} DESC")?.use { cursor ->
            val calls = ArrayList<KeptCall>()
            while (cursor.moveToNext() && calls.size < limit) {
                val id = cursor.getLong(0).takeIf { it >= 1 } ?: continue
                val allowed = cursor.getInt(7) == CallLog.Calls.PRESENTATION_ALLOWED
                calls += KeptCall(
                    id = id,
                    address = if (allowed) cursor.getString(1)?.trim().orEmpty() else "",
                    name = cursor.getString(2)?.trim()?.takeIf { allowed && it.isNotEmpty() },
                    type = RecentType.fromCallLog(cursor.getInt(3)),
                    date = cursor.getLong(4),
                    duration = cursor.getLong(5),
                    sim = cursor.getString(6)?.let(labels::get),
                    modified = if (stamped) cursor.getLong(8).coerceAtLeast(0) else 0,
                )
            }
            calls
        }
    }

    @Synchronized override fun observe(book: Book, onChange: (() -> Unit)?) {
        observers.remove(book)?.let { runCatching { resolver.unregisterContentObserver(it) } }
        val changed = onChange ?: return
        val observer = object : android.database.ContentObserver(handler) {
            override fun onChange(selfChange: Boolean) = changed()
        }
        val uri = if (book == Book.CONTACTS) ContactsContract.Contacts.CONTENT_URI else CallLog.Calls.CONTENT_URI
        if (runCatching { resolver.registerContentObserver(uri, true, observer) }.isSuccess) observers[book] = observer
    }

    private fun query(uri: Uri, projection: Array<String>, selection: String? = null, args: Array<String>? = null, order: String? = null): Cursor? =
        runCatching { resolver.query(uri, projection, selection, args, order) }.getOrNull()

    private companion object {
        /** SQLite takes at most 999 arguments. */
        const val IDS_PER_QUERY = 200
    }
}
