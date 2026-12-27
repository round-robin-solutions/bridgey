package dev.bridgey.android.clipboard

import android.app.Application
import android.content.Context
import android.graphics.Bitmap
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import dev.bridgey.android.ui.ClipRow
import dev.bridgey.android.ui.DaySection
import dev.bridgey.android.ui.UiPreferences
import dev.bridgey.android.ui.clipRows
import dev.bridgey.android.ui.link
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.TimeZone
import java.util.UUID
import java.util.concurrent.Executor
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** The clipboard history keeps what the Mac's does (macos ClipboardHistoryTests), survives a bad index, and undoes a delete. */
@RunWith(AndroidJUnit4::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], application = Application::class)
class ClipHistoryStoreTest {
    @get:Rule val temp = TemporaryFolder()

    private var now = 1_800_000_000_000L
    private val folder by lazy { File(temp.root, ClipHistoryStore.DIRECTORY) }
    private val exports by lazy { File(temp.root, ClipHistoryStore.EXPORTS) }
    private val preferences = ApplicationProvider.getApplicationContext<Context>().getSharedPreferences("bridgey.ui", Context.MODE_PRIVATE)

    /** Every change done before the call returns. */
    private fun store() = ClipHistoryStore(folder, exports, preferences, Executor { it.run() }) { now }

    private val ClipHistoryStore.list get() = entries.value!!
    private fun ClipHistoryStore.received(text: String, sensitive: Boolean = false) =
        record(ClipContent.Text(text), ClipDirection.RECEIVED, "mac", "Work Mac", sensitive)

    private fun png(): ByteArray = ByteArrayOutputStream().also {
        Bitmap.createBitmap(3, 2, Bitmap.Config.ARGB_8888).compress(Bitmap.CompressFormat.PNG, 100, it)
    }.toByteArray()

    private fun entry(bytes: Long = 10, pinned: Boolean = false, age: Long = 0, text: String? = "hi", kind: ClipKind = ClipKind.TEXT): ClipEntry {
        val id = UUID.randomUUID().toString()
        return ClipEntry(id, kind, ClipDirection.RECEIVED, "mac", "Work Mac", now - age, text, "$id.txt", null, bytes, null, null, id, pinned)
    }

    @Test
    fun keepsOnlyWhatItMay() {
        fun skip(text: String, sensitive: Boolean = false, paused: Boolean = false) = ClipHistoryRules.skip(ClipContent.Text(text), sensitive, paused)
        assertEquals(ClipSkip.SENSITIVE, skip("hunter2 is it", sensitive = true))
        assertEquals(ClipSkip.CODE, skip("482913"))
        assertEquals(ClipSkip.CODE, skip(" G-482913\n"))
        assertEquals(ClipSkip.EMPTY, skip(" \n"))
        assertEquals(ClipSkip.PAUSED, skip("Room 2 at 4", paused = true))
        assertEquals(ClipSkip.TOO_LARGE, skip("a".repeat(10_000_001)))
        assertEquals(ClipSkip.TOO_LARGE, ClipHistoryRules.skip(ClipContent.Image(ByteArray(10_000_001), "image/png"), sensitive = false, paused = false))
        assertNull(skip("Room 2 at 4, bring the deck"))

        val store = store()
        store.received("hunter2 is it", sensitive = true)
        store.setPaused(true)
        store.received("Room 2 at 4")
        assertTrue(store.list.isEmpty())
        assertTrue("paused is remembered", store().paused.value)
        store.setPaused(false)
    }

    /** Turning previews off meant no clip text was stored; the history must not start keeping it after an update. */
    @Test
    fun withPreviewsOffItStartsPausedUntilThePersonTurnsItOn() {
        preferences.edit().clear().putBoolean(UiPreferences.KEY_SHOW_PREVIEWS, false).commit()
        val store = store()
        store.received("Room 2 at 4")
        assertTrue(store.paused.value && store.list.isEmpty())
        store.setPaused(false)
        assertFalse(store().paused.value)

        preferences.edit().clear().commit()
        assertFalse("everyone else", store().paused.value)
        preferences.edit().putBoolean(UiPreferences.KEY_SHOW_PREVIEWS, false).commit()
        assertFalse("previews off later is about previews", store().paused.value)
    }

    @Test
    fun theSameClipMovesToTheTopWithItsPinAndSurvivesARestart() = runBlocking {
        val store = store()
        store.received("Room 2 at 4, bring the deck")
        now += 60_000
        store.record(ClipContent.Image(png(), "image/PNG"), ClipDirection.SENT, "mac", "Work Mac")
        assertEquals(listOf(ClipKind.IMAGE, ClipKind.TEXT), store.list.map { it.kind })
        assertEquals(3 to 2, store.list[0].width to store.list[0].height)
        store.setPinned(store.list[1].id, true)
        now += 60_000
        store.received("Room 2 at 4, bring the deck")
        assertEquals(listOf(ClipKind.TEXT, ClipKind.IMAGE), store.list.map { it.kind })
        assertTrue(store.list[0].pinned)
        assertEquals("the index and two items", 3, folder.list()!!.size)

        // Past 7 days the image goes, and its file with it; the pinned text stays.
        now += ClipHistoryRules.MAX_AGE_MILLIS + 1
        val reopened = store()
        assertEquals(listOf(ClipKind.TEXT), reopened.list.map { it.kind })
        assertEquals("Room 2 at 4, bring the deck", reopened.read(reopened.list[0])!!.toString(Charsets.UTF_8))
        assertEquals(2, folder.list()!!.size)
        reopened.clear(keepPinned = true)
        assertEquals(1, reopened.list.size)
        reopened.erase()
        assertFalse(folder.exists())
    }

    @Test
    fun theOldestUnpinnedItemsGoOverTheLimits() {
        val new = entry(bytes = 9_000_000, age = 10)
        val pinned = entry(bytes = 9_000_000, pinned = true, age = ClipHistoryRules.MAX_AGE_MILLIS * 2)
        val fill = (1..22).map { entry(bytes = 9_000_000, age = 10L + it) }
        val kept = ClipHistoryRules.prune(fill + pinned + new, now)
        assertEquals(22, kept.size)
        assertEquals(new.id, kept.first().id)
        assertEquals(pinned.id, kept.last().id)
        assertFalse(fill.last().id in kept.map { it.id })
        assertEquals(ClipHistoryRules.MAX_ENTRIES, ClipHistoryRules.prune((0..600).map { entry(age = it.toLong()) }, now).size)
    }

    /** A damaged index never crashes: bad items go one by one, and a path never leads out of the folder. */
    @Test
    fun aDamagedIndexLoadsWhatItCan() {
        folder.mkdirs()
        val good = entry()
        File(folder, good.file).writeText("hi")
        val json = ClipHistoryRules.encode(
            listOf(good, good, entry().copy(file = "../../databases"), entry().copy(id = "../.."), entry(bytes = -1), entry()),
        )
        File(folder, ClipHistoryStore.INDEX).writeText(json.dropLast(1) + ",7,{\"kind\":\"text\"}]")
        File(folder, "orphan.txt").writeText("left behind")
        assertEquals(listOf(good), store().list)
        assertEquals(setOf(ClipHistoryStore.INDEX, good.file), folder.list()!!.toSet())

        File(folder, ClipHistoryStore.INDEX).writeText("{ not json")
        assertTrue(store().list.isEmpty())
    }

    @Test
    fun deleteCanBeUndoneUntilItIsDiscarded() {
        val store = store()
        store.received("Room 2 at 4")
        val clip = store.list.single()
        store.delete(clip.id)
        assertTrue(store.list.isEmpty())
        store.restore(clip)
        store.discard(clip)
        assertEquals(listOf(clip), store.list)
        assertTrue(File(folder, clip.file).isFile)
        store.delete(clip.id)
        store.discard(clip)
        assertFalse(File(folder, clip.file).exists())
        store.restore(clip)
        assertTrue("nothing to bring back", store.list.isEmpty())
    }

    /** One copy to several devices is one entry, from the first that takes it; a copy nobody took is none. */
    @Test
    fun oneCopyToSeveralDevicesIsOneEntry() {
        val store = store()
        val sends = ClipHistorySends(store, { " and " }) { it() }
        val text = listOf<() -> ClipContent?>({ ClipContent.Text("Room 2 at 4") })
        sends.hold("copy", sensitive = false, contents = text)
        assertTrue(store.list.isEmpty())
        sends.delivered("copy", "work", "Work Mac")
        sends.hold("copy", sensitive = false, contents = text)
        sends.delivered("copy", "mini", "Mac mini")
        assertEquals("Work Mac and Mac mini", store.list.single().deviceName)
        assertEquals(ClipDirection.SENT, store.list.single().direction)

        sends.hold("secret", sensitive = true, contents = listOf({ ClipContent.Text("hunter2 is it") }))
        sends.delivered("secret", "work", "Work Mac")
        assertEquals(1, store.list.size)
    }

    @Test
    fun theListIsPinnedThenByDayAndSearchIgnoresCaseAndAccents() {
        val zone = TimeZone.getTimeZone("UTC")
        val day = 24L * 60 * 60 * 1000
        val today = entry(text = "Café at noon")
        val pinned = entry(text = "Wi-Fi: guest", pinned = true, age = day)
        val old = entry(text = "Room 2", age = 3 * day)
        val rows = clipRows(listOf(today, pinned, old), now, zone)
        assertEquals(listOf("header:PINNED", pinned.id, "header:TODAY", today.id, "header:EARLIER", old.id), rows.map { it.key })
        assertEquals(DaySection.YESTERDAY, (rows[1] as ClipRow.Item).day)

        val search = ClipHistorySearch()
        val all = listOf(today, pinned, old)
        assertEquals(listOf(today), search.filter(all, "cafe  NOON"))
        assertEquals("the device's name counts", all, search.filter(all, "work"))
        assertTrue(search.filter(all, "cafe room").isEmpty())
    }

    @Test
    fun onlyAWholeAddressIsALink() {
        assertNotNull(entry(text = " https://example.com/a \n").link())
        assertNull(entry(text = "See https://example.com/a").link())
        assertNull(entry(text = "javascript:alert(1)").link())
        assertNull("cut short, so it may be another address", entry(text = "https://example.com/" + "a".repeat(ClipHistoryRules.SNIPPET_LENGTH)).link())
    }

    /** Nothing from the history reaches the log, diagnostics or settings sync. */
    @Test
    fun theHistoryIsNeverLoggedOrSynced() {
        val root = File(System.getProperty("bridgey.repoRoot"), "android/app/src/main/java/dev/bridgey/android")
        (File(root, "clipboard").listFiles()!!.toList() + File(root, "ClipHistoryUi.kt") + File(root, "ui/ClipboardHistoryScreen.kt")).forEach { file ->
            listOf("BridgeyLogging", "Log.", "println(").forEach { assertFalse("${file.name} uses $it", file.readText().contains(it)) }
        }
        listOf("BridgeyDiagnostics.kt", "sync/SettingsSync.kt", "sync/SyncAdapters.kt").forEach { name ->
            assertFalse(name, File(root, name).readText().contains("clipHistory", ignoreCase = true))
        }
    }
}
