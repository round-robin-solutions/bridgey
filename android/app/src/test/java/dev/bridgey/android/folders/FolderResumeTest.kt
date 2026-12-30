package dev.bridgey.android.folders

import dev.bridgey.android.FileResume
import dev.bridgey.android.LateCancel
import dev.bridgey.android.LateCancels
import dev.bridgey.android.ResumeRecord
import dev.bridgey.android.ResumeStore
import java.io.ByteArrayInputStream
import java.io.File
import java.util.Base64
import java.util.UUID
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** A folder goes on inside its cut-off file (docs/protocol.md "Resuming inside folders"), and only there. */
class FolderResumeTest {
    @get:Rule val temp = TemporaryFolder()

    private val mib = FileResume.BLOCK.toInt()
    private fun bytes(size: Int, seed: Int = 0) = ByteArray(size) { ((it * 31 % 251) xor seed).toByte() }
    private val film = bytes(3 * mib + 500)
    private val trip = TestFolder("Trip", mapOf("a.txt" to "alpha".toByteArray(), "b.mp4" to film, "c.txt" to "last".toByteArray()))
    private val toPictures = FolderDestination(Phone.PICTURES, "")
    private val id = UUID.randomUUID().toString()
    private val part = "Trip/.b.mp4.bridgey-part"

    private fun vectors(): JSONObject {
        val root = generateSequence(File("").absoluteFile, File::getParentFile).first { File(it, "protocol/test-vectors").isDirectory }
        return JSONObject(File(root, "protocol/test-vectors/files-resume-v1.json").readText())
    }

    private fun link() = RecordingLink().apply { resumes = true }

    /** The offer of [folder] with every page; [marked] as a sender with the key marks it. */
    private fun deliver(phone: Phone, folder: TestFolder, link: RecordingLink, resume: Boolean, marked: Boolean = resume, peer: String = "mac-1"): FolderReceiveSession {
        phone.finished = null
        val env = FolderEnvironment(phone.places, { phone.settings }, phone.journals, InlineFolderWorker(), phone.scheduler, phone.clock::read)
        val offer = folder.offer(id, toPictures, resume).copy(resumable = marked)
        val session = FolderReceiveSession(offer, peer, "MacBook Pro", env, link, phone.listener)
        session.start()
        folder.pages(id).forEach { session.manifestPage(it, it.toJson().toString().length) }
        return session
    }

    /** a.txt arrived, and b.mp4 up to a little over 2 MiB. */
    private fun cutOff(phone: Phone) {
        val session = deliver(phone, trip, link(), resume = false)
        session.sendFile(trip, "a.txt")
        session.sendFile(trip, "b.mp4", complete = false, chunks = 2 * mib / (24 * 1024) + 2)
        session.interrupt()
        assertEquals(FolderEnd.INTERRUPTED, phone.finished!!.end)
        assertNotNull("the cut-off file is kept", phone.pictures.find(part))
        assertEquals(2L * mib, phone.journals.read(id)!!.kept.values.single().length)
    }

    private fun FolderReceiveSession.offerAt(path: String, offset: Long?, folder: TestFolder = trip): String {
        val transfer = UUID.randomUUID().toString()
        claim(transfer)
        val content = folder.contents.getValue(path)
        fileOffer(transfer, FolderFileFields(id, folder.index(path), path, offset), path, content.size.toLong(), sha(content))
        return transfer
    }

    @Test
    fun theFolderGoesOnInsideTheCutOffFile() {
        val phone = Phone(temp.newFolder())
        cutOff(phone)
        val again = link()
        val session = deliver(phone, trip, again, resume = true)
        assertEquals("files.resume.wait", again.sent.first().kind)
        val accept = again.last(FolderKinds.ACCEPT)!!
        val partial = accept.getJSONObject("partial")
        assertEquals(trip.index("b.mp4"), partial.getInt("entry"))
        assertEquals(2L * mib, partial.getLong("offset"))
        assertEquals(sha(film.copyOf(2 * mib)), partial.getString("prefixSha256"))
        assertEquals("a.txt and 2 MiB are not sent again", 5L + 2 * mib, phone.snapshots.last().alreadyThere)

        val transfer = session.offerAt("b.mp4", 2L * mib)
        film.copyOfRange(2 * mib, film.size).toList().chunked(24 * 1024).forEachIndexed { i, chunk -> session.chunk(transfer, i.toLong(), chunk.toByteArray()) }
        session.fileComplete(transfer, sha(film))
        session.sendFile(trip, "c.txt")
        session.completeFolder(2)
        assertEquals("complete", again.last(FolderKinds.RESULT)!!.getString("status"))
        assertArrayEquals(film, phone.pictures.find("Trip/b.mp4")!!.content)
        assertEquals(listOf("Trip/", "Trip/a.txt", "Trip/b.mp4", "Trip/c.txt"), phone.pictures.tree())
        assertNull(phone.journals.read(id))
    }

    @Test
    fun aFileThatChangedAtItsSourceComesWholeAndWhatArrivedStays() {
        val phone = Phone(temp.newFolder())
        cutOff(phone)
        val newer = bytes(2 * mib + 9, seed = 7)
        val changed = TestFolder("Trip", trip.contents + ("b.mp4" to newer) + ("a.txt" to "other".toByteArray()))
        val again = link()
        val session = deliver(phone, changed, again, resume = true)
        val accept = again.last(FolderKinds.ACCEPT)!!
        assertFalse("nothing of the old file is offered", accept.has("partial"))
        assertNull("and it goes", phone.pictures.find(part))
        assertEquals(setOf(changed.index("a.txt")), CompletedBitmap.decode(accept.getString("completedBitmap"), 3))
        session.sendFile(changed, "b.mp4")
        session.sendFile(changed, "c.txt")
        session.completeFolder(2)
        assertArrayEquals(newer, phone.pictures.find("Trip/b.mp4")!!.content)
        assertArrayEquals("alpha".toByteArray(), phone.pictures.find("Trip/a.txt")!!.content)
        assertNull(phone.pictures.find("Trip/a (1).txt"))
    }

    @Test
    fun resumeDataFromAPeerIsCheckedLikeANewFolder() {
        val phone = Phone(temp.newFolder())
        cutOff(phone)
        fun refused(folder: TestFolder, marked: Boolean = true, peer: String = "mac-1") {
            val link = link()
            deliver(phone, folder, link, resume = true, marked = marked, peer = peer)
            assertEquals("resume_unavailable", link.last(FolderKinds.REJECTED)?.getString("code"))
        }
        refused(trip, peer = "mac-2")
        refused(TestFolder("Trip", trip.contents + ("extra.txt" to ByteArray(1))))
        refused(TestFolder("Trip", trip.contents + ("c.txt" to "other".toByteArray())), marked = false)
        assertNotNull("a refusal costs nothing", phone.pictures.find(part))

        // Chunks may start only where this phone said it stopped, and only for that file.
        for ((path, offset) in listOf("b.mp4" to 1L * mib, "b.mp4" to -1L, "c.txt" to 2L * mib)) {
            val other = Phone(temp.newFolder())
            cutOff(other)
            val link = link()
            deliver(other, trip, link, resume = true).offerAt(path, offset)
            assertEquals("$path at $offset", "invalid_message", link.last(FolderKinds.ENTRY_FAILED)?.getString("code"))
            assertNull(other.pictures.find("Trip/$path"))
        }
    }

    @Test
    fun aDamagedPartIsNotUsed() {
        val phone = Phone(temp.newFolder())
        cutOff(phone)
        phone.pictures.find(part)!!.content[100]++
        val again = link()
        val session = deliver(phone, trip, again, resume = true)
        assertFalse(again.last(FolderKinds.ACCEPT)!!.has("partial"))
        assertNull(phone.pictures.find(part))
        session.sendFile(trip, "b.mp4")
        assertArrayEquals(film, phone.pictures.find("Trip/b.mp4")!!.content)
    }

    /** A sender from before this resumes as it always did: the cut-off file comes again from byte zero. */
    @Test
    fun anOlderSenderMeetsNothingNew() {
        val phone = Phone(temp.newFolder())
        cutOff(phone)
        val again = link()
        val session = deliver(phone, trip, again, resume = true, marked = false)
        assertFalse(again.last(FolderKinds.ACCEPT)!!.has("partial"))
        assertEquals(0, again.count("files.resume.wait"))
        assertNull(phone.pictures.find(part))
        session.sendFile(trip, "b.mp4")
        session.sendFile(trip, "c.txt")
        session.completeFolder(2)
        assertEquals(FolderEnd.COMPLETE, phone.finished!!.end)
    }

    @Test
    fun aRestartKeepsTheCutOffFileAndACancelOrADayTakesIt() {
        val phone = Phone(temp.newFolder())
        cutOff(phone)
        assertTrue("what a new process does first", phone.journals.recover { phone.pictures }.isEmpty())
        assertNotNull(phone.pictures.find(part))
        fun receiver(phone: Phone, gone: MutableList<String>) = FolderReceiver(phone.places, { phone.settings }, phone.journals, object : FolderReceiverListener {
            override fun gaveUp(folderTransferId: String) { gone += folderTransferId }
        }, { InlineFolderWorker() }, phone.scheduler, { it() }, phone.clock::read, storeFor = { phone.pictures })

        val gone = ArrayList<String>()
        val cancel = FolderCancelPayload(id, CancelReasons.USER, FolderCodes.CANCELLED).toJson()
        receiver(phone, gone).cancel("mac-2", link(), cancel)
        assertNotNull("not from another device", phone.pictures.find(part))
        val acknowledged = link()
        receiver(phone, gone).cancel("mac-1", acknowledged, cancel)
        assertEquals(listOf(FolderKinds.CANCEL_ACK), acknowledged.kinds())
        assertEquals(listOf(id), gone)
        assertEquals("what arrived stays", listOf("Trip/", "Trip/a.txt"), phone.pictures.tree())
        assertNull(phone.journals.read(id))

        val late = Phone(temp.newFolder())
        cutOff(late)
        late.clock.now += FolderTimeouts.RESUME_WINDOW_MILLIS
        receiver(late, gone).expire()
        assertEquals(listOf("Trip/", "Trip/a.txt"), late.pictures.tree())
    }

    // The sending side.

    private class Wire(override val resumesInsideFiles: Boolean = true) : FolderSendLink {
        val sent = ArrayList<Pair<String, JSONObject>>()
        val chunks = java.io.ByteArrayOutputStream()
        override fun send(kind: String, payload: JSONObject, outerTransferId: String?): Boolean { sent += kind to payload; return true }
        override fun sendChunk(transferId: String, sequence: Long, bytes: ByteArray): Boolean { chunks.write(bytes); return true }
        override fun sendOuter(kind: String, transferId: String) = true
        fun offers() = sent.filter { it.first == "files.offer" }.map { it.second }
    }

    private fun sender(wire: Wire, partial: FolderPartial?): Wire {
        val clock = FakeClock()
        val queue = ArrayDeque<() -> Unit>()
        val plan = FolderSendPlan(id, "Trip", trip.entries, { ByteArrayInputStream(trip.contents.getValue(trip.entries[it].path)) }, SkippedCounts(), false, null, false)
            .resumed(resumable = wire.resumesInsideFiles)
        val session = FolderSendSession(plan, emptySet(), wire, FakeScheduler(clock), { queue.addLast(it) }, object : FolderSendEvents {}, clock::read)
        session.start()
        val done = CompletedBitmap.encode(3) { it == trip.index("a.txt") }
        session.receivedAccept(FolderAcceptPayload(id, "Trip", "Pictures", ConflictChoice.NONE, done, null, partial))
        while (queue.isNotEmpty()) queue.removeFirst()()
        return wire
    }

    @Test
    fun theSenderStartsWhereBothAgreeAndFromZeroOtherwise() {
        val index = trip.index("b.mp4")
        fun hash(size: Int) = Base64.getDecoder().decode(sha(film.copyOf(size)))
        val agreed = sender(Wire(), FolderPartial(index, 2L * mib, hash(2 * mib)))
        assertTrue(agreed.sent.first().second.getBoolean("resumable"))
        assertEquals(2L * mib, agreed.offers().first().getLong("offset"))
        assertArrayEquals(film.copyOfRange(2 * mib, 2 * mib + 1000), agreed.chunks.toByteArray().copyOf(1000))
        // Another prefix, an offset that breaks the rules, a finished entry, a receiver without the key.
        for (partial in listOf(FolderPartial(index, 2L * mib, hash(mib)), FolderPartial(index, 1_000_000, hash(1_000_000)), FolderPartial(index, 4L * mib, hash(mib)),
            FolderPartial(trip.index("a.txt"), 5, Base64.getDecoder().decode(sha("alpha".toByteArray()))))) {
            val wire = sender(Wire(), partial)
            assertFalse(wire.offers().first().has("offset"))
            assertArrayEquals(film.copyOf(1000), wire.chunks.toByteArray().copyOf(1000))
        }
        val older = sender(Wire(resumesInsideFiles = false), FolderPartial(index, 2L * mib, hash(2 * mib)))
        assertFalse(older.sent.first().second.has("resumable"))
        assertFalse(older.offers().first().has("offset"))
    }

    @Test
    fun sharedVectors() {
        val v = vectors()
        v.getJSONArray("folderAccept").let { cases ->
            for (i in 0 until cases.length()) {
                val case = cases.getJSONObject(i)
                val sizes = case.getJSONObject("entrySizes")
                val got = FolderPartial.parse(case.opt("partial"))?.takeIf { it.fits(if (sizes.has("${it.entry}")) sizes.getLong("${it.entry}") else null) }
                val want = case.opt("expect") as? JSONObject
                assertEquals(case.getString("name"), want?.toString(), got?.toJson()?.let { JSONObject(it.toString()).toString() })
            }
        }
        v.getJSONArray("folderLayout").let { cases ->
            for (i in 0 until cases.length()) {
                val case = cases.getJSONObject(i)
                val list = case.getJSONArray("entries")
                val entries = (0 until list.length()).map { n ->
                    val e = list.getJSONObject(n)
                    ManifestEntry(if (e.getString("type") == "dir") ManifestEntry.Type.DIR else ManifestEntry.Type.FILE, e.getString("path"))
                }
                assertEquals(case.getString("name"), case.getString("layoutSha256"), FolderLayout.compute(case.getString("rootName"), entries))
            }
        }
    }

    // What is stored.

    private fun fixture(path: String): File {
        val root = generateSequence(File("").absoluteFile, File::getParentFile).first { File(it, "protocol/test-vectors").isDirectory }
        return File(root, "protocol/test-vectors/migrations/android/$path")
    }

    @Test
    fun aJournalWithACutOffFileReadsBackAndBadLinesDoNot() {
        val dir = temp.newFolder()
        val name = "6e785066-c9ba-412d-a466-6ff04842d3a5"
        fixture("folder-transfers-1.2/$name.journal").copyTo(File(dir, "$name.journal"))
        val record = FolderJournals(dir).read(name)!!
        assertEquals(3 to 31_457_280L, record.header.files to record.header.bytes)
        assertEquals(setOf(2), record.kept.keys)
        assertEquals(8_388_608L, record.kept.getValue(2).length)
        assertTrue(record.openParts.getValue(2).endsWith(".bridgey-part"))
    }

    @Test
    fun lateCancelsAreToldOnceAndOnlyTheirOwnPartialGoes() {
        val file = temp.newFile("late-cancels.json").apply { writeBytes(fixture("late-cancels/late-cancels.json").readBytes()) }
        val peer = "d60c274e-f2b8-452d-8031-912d80624414"
        val at = 1_793_005_200_000L
        assertEquals(listOf(LateCancel(peer, true, "4b0c9d5e-1b2c-4d5e-8f90-0a1b2c3d4e5f", at)), LateCancels(file) { at + 1 }.take(peer))
        val later = LateCancels(file) { at }
        assertTrue("told once, also after a restart", later.take(peer).isEmpty())
        val id = UUID.randomUUID().toString()
        later.add(peer, false, id)
        assertTrue("a day later its partial is gone by itself", LateCancels(file) { at + FileResume.LIFETIME_MILLIS }.take(peer).isEmpty())

        val hash = sha(ByteArray(1))
        val store = ResumeStore(listOf(ResumeRecord(peer, 9, hash, 1, hash, FileResume.RECEIVE_DIR, "content://media/1", "a", 5, transfer = id)))
        assertTrue(store.dropTransfer("662af8a6-40db-4ee9-8fa4-7a8d96bc57aa", id).isEmpty())
        assertTrue(store.dropTransfer(peer, "").isEmpty())
        assertEquals(listOf("content://media/1"), store.dropTransfer(peer, id))
    }
}
