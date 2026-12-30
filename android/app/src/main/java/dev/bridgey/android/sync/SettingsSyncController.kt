package dev.bridgey.android.sync

import android.content.SharedPreferences
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import org.json.JSONObject

/** The two sync switches, on this device only. */
data class SyncSwitches(
    /** Settings > General > Sync settings with paired devices. On by default, fresh installs too (8.4). */
    val enabled: Boolean = true,
    /** Each device page's "Sync settings with this device"; absent means on. */
    val devices: Map<String, Boolean> = emptyMap(),
    /** Only on this phone: the value here is not sent, and others' changes do not reach it. */
    val excluded: Set<SyncKey> = emptySet(),
) {
    fun on(deviceId: String): Boolean = enabled && devices[deviceId] != false
}

/** One setting's sync line in Settings, with device names. */
data class SyncRowStatus(
    val waitingHere: Boolean = false,
    val differentOn: List<String> = emptyList(),
    val waitingOn: List<String> = emptyList(),
    val pinned: Boolean = false,
    /** While a value differs: what it is here, and on each device that said, by name. */
    val here: Any? = null,
    val there: List<Pair<String, Any>> = emptyList(),
)

/** A first-connect question waiting for the person: "Use the same settings as <device>?", or as all devices on the list. */
data class SyncQuestion(val deviceId: String, val deviceName: String) {
    val forList: Boolean get() = deviceId == LIST

    companion object { const val LIST = "list" }
}

/**
 * The device list, as the accounts part runs it (accounts-contract.md A10). It calls [SettingsSyncController.listChanged]
 * whenever `settings`, `own` or who is listed changes, and once at launch. Every call here may come on the main thread:
 * [data] answers from what is already read, and [put] and [keep] return at once and do their work after.
 */
interface ListSettings {
    /** This device is on a list. */
    fun on(): Boolean
    /** The other devices on it. */
    fun others(): Collection<String>
    fun name(deviceId: String): String?
    /** The core's answer to `data`, or null when it cannot say now. */
    fun data(): JSONObject?
    /** `settings.put`: signs and sends these values. */
    fun put(values: Map<String, Any>)
    /** `own.put` with these `keeps`, beside the name, switches and apps the accounts part writes there. */
    fun keep(values: Map<String, Any>)
    /** This device is asking to join a list, which soon settles what one device alone would ask. */
    fun joining(): Boolean = false
}

/** What Settings and the device pages show about sync. */
data class SyncUiState(
    val switches: SyncSwitches = SyncSwitches(),
    /** Open first-connect questions, oldest first. */
    val questions: List<SyncQuestion> = emptyList(),
    val rows: Map<SyncKey, SyncRowStatus> = emptyMap(),
    /** Connected devices whose latest features.update shows sync off (or an older build): "Off on <device>". */
    val offOn: Set<String> = emptySet(),
) {
    /** Whether the setting takes part in sync at all: it can be kept on this phone, and may show a mark. */
    fun syncs(key: SyncKey): Boolean = switches.enabled && key !in LocalOnlySyncKeys
    fun row(key: SyncKey): SyncRowStatus? = rows[key]?.takeIf { switches.enabled }
}

/**
 * Settings sync on the phone: the stored records and switches (`bridgey.sync`), when snapshots and updates go to
 * each Mac, what arrives from them, and what Settings shows. The coordinator owns the sessions and calls in; the
 * rules live in [SettingsSyncEngine].
 */
class SettingsSyncController(
    private val preferences: SharedPreferences,
    /** First-connect answers, apart from [preferences] so Reset > Settings keeps them (`bridgey.sync.answers`). */
    private val answerPreferences: SharedPreferences,
    private val localDeviceId: String,
    private val scope: CoroutineScope,
    private val clock: () -> Long = System::currentTimeMillis,
    private val debounceMillis: Long = SETTINGS_DEBOUNCE_MILLIS,
    /** When both devices are new, the phone asks; tests play a Mac with false. */
    private val isPhone: Boolean = true,
) {
    /** The coordinator's side: sessions, names and the peer's latest feature map. */
    interface Transport {
        fun send(deviceId: String, kind: String, payload: JSONObject, messageId: String): Boolean
        fun peerName(deviceId: String): String?
        /** Connected and authenticated devices. */
        fun connected(): Collection<String>
        /** The device's latest features.update shows settings_sync_draft1 true. */
        fun remoteOn(deviceId: String): Boolean
        /** A device of one's own in full: not paired by link, not a server, not a guest. */
        fun relaysWith(deviceId: String): Boolean = true
    }

    /** What a received settings.* message means for the session. */
    enum class Receipt { HANDLED, IGNORED }

    @Volatile var transport: Transport? = null

    /** The signed way between devices on one list; null without the accounts part. Set it once its stored state is read, then call [listChanged]. */
    @Volatile var list: ListSettings? = null
    @Volatile private var listed = ListedSettings(emptyMap(), emptyMap())
    @Volatile private var listAsking = false
    private var keepsSent: Map<SyncKey, Any>? = null

    /** A device's snapshot or update changed settings here: one activity item. */
    @Volatile var onSynced: (deviceId: String, deviceName: String, changes: List<SyncChange>) -> Unit = { _, _, _ -> }

    /** A device turned a feature on here that needs a permission on this phone: the only notification sync posts. */
    @Volatile var onNeedsPermission: (deviceId: String, deviceName: String, key: SyncKey) -> Unit = { _, _, _ -> }

    /** A switch changed: the coordinator sends features.update again. */
    @Volatile var onSwitchesChanged: () -> Unit = {}

    /** Diagnostics: event names, codes and counts only. */
    @Volatile var diagnostics: (event: String, outcome: String?, deviceId: String?) -> Unit = { _, _, _ -> }

    private val mutableSwitches = MutableStateFlow(loadSwitches())
    val switches: StateFlow<SyncSwitches> = mutableSwitches.asStateFlow()
    private val mutableUi = MutableStateFlow(SyncUiState(mutableSwitches.value))
    val ui: StateFlow<SyncUiState> = mutableUi.asStateFlow()

    @Volatile private var engine: SettingsSyncEngine? = null
    private var settings: Map<SyncKey, SyncedSetting> = emptyMap()
    private val lock = Any()
    private var flushJob: Job? = null
    private val rate = HashMap<String, ArrayDeque<Long>>()
    private val rateWarned = HashMap<String, Long>()
    private val stopped = HashSet<String>()

    /** Starts syncing with the settings this phone has. Call once, before sessions start. */
    fun attach(settings: Map<SyncKey, SyncedSetting>) = synchronized(lock) {
        this.settings = settings
        engine = SettingsSyncEngine(
            localDeviceId, clock, PreferencesStore(), settings, { mutableSwitches.value.excluded }, AnswerStore(), isPhone,
            // On a list, only signed changes are passed on, and the core does that.
            relaysWith = { list?.on() != true && transport?.relaysWith(it) ?: false },
            listed = { id -> list?.let { it.on() && id in it.others() } == true },
        )
        publish()
    }

    fun record(key: SyncKey): SyncRecord? = engine?.record(key)

    /** settings_sync_draft1 for [deviceId]'s features.update. */
    fun advertised(deviceId: String): Boolean = engine != null && mutableSwitches.value.on(deviceId)

    fun setEnabled(enabled: Boolean) {
        preferences.edit().putBoolean(KEY_ENABLED, enabled).apply()
        mutableSwitches.value = mutableSwitches.value.copy(enabled = enabled)
        switchesChanged()
        listChanged()
    }

    /** Only on this phone: on, the value here stays here; off, this phone takes the others' value. */
    fun setPinned(key: SyncKey, pinned: Boolean) {
        val current = engine ?: return
        val before = mutableSwitches.value.excluded
        if (pinned == key in before) return
        setExcluded(if (pinned) before + key else before - key)
        if (!pinned) {
            current.rejoin(key)
            if (list?.on() == true) listed.records[key]?.let { current.takeAllListed(mapOf(key to it)) }
        }
        diagnostics(if (pinned) "kept_here" else "shared_again", key.token, null)
        scheduleFlush(immediately = true)
        listChanged()
    }

    private fun setExcluded(keys: Set<SyncKey>) {
        preferences.edit().putStringSet(KEY_EXCLUDED, keys.mapTo(HashSet()) { it.key }).apply()
        mutableSwitches.value = mutableSwitches.value.copy(excluded = keys)
    }

    fun setDeviceEnabled(deviceId: String, enabled: Boolean) {
        preferences.edit().putBoolean(KEY_DEVICE_PREFIX + deviceId, enabled).apply()
        mutableSwitches.value = mutableSwitches.value.copy(devices = mutableSwitches.value.devices + (deviceId to enabled))
        switchesChanged()
    }

    /** Forget device: its switch, its first-connect answer and its session state go. */
    fun forget(deviceId: String) {
        preferences.edit().remove(KEY_DEVICE_PREFIX + deviceId).apply()
        mutableSwitches.value = mutableSwitches.value.copy(devices = mutableSwitches.value.devices - deviceId)
        engine?.forget(deviceId)
        sessionEnded(deviceId)
    }

    /** The person answered "Use the same settings as <device>?" ([use]: Use these; else Keep mine). */
    fun answer(deviceId: String, use: Boolean) {
        if (deviceId == SyncQuestion.LIST) return answerList(use)
        val current = engine ?: return
        val receipt = current.answer(deviceId, use) ?: return
        diagnostics("first_connect", if (use) SyncAnswers.USE else SyncAnswers.KEEP, deviceId)
        reportChanges(current, deviceId, receipt.changes)
        scheduleFlush(immediately = true)
        publish()
    }

    /** A synced setting may have changed here (Settings, setup, shortcuts): stamp it and send it after 500 ms. */
    fun localChanged() {
        val current = engine ?: return
        if (current.observeLocal()) {
            scheduleFlush(immediately = false)
            listChanged()
        }
        publish()
    }

    /**
     * The list's settings, what a device keeps, or who is listed changed; or something here did. Takes what is new, sends
     * what the person chose here since, and says what this phone keeps different.
     */
    @Synchronized fun listChanged() {
        val current = engine ?: return
        // No accounts part, or not started yet: that says nothing about the list.
        val link = list ?: return
        if (!link.on()) {
            // Off the list: every value stays. Joining one again asks again.
            if (preferences.contains(KEY_LIST_SEEN)) preferences.edit().remove(KEY_LIST_SEEN).apply()
            listed = ListedSettings(emptyMap(), emptyMap())
            listAsking = false
            keepsSent = null
            publish()
            return
        }
        listed = link.data()?.let { ListedSettings.read(it) } ?: return
        if (!mutableSwitches.value.enabled) return publish()
        val seen = seenOnList()
        if (seen == null) {
            // The first time on this list. Nothing that differs, or nothing chosen here yet: no question.
            listAsking = !current.untouched() && current.keeps(listed.records).keys.any { it !in mutableSwitches.value.excluded }
            if (listAsking) return publish()
        }
        val fresh = listed.records.filter { (key, record) -> seen?.get(key.key) != stamp(record) }
        val now = clock()
        val changes = current.takeListed(fresh, first = seen == null) { now - it.changedAt > SETTINGS_LATE_MILLIS }
        saveSeen()
        fresh.entries.filter { (key, _) -> changes.any { it.key == key } }.groupBy { it.value.deviceId }.minus(localDeviceId).forEach { (device, records) ->
            reportChanges(current, device, changes.filter { change -> records.any { it.key == change.key } })
        }
        shareWithList(current, link)
        publish()
    }

    private fun shareWithList(current: SettingsSyncEngine, link: ListSettings) {
        current.unsentTo(listed.records).takeIf { it.isNotEmpty() }?.let { values -> link.put(values.mapKeys { it.key.key }) }
        val keeps = current.keeps(listed.records)
        if (keeps != keepsSent) {
            keepsSent = keeps
            link.keep(keeps.mapKeys { it.key.key })
        }
    }

    /** "Use the same settings as your other devices?" */
    @Synchronized private fun answerList(use: Boolean) {
        val current = engine ?: return
        val link = list?.takeIf { it.on() && listAsking } ?: return
        listAsking = false
        diagnostics("first_connect", if (use) SyncAnswers.USE else SyncAnswers.KEEP, null)
        if (use) current.takeAllListed(listed.records) else current.keepAgainst(listed.records)
        saveSeen()
        shareWithList(current, link)
        scheduleFlush(immediately = true)
        publish()
    }

    private fun stamp(record: ListedRecord) = "${record.changedAt}.${record.version}.${record.deviceId}"

    /** The signed records already dealt with here, or null before the first time on this list. */
    private fun seenOnList(): Map<String, String>? = preferences.getString(KEY_LIST_SEEN, null)?.let { text ->
        runCatching { JSONObject(text).let { json -> json.keys().asSequence().associateWith { json.optString(it) } } }.getOrNull()
    }

    private fun saveSeen() {
        val json = JSONObject()
        listed.records.forEach { (key, record) -> json.put(key.key, stamp(record)) }
        preferences.edit().putString(KEY_LIST_SEEN, json.toString()).apply()
    }

    /** A permission may have changed: the waiting list goes to the Macs when it differs. */
    fun permissionsChanged() {
        scheduleFlush(immediately = true)
        publish()
    }

    /** Apply to all: this phone's value goes to every Mac that syncs. */
    fun applyToAll(key: SyncKey) {
        val current = engine ?: return
        if (key in mutableSwitches.value.excluded) setExcluded(mutableSwitches.value.excluded - key)
        current.applyToAll(key)
        diagnostics("apply_to_all", key.token, null)
        scheduleFlush(immediately = true)
        listChanged()
        publish()
    }

    /** The device's features.update arrived, or a switch changed: start or stop syncing with it. */
    fun peerChanged(deviceId: String) {
        val current = engine ?: return
        val link = transport ?: return
        val available = deviceId in link.connected() && advertised(deviceId) && link.remoteOn(deviceId) && deviceId !in synchronized(lock) { stopped }
        when {
            available && !current.isActive(deviceId) -> {
                val messageId = UUID.randomUUID().toString()
                val snapshot = current.start(deviceId, messageId)
                send(deviceId, SettingsSyncKinds.SNAPSHOT, settingsPayload(snapshot, snapshot = true), messageId)
                diagnostics("snapshot_sent", "${snapshot.records.size}", deviceId)
            }
            !available && current.isActive(deviceId) -> current.stop(deviceId)
        }
        publish()
    }

    fun sessionEnded(deviceId: String) {
        engine?.stop(deviceId)
        synchronized(lock) {
            stopped.remove(deviceId)
            rate.remove(deviceId)
            rateWarned.remove(deviceId)
        }
        publish()
    }

    /**
     * A decrypted settings.* plaintext from [deviceId]. Ignored unless both sides advertise the key; over the rate
     * limit it is dropped (answered rate_limited once per window). Malformed payloads are answered settings.error.
     */
    fun receive(deviceId: String, kind: String, messageId: String, plaintext: ByteArray): Receipt {
        val current = engine ?: return Receipt.IGNORED
        if (!current.isActive(deviceId)) return Receipt.IGNORED
        if (!allow(deviceId)) return Receipt.IGNORED
        when (kind) {
            SettingsSyncKinds.SNAPSHOT, SettingsSyncKinds.UPDATE -> receiveRecords(current, deviceId, kind, messageId, plaintext)
            SettingsSyncKinds.ACK -> decodeSettingsAck(plaintext)?.let { current.receiveAck(deviceId, it) }
            SettingsSyncKinds.ERROR -> {
                val code = decodeSettingsError(plaintext) ?: return Receipt.IGNORED
                // Only a schema the Mac cannot read stops sync (until the next session); the others are logged.
                if (code == SettingsErrorCodes.UNSUPPORTED_SCHEMA) {
                    synchronized(lock) { stopped += deviceId }
                    current.stop(deviceId)
                }
                diagnostics("error_received", knownCode(code), deviceId)
            }
            else -> return Receipt.IGNORED
        }
        publish()
        return Receipt.HANDLED
    }

    private fun receiveRecords(current: SettingsSyncEngine, deviceId: String, kind: String, messageId: String, plaintext: ByteArray) {
        val decoded = decodeSettingsPayload(plaintext)
        val records = when (decoded) {
            SettingsPayloadDecoding.Invalid -> {
                send(deviceId, SettingsSyncKinds.ERROR, settingsErrorPayload(SettingsErrorCodes.INVALID_MESSAGE))
                diagnostics("payload_rejected", SettingsErrorCodes.INVALID_MESSAGE, deviceId)
                return
            }
            is SettingsPayloadDecoding.UnsupportedSchema -> {
                send(deviceId, SettingsSyncKinds.ERROR, settingsErrorPayload(SettingsErrorCodes.UNSUPPORTED_SCHEMA))
                diagnostics("payload_rejected", SettingsErrorCodes.UNSUPPORTED_SCHEMA, deviceId)
                return
            }
            is SettingsPayloadDecoding.Records -> {
                val latest = clock() + SETTINGS_FUTURE_LIMIT_MILLIS
                val sane = decoded.records.filterValues { it.changedAt <= latest }
                if (sane.size != decoded.records.size) {
                    send(deviceId, SettingsSyncKinds.ERROR, settingsErrorPayload(SettingsErrorCodes.INVALID_MESSAGE))
                    diagnostics("record_refused", "far_ahead", deviceId)
                }
                decoded.copy(records = sane)
            }
        }
        val receipt = if (kind == SettingsSyncKinds.SNAPSHOT) {
            current.receiveSnapshot(deviceId, records.records, records.waiting, records.first, records.new)
        } else {
            current.receiveUpdate(deviceId, records.records, records.waiting, records.answered)
        } ?: return
        send(deviceId, SettingsSyncKinds.ACK, settingsAckPayload(messageId, receipt.applied, receipt.kept))
        if (receipt.question) diagnostics("first_connect", "asked", deviceId)
        if (receipt.changes.isNotEmpty()) {
            diagnostics(if (kind == SettingsSyncKinds.SNAPSHOT) "snapshot_applied" else "update_applied", "${receipt.changes.size}", deviceId)
            reportChanges(current, deviceId, receipt.changes)
        }
        // Relays what won here to the other Macs, and answers what this phone kept.
        scheduleFlush(immediately = true)
    }

    /** One activity item; a notification only for a feature turned on here that waits for a permission. */
    private fun reportChanges(current: SettingsSyncEngine, deviceId: String, changes: List<SyncChange>) {
        if (changes.isEmpty()) return
        val name = (transport?.peerName(deviceId) ?: list?.name(deviceId)).orEmpty()
        onSynced(deviceId, name, changes)
        val waiting = current.waitingHere().toSet()
        changes.filter { it.key.feature && it.value == true && it.key in waiting }.forEach { onNeedsPermission(deviceId, name, it.key) }
    }

    private fun switchesChanged() {
        onSwitchesChanged()
        transport?.connected()?.forEach(::peerChanged)
        publish()
    }

    private fun allow(deviceId: String): Boolean = synchronized(lock) {
        val now = clock()
        val window = rate.getOrPut(deviceId) { ArrayDeque() }
        while (window.isNotEmpty() && now - window.first() >= SETTINGS_RATE_WINDOW_MILLIS) window.removeFirst()
        if (window.size < SETTINGS_RATE_LIMIT) {
            window.addLast(now)
            return true
        }
        val warned = rateWarned[deviceId]
        if (warned == null || now - warned >= SETTINGS_RATE_WINDOW_MILLIS) {
            rateWarned[deviceId] = now
            send(deviceId, SettingsSyncKinds.ERROR, settingsErrorPayload(SettingsErrorCodes.RATE_LIMITED))
            diagnostics("rate_limited", null, deviceId)
        }
        false
    }

    private fun scheduleFlush(immediately: Boolean) {
        synchronized(lock) {
            flushJob?.cancel()
            flushJob = scope.launch {
                if (!immediately) delay(debounceMillis)
                flush()
            }
        }
    }

    /** Sends each ready Mac what it has not seen. Public for tests that run without a dispatcher. */
    fun flush() {
        val current = engine ?: return
        current.flush { UUID.randomUUID().toString() }.forEach { (deviceId, out) ->
            val (messageId, outgoing) = out
            send(deviceId, SettingsSyncKinds.UPDATE, settingsPayload(outgoing, snapshot = false), messageId)
        }
        publish()
    }

    private fun send(deviceId: String, kind: String, payload: JSONObject, messageId: String = UUID.randomUUID().toString()) {
        transport?.send(deviceId, kind, payload, messageId)
    }

    private fun publish() {
        val link = transport
        val names = { id: String -> (link?.peerName(id) ?: list?.name(id))?.takeIf(String::isNotBlank) ?: id.take(8) }
        val values = listed.records.mapValues { it.value.value }
        val onList = list?.takeIf { it.on() && !listAsking }?.others().orEmpty().associateWith { values + listed.keeps[it].orEmpty() }
        val status = engine?.status(onList).orEmpty()
        val questions = (if (list?.joining() == true) emptyList() else engine?.questions().orEmpty()).map { SyncQuestion(it, names(it)) }
        mutableUi.value = SyncUiState(
            switches = mutableSwitches.value,
            questions = if (listAsking) questions + SyncQuestion(SyncQuestion.LIST, "") else questions,
            rows = status.mapValues { (_, value) ->
                SyncRowStatus(value.waitingHere, value.differentOn.map(names), value.waitingOn.map(names), value.pinned, value.here, value.there.map { names(it.first) to it.second })
            },
            offOn = link?.connected()?.filterTo(HashSet()) { !link.remoteOn(it) }.orEmpty(),
        )
    }

    private fun loadSwitches(): SyncSwitches {
        val devices = preferences.all.mapNotNull { (key, value) ->
            if (!key.startsWith(KEY_DEVICE_PREFIX) || value !is Boolean) return@mapNotNull null
            key.removePrefix(KEY_DEVICE_PREFIX).takeIf(String::isNotBlank)?.let { it to value }
        }.toMap()
        val excluded = preferences.getStringSet(KEY_EXCLUDED, emptySet()).orEmpty().mapNotNullTo(HashSet(), SyncKey::from)
        return SyncSwitches(preferences.getBoolean(KEY_ENABLED, true), devices, excluded)
    }

    private fun knownCode(code: String): String = code.takeIf {
        it == SettingsErrorCodes.UNSUPPORTED_SCHEMA || it == SettingsErrorCodes.INVALID_MESSAGE || it == SettingsErrorCodes.RATE_LIMITED
    } ?: "other"

    private inner class PreferencesStore : SyncRecordStore {
        override fun load(): Map<SyncKey, SyncRecord>? {
            if (!preferences.getBoolean(KEY_STAMPED, false)) return null
            return SyncKey.entries.mapNotNull { key ->
                val json = preferences.getString(KEY_RECORD_PREFIX + key.key, null) ?: return@mapNotNull null
                runCatching { SyncRecord.parse(key, JSONObject(json)) }.getOrNull()?.let { key to it }
            }.toMap()
        }

        override fun save(records: Map<SyncKey, SyncRecord>) {
            val editor = preferences.edit()
            records.forEach { (key, record) -> editor.putString(KEY_RECORD_PREFIX + key.key, record.toJson().toString()) }
            editor.putBoolean(KEY_STAMPED, true).apply()
        }

        override fun loadNotes(): SyncNotes {
            val json = preferences.getString(KEY_NOTES, null)?.let { runCatching { JSONObject(it) }.getOrNull() } ?: return SyncNotes()
            fun <T> read(name: String, value: (Any?) -> T?): Map<SyncKey, T> = json.optJSONObject(name)?.let { map ->
                map.keys().asSequence().mapNotNull { key -> SyncKey.from(key)?.let { known -> value(map.opt(key))?.let { known to it } } }.toMap()
            }.orEmpty()
            return SyncNotes(read("origins") { it as? String }, read("settled") { (it as? Number)?.toLong() }, (json.opt("since") as? Number)?.toLong())
        }

        override fun saveNotes(notes: SyncNotes) {
            val json = JSONObject().put("since", notes.since)
            json.put("origins", JSONObject(notes.origins.mapKeys { it.key.key })).put("settled", JSONObject(notes.settled.mapKeys { it.key.key }))
            preferences.edit().putString(KEY_NOTES, json.toString()).apply()
        }
    }

    private inner class AnswerStore : SyncAnswerStore {
        override fun load(): Map<String, String> =
            answerPreferences.all.mapNotNull { (key, value) -> (value as? String)?.let { key to it } }.toMap()

        override fun save(answers: Map<String, String>) {
            val editor = answerPreferences.edit().clear()
            answers.forEach { (key, value) -> editor.putString(key, value) }
            editor.apply()
        }
    }

    companion object {
        const val PREFERENCES = "bridgey.sync"
        const val ANSWER_PREFERENCES = "bridgey.sync.answers"
        const val KEY_ENABLED = "enabled"
        const val KEY_DEVICE_PREFIX = "device."
        const val KEY_EXCLUDED = "excluded"
        const val KEY_STAMPED = "stamped"
        const val KEY_RECORD_PREFIX = "record."
        const val KEY_NOTES = "notes"
        const val KEY_LIST_SEEN = "list.seen"
    }
}
