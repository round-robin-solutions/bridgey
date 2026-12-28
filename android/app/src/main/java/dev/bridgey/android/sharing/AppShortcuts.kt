package dev.bridgey.android.sharing

import android.content.Context
import android.content.Intent
import android.content.pm.ShortcutInfo
import android.content.pm.ShortcutManager
import android.graphics.drawable.Icon
import android.os.Build
import dev.bridgey.android.ClipboardCaptureActivity
import dev.bridgey.android.R
import dev.bridgey.android.TrustedDevice
import dev.bridgey.android.remote.RemoteShortcutTarget
import dev.bridgey.android.remote.RemoteShortcuts
import dev.bridgey.android.ui.attach.AttachRequests

/** One entry in the launcher's long press on Bridgey, or a computer in Android's share sheet. */
data class AppShortcut(val kind: Kind, val deviceId: String? = null, val name: String = "") {
    enum class Kind { COPIED, FILES, REMOTE, COMPUTER }

    val id: String get() = when (kind) {
        Kind.COPIED -> "copied"
        Kind.FILES -> "files"
        Kind.REMOTE -> "remote:$deviceId"
        Kind.COMPUTER -> AppShortcuts.COMPUTER_PREFIX + deviceId
    }
}

/** Android's share sheet shows a few targets per app at most. */
private const val MAX_COMPUTERS = 4

/**
 * What to publish, first in the launcher first. Computers come last, because Android 12 and older shows them in the
 * launcher too. Never a server: those are picked by hand each time. The order does not follow connections, since
 * Android allows an app in the background only a few changes a day.
 */
fun appShortcuts(paired: List<TrustedDevice>, remote: List<RemoteShortcutTarget>, lastShared: String?, max: Int = Int.MAX_VALUE): List<AppShortcut> {
    val computers = paired.filterNot { it.isAgent }
    if (computers.isEmpty()) return emptyList()
    val first = listOf(AppShortcut(AppShortcut.Kind.COPIED), AppShortcut(AppShortcut.Kind.FILES)) +
        remote.map { AppShortcut(AppShortcut.Kind.REMOTE, it.deviceId, it.name) }
    val shares = computers.sortedWith(compareByDescending<TrustedDevice> { it.id == lastShared }.thenBy { it.name.lowercase() }.thenBy { it.id })
        .take(MAX_COMPUTERS).map { AppShortcut(AppShortcut.Kind.COMPUTER, it.id, it.name) }
    return (first + shares).take(max)
}

/** Publishes [appShortcuts]: the launcher's quick actions and the computers in Android's share sheet (res/xml/shortcuts.xml). */
class AppShortcuts(private val context: Context) {
    private val manager: ShortcutManager? = context.getSystemService(ShortcutManager::class.java)
    private var published: List<AppShortcut>? = null
    val max: Int get() = manager?.maxShortcutCountPerActivity ?: 0

    fun publish(shortcuts: List<AppShortcut>) {
        if (shortcuts == published) return
        val manager = manager ?: return
        runCatching {
            val before = manager.dynamicShortcuts
            val infos = shortcuts.mapIndexed { rank, shortcut -> info(shortcut, rank) }
            // Each start of Bridgey comes here; an unchanged list must not use up Android's daily allowance.
            val same = before.sortedBy { it.rank }.map { Triple(it.id, it.shortLabel?.toString(), it.longLabel?.toString()) } ==
                infos.map { Triple(it.id, it.shortLabel?.toString(), it.longLabel?.toString()) }
            if (!same && !manager.setDynamicShortcuts(infos)) return
            val gone = before.map { it.id }.filter { it.startsWith(COMPUTER_PREFIX) } - infos.map { it.id }.toSet()
            // The share sheet keeps a target it has shown, also after its computer was forgotten here.
            if (gone.isNotEmpty() && Build.VERSION.SDK_INT >= 30) manager.removeLongLivedShortcuts(gone)
            published = shortcuts
        }
    }

    private fun info(shortcut: AppShortcut, rank: Int): ShortcutInfo {
        val (short, long) = when (shortcut.kind) {
            AppShortcut.Kind.COPIED -> context.getString(R.string.ux_share_shortcut_copied).let { it to it }
            AppShortcut.Kind.FILES -> context.getString(R.string.ux_share_shortcut_files).let { it to it }
            AppShortcut.Kind.REMOTE -> context.getString(R.string.ux_share_shortcut_remote, shortcut.name) to
                context.getString(R.string.remote_shortcut_long, shortcut.name)
            AppShortcut.Kind.COMPUTER -> shortcut.name to shortcut.name
        }
        val icon = when (shortcut.kind) {
            AppShortcut.Kind.COPIED -> R.drawable.ic_shortcut_copied
            AppShortcut.Kind.FILES -> R.drawable.ic_shortcut_files
            AppShortcut.Kind.REMOTE -> R.drawable.ic_shortcut_remote
            AppShortcut.Kind.COMPUTER -> R.drawable.ic_shortcut_computer
        }
        val intent = when (shortcut.kind) {
            AppShortcut.Kind.COPIED -> Intent(ACTION_SEND_COPIED).setClass(context, ClipboardCaptureActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION)
            AppShortcut.Kind.REMOTE -> RemoteShortcuts.intent(context, shortcut.deviceId.orEmpty())
            AppShortcut.Kind.FILES, AppShortcut.Kind.COMPUTER -> AttachRequests.intent(context, shortcut.deviceId)
        }
        val builder = ShortcutInfo.Builder(context, shortcut.id)
            .setShortLabel(short.ifBlank { context.getString(R.string.share_device) })
            .setLongLabel(long.ifBlank { context.getString(R.string.share_device) })
            .setIcon(Icon.createWithResource(context, icon))
            .setIntent(intent)
            .setRank(rank)
        if (shortcut.kind == AppShortcut.Kind.COMPUTER) {
            builder.setCategories(setOf(CATEGORY_SEND))
            if (Build.VERSION.SDK_INT >= 29) builder.setLongLived(true)
            if (Build.VERSION.SDK_INT >= 33) builder.setExcludedFromSurfaces(ShortcutInfo.SURFACE_LAUNCHER)
        }
        return builder.build()
    }

    companion object {
        const val COMPUTER_PREFIX = "share:"

        /** The category of the share target in res/xml/shortcuts.xml. */
        const val CATEGORY_SEND = "dev.bridgey.android.category.SEND_TO_DEVICE"
        private const val ACTION_SEND_COPIED = "dev.bridgey.android.action.SEND_COPIED"

        /** Something was sent to this computer: Android's share sheet learns to offer it first. */
        fun used(context: Context, deviceId: String) {
            runCatching { context.getSystemService(ShortcutManager::class.java)?.reportShortcutUsed(COMPUTER_PREFIX + deviceId) }
        }
    }
}
