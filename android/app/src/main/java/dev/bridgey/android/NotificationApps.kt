package dev.bridgey.android

import android.content.Context
import android.content.SharedPreferences
import android.content.pm.ApplicationInfo
import android.content.pm.LauncherApps
import android.graphics.drawable.Drawable
import android.os.UserManager

/** One app on the Notification apps page. [lastPosted]: its newest notification, null when none was seen. */
data class NotificationApp(val packageName: String, val name: String, val lastPosted: Long? = null)

/** The page's two groups: the apps that posted last, then the rest by name. */
data class NotificationAppGroups(val recent: List<NotificationApp>, val others: List<NotificationApp>)

/** How many apps the Recent group holds; a list this short needs no groups and no search. */
const val RECENT_NOTIFICATION_APPS = 5

/** Recent apps first, or every app whose name holds [query], by name. */
fun groupNotificationApps(apps: List<NotificationApp>, query: String = ""): NotificationAppGroups {
    val byName = apps.sortedBy { "${it.name.lowercase()}\u0000${it.packageName}" }
    val wanted = query.trim()
    if (wanted.isNotEmpty()) return NotificationAppGroups(emptyList(), byName.filter { it.name.contains(wanted, ignoreCase = true) })
    if (apps.size <= RECENT_NOTIFICATION_APPS) return NotificationAppGroups(emptyList(), byName)
    val recent = byName.filter { it.lastPosted != null }.sortedByDescending { it.lastPosted }.take(RECENT_NOTIFICATION_APPS)
    return NotificationAppGroups(recent, byName - recent.toSet())
}

/** How long an app that never had a name stays after its last notification. */
private const val UNNAMED_KEPT_MILLIS = 30L * 24 * 60 * 60_000

/**
 * The apps of [known] (package to name) that are no longer on this phone. An app only ever listed by its package
 * was never visible to Bridgey (a second profile), so not finding it says nothing: it goes a month after it last
 * posted. When nothing at all is found the lookup itself failed, and every app stays.
 */
fun goneNotificationApps(known: Map<String, String>, installed: Set<String>, posted: Map<String, Long>, now: Long): Set<String> {
    if (installed.isEmpty()) return emptySet()
    return known.filter { (packageName, name) ->
        packageName !in installed && (name != packageName || now - (posted[packageName] ?: 0L) > UNNAMED_KEPT_MILLIS)
    }.keys
}

/**
 * When each app last posted, in Bridgey's settings file so Reset clears it with the list. Exact in memory; written
 * at most every ten minutes per app, as some apps update a notification every second.
 */
internal class NotificationAppTimes(private val preferences: SharedPreferences) {
    private val times: MutableMap<String, Long> = HashMap()
    private val written: MutableMap<String, Long> = HashMap()

    init {
        preferences.all.forEach { (key, value) -> if (key.startsWith(PREFIX) && value is Long) times[key.removePrefix(PREFIX)] = value }
        written += times
    }

    @Synchronized
    fun posted(packageName: String, atMillis: Long) {
        if (packageName.isBlank() || packageName.length > 256 || atMillis <= (times[packageName] ?: 0L)) return
        times[packageName] = atMillis
        if (atMillis - (written[packageName] ?: 0L) < WRITE_EVERY_MILLIS) return
        written[packageName] = atMillis
        preferences.edit().putLong(PREFIX + packageName, atMillis).apply()
    }

    @Synchronized
    fun snapshot(): Map<String, Long> = times.toMap()

    @Synchronized
    fun forget(packages: Set<String>) {
        times -= packages
        written -= packages
        preferences.edit().apply { packages.forEach { remove(PREFIX + it) } }.apply()
    }

    private companion object {
        const val PREFIX = "notification.posted."
        const val WRITE_EVERY_MILLIS = 10 * 60_000L
    }
}

/** Names and icons of installed apps, in this profile and the work profile. Off the main thread. */
internal class InstalledApps(context: Context) {
    private val packages = context.packageManager
    private val launcher = context.getSystemService(LauncherApps::class.java)
    private val profiles by lazy { runCatching { context.getSystemService(UserManager::class.java).userProfiles }.getOrDefault(emptyList()) }

    private fun info(packageName: String): ApplicationInfo? =
        runCatching { packages.getApplicationInfo(packageName, 0) }.getOrNull()
            ?: profiles.firstNotNullOfOrNull { user -> runCatching { launcher?.getApplicationInfo(packageName, 0, user) }.getOrNull() }

    /** The app's name, or null when it is not installed. */
    fun name(packageName: String): String? = info(packageName)?.let { packages.getApplicationLabel(it).toString().ifBlank { packageName } }

    fun icon(packageName: String): Drawable? = info(packageName)?.let { runCatching { packages.getApplicationIcon(it) }.getOrNull() }
}
