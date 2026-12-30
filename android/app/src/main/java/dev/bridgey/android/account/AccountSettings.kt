package dev.bridgey.android.account

import dev.bridgey.android.BridgeyFeature
import dev.bridgey.android.BridgeySettings
import dev.bridgey.android.sync.FixedSyncKeys
import dev.bridgey.android.sync.SyncKey
import dev.bridgey.android.sync.SyncedSetting
import org.json.JSONObject

/**
 * What the list carries besides devices: the synced settings, and this phone's own switches and notification app choices.
 * The core signs and judges them; this reads them from the phone's settings and puts them back.
 */
class AccountSettings(
    private val settings: BridgeySettings,
    private val synced: Map<SyncKey, SyncedSetting>,
    /** Sync settings with paired devices is on. */
    private val on: () -> Boolean,
) {
    private val shared = synced.filterKeys { it !in FixedSyncKeys && it !in OWN_ONLY }

    /** The settings somebody chose here. */
    fun values(): Map<String, Any> =
        if (!on()) emptyMap() else shared.filterValues { it.stored() && it.followsDefault() != true }.map { (key, setting) -> key.key to setting.read() }.toMap()

    /** [records] is the core's `data.settings`: only records that count. True when one would change something here. */
    fun differs(records: JSONObject): Boolean = on() && shared.any { (key, setting) -> value(records, key)?.let { !setting.matches(it) } == true }

    /** Puts the values in [records] in place, or only those of [keys]. */
    fun apply(records: JSONObject, keys: Collection<String>? = null) {
        if (!on()) return
        shared.forEach { (key, setting) ->
            if (keys != null && key.key !in keys) return@forEach
            value(records, key)?.takeUnless(setting::matches)?.let(setting::write)
        }
    }

    private fun value(records: JSONObject, key: SyncKey): Any? = records.optJSONObject(key.key)?.opt("value")?.takeIf(key::accepts)

    /**
     * This phone's own data, at most [MAX_OWN_BYTES]: its switches for listed devices ([members]) and the apps whose
     * notifications stay here. Apps go first when it does not fit.
     */
    fun own(name: String, members: Collection<String>): JSONObject {
        val state = settings.state.value
        val switches = JSONObject()
        members.sorted().forEach { id ->
            val features = state.deviceFeatures[id].orEmpty()
            if (features.isNotEmpty()) switches.put(id, JSONObject(features.entries.sortedBy { it.key.key }.associate { it.key.key to it.value }))
        }
        val apps = state.disabledNotificationPackages.filter { PACKAGE.matches(it) }.sorted()
        for (count in listOf(apps.size, apps.size / 2, 0)) {
            val own = JSONObject().put("name", name).put("switches", switches).put("apps", JSONObject(apps.take(count).associateWith { false }))
            if (own.toString().toByteArray().size <= MAX_OWN_BYTES) return own
        }
        return JSONObject().put("name", name)
    }

    /**
     * A phone that comes back takes over what an older phone of the person's kept for itself. What lets a device see or
     * control this phone, or this phone a computer, stays off until it is turned on here.
     */
    fun takeOver(own: JSONObject, members: Collection<String>) {
        own.optJSONObject("switches")?.let { switches ->
            members.forEach { id ->
                val features = switches.optJSONObject(id) ?: return@forEach
                BridgeyFeature.entries.filterNot(ACCOUNT_HELD_FEATURES::contains).forEach { feature ->
                    (features.opt(feature.key) as? Boolean)?.let { settings.setForDevice(id, feature, it) }
                }
            }
        }
        own.optJSONObject("apps")?.let { apps -> settings.keepNotificationsHere(apps.keys().asSequence().filter { apps.opt(it) == false }.toSet()) }
    }

    private companion object {
        const val MAX_OWN_BYTES = 4_096
        val PACKAGE = Regex("[A-Za-z0-9._-]{1,255}")

        /** These let one device see or control another, so they never travel through a third one. */
        val OWN_ONLY = setOf(SyncKey.SCREEN, SyncKey.REMOTE_INPUT, SyncKey.MAC_ACTIONS)
    }
}
