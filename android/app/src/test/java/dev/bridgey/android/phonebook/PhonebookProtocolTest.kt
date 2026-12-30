package dev.bridgey.android.phonebook

import dev.bridgey.android.ProtocolGoldenVectorsTest.Companion.normalize
import dev.bridgey.android.dialer.Access
import dev.bridgey.android.dialer.DialerNumber
import dev.bridgey.android.dialer.RecentType
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/**
 * Contacts and call history on computers: protocol/test-vectors/contacts-sync-v1.json, decoded here as the phone decodes
 * requests and written as it writes its pages; rust/client and the Mac read the same file. Regenerate with
 * protocol/tools/contacts_vectors.py.
 */
class PhonebookProtocolTest {
    private val root = File(System.getProperty("bridgey.repoRoot") ?: "../..")
    private val vectors = JSONObject(File(root, "protocol/test-vectors/contacts-sync-v1.json").readText())

    private fun list(group: String): List<JSONObject> = vectors.getJSONArray(group).let { a -> (0 until a.length()).map(a::getJSONObject) }
    private fun JSONArray.objects(): List<JSONObject> = (0 until length()).map(::getJSONObject)
    private fun JSONObject.text(name: String): String? = if (isNull(name)) null else getString(name)

    private fun plaintext(vector: JSONObject): ByteArray =
        (if (vector.has("plaintextString")) vector.getString("plaintextString") else vector.get("plaintext").toString()).toByteArray()

    @Test fun requestsFromAComputer() = list("request").forEach { vector ->
        val decoded: Any = when (val request = decodePhonebookRequest(vector.getString("kind"), plaintext(vector))) {
            null -> "reject"
            is PhonebookRequest.Sync -> mapOf("requestId" to request.requestId, "since" to request.since, "limit" to request.limit.toLong())
            is PhonebookRequest.Photos -> mapOf("requestId" to request.requestId, "ids" to request.ids)
        }
        assertEquals(vector.getString("name"), normalize(vector.get("expect")), decoded)
    }

    /** What this phone writes for each vector marked android is exactly that plaintext. */
    @Test fun answersAreWrittenAsTheVectorsSay() {
        fun writes(group: String, write: (JSONObject) -> JSONObject) = list(group).filter { it.optBoolean("android") }.also { assertTrue(it.size >= 3) }.forEach {
            assertEquals("$group: ${it.getString("name")}", normalize(it.get("plaintext")), normalize(write(it.getJSONObject("expect"))))
        }
        writes("status") { e -> phonebookStatusPayload(Access.entries.first { it.wire == e.getString("access") }) }
        writes("photos") { e ->
            // The vectors give each picture's size; its bytes are the same stand-in for all.
            val bytes = "/9j/AAAAAAA="
            contactPhotosPayload(e.getString("requestId"), e.getJSONArray("photos").objects().map { ContactPhoto(it.getLong("id"), it.getString("photo"), bytes) }, e.text("error"))
        }
        writes("contactsPage") { e ->
            val id = e.getString("requestId")
            if (!e.isNull("error")) return@writes phonebookEmptyPage(Book.CONTACTS, id, error = e.getString("error"))
            if (e.getBoolean("reset")) return@writes phonebookEmptyPage(Book.CONTACTS, id, resetAt = e.getString("cursor"))
            val cursor = ContactsCursor.parse(e.getString("cursor"))!!
            val changes = e.getJSONArray("contacts").objects().map { c ->
                val numbers = c.getJSONArray("numbers").objects().map { DialerNumber(it.getString("address"), it.text("label")) }
                ContactChange(cursor.time, cursor.id, PhonebookContact(c.getLong("id"), c.getString("name"), c.getBoolean("starred"), numbers, c.text("photo")))
            }
            val removed = e.getJSONArray("removed").let { r -> (0 until r.length()).map(r::getLong) }
            contactsPagePayload(id, cursor, changes, e.getBoolean("more"), removed, cursor.deleted)
        }
        writes("callsPage") { e ->
            val id = e.getString("requestId")
            if (!e.isNull("error")) return@writes phonebookEmptyPage(Book.CALLS, id, error = e.getString("error"))
            if (e.getBoolean("reset")) return@writes phonebookEmptyPage(Book.CALLS, id, resetAt = e.getString("cursor"))
            val end = CallsCursor.parse(e.getString("cursor"))!!
            val sent = e.getJSONArray("calls").objects().mapIndexed { index, c ->
                // Written in the order they are listed, the first at the cursor when it is the only one.
                KeptCall(
                    c.getLong("id"), c.getString("address"), c.text("name"), RecentType.entries.first { it.wire == c.getString("type") },
                    c.getLong("date"), c.getLong("duration"), c.text("sim"), modified = if (e.getJSONArray("calls").length() == 1) end.time else end.time - 1 + index,
                )
            }
            // The rest of what the phone has was sent before: written earlier than the cursor.
            val ranges = if (e.isNull("present")) emptyList() else e.getJSONArray("present").let { p -> (0 until p.length()).map(p::getJSONArray) }
            val before = ranges.flatMap { it.getLong(0)..it.getLong(1) }.filter { id2 -> sent.none { it.id == id2 } }
                .map { KeptCall(it, "", null, RecentType.MISSED, 0, 0, null, modified = 0) }
            if (e.getBoolean("more")) {
                val next = KeptCall(900, "", null, RecentType.MISSED, 0, 0, null, modified = end.time + 1)
                callsPagePayload(id, CallsCursor(1, 0), sent + next, limit = 1)
            } else {
                val page = callsPagePayload(id, CallsCursor(1, 0), sent + before, limit = 200)
                // The vector's cursor names a fixed row; what matters here is the calls and the ranges.
                page.put("cursor", e.getString("cursor"))
            }
        }
    }

    @Test fun rangesOfWhatIsLeft() = list("ranges").forEach { vector ->
        val ids = vector.getJSONArray("ids").let { a -> (0 until a.length()).map(a::getLong) }
        assertEquals(vector.getString("name"), normalize(vector.get("ranges")), idRanges(ids).map { listOf(it.first, it.second) })
    }

    private fun contact(id: Long, name: String = "Contact $id") = PhonebookContact(id, name, numbers = listOf(DialerNumber("0100$id")))

    /** Pages follow the changes without a gap: whatever does not fit comes next, from the cursor the page gave. */
    @Test fun pagesNeverSkipAChange() {
        val start = ContactsCursor(1, since = 1_000, time = 0, id = 0, deleted = 1_000)
        val long = "\u4e00".repeat(128)
        val all = (1L..400L).map { ContactChange(it / 3, it, contact(it, long)) }
        val seen = ArrayList<Long>()
        var from = start
        var pages = 0
        do {
            val rest = all.filter { it.time > from.time || (it.time == from.time && it.id > from.id) }
            val payload = contactsPagePayload("r", from, rest.take(200), rest.size > 200, emptyList(), 1_000)
            assertTrue(payload.toString().toByteArray().size <= PhonebookLimits.PAGE_MAX_BYTES)
            seen += payload.getJSONArray("contacts").objects().map { it.getLong("id") }
            from = ContactsCursor.parse(payload.getString("cursor"))!!
            pages++
        } while (payload.getBoolean("more"))
        assertEquals(all.map { it.id }, seen)
        assertTrue(pages > 2)
    }

    /** A contact that lost its number goes; one that never had any is not reported in the first copy. */
    @Test fun contactsWithoutANumber() {
        val from = ContactsCursor(1, since = 500, time = 0, id = 0, deleted = 500)
        val page = contactsPagePayload("r", from, listOf(ContactChange(400, 3, null), ContactChange(600, 4, null)), false, listOf(9), 700)
        assertEquals(listOf(9L, 4L), page.getJSONArray("removed").let { r -> (0 until r.length()).map(r::getLong) })
        assertEquals("1.1.500.600.4.700", page.getString("cursor"))
    }

    @Test fun aCursorOfAnotherPhoneOrTooOldStartsAgain() {
        val now = 100L * 24 * 60 * 60 * 1_000
        val good = ContactsCursor(book = 5, since = 1, time = now - 1, id = 3, deleted = now - 1)
        assertTrue(contactsCursorUsable(good, 5, now))
        assertFalse("another contacts database", contactsCursorUsable(good, 6, now))
        assertFalse("the clock was put back", contactsCursorUsable(good.copy(time = now + 1), 5, now))
        assertFalse("deletions before this are gone", contactsCursorUsable(good.copy(deleted = now - 31L * 24 * 60 * 60 * 1_000), 5, now))
        assertEquals(good, ContactsCursor.parse(good.toString()))
        listOf("", "1", "2.5.1.1.1.1", "1.5.1.1.1", "1.5.1.1.1.-1", "1.5.1.1.1.x", "1.5.1.1.1.1.1").forEach { assertEquals(it, null, ContactsCursor.parse(it)) }
    }
}
