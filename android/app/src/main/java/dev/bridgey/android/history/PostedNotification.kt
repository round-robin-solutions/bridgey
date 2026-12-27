package dev.bridgey.android.history

import android.app.Notification
import android.os.Bundle

/** What the history reads from a notification on the listener's thread: plain strings, so the rest runs elsewhere. */
internal data class PostedNotification(
    val systemKey: String,
    val packageName: String,
    val postedAt: Long,
    /** Notification.when, or [postedAt] when the app set none. */
    val stamp: Long,
    /** The app updates this one quietly (FLAG_ONLY_ALERT_ONCE). */
    val quietUpdates: Boolean,
    val title: String,
    val text: String,
    val bigText: String = "",
    val lines: List<String> = emptyList(),
    /** A group conversation's name. */
    val conversation: String = "",
    val messages: List<PostedMessage> = emptyList(),
)

internal data class PostedMessage(val at: Long, val sender: String, val text: String, /** Written by this phone's owner. */ val own: Boolean)

/** The parts of a notification that decide whether it is kept at all. */
internal data class HistoryFacts(
    val flags: Int = 0,
    val category: String? = null,
    val visibility: Int = Notification.VISIBILITY_PRIVATE,
    val template: String? = null,
    val mediaSession: Boolean = false,
    val progressMax: Int = 0,
    val indeterminate: Boolean = false,
    val callType: Int = 0,
    val fullScreen: Boolean = false,
)

private const val STANDING = Notification.FLAG_ONGOING_EVENT or Notification.FLAG_NO_CLEAR or Notification.FLAG_FOREGROUND_SERVICE

/** Events are kept; states (playing, downloading, in a call), group summaries and secret notifications are not. */
internal fun keptInHistory(facts: HistoryFacts): Boolean = when {
    facts.visibility == Notification.VISIBILITY_SECRET -> false
    facts.flags and (STANDING or Notification.FLAG_GROUP_SUMMARY) != 0 -> false
    facts.category in setOf(Notification.CATEGORY_TRANSPORT, Notification.CATEGORY_PROGRESS, Notification.CATEGORY_SERVICE) -> false
    facts.mediaSession || facts.template.orEmpty().endsWith("MediaStyle") -> false
    facts.progressMax > 0 || facts.indeterminate || facts.template.orEmpty().endsWith("ProgressStyle") -> false
    // A call that rings now. A missed call is an ordinary notification.
    facts.callType != 0 || (facts.category == Notification.CATEGORY_CALL && facts.fullScreen) -> false
    else -> true
}

/** Null when the history does not keep this kind of notification, or it cannot be read. */
internal fun postedNotification(notification: Notification, systemKey: String, packageName: String, postedAt: Long): PostedNotification? = runCatching {
    val extras = notification.extras
    val facts = HistoryFacts(
        flags = notification.flags,
        category = notification.category,
        visibility = notification.visibility,
        template = extras.getString(Notification.EXTRA_TEMPLATE),
        mediaSession = extras.containsKey(Notification.EXTRA_MEDIA_SESSION),
        progressMax = extras.getInt(Notification.EXTRA_PROGRESS_MAX, 0),
        indeterminate = extras.getBoolean(Notification.EXTRA_PROGRESS_INDETERMINATE, false),
        callType = extras.getInt("android.callType", 0),
        fullScreen = notification.fullScreenIntent != null,
    )
    if (!keptInHistory(facts)) return null
    PostedNotification(
        systemKey = systemKey,
        packageName = packageName,
        postedAt = postedAt,
        stamp = notification.`when`.takeIf { it > 0 } ?: postedAt,
        quietUpdates = notification.flags and Notification.FLAG_ONLY_ALERT_ONCE != 0,
        title = extras.short(Notification.EXTRA_TITLE, HistoryLimits.MAX_TITLE),
        text = extras.short(Notification.EXTRA_TEXT),
        bigText = extras.short(Notification.EXTRA_BIG_TEXT),
        lines = extras.getCharSequenceArray(Notification.EXTRA_TEXT_LINES).orEmpty().mapNotNull { it?.toString()?.trim()?.ifEmpty { null } },
        conversation = extras.short(Notification.EXTRA_CONVERSATION_TITLE, HistoryLimits.MAX_TITLE),
        messages = messages(extras),
    )
}.getOrNull()

private fun Bundle.short(key: String, limit: Int = HistoryLimits.MAX_TEXT): String = getCharSequence(key)?.let { cut(it.toString().trim(), limit) }.orEmpty()

/** The keys Notification.MessagingStyle.Message writes into each EXTRA_MESSAGES bundle. */
@Suppress("DEPRECATION")
private fun messages(extras: Bundle): List<PostedMessage> =
    extras.getParcelableArray(Notification.EXTRA_MESSAGES).orEmpty().mapNotNull { it as? Bundle }.map { message ->
        val sender = message.short("sender", HistoryLimits.MAX_TITLE)
        PostedMessage(message.getLong("time"), sender, message.short("text"), own = sender.isEmpty() && !message.containsKey("sender_person"))
    }

/** At most [limit] characters, never half of a pair. */
internal fun cut(text: String, limit: Int): String = dev.bridgey.android.codes.CodeRelay.prefixWhole(text, limit)
