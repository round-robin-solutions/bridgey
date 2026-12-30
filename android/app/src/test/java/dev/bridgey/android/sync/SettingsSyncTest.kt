package dev.bridgey.android.sync

import android.app.Application
import android.content.Context
import androidx.test.core.app.ApplicationProvider
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/**
 * Settings sync between devices over a fake network (docs/folders-and-settings-sync.md 8.2 and 8.4). Each device
 * is a real [SettingsSyncController] with its own preferences; messages queue and are delivered in order, as on
 * one TCP session. The Mac runs the same cases in SettingsSyncTests.swift.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class SettingsSyncTest {
    private val context: Context get() = ApplicationProvider.getApplicationContext<Application>()
    private var now = 1_792_900_000_000L

    /** One setting held in memory. */
    private open class Fake(open var value: Any, var stored: Boolean = false, var waiting: Boolean = false) : SyncedSetting {
        var writes = 0
        override fun read(): Any = value
        override fun write(value: Any) { this.value = value; writes++ }
        override fun stored(): Boolean = stored
        override fun waitingForPermission(): Boolean = value == true && waiting
    }

    /** Update all devices automatically: follows its channel's default until the person (or a synced value) chooses. */
    private class Following(var defaultOn: Boolean, var choice: Boolean? = null) : Fake(defaultOn) {
        override var value: Any
            get() = choice ?: defaultOn
            set(new) { choice = new as Boolean }
        override fun stored(): Boolean = choice != null
        override fun followsDefault(): Boolean = choice == null
    }

    private data class Sent(val from: String, val to: String, val kind: String, val messageId: String, val payload: JSONObject)

    private inner class Net {
        val devices = LinkedHashMap<String, Device>()
        val queue = ArrayDeque<Sent>()
        val log = ArrayList<Sent>()
        val links = HashSet<Pair<String, String>>()

        fun link(a: Device, b: Device) {
            links += a.id to b.id
            links += b.id to a.id
            a.sync.peerChanged(b.id)
            b.sync.peerChanged(a.id)
        }

        fun unlink(a: Device, b: Device) {
            links -= a.id to b.id
            links -= b.id to a.id
            a.sync.sessionEnded(b.id)
            b.sync.sessionEnded(a.id)
        }

        fun pump(limit: Int = 200) {
            var n = 0
            while (queue.isNotEmpty()) {
                check(++n <= limit) { "messages keep flowing: ${log.takeLast(6).map { "${it.from.take(1)}>${it.to.take(1)} ${it.kind}" }}" }
                val message = queue.removeFirst()
                if (message.from to message.to !in links) continue
                devices.getValue(message.to).sync.receive(message.from, message.kind, message.messageId, message.payload.toString().toByteArray())
            }
        }

        fun kinds(): List<String> = log.map { it.kind }
    }

    /**
     * One device. [veteran]: it synced with another device before (it has a first-connect answer), so a first connect
     * with it asks nobody unless the other device is new (8.4).
     */
    private inner class Device(
        val id: String,
        val name: String,
        val net: Net,
        settings: Map<SyncKey, Fake> = fakes(),
        prefs: String = id,
        veteran: Boolean = true,
    ) {
        val settings = settings
        val answers = context.getSharedPreferences("sync-test-answers-$prefs", Context.MODE_PRIVATE)
        val sync: SettingsSyncController
        val synced = ArrayList<List<SyncChange>>()
        val turnedOn = ArrayList<SyncKey>()
        /** Devices this one paired by link. */
        val linkOnly = HashSet<String>()

        init {
            if (veteran && answers.all.isEmpty()) answers.edit().putString("an-older-device", SyncAnswers.AUTO).commit()
            sync = SettingsSyncController(
                context.getSharedPreferences("sync-test-$prefs", Context.MODE_PRIVATE), answers, id,
                CoroutineScope(Dispatchers.Unconfined), { now }, debounceMillis = 0, isPhone = id == "phone",
            )
            net.devices[id] = this
            sync.transport = object : SettingsSyncController.Transport {
                override fun send(deviceId: String, kind: String, payload: JSONObject, messageId: String): Boolean {
                    val message = Sent(this@Device.id, deviceId, kind, messageId, payload)
                    net.queue.addLast(message)
                    net.log += message
                    return true
                }
                override fun peerName(deviceId: String): String? = net.devices[deviceId]?.name
                override fun connected(): Collection<String> = net.links.filter { it.first == this@Device.id }.map { it.second }
                override fun remoteOn(deviceId: String): Boolean = net.devices[deviceId]?.sync?.advertised(this@Device.id) == true
                override fun relaysWith(deviceId: String): Boolean = deviceId !in linkOnly
            }
            sync.attach(settings)
            sync.onSynced = { _, _, changes -> synced += changes }
            sync.onNeedsPermission = { _, _, key -> turnedOn += key }
        }

        operator fun get(key: SyncKey): Any = settings.getValue(key).value

        /** The person changes [key] here; the observer stamps it. */
        fun edit(key: SyncKey, value: Any) {
            settings.getValue(key).value = value
            sync.localChanged()
        }
    }

    /** The phone's settings: everything but the Mac-only codes and Update all devices automatically (tested on its own). */
    private fun fakes(): Map<SyncKey, Fake> =
        SyncKey.entries.filter { it != SyncKey.CODES && it != SyncKey.AUTO_UPDATE_ALL }.associateWith { Fake(it.default) }

    private fun clear(vararg names: String) = names.forEach {
        context.getSharedPreferences("sync-test-$it", Context.MODE_PRIVATE).edit().clear().commit()
        context.getSharedPreferences("sync-test-answers-$it", Context.MODE_PRIVATE).edit().clear().commit()
    }

    private fun pair(): Triple<Net, Device, Device> {
        clear("phone", "mac")
        val net = Net()
        return Triple(net, Device("phone", "OnePlus 11", net), Device("mac", "Work Mac", net))
    }

    @Test fun connectingSendsOneSnapshotEachWayAndNothingMore() {
        val (net, phone, mac) = pair()
        net.link(phone, mac)
        net.pump()
        assertEquals(listOf(SettingsSyncKinds.SNAPSHOT, SettingsSyncKinds.SNAPSHOT, SettingsSyncKinds.ACK, SettingsSyncKinds.ACK), net.kinds())
        assertTrue(phone.synced.isEmpty() && mac.synced.isEmpty())
    }

    @Test fun theSpecExampleEndsWithTheLaterEditAfterOneUpdateAndOneAckEachWay() {
        val (net, phone, mac) = pair()
        net.link(phone, mac)
        net.pump()
        net.log.clear()
        // The phone picks Merge at 1000; the Mac picks Replace at 1200, before hearing of it.
        now = 1_000
        phone.edit(SyncKey.FOLDER_CONFLICT, "merge")
        now = 1_200
        mac.edit(SyncKey.FOLDER_CONFLICT, "replace")
        net.pump()
        assertEquals("replace", phone[SyncKey.FOLDER_CONFLICT])
        assertEquals("replace", mac[SyncKey.FOLDER_CONFLICT])
        assertEquals(phone.sync.record(SyncKey.FOLDER_CONFLICT), mac.sync.record(SyncKey.FOLDER_CONFLICT))
        assertEquals(2, net.kinds().count { it == SettingsSyncKinds.UPDATE })
        assertEquals(2, net.kinds().count { it == SettingsSyncKinds.ACK })
        assertEquals(4, net.kinds().size)
    }

    @Test fun hiddenAndSystemFileChoicesSyncUnderTheDocumentedKeys() {
        assertEquals("files.folder_include_hidden", SyncKey.FOLDER_INCLUDE_HIDDEN.key)
        assertEquals("files.folder_include_system", SyncKey.FOLDER_INCLUDE_SYSTEM.key)
        assertEquals(false, SyncKey.FOLDER_INCLUDE_HIDDEN.default)
        assertEquals(false, SyncKey.FOLDER_INCLUDE_SYSTEM.default)
        // The Mac's call policy is a Mac-only setting: no key carries it.
        assertTrue(SyncKey.entries.none { it.key.contains("other_apps") || it.key.contains("otherApps") })
        val (net, phone, mac) = pair()
        net.link(phone, mac)
        net.pump()
        now = 1_000
        phone.edit(SyncKey.FOLDER_INCLUDE_HIDDEN, true)
        now = 2_000
        mac.edit(SyncKey.FOLDER_INCLUDE_SYSTEM, true)
        net.pump()
        assertEquals(true, mac[SyncKey.FOLDER_INCLUDE_HIDDEN])
        assertEquals(true, phone[SyncKey.FOLDER_INCLUDE_SYSTEM])
        assertEquals(phone.sync.record(SyncKey.FOLDER_INCLUDE_HIDDEN), mac.sync.record(SyncKey.FOLDER_INCLUDE_HIDDEN))
        assertEquals(phone.sync.record(SyncKey.FOLDER_INCLUDE_SYSTEM), mac.sync.record(SyncKey.FOLDER_INCLUDE_SYSTEM))
        // They share nothing that needs a permission, so no device is told to allow anything.
        assertTrue(phone.turnedOn.isEmpty() && mac.turnedOn.isEmpty())
        // Turning one off on the Mac comes back to the phone.
        now = 3_000
        mac.edit(SyncKey.FOLDER_INCLUDE_HIDDEN, false)
        net.pump()
        assertEquals(false, phone[SyncKey.FOLDER_INCLUDE_HIDDEN])
    }

    @Test fun aLiveChangeAppliesOnTheOtherDeviceAndIsNeverSentBack() {
        val (net, phone, mac) = pair()
        net.link(phone, mac)
        net.pump()
        net.log.clear()
        mac.edit(SyncKey.ACTIVITY_PREVIEWS, false)
        net.pump()
        assertEquals(false, phone[SyncKey.ACTIVITY_PREVIEWS])
        assertEquals(listOf(listOf(SyncChange(SyncKey.ACTIVITY_PREVIEWS, false))), phone.synced)
        // The apply is not a local edit: the observer sees a match and nothing goes back.
        phone.sync.localChanged()
        net.pump()
        assertEquals(listOf(SettingsSyncKinds.UPDATE, SettingsSyncKinds.ACK), net.kinds())
    }

    @Test fun aRemoteEnableTurnsTheFeatureOnAndSaysSo() {
        val (net, phone, mac) = pair()
        net.link(phone, mac)
        net.pump()
        mac.edit(SyncKey.CALLS, true)
        net.pump()
        assertEquals(true, phone[SyncKey.CALLS])
        // An activity item only: no notification, since the phone needs no permission for it.
        assertTrue(phone.turnedOn.isEmpty())
        assertEquals("calls=1", SyncDetail.encode(phone.synced.single()))
    }

    @Test fun aFeatureWaitingForPermissionShowsOnBothAndClearsOnceAllowed() {
        val (net, phone, mac) = pair()
        phone.settings.getValue(SyncKey.NOTIFICATIONS).waiting = true
        net.link(phone, mac)
        net.pump()
        mac.edit(SyncKey.NOTIFICATIONS, true)
        net.pump()
        assertEquals(true, phone[SyncKey.NOTIFICATIONS])
        assertEquals(listOf(SyncKey.NOTIFICATIONS), phone.turnedOn)
        assertTrue(phone.sync.ui.value.row(SyncKey.NOTIFICATIONS)!!.waitingHere)
        // The phone's update (here its ack's follow-up) carries the waiting list.
        phone.sync.permissionsChanged()
        net.pump()
        assertEquals(listOf("OnePlus 11"), mac.sync.ui.value.row(SyncKey.NOTIFICATIONS)!!.waitingOn)
        // Notification access granted on the phone: an update with no records and an empty list.
        phone.settings.getValue(SyncKey.NOTIFICATIONS).waiting = false
        net.log.clear()
        phone.sync.permissionsChanged()
        net.pump()
        val update = net.log.first { it.kind == SettingsSyncKinds.UPDATE }
        assertEquals(0, update.payload.getJSONObject("records").length())
        assertEquals(0, update.payload.getJSONArray("waiting").length())
        assertNull(mac.sync.ui.value.row(SyncKey.NOTIFICATIONS))
    }

    @Test fun aNeverChosenSettingTakesTheOtherDevicesChoiceOnConnect() {
        clear("phone", "mac")
        val net = Net()
        val phone = Device("phone", "OnePlus 11", net)
        val mac = Device("mac", "Work Mac", net)
        mac.edit(SyncKey.FILES, true)
        net.link(phone, mac)
        net.pump()
        assertEquals(true, phone[SyncKey.FILES])
        assertEquals(mac.sync.record(SyncKey.FILES), phone.sync.record(SyncKey.FILES))
        // The snapshot's ack tells the Mac the phone adopted it: no "Different on" either side.
        assertNull(phone.sync.ui.value.row(SyncKey.FILES))
        assertNull(mac.sync.ui.value.row(SyncKey.FILES))
    }

    /** Two devices that both chose before this rule existed: the difference stays until someone settles it. */
    @Test fun aDifferenceFromBeforeStaysUntilApplyToAll() {
        clear("phone", "mac")
        for ((id, value, at) in listOf(Triple("phone", true, now - 7_200_000), Triple("mac", false, now - 3_600_000))) {
            context.getSharedPreferences("sync-test-$id", Context.MODE_PRIVATE).edit().putBoolean(SettingsSyncController.KEY_STAMPED, true)
                .putString("record.feature.calls", SyncRecord(value, at, 2, id).toJson().toString()).commit()
        }
        val net = Net()
        val phone = Device("phone", "OnePlus 11", net, fakes() + (SyncKey.CALLS to Fake(true)))
        val mac = Device("mac", "Work Mac", net)
        net.link(phone, mac)
        net.pump()
        assertEquals(true, phone[SyncKey.CALLS])
        assertEquals(false, mac[SyncKey.CALLS])
        assertEquals(listOf("Work Mac"), phone.sync.ui.value.row(SyncKey.CALLS)!!.differentOn)
        assertEquals(listOf("OnePlus 11"), mac.sync.ui.value.row(SyncKey.CALLS)!!.differentOn)
        assertEquals(listOf("Work Mac" to false), phone.sync.ui.value.row(SyncKey.CALLS)!!.there)
        // Apply to all on the phone wins on the Mac even though the Mac chose later.
        phone.sync.applyToAll(SyncKey.CALLS)
        net.pump()
        assertEquals(true, mac[SyncKey.CALLS])
        assertNull(phone.sync.ui.value.row(SyncKey.CALLS))
        assertNull(mac.sync.ui.value.row(SyncKey.CALLS))
    }

    @Test fun aDeviceThatWasOfflineTakesTheLaterChange() {
        clear("phone", "a", "b")
        val net = Net()
        val phone = Device("phone", "OnePlus 11", net)
        val a = Device("a", "Work Mac", net)
        val b = Device("b", "Home Mac", net)
        net.link(phone, a)
        net.link(phone, b)
        net.pump()
        net.unlink(phone, b)
        a.edit(SyncKey.MEDIA, true)
        b.edit(SyncKey.CALLS, true)
        now += 60_000
        // Both changed the same two settings while apart: the later change wins everywhere, whichever side made it.
        b.edit(SyncKey.MEDIA, true)
        b.edit(SyncKey.MEDIA, false)
        a.edit(SyncKey.CALLS, true)
        a.edit(SyncKey.CALLS, false)
        net.pump()
        net.link(phone, b)
        net.pump()
        for (device in listOf(phone, a, b)) {
            assertEquals(device.name, false, device[SyncKey.MEDIA])
            assertEquals(device.name, false, device[SyncKey.CALLS])
            assertNull(device.sync.ui.value.row(SyncKey.MEDIA))
        }
    }

    @Test fun thePhoneRelaysOneMacsChangeToTheOther() {
        clear("phone", "a", "b")
        val net = Net()
        val phone = Device("phone", "OnePlus 11", net)
        val a = Device("a", "Work Mac", net)
        val b = Device("b", "Home Mac", net)
        net.link(phone, a)
        net.link(phone, b)
        net.pump()
        a.edit(SyncKey.REDUCE_MOTION, true)
        net.pump()
        assertEquals(true, phone[SyncKey.REDUCE_MOTION])
        assertEquals(true, b[SyncKey.REDUCE_MOTION])
        assertEquals(a.sync.record(SyncKey.REDUCE_MOTION), b.sync.record(SyncKey.REDUCE_MOTION))
        a.edit(SyncKey.CALLS, true)
        net.pump()
        assertEquals(true, b[SyncKey.CALLS])
        // Remote control, Mac actions and screen sharing are each device's own (DECISION 1).
        ControlSyncKeys.forEach { a.edit(it, true) }
        net.pump()
        ControlSyncKeys.forEach { key ->
            assertEquals(CONTROL_KEYS_SYNC, phone[key])
            assertEquals("never through a third device", false, b[key])
        }
    }

    /** What a device paired by link says stops here: not in an update, not in a snapshot, not after a restart. */
    @Test fun aLinkOnlyDeviceNeverChangesASettingOnAThird() {
        clear("phone", "a", "guest")
        val net = Net()
        val phone = Device("phone", "OnePlus 11", net)
        val linked = Device("guest", "Laptop", net)
        val a = Device("a", "Work Mac", net)
        phone.linkOnly += "guest"
        net.link(phone, a)
        net.link(phone, linked)
        net.pump()
        linked.edit(SyncKey.CALLS, true)
        net.pump()
        assertEquals(true, phone[SyncKey.CALLS])
        assertEquals(false, a[SyncKey.CALLS])
        // And nothing another device chose reaches it.
        a.edit(SyncKey.MEDIA, true)
        net.pump()
        assertEquals(true, phone[SyncKey.MEDIA])
        assertEquals(false, linked[SyncKey.MEDIA])
        // The phone starts again, forgets the link and meets the Mac: the record still knows where it came from.
        net.unlink(phone, a)
        net.unlink(phone, linked)
        val again = Device("phone", "OnePlus 11", net, phone.settings)
        net.link(again, a)
        net.pump()
        assertEquals(false, a[SyncKey.CALLS])
    }

    @Test fun theSharedRules() {
        val file = generateSequence(File("").absoluteFile) { it.parentFile }.map { File(it, "protocol/test-vectors/settings-sync-1.2.json") }.first(File::exists)
        val vectors = JSONObject(file.readText())
        fun cases(name: String) = vectors.getJSONArray(name).let { list -> List(list.length()) { list.getJSONObject(it) } }
        fun stamp(json: JSONObject) = SyncStamp(json.getLong("changedAt"), json.getLong("version"), json.getString("changedBy"))
        for (case in cases("catchUp")) {
            assertEquals(case.getString("name"), case.getBoolean("expect"), takesNewer(stamp(case.getJSONObject("local")), stamp(case.getJSONObject("remote")), case.getLong("settled")))
        }
        for (case in cases("passOn")) {
            val source = SyncSource.valueOf(case.getString("source").uppercase())
            assertEquals(case.getString("name"), case.getBoolean("expect"), maySend(SyncKey.from(case.getString("key"))!!, source, case.getBoolean("relays")))
        }
        val control = vectors.getJSONArray("controlKeys").let { list -> List(list.length()) { list.getString(it) } }
        assertEquals(control.toSet(), ControlSyncKeys.map { it.key }.toSet())
        assertEquals(vectors.getLong("futureLimitMs"), SETTINGS_FUTURE_LIMIT_MILLIS)
    }

    @Test fun aRecordFromFarInTheFutureIsNeitherStoredNorPassedOn() {
        clear("phone", "a", "b")
        val net = Net()
        val phone = Device("phone", "OnePlus 11", net)
        val a = Device("a", "Work Mac", net)
        net.link(phone, a)
        net.pump()
        now += SETTINGS_FUTURE_LIMIT_MILLIS + 60_000
        a.edit(SyncKey.REDUCE_MOTION, true)
        now -= SETTINGS_FUTURE_LIMIT_MILLIS + 60_000
        net.pump()
        assertEquals(false, phone[SyncKey.REDUCE_MOTION])
        assertTrue(net.log.any { it.from == "phone" && it.kind == SettingsSyncKinds.ERROR })
    }

    @Test fun anAdoptionNeverOverwritesAChoiceOnAMacWhoseSnapshotHasNotArrived() {
        clear("phone", "a", "b")
        val net = Net()
        val phone = Device("phone", "OnePlus 11", net)
        val a = Device("a", "Work Mac", net)
        val b = Device("b", "Home Mac", net)
        a.edit(SyncKey.MEDIA, true)
        now += 1_000
        b.edit(SyncKey.MEDIA, true)
        b.edit(SyncKey.MEDIA, false)
        // Both Macs connect at once; the phone (never chose) hears Work Mac first.
        net.link(phone, b)
        net.link(phone, a)
        val fromB = net.queue.filter { it.from == "b" }
        net.queue.removeAll(fromB)
        net.pump()
        fromB.forEach(net.queue::addLast)
        net.pump()
        // Home Mac chose last, so its value is the one everywhere, although the phone heard the other first.
        for (device in listOf(phone, a, b)) assertEquals(device.name, false, device[SyncKey.MEDIA])
    }

    @Test fun aSettingKeptOnThisPhoneShowsTheDifferenceUntilItIsShared() {
        clear("phone", "mac")
        val net = Net()
        val phone = Device("phone", "OnePlus 11", net)
        val mac = Device("mac", "Work Mac", net)
        phone.sync.setPinned(SyncKey.LINKS, true)
        net.link(phone, mac)
        net.pump()
        assertFalse(net.log.first { it.from == "phone" && it.kind == SettingsSyncKinds.SNAPSHOT }.payload.getJSONObject("records").has("feature.links"))
        mac.edit(SyncKey.LINKS, true)
        net.pump()
        assertEquals(false, phone[SyncKey.LINKS])
        val row = phone.sync.ui.value.row(SyncKey.LINKS)!!
        assertTrue(row.pinned)
        assertEquals(listOf("Work Mac" to true), row.there)
        // Shared again: this phone takes the others' value, not the other way round.
        phone.sync.setPinned(SyncKey.LINKS, false)
        net.pump()
        assertEquals(true, phone[SyncKey.LINKS])
        assertEquals(true, mac[SyncKey.LINKS])
        assertNull(phone.sync.ui.value.row(SyncKey.LINKS))
        // Apply to all from a pinned setting makes its value everyone's and ends the pin.
        phone.sync.setPinned(SyncKey.LINKS, true)
        phone.edit(SyncKey.LINKS, false)
        net.pump()
        assertEquals(true, mac[SyncKey.LINKS])
        phone.sync.applyToAll(SyncKey.LINKS)
        net.pump()
        assertEquals(false, mac[SyncKey.LINKS])
        assertTrue(phone.sync.switches.value.excluded.isEmpty())
    }

    // MARK: The device list (accounts-contract A6)

    /** What the core does with the signed records, without the signatures: one store, every listed device reads it. */
    private inner class FakeList {
        val members = LinkedHashMap<String, Device>()
        val away = HashSet<String>()
        private val records = LinkedHashMap<String, JSONObject>()
        private val own = LinkedHashMap<String, JSONObject>()

        fun join(device: Device) {
            members[device.id] = device
            device.sync.list = object : ListSettings {
                override fun on() = true
                override fun others() = members.keys - device.id
                override fun name(deviceId: String) = members[deviceId]?.name
                override fun data() = JSONObject().put("settings", JSONObject(records.toMap())).put("own", JSONObject(own.toMap()))
                override fun put(values: Map<String, Any>) {
                    values.forEach { (key, value) ->
                        val old = records[key]
                        val at = maxOf(now, (old?.getLong("changedAt") ?: 0) + 1)
                        records[key] = JSONObject().put("value", value).put("changedAt", at).put("version", (old?.getLong("version") ?: 0) + 1).put("deviceId", device.id)
                    }
                    changed()
                }
                override fun keep(values: Map<String, Any>) {
                    own[device.id] = JSONObject().put("keeps", JSONObject(values))
                    changed()
                }
            }
            device.sync.listChanged()
        }

        fun changed() = members.values.filter { it.id !in away }.forEach { it.sync.listChanged() }
        fun value(key: SyncKey): Any? = records[key.key]?.get("value")
        fun keys(): Set<String> = records.keys
    }

    @Test fun aSignedChangeReachesEveryListedDeviceAndNobodyElse() {
        clear("phone", "a", "b", "other")
        val net = Net()
        val phone = Device("phone", "OnePlus 11", net)
        val a = Device("a", "Work Mac", net)
        val b = Device("b", "Home Mac", net)
        val other = Device("other", "Old Mac", net)
        val list = FakeList()
        listOf(phone, a, b).forEach(list::join)
        // Only paired with the phone, and not on the list.
        net.link(phone, other)
        net.pump()
        // The Macs are not paired with each other at all.
        a.edit(SyncKey.CALLS, true)
        a.edit(SyncKey.SCREEN, true)
        net.pump()
        assertEquals(true, phone[SyncKey.CALLS])
        assertEquals(true, b[SyncKey.CALLS])
        assertEquals("a listed change goes to listed devices only", false, other[SyncKey.CALLS])
        assertTrue("control settings are never signed", ControlSyncKeys.none { it.key in list.keys() })
        // And a device outside the list changes the one it is paired with, no other.
        other.edit(SyncKey.MEDIA, true)
        net.pump()
        assertEquals(true, phone[SyncKey.MEDIA])
        assertEquals(false, b[SyncKey.MEDIA])
        assertNull(list.value(SyncKey.MEDIA))
    }

    @Test fun aListedDeviceThatWasAwayCatchesUpAndAKeptValueShows() {
        clear("a", "b")
        val net = Net()
        val a = Device("a", "Work Mac", net)
        val b = Device("b", "Home Mac", net)
        val list = FakeList()
        listOf(a, b).forEach(list::join)
        list.away += "b"
        a.edit(SyncKey.CALLS, true)
        a.edit(SyncKey.MEDIA, true)
        now += 3_600_000
        list.away -= "b"
        list.changed()
        assertEquals(true, b[SyncKey.CALLS])
        // Only on this device: the others see the difference, and Apply to all there leaves it alone.
        b.sync.setPinned(SyncKey.MEDIA, true)
        b.edit(SyncKey.MEDIA, false)
        assertEquals(true, a[SyncKey.MEDIA])
        assertEquals(listOf("Home Mac" to false), a.sync.ui.value.row(SyncKey.MEDIA)!!.there)
        a.sync.applyToAll(SyncKey.MEDIA)
        assertEquals(false, b[SyncKey.MEDIA])
        b.sync.setPinned(SyncKey.MEDIA, false)
        assertEquals(true, b[SyncKey.MEDIA])
        assertNull(a.sync.ui.value.row(SyncKey.MEDIA))
    }

    @Test fun aDeviceJustSetUpTakesTheListWithoutAQuestion() {
        clear("a", "new")
        val net = Net()
        val a = Device("a", "Work Mac", net)
        a.edit(SyncKey.CALLS, true)
        val list = FakeList()
        list.join(a)
        val new = Device("new", "New Mac", net)
        list.join(new)
        assertTrue(new.sync.ui.value.questions.isEmpty())
        assertEquals(true, new[SyncKey.CALLS])
        assertEquals("nothing of its own goes out", setOf(SyncKey.CALLS.key), list.keys())
    }

    @Test fun joiningTheListAsksOnce() {
        clear("a", "b")
        val net = Net()
        val a = Device("a", "Work Mac", net)
        val b = Device("b", "Home Mac", net)
        a.edit(SyncKey.CALLS, true)
        b.edit(SyncKey.MEDIA, true)
        val list = FakeList()
        list.join(a)
        assertEquals("the first device brings its choices", true, list.value(SyncKey.CALLS))
        list.join(b)
        assertEquals(listOf(SyncQuestion.LIST), b.sync.ui.value.questions.map { it.deviceId })
        assertEquals("nothing moves before the answer", false, b[SyncKey.CALLS])
        assertNull(list.value(SyncKey.MEDIA))
        b.sync.answer(SyncQuestion.LIST, use = false)
        assertEquals(false, b[SyncKey.CALLS])
        assertEquals("what only this device chose goes to the others", true, a[SyncKey.MEDIA])
        assertEquals(listOf("Home Mac" to false), a.sync.ui.value.row(SyncKey.CALLS)!!.there)
        assertTrue(b.sync.ui.value.questions.isEmpty())
        // The app starts again: before the accounts part is there, nothing is forgotten, and it does not ask again.
        val again = Device("b", "Home Mac", net, b.settings)
        again.sync.localChanged()
        list.join(again)
        assertTrue(again.sync.ui.value.questions.isEmpty())
        assertEquals(false, again[SyncKey.CALLS])
        // A later change is taken as usual.
        now += 1_000
        a.edit(SyncKey.CALLS, false)
        a.edit(SyncKey.CALLS, true)
        assertEquals(true, b[SyncKey.CALLS])
    }

    /** Reduce motion and the folder options, which the phone fixed: passed on between the Macs, with no effect here. */
    @Test fun aSettingThePhoneFixedIsRelayedAndNeverAppliedOrSentBack() {
        val key = SyncKey.REDUCE_MOTION
        assertTrue(key in FixedSyncKeys)
        val store = object : SyncRecordStore {
            var saved: Map<SyncKey, SyncRecord>? = null
            override fun load() = saved
            override fun save(records: Map<SyncKey, SyncRecord>) { saved = LinkedHashMap(records) }
        }
        val phone = SettingsSyncEngine("phone", { now }, store, mapOf(key to RelayedSetting(key)))
        listOf("a", "b").forEach { mac ->
            phone.start(mac, "snapshot-$mac")
            phone.receiveSnapshot(mac, emptyMap(), emptyList())
        }
        val chosen = SyncRecord(true, now, 1, "a")
        val receipt = phone.receiveUpdate("a", mapOf(key to chosen), emptyList())!!
        assertEquals(listOf(key), receipt.applied)
        assertTrue("no activity here", receipt.changes.isEmpty())
        val out = phone.flush { "update" }
        assertEquals(setOf("b"), out.keys)
        assertEquals(mapOf(key to chosen), out.getValue("b").second.records)
        // The observer sees nothing to stamp, so nothing goes round again, and no difference is shown.
        assertFalse(phone.observeLocal())
        assertTrue(phone.flush { "again" }.isEmpty())
        assertTrue(phone.status().isEmpty())
    }

    @Test fun syncOffKeepsValuesAndOnAgainSendsAFreshSnapshot() {
        val (net, phone, mac) = pair()
        net.link(phone, mac)
        net.pump()
        mac.edit(SyncKey.PING, true)
        net.pump()
        phone.sync.setEnabled(false)
        mac.sync.peerChanged("phone")
        assertEquals(true, phone[SyncKey.PING])
        mac.edit(SyncKey.PING, false)
        now += 1
        net.pump()
        assertEquals(true, phone[SyncKey.PING])
        net.log.clear()
        phone.sync.setEnabled(true)
        mac.sync.peerChanged("phone")
        net.pump()
        assertEquals(2, net.kinds().count { it == SettingsSyncKinds.SNAPSHOT })
        // Both chose differently while sync was off: shown, not overwritten.
        assertEquals(true, phone[SyncKey.PING])
        assertEquals(listOf("Work Mac"), phone.sync.ui.value.row(SyncKey.PING)!!.differentOn)
    }

    @Test fun messagesAreIgnoredUnlessBothSidesSync() {
        val (net, phone, mac) = pair()
        mac.sync.setDeviceEnabled("phone", false)
        net.link(phone, mac)
        net.pump()
        assertTrue(net.log.isEmpty())
        val update = settingsPayload(mapOf(SyncKey.CALLS to SyncRecord(true, now, 1, "mac")), emptyList(), snapshot = false)
        assertEquals(SettingsSyncController.Receipt.IGNORED, phone.sync.receive("mac", SettingsSyncKinds.UPDATE, "m1", update.toString().toByteArray()))
        assertEquals(false, phone[SyncKey.CALLS])
    }

    @Test fun malformedAndFutureSchemasAreAnsweredWithAnError() {
        val (net, phone, mac) = pair()
        net.link(phone, mac)
        net.pump()
        net.log.clear()
        phone.sync.receive("mac", SettingsSyncKinds.UPDATE, "m1", "{schema:1}".toByteArray())
        phone.sync.receive("mac", SettingsSyncKinds.UPDATE, "m2", """{"schema":2,"records":{}}""".toByteArray())
        val errors = net.log.filter { it.kind == SettingsSyncKinds.ERROR }.map { it.payload.getString("code") }
        assertEquals(listOf(SettingsErrorCodes.INVALID_MESSAGE, SettingsErrorCodes.UNSUPPORTED_SCHEMA), errors)
        // invalid_message is only logged; unsupported_schema stops sync with that device for the session.
        net.queue.clear()
        mac.sync.receive("phone", SettingsSyncKinds.ERROR, "e1", settingsErrorPayload(SettingsErrorCodes.INVALID_MESSAGE).toString().toByteArray())
        mac.edit(SyncKey.BATTERY, true)
        net.pump()
        assertEquals(true, phone[SyncKey.BATTERY])
        mac.sync.receive("phone", SettingsSyncKinds.ERROR, "e2", settingsErrorPayload(SettingsErrorCodes.UNSUPPORTED_SCHEMA).toString().toByteArray())
        mac.edit(SyncKey.BATTERY, false)
        net.pump()
        assertEquals(true, phone[SyncKey.BATTERY])
    }

    @Test fun moreThanTwentyMessagesInTenSecondsAreDroppedAndAnsweredOnce() {
        val (net, phone, mac) = pair()
        net.link(phone, mac)
        net.pump()
        net.log.clear()
        // The snapshot and the ack already used 2 of the 20.
        repeat(25) { n ->
            val update = settingsPayload(mapOf(SyncKey.REDUCE_MOTION to SyncRecord(n % 2 == 0, now + n, 10L + n, "mac")), emptyList(), snapshot = false)
            phone.sync.receive("mac", SettingsSyncKinds.UPDATE, "r$n", update.toString().toByteArray())
        }
        assertEquals(1, net.log.count { it.kind == SettingsSyncKinds.ERROR && it.payload.getString("code") == SettingsErrorCodes.RATE_LIMITED })
        assertEquals(18, net.log.count { it.kind == SettingsSyncKinds.ACK })
        now += SETTINGS_RATE_WINDOW_MILLIS
        val late = settingsPayload(mapOf(SyncKey.REDUCE_MOTION to SyncRecord(true, now, 99, "mac")), emptyList(), snapshot = false)
        assertEquals(SettingsSyncController.Receipt.HANDLED, phone.sync.receive("mac", SettingsSyncKinds.UPDATE, "late", late.toString().toByteArray()))
    }

    @Test fun forgetRemovesTheDeviceSwitch() {
        val (_, phone, _) = pair()
        phone.sync.setDeviceEnabled("mac", false)
        assertFalse(phone.sync.advertised("mac"))
        phone.sync.forget("mac")
        assertTrue(phone.sync.advertised("mac"))
        assertTrue("mac" !in phone.sync.switches.value.devices)
    }

    @Test fun theFirstSyncBuildStampsStoredValuesAsChosen() {
        clear("upgrade")
        val net = Net()
        val settings = fakes().toMutableMap()
        settings[SyncKey.REDUCE_MOTION] = Fake(true, stored = true)
        settings[SyncKey.FOLDER_CONFLICT] = Fake("ask", stored = true)
        val phone = Device("phone", "OnePlus 11", net, settings, prefs = "upgrade")
        assertEquals(SyncRecord(true, 1, 1, "phone"), phone.sync.record(SyncKey.REDUCE_MOTION))
        assertEquals(SyncRecord("ask", 1, 1, "phone"), phone.sync.record(SyncKey.FOLDER_CONFLICT))
        assertEquals(SyncRecord(false, 0, 0, ""), phone.sync.record(SyncKey.CALLS))
        // Store-and-relay only: codes from messages has no setting on the phone.
        assertEquals(SyncRecord(false, 0, 0, ""), phone.sync.record(SyncKey.CODES))
        // A second start keeps the stamps (no new upgrade stamp).
        settings.getValue(SyncKey.CALLS).stored = true
        val again = Device("phone", "OnePlus 11", Net(), settings, prefs = "upgrade")
        assertEquals(SyncRecord(false, 0, 0, ""), again.sync.record(SyncKey.CALLS))
    }

    @Test fun aFeatureSwitchThePhoneOnlyStoresIsPassedOn() {
        clear("phone", "a", "b")
        val net = Net()
        val phone = Device("phone", "OnePlus 11", net)
        val macSettings = { fakes() + (SyncKey.CODES to Fake(false)) }
        val a = Device("a", "Work Mac", net, macSettings())
        val b = Device("b", "Home Mac", net, macSettings())
        net.link(phone, a)
        net.link(phone, b)
        net.pump()
        a.edit(SyncKey.CODES, true)
        net.pump()
        assertEquals(true, b[SyncKey.CODES])
        assertEquals(true, phone.sync.record(SyncKey.CODES)!!.value)
        // Nothing to show on the phone for a setting it does not have.
        assertTrue(phone.synced.isEmpty())
    }

    // MARK: First connect, ask once (Rahul, 2026-10-27)

    private fun newPhoneAndMac(): Triple<Net, Device, Device> {
        clear("phone", "mac")
        val net = Net()
        return Triple(net, Device("phone", "OnePlus 11", net, veteran = false), Device("mac", "Work Mac", net))
    }

    @Test fun aNewPhoneAsksAndUseTheseTakesTheMacsFeatures() {
        val (net, phone, mac) = newPhoneAndMac()
        mac.edit(SyncKey.CALLS, true)
        mac.edit(SyncKey.FOLDER_CONFLICT, "merge")
        net.link(phone, mac)
        net.pump()
        assertEquals(listOf(SyncQuestion("mac", "Work Mac")), phone.sync.ui.value.questions)
        assertTrue(mac.sync.ui.value.questions.isEmpty())
        // Nothing moved yet, either way.
        assertEquals(false, phone[SyncKey.CALLS])
        assertEquals("merge", mac[SyncKey.FOLDER_CONFLICT])
        phone.sync.answer("mac", use = true)
        net.pump()
        assertEquals(true, phone[SyncKey.CALLS])
        assertEquals("merge", phone[SyncKey.FOLDER_CONFLICT])
        assertTrue(phone.sync.ui.value.questions.isEmpty())
        assertEquals(SyncAnswers.USE, phone.answers.getString("mac", null))
        assertEquals(SyncAnswers.PEER, mac.answers.getString("phone", null))
        assertNull(phone.sync.ui.value.row(SyncKey.CALLS))
        assertNull(mac.sync.ui.value.row(SyncKey.CALLS))
        // From now on sync runs silently.
        mac.edit(SyncKey.REDUCE_MOTION, true)
        net.pump()
        assertEquals(true, phone[SyncKey.REDUCE_MOTION])
        net.unlink(phone, mac)
        net.link(phone, mac)
        net.pump()
        assertTrue(phone.sync.ui.value.questions.isEmpty())
    }

    @Test fun keepMineKeepsBothSidesAndShowsWhereTheyDiffer() {
        val (net, phone, mac) = newPhoneAndMac()
        phone.edit(SyncKey.FILES, true)
        mac.edit(SyncKey.CALLS, true)
        net.link(phone, mac)
        net.pump()
        phone.sync.answer("mac", use = false)
        net.pump()
        assertEquals(false, phone[SyncKey.CALLS])
        assertEquals(true, phone[SyncKey.FILES])
        // The Mac never took the phone's values either.
        assertEquals(false, mac[SyncKey.FILES])
        assertEquals(listOf("Work Mac"), phone.sync.ui.value.row(SyncKey.CALLS)!!.differentOn)
        assertEquals(listOf("OnePlus 11"), mac.sync.ui.value.row(SyncKey.FILES)!!.differentOn)
        assertEquals(SyncAnswers.KEEP, phone.answers.getString("mac", null))
        // The kept values nobody had chosen are pinned, so the next connect does not quietly take the other's.
        assertEquals(SyncRecord(false, 1, 1, "phone"), phone.sync.record(SyncKey.CALLS))
        assertEquals(SyncRecord(false, 1, 1, "mac"), mac.sync.record(SyncKey.FILES))
        net.unlink(phone, mac)
        net.link(phone, mac)
        net.pump()
        assertEquals(false, phone[SyncKey.CALLS])
        assertEquals(false, mac[SyncKey.FILES])
        assertEquals(listOf("Work Mac"), phone.sync.ui.value.row(SyncKey.CALLS)!!.differentOn)
        phone.sync.applyToAll(SyncKey.CALLS)
        net.pump()
        assertEquals(false, mac[SyncKey.CALLS])
        assertNull(phone.sync.ui.value.row(SyncKey.CALLS))
        // Live edits sync as usual after the answer.
        phone.edit(SyncKey.PING, true)
        net.pump()
        assertEquals(true, mac[SyncKey.PING])
    }

    @Test fun nothingToAskWhenNothingDiffers() {
        val (net, phone, mac) = newPhoneAndMac()
        net.link(phone, mac)
        net.pump()
        assertTrue(phone.sync.ui.value.questions.isEmpty())
        assertEquals(SyncAnswers.USE, phone.answers.getString("mac", null))
        mac.edit(SyncKey.MEDIA, true)
        net.pump()
        assertEquals(true, phone[SyncKey.MEDIA])
    }

    @Test fun whenBothAreNewThePhoneAsks() {
        clear("phone", "mac")
        val net = Net()
        val phone = Device("phone", "OnePlus 11", net, veteran = false)
        val mac = Device("mac", "Work Mac", net, veteran = false)
        mac.edit(SyncKey.LINKS, true)
        net.link(phone, mac)
        net.pump()
        assertEquals(listOf("mac"), phone.sync.ui.value.questions.map { it.deviceId })
        assertTrue(mac.sync.ui.value.questions.isEmpty())
    }

    @Test fun aQuestionLeftOpenIsAskedAgainNextTime() {
        val (net, phone, mac) = newPhoneAndMac()
        mac.edit(SyncKey.CALLS, true)
        net.link(phone, mac)
        net.pump()
        net.unlink(phone, mac)
        assertTrue(phone.sync.ui.value.questions.isEmpty())
        net.link(phone, mac)
        net.pump()
        assertEquals(listOf("mac"), phone.sync.ui.value.questions.map { it.deviceId })
    }

    @Test fun resetSettingsKeepsTheAnswerSoTheOthersChoicesComeBackSilently() {
        val (net, phone, mac) = newPhoneAndMac()
        mac.edit(SyncKey.CALLS, true)
        net.link(phone, mac)
        net.pump()
        phone.sync.answer("mac", use = false)
        net.pump()
        net.unlink(phone, mac)
        // Reset > Settings clears bridgey.sync and the settings, not the answers.
        context.getSharedPreferences("sync-test-phone", Context.MODE_PRIVATE).edit().clear().commit()
        val reset = Device("phone", "OnePlus 11", net, veteran = false)
        net.link(reset, mac)
        net.pump()
        assertTrue(reset.sync.ui.value.questions.isEmpty())
        assertEquals(true, reset[SyncKey.CALLS])
        // Nothing was pushed to the Mac.
        assertEquals(true, mac[SyncKey.CALLS])
    }

    @Test fun forgetClearsTheAnswer() {
        val (net, phone, mac) = newPhoneAndMac()
        net.link(phone, mac)
        net.pump()
        assertEquals(SyncAnswers.USE, phone.answers.getString("mac", null))
        net.unlink(phone, mac)
        phone.sync.forget("mac")
        assertNull(phone.answers.getString("mac", null))
    }

    @Test fun textMessagesTurnedOnByAMacWaitForTheSmsPermissionHere() {
        val (net, phone, mac) = pair()
        phone.settings.getValue(SyncKey.SMS).waiting = true
        net.link(phone, mac)
        net.pump()
        mac.edit(SyncKey.SMS, true)
        net.pump()
        assertEquals(true, phone[SyncKey.SMS])
        // The permission is this phone's to give: the one case that notifies.
        assertEquals(listOf(SyncKey.SMS), phone.turnedOn)
        assertEquals(listOf("OnePlus 11"), mac.sync.ui.value.row(SyncKey.SMS)!!.waitingOn)
    }

    @Test fun updateAllDevicesAutomaticallyIsPassedOn() {
        clear("phone", "a", "b")
        val net = Net()
        val phone = Device("phone", "OnePlus 11", net)
        val macSettings = { fakes() + (SyncKey.AUTO_UPDATE_ALL to Fake(false)) }
        val a = Device("a", "Work Mac", net, macSettings())
        val b = Device("b", "Home Mac", net, macSettings())
        net.link(phone, a)
        net.link(phone, b)
        net.pump()
        a.edit(SyncKey.AUTO_UPDATE_ALL, true)
        net.pump()
        assertEquals(true, b[SyncKey.AUTO_UPDATE_ALL])
        assertEquals(true, phone.sync.record(SyncKey.AUTO_UPDATE_ALL)!!.value)
    }

    @Test fun updateAllDevicesAutomaticallyFollowsTheChannelUntilAChoiceSyncs() {
        clear("phone", "mac")
        val net = Net()
        // The phone is on Beta (on by default), the Mac on Stable (off by default); nobody chose yet.
        val phoneAuto = Following(defaultOn = true)
        val macAuto = Following(defaultOn = false)
        val phone = Device("phone", "OnePlus 11", net, fakes() + (SyncKey.AUTO_UPDATE_ALL to phoneAuto))
        val mac = Device("mac", "Work Mac", net, fakes() + (SyncKey.AUTO_UPDATE_ALL to macAuto))
        net.link(phone, mac)
        net.pump()
        net.log.clear()
        // A channel change moves the default, which is not a choice: nothing is sent and nothing becomes chosen.
        phoneAuto.defaultOn = false
        phone.sync.localChanged()
        net.pump()
        assertTrue(net.kinds().isEmpty())
        assertNull(phoneAuto.choice)
        assertNull(macAuto.choice)
        assertFalse(phone.sync.record(SyncKey.AUTO_UPDATE_ALL)!!.chosen)
        // The Mac's person turns it off, the same value its default already had: still a choice, and it syncs.
        mac.edit(SyncKey.AUTO_UPDATE_ALL, false)
        net.pump()
        assertEquals(false, macAuto.choice)
        assertEquals("a synced value counts as the phone's own choice", false, phoneAuto.choice)
        assertEquals(1, phoneAuto.writes)
        // The phone's channel default can no longer turn it on.
        phoneAuto.defaultOn = true
        assertEquals(false, phone[SyncKey.AUTO_UPDATE_ALL])
        // And the phone's own choice goes the other way.
        phone.edit(SyncKey.AUTO_UPDATE_ALL, true)
        net.pump()
        assertEquals(true, macAuto.choice)
    }

    @Test fun anUnchosenUpdateAllSettingIsNeverAppliedAsAChoice() {
        clear("phone", "mac")
        val net = Net()
        val phoneAuto = Following(defaultOn = true)
        val macAuto = Following(defaultOn = false)
        val phone = Device("phone", "OnePlus 11", net, fakes() + (SyncKey.AUTO_UPDATE_ALL to phoneAuto))
        val mac = Device("mac", "Work Mac", net, fakes() + (SyncKey.AUTO_UPDATE_ALL to macAuto))
        net.link(phone, mac)
        net.pump()
        phone.sync.localChanged()
        mac.sync.localChanged()
        net.pump()
        assertNull(phoneAuto.choice)
        assertNull(macAuto.choice)
        assertEquals(0, phoneAuto.writes + macAuto.writes)
    }

    /** A new phone on Beta (on by default) meets a Mac; [macChoice] null: the Mac follows Stable (off by default). */
    private inner class AutoPair(macChoice: Boolean?) {
        init { clear("phone", "mac") }
        val net = Net()
        val phoneAuto = Following(defaultOn = true)
        val macAuto = Following(defaultOn = false, choice = macChoice)
        val phone = Device("phone", "OnePlus 11", net, fakes() + (SyncKey.AUTO_UPDATE_ALL to phoneAuto), veteran = false)
        val mac = Device("mac", "Work Mac", net, fakes() + (SyncKey.AUTO_UPDATE_ALL to macAuto))
    }

    @Test fun aFirstConnectNeverAsksAboutUpdateAllWhenEachDeviceFollowsItsChannel() {
        val pair = AutoPair(macChoice = null)
        val (net, phone, mac) = Triple(pair.net, pair.phone, pair.mac)
        net.link(phone, mac)
        net.pump()
        // On here and off there, but nobody chose: each follows its own channel, so there is nothing to ask or show.
        assertTrue(phone.sync.ui.value.questions.isEmpty())
        assertNull(phone.sync.ui.value.row(SyncKey.AUTO_UPDATE_ALL))
        assertNull(mac.sync.ui.value.row(SyncKey.AUTO_UPDATE_ALL))
        assertNull(pair.phoneAuto.choice)
        assertNull(pair.macAuto.choice)
    }

    @Test fun useTheseTakesTheMacsUpdateAllChoice() {
        val pair = AutoPair(macChoice = false)
        val (net, phone, mac) = Triple(pair.net, pair.phone, pair.mac)
        net.link(phone, mac)
        net.pump()
        assertEquals(listOf("mac"), phone.sync.ui.value.questions.map { it.deviceId })
        phone.sync.answer("mac", use = true)
        net.pump()
        assertEquals("the Mac's choice is the phone's choice now", false, pair.phoneAuto.choice)
        assertNull(phone.sync.ui.value.row(SyncKey.AUTO_UPDATE_ALL))
    }

    @Test fun keepMineAndApplyToAllMakeAFollowedUpdateAllSettingAChoice() {
        val pair = AutoPair(macChoice = false)
        val (net, phone, mac) = Triple(pair.net, pair.phone, pair.mac)
        net.link(phone, mac)
        net.pump()
        phone.sync.answer("mac", use = false)
        net.pump()
        // Keep mine: what the phone did (on, from Beta) is its choice now, so a later channel change cannot move it.
        assertEquals(true, pair.phoneAuto.choice)
        assertEquals(SyncRecord(true, 1, 1, "phone"), phone.sync.record(SyncKey.AUTO_UPDATE_ALL))
        assertEquals(false, pair.macAuto.choice)
        assertEquals(listOf("Work Mac"), phone.sync.ui.value.row(SyncKey.AUTO_UPDATE_ALL)!!.differentOn)
        phone.sync.applyToAll(SyncKey.AUTO_UPDATE_ALL)
        net.pump()
        assertEquals(true, pair.macAuto.choice)
        assertNull(phone.sync.ui.value.row(SyncKey.AUTO_UPDATE_ALL))
    }

    @Test fun applyToAllFromAFollowedUpdateAllSettingSendsWhatItDoesNowAndChoosesIt() {
        clear("phone", "mac")
        val net = Net()
        val phoneAuto = Following(defaultOn = false)
        val macAuto = Following(defaultOn = false)
        val phone = Device("phone", "OnePlus 11", net, fakes() + (SyncKey.AUTO_UPDATE_ALL to phoneAuto))
        val mac = Device("mac", "Work Mac", net, fakes() + (SyncKey.AUTO_UPDATE_ALL to macAuto))
        net.link(phone, mac)
        net.pump()
        // The phone moves to Nightly after its record was made: Apply to all sends on, not the record's old off.
        phoneAuto.defaultOn = true
        phone.sync.applyToAll(SyncKey.AUTO_UPDATE_ALL)
        net.pump()
        assertEquals(true, phoneAuto.choice)
        assertEquals(true, macAuto.choice)
    }

    @Test fun connectAwayOnByDefaultIsNeitherSentNorShownAsDifferent() {
        clear("phone", "mac")
        val net = Net()
        // Both on by default, nobody chose; and a Mac from before still holds the old default (off, never chosen).
        val phoneAway = Following(defaultOn = true)
        val macAway = Following(defaultOn = true)
        val phone = Device("phone", "OnePlus 11", net, fakes() + (SyncKey.CONNECT_AWAY to phoneAway), veteran = false)
        val mac = Device("mac", "Work Mac", net, fakes() + (SyncKey.CONNECT_AWAY to macAway))
        net.link(phone, mac)
        net.pump()
        net.log.clear()
        phone.sync.localChanged()
        mac.sync.localChanged()
        net.pump()
        assertTrue(net.kinds().isEmpty())
        assertTrue(phone.sync.ui.value.questions.isEmpty())
        assertNull(phone.sync.ui.value.row(SyncKey.CONNECT_AWAY))
        assertNull(mac.sync.ui.value.row(SyncKey.CONNECT_AWAY))
        assertFalse(phone.sync.record(SyncKey.CONNECT_AWAY)!!.chosen)
        assertEquals(0, phoneAway.writes + macAway.writes)
        assertNull(phoneAway.choice)
        // An explicit off on the Mac is a choice: it syncs, and the phone keeps it as its own.
        mac.edit(SyncKey.CONNECT_AWAY, false)
        net.pump()
        assertEquals(false, phoneAway.choice)
        assertEquals(false, phone[SyncKey.CONNECT_AWAY])
    }

    @Test fun connectAwayOnByDefaultIsNotDifferentFromAnOlderBuildsUnchosenOff() {
        clear("phone", "mac")
        val net = Net()
        val phoneAway = Following(defaultOn = true)
        val phone = Device("phone", "OnePlus 11", net, fakes() + (SyncKey.CONNECT_AWAY to phoneAway))
        val mac = Device("mac", "Work Mac", net, fakes() + (SyncKey.CONNECT_AWAY to Fake(false)))
        net.link(phone, mac)
        net.pump()
        assertNull(phone.sync.ui.value.row(SyncKey.CONNECT_AWAY))
        assertNull(phoneAway.choice)
        assertEquals(true, phone[SyncKey.CONNECT_AWAY])
    }

    @Test fun codesFromEmailIsOnUntilChosenAndSyncsUnderItsKey() {
        assertEquals("codes.email", SyncKey.EMAIL_CODES.key)
        assertEquals(true, SyncKey.EMAIL_CODES.default)
        // Appended after the folder switches, so earlier keys and tokens keep their order.
        assertEquals(SyncKey.EMAIL_CODES, SyncKey.entries.last())
        assertEquals(SyncKey.FOLDER_INCLUDE_SYSTEM, SyncKey.entries[SyncKey.entries.size - 2])
        assertEquals(28, SyncKey.entries.size)
        clear("phone", "mac")
        val net = Net()
        val phoneEmail = Following(defaultOn = true)
        val macEmail = Following(defaultOn = true)
        val phone = Device("phone", "OnePlus 11", net, fakes() + (SyncKey.EMAIL_CODES to phoneEmail), veteran = false)
        val mac = Device("mac", "Work Mac", net, fakes() + (SyncKey.EMAIL_CODES to macEmail))
        net.link(phone, mac)
        net.pump()
        net.log.clear()
        // Nobody chose: the default is not a choice, so nothing is sent and nothing shows as different.
        phone.sync.localChanged()
        mac.sync.localChanged()
        net.pump()
        assertTrue(net.kinds().isEmpty())
        assertNull(phone.sync.ui.value.row(SyncKey.EMAIL_CODES))
        assertFalse(phone.sync.record(SyncKey.EMAIL_CODES)!!.chosen)
        assertEquals(0, phoneEmail.writes + macEmail.writes)
        // Turned off on the Mac: a choice, and the phone keeps it as its own. No permission is asked for.
        now = 1_000
        mac.edit(SyncKey.EMAIL_CODES, false)
        net.pump()
        assertEquals(false, phoneEmail.choice)
        assertEquals(false, phone[SyncKey.EMAIL_CODES])
        assertTrue(phone.turnedOn.isEmpty() && mac.turnedOn.isEmpty())
        // And back on from the phone.
        now = 2_000
        phone.edit(SyncKey.EMAIL_CODES, true)
        net.pump()
        assertEquals(true, macEmail.choice)
        assertEquals(phone.sync.record(SyncKey.EMAIL_CODES), mac.sync.record(SyncKey.EMAIL_CODES))
    }

    @Test fun activityDetailRoundTrips() {
        val changes = listOf(SyncChange(SyncKey.REDUCE_MOTION, false), SyncChange(SyncKey.FOLDER_DESTINATION, "fixed"), SyncChange(SyncKey.CALLS, true))
        val detail = SyncDetail.encode(changes)
        assertEquals("folder_destination=2,reduce_motion=0,calls=1", detail)
        assertEquals(listOf(changes[1], changes[0], changes[2]), SyncDetail.decode(detail))
        assertEquals(28, SyncDetail.decode(SyncDetail.encode(SyncKey.entries.map { SyncChange(it, it.default) })).size)
        assertTrue(SyncDetail.decode("calls=1,evil text").isEmpty())
    }
}
