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
    /** Settings the person kept on this phone while they could choose each one; until they turn sync on again. */
    val excluded: Set<SyncKey> = emptySet(),
) {
    fun on(deviceId: String): Boolean = enabled && devices[deviceId] != false
}

/** One setting's sync line in Settings, with device names. */
data class SyncRowStatus(
    val waitingHere: Boolean = false,
    val differentOn: List<String> = emptyList(),
    val waitingOn: List<String> = emptyList(),
)

/** A first-connect question waiting for the person: "Use the same settings as <device>?". */
data class SyncQuestion(val deviceId: String, val deviceName: String)

/** What Settings and the device pages show about sync. */
data class SyncUiState(
    val switches: SyncSwitches = SyncSwitches(),
    /** Open first-connect questions, oldest first. */
    val questions: List<SyncQuestion> = emptyList(),
    val rows: Map<SyncKey, SyncRowStatus> = emptyMap(),
    /** Connected devices whose latest features.update shows sync off (or an older build): "Off on <device>". */
    val offOn: Set<String> = emptySet(),
) {
    /** The sync mark shows on rows that sync. */
    fun syncs(key: SyncKey): Boolean = switches.enabled && key !in switches.excluded
    fun row(key: SyncKey): SyncRowStatus? = rows[key]?.takeIf { syncs(key) }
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
            relaysWith = { transport?.relaysWith(it) ?: false },
        )
        publish()
    }

    fun record(key: SyncKey): SyncRecord? = engine?.record(key)

    /** settings_sync_draft1 for [deviceId]'s features.update. */
    fun advertised(deviceId: String): Boolean = engine != null && mutableSwitches.value.on(deviceId)

    fun setEnabled(enabled: Boolean) {
        val afresh = enabled && !mutableSwitches.value.enabled
        preferences.edit().putBoolean(KEY_ENABLED, enabled).apply { if (afresh) remove(KEY_EXCLUDED) }.apply()
        mutableSwitches.value = mutableSwitches.value.copy(enabled = enabled, excluded = if (afresh) emptySet() else mutableSwitches.value.excluded)
        switchesChanged()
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
        if (current.observeLocal()) scheduleFlush(immediately = false)
        publish()
    }

    /** A permission may have changed: the waiting list goes to the Macs when it differs. */
    fun permissionsChanged() {
        scheduleFlush(immediately = true)
        publish()
    }

    /** Apply to all: this phone's value goes to every Mac that syncs. */
    fun applyToAll(key: SyncKey) {
        val current = engine ?: return
        current.applyToAll(key)
        diagnostics("apply_to_all", key.token, null)
        scheduleFlush(immediately = true)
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
        val name = transport?.peerName(deviceId).orEmpty()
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
        val names = { id: String -> link?.peerName(id)?.takeIf(String::isNotBlank) ?: id.take(8) }
        val status = engine?.status().orEmpty()
        mutableUi.value = SyncUiState(
            switches = mutableSwitches.value,
            questions = engine?.questions().orEmpty().map { SyncQuestion(it, names(it)) },
            rows = status.mapValues { (_, value) -> SyncRowStatus(value.waitingHere, value.differentOn.map(names), value.waitingOn.map(names)) },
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
    }
}
