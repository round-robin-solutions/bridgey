package dev.bridgey.android.activity

import dev.bridgey.android.routing.NotificationRecipient
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** One alert is one row, and what a row can open survives a restart. */
class TimelineLogTest {
    @get:Rule
    val folder = TemporaryFolder()

    private var now = 1_800_000_000_000L
    private fun log(file: File? = null) = ActivityLog(file, java.util.concurrent.Executor { it.run() }) { now }
    private fun id(digit: Char) = digit.toString().repeat(64)
    private val work = NotificationRecipient("work", "Work Mac", alerted = true)
    private val home = NotificationRecipient("home", "Personal Mac", alerted = false)

    @Test
    fun oneAlertForSeveralComputersIsOneRowThatSaysWhoAlerted() {
        val file = File(folder.root, ActivityLog.FILE_NAME)
        val log = log(file)
        recordNotification(log, listOf(home, work), ForwardedAlert("X", "com.twitter.android", id('a')), previews = true)
        now += 60_000
        // The other computer alerts for the next one: still one row.
        recordNotification(log, listOf(home.copy(alerted = true)), ForwardedAlert("X", "com.twitter.android", id('b')), previews = true)
        val item = log(file).items.value.single()
        assertEquals(2, item.count)
        assertEquals("com.twitter.android", item.packageName)
        assertEquals(listOf(id('b'), id('a')), item.notificationIds)
        assertEquals(setOf("work", "home"), item.peers!!.map { it.deviceId }.toSet())
        assertTrue(item.peers!!.all { it.state == ActivityPeerState.DELIVERED })
    }

    @Test
    fun quietDevicesAreNotNamedAsAlerted() {
        val log = log()
        recordNotification(log, listOf(home, work), ForwardedAlert("X", "com.twitter.android", id('a')), previews = true)
        val item = log.items.value.single()
        assertEquals("work", item.deviceId)
        assertEquals(mapOf("work" to ActivityPeerState.DELIVERED, "home" to ActivityPeerState.QUIET), item.peers!!.associate { it.deviceId to it.state })
    }

    @Test
    fun rowsOfOneAlertFromAnEarlierVersionFoldOnLoad() {
        fun row(id: Long, device: String, app: String, count: Int, at: Long) =
            """{"id":$id,"kind":"notifications_shown","deviceId":"$device","deviceName":"$device","appName":"$app","count":$count,"at":$at}"""
        val json = "[" + listOf(
            row(6, "c", "X", 2, now), row(5, "b", "X", 3, now - 4), row(4, "a", "X", 3, now - 9),
            row(3, "a", "Gmail", 1, now - 9),
            // The same app on the same device a minute earlier is another alert.
            row(2, "a", "X", 1, now - 60_000),
        ).joinToString(",") + "]"
        val items = ActivityHistory.decode(json, now)
        assertEquals(listOf(6L, 3L, 2L), items.map { it.id })
        assertEquals("each row counted the same alerts", 3, items.first().count)
        assertEquals(setOf("a", "b", "c"), items.first().peers!!.map { it.deviceId }.toSet())
        assertNull(items.last().peers)
    }

    @Test
    fun addressesAreKeptOnlyWhereTheyBelong() {
        val file = File(folder.root, ActivityLog.FILE_NAME)
        val log = log(file)
        val saved = "content://media/external/downloads/12"
        ActivityKind.entries.forEach { log.record(it, "mac", "Mac", target = saved, url = "https://example.com/a?b=c") }
        log(file).items.value.forEach { item ->
            assertEquals(item.kind.key, saved.takeIf { item.kind.carriesTarget }, item.target)
            assertEquals(item.kind.key, "https://example.com/a?b=c".takeIf { item.kind.carriesUrl }, item.url)
        }
        log.clear()
        log.record(ActivityKind.FILE_RECEIVED, "mac", "Mac", "a.pdf", target = "file:///data/private")
        log.record(ActivityKind.LINK_RECEIVED, "mac", "Mac", url = "javascript:alert(1)")
        assertTrue(log.items.value.all { it.target == null && it.url == null })
    }

    @Test
    fun undoPutsTheSameRowBackButNeverAfterClear() {
        val log = log()
        log.record(ActivityKind.PING_SENT, "mac", "Mac")
        now += 1_000
        log.record(ActivityKind.PAIRED, "mac", "Mac")
        val before = log.items.value
        val removed = log.remove(before.last().id)!!
        assertEquals(1, log.items.value.size)
        assertNull("already gone", log.remove(removed.id))
        log.restore(listOf(removed))
        log.restore(listOf(removed))
        assertEquals(before, log.items.value)

        log.remove(removed.id)
        log.clear()
        log.restore(listOf(removed))
        assertTrue("Clear activity erases it for good", log.items.value.isEmpty())
    }

    @Test
    fun aFullTimelineOfLongLinksStillLoads() {
        val file = File(folder.root, ActivityLog.FILE_NAME)
        val log = log(file)
        repeat(ActivityHistory.MAX_ITEMS) { index ->
            now += 1
            log.record(ActivityKind.LINK_RECEIVED, "mac", "Mac", url = "https://example.com/$index/" + "x".repeat(4_000))
        }
        assertTrue(file.length() <= 512 * 1024)
        assertEquals(log.items.value.first(), log(file).items.value.first())
    }
}
