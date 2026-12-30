package dev.bridgey.android.account

import dev.bridgey.android.BridgeyFeature
import dev.bridgey.android.BridgeySettings
import org.json.JSONObject

/**
 * This phone's own data on the list: its switches and notification app choices. The core signs and judges it; this reads it
 * from the phone's settings and puts it back. The synced settings are settings sync's (sync/SettingsSyncController.kt).
 */
class AccountSettings(private val settings: BridgeySettings) {
    /**
     * This phone's own data, at most [MAX_OWN_BYTES]: its switches for listed devices ([members]), the apps whose
     * notifications stay here, and the settings it [keeps] different. Apps go first when it does not fit.
     */
    fun own(name: String, members: Collection<String>, keeps: JSONObject? = null): JSONObject {
        fun data() = JSONObject().put("name", name).apply { keeps?.takeIf { it.length() > 0 }?.let { put("keeps", it) } }
        val state = settings.state.value
        val switches = JSONObject()
        members.sorted().forEach { id ->
            val features = state.deviceFeatures[id].orEmpty()
            if (features.isNotEmpty()) switches.put(id, JSONObject(features.entries.sortedBy { it.key.key }.associate { it.key.key to it.value }))
        }
        val apps = state.disabledNotificationPackages.filter { PACKAGE.matches(it) }.sorted()
        for (count in listOf(apps.size, apps.size / 2, 0)) {
            val own = data().put("switches", switches).put("apps", JSONObject(apps.take(count).associateWith { false }))
            if (own.toString().toByteArray().size <= MAX_OWN_BYTES) return own
        }
        return data()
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
    }
}
