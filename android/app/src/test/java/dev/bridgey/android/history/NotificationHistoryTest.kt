package dev.bridgey.android.history

import android.app.Application
import android.app.Notification
import android.app.Person
import android.content.Context
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import java.io.File
import java.security.SecureRandom
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.annotation.Config

/** The switch, what reaches the disk, and what leaves it. Real SQLite; the Keystore is a fake. */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = Application::class)
class NotificationHistoryTest {
    @get:Rule val temp = TemporaryFolder()

    private val context: Context get() = ApplicationProvider.getApplicationContext()
    private var now = 1_800_000_000_000L
    private val keys = object : HistoryKeys {
        var key: ByteArray? = null
        override fun load() = key
        override fun create() = ByteArray(32).also(SecureRandom()::nextBytes).also { key = it }
        override fun delete() { key = null }
    }
    private val thread = object : HistoryThread {
        val waiting = ArrayList<() -> Unit>()
        override fun run(task: () -> Unit) = task()
        override fun later(delayMillis: Long, task: () -> Unit) { waiting += task }
        fun wake() = waiting.toList().also { waiting.clear() }.forEach { it() }
    }
    private val directory by lazy { File(temp.root, HistoryStore.DIRECTORY) }
    private val file get() = File(directory, HistoryStore.FILE_NAME)

    private fun store() = HistoryStore(directory, keys)

    private fun history() = NotificationHistory(
        store(), context.getSharedPreferences(NotificationHistory.PREFERENCES, Context.MODE_PRIVATE), thread, { "App $it" }, { null }, { now },
    )

    private fun builder(text: String) = Notification.Builder(context, "c").setSmallIcon(android.R.drawable.ic_dialog_info).setContentTitle("Title").setContentText(text)

    private fun NotificationHistory.post(text: String, app: String = "a", key: String = text) = posted(builder(text).build(), key, app, now)

    private fun entry(id: Long, at: Long = now, text: String = "text $id") = HistoryEntry(id, at, "a", "App", "Title", text)

    private fun NotificationHistory.texts(): List<String> {
        show()
        return entries.value!!.map { it.text }.also { hide() }
    }

    @Test
    fun offKeepsNothing() {
        val history = history()
        history.post("Hello")
        thread.wake()
        assertFalse(history.choices.value.on)
        assertFalse(file.exists())
        history.setOn(true)
        history.post("Now on")
        history.setOn(false)
        history.post("Off again")
        thread.wake()
        assertEquals(listOf("Now on"), history.texts())
    }

    @Test
    fun anExcludedAppIsNotKeptUntilItIsLetBack() {
        val history = history().apply { setOn(true) }
        history.post("One", app = "a")
        history.post("Two", app = "b")
        history.exclude("a", "App a")
        history.post("Three", app = "a")
        assertEquals(listOf("Two", "One"), history.texts())
        history.deleteApp("a")
        assertEquals(listOf("Two"), history.texts())
        assertEquals("the choice survives a restart", mapOf("a" to "App a"), history().choices.value.excluded)
        history.include("a")
        history.post("Four", app = "a")
        assertEquals(listOf("Four", "Two"), history.texts())
    }

    @Test
    fun writesWaitForABatchAndAnOpenPageSeesThemAtOnce() {
        val history = history().apply { setOn(true) }
        history.show()
        history.post("Hello")
        assertEquals(listOf("Hello"), history.entries.value!!.map { it.text })
        assertFalse("nothing written yet", file.exists())
        thread.wake()
        assertEquals(1, store().count())
        history.hide()
        assertNull("closed: not in memory", history.entries.value)
    }

    @Test
    fun undoBringsBackADeletedEntryButNeverAClearedOne() {
        val history = history().apply { setOn(true) }
        history.post("One")
        history.show()
        val entry = history.entries.value!!.single()
        history.delete(listOf(entry))
        assertEquals(emptyList<HistoryEntry>(), history.entries.value)
        history.restore(listOf(entry))
        assertEquals(listOf(entry), history.entries.value)
        history.delete(listOf(entry))
        history.clear()
        history.restore(listOf(entry))
        assertEquals(emptyList<HistoryEntry>(), history.entries.value)
        assertFalse(directory.exists())
        assertNull(keys.key)
    }

    @Test
    fun sevenDaysThenTheNewestWithinBothBounds() {
        val store = store()
        val day = 24L * 60 * 60 * 1000
        store.write(listOf(entry(1, now - 8 * day), entry(2, now - 6 * day), entry(3, now + 3 * day)) + (4L..20L).map { entry(it, now + it) })
        assertEquals("expired ones are never shown", 18, store.load(now + 20).size)
        store.prune(now + 20, maxEntries = 10)
        assertEquals((20L downTo 11L).toList(), store.load(now + 20).map { it.id })
        store.write((100L..300L).map { entry(it, now + it, "x".repeat(1_000)) })
        store.prune(now + 400, maxBytes = 100_000)
        val kept = store.load(now + 400)
        assertTrue("${kept.size}", kept.size in 40..100)
        assertEquals("the newest stay", 300L, kept.first().id)
    }

    @Test
    fun nothingReadableIsOnTheDisk() {
        val history = history().apply { setOn(true) }
        history.post("Dinner at eight", app = "com.example.chat")
        thread.wake()
        val bytes = directory.listFiles()!!.joinToString("") { String(it.readBytes(), Charsets.ISO_8859_1) }
        listOf("Dinner", "Title", "example").forEach { assertFalse(it, it in bytes) }
    }

    @Test
    fun damageOrALostKeyStartsAnEmptyHistory() {
        store().apply { write(listOf(entry(1))); close() }
        keys.key = null
        assertEquals(emptyList<HistoryEntry>(), store().load(now))
        store().apply { write(listOf(entry(2))); close() }
        file.writeText("not a database, and longer than the header of one".repeat(50))
        val damaged = store()
        assertEquals(emptyList<HistoryEntry>(), damaged.load(now))
        damaged.write(listOf(entry(3)))
        assertEquals(listOf(3L), damaged.load(now).map { it.id })
    }

    @Test
    fun aKeystoreThatDoesNotAnswerLosesNothingStored() {
        store().apply { write(listOf(entry(1))); close() }
        val silent = object : HistoryKeys by keys {
            override fun load(): ByteArray? = throw java.security.ProviderException("busy")
        }
        assertEquals(emptyList<HistoryEntry>(), HistoryStore(directory, silent).load(now))
        assertEquals(1, store().count())
    }

    @Test
    fun realNotificationsAreRead() {
        fun read(notification: Notification) = postedNotification(notification, "k", "a", now)
        val mum = Person.Builder().setName("Mum").build()
        val chat = read(
            builder("Dinner?").setStyle(
                Notification.MessagingStyle(Person.Builder().setName("Me").build()).setConversationTitle("Family").setGroupConversation(true)
                    .addMessage("Dinner?", now, mum).addMessage("Yes", now + 1, null as Person?),
            ).build(),
        )!!
        assertEquals("Family", chat.conversation)
        assertEquals(listOf(PostedMessage(now, "Mum", "Dinner?", own = false), PostedMessage(now + 1, "", "Yes", own = true)), chat.messages)
        val mail = read(builder("Subject").setStyle(Notification.BigTextStyle().bigText("The whole mail")).build())!!
        assertEquals("Subject" to "The whole mail", mail.text to mail.bigText)
        assertNull(read(builder("Song").setStyle(Notification.MediaStyle()).build()))
        assertNull(read(builder("Downloading").setProgress(100, 40, false).build()))
        assertNull(read(builder("Secret").setVisibility(Notification.VISIBILITY_SECRET).build()))
        assertNull(read(builder("2 new").setGroup("g").setGroupSummary(true).build()))
    }
}
