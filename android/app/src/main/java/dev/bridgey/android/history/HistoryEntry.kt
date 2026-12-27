package dev.bridgey.android.history

import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream

/*
 * Notification history (ui/NotificationHistoryScreen.kt): every app's notifications for 7 days, on this phone only.
 * Nothing in this package may reach a computer, settings sync, diagnostics, a log, an agent or the browse server;
 * NotificationHistoryPrivacyTest pins which files may use it.
 */

/** One kept notification, or one message of a conversation. */
data class HistoryEntry(
    val id: Long,
    val at: Long,
    val packageName: String,
    val appName: String,
    val title: String,
    /** Empty when [code] is true: a one-time code is never kept, only that there was one. */
    val text: String,
    val code: Boolean = false,
    /** Bridgey's hashed ID of the notification, to open it while it still shows (ShownNotifications). */
    val notificationId: String = "",
    /** The message's own time, or the notification's; tells a repost from something new after a restart. */
    val stamp: Long = 0,
    /** One message of a conversation. */
    val message: Boolean = false,
)

object HistoryLimits {
    const val MAX_AGE_MILLIS = 7L * 24 * 60 * 60 * 1000

    /** A busy phone gets some 700 a day: a full week of that. */
    const val MAX_ENTRIES = 5_000

    /** Usual rows take 200 to 400 bytes, so only a phone full of long mails meets this one first. */
    const val MAX_BYTES = 8L * 1024 * 1024
    const val MAX_TITLE = 200
    const val MAX_TEXT = 4_000

    /** A clock set back leaves entries in the future: a day of them is kept, no more. */
    const val FUTURE_TOLERANCE_MILLIS = 24L * 60 * 60 * 1000
}

/** What is sealed in a row: everything but its number and time. */
internal object HistoryCodec {
    private const val VERSION = 1

    fun encode(entry: HistoryEntry): ByteArray {
        val bytes = ByteArrayOutputStream(256)
        DataOutputStream(bytes).use { out ->
            out.writeByte(VERSION)
            out.writeUTF(entry.packageName)
            out.writeUTF(entry.appName)
            out.writeUTF(entry.title)
            out.writeUTF(entry.text)
            out.writeBoolean(entry.code)
            out.writeUTF(entry.notificationId)
            out.writeLong(entry.stamp)
            out.writeBoolean(entry.message)
        }
        return bytes.toByteArray()
    }

    /** Null for a row this build cannot read. */
    fun decode(id: Long, at: Long, bytes: ByteArray): HistoryEntry? = runCatching {
        DataInputStream(ByteArrayInputStream(bytes)).use { input ->
            if (input.readByte().toInt() != VERSION) return null
            HistoryEntry(
                id = id, at = at,
                packageName = input.readUTF(), appName = input.readUTF(), title = input.readUTF(), text = input.readUTF(),
                code = input.readBoolean(), notificationId = input.readUTF(), stamp = input.readLong(), message = input.readBoolean(),
            )
        }
    }.getOrNull()
}

/** Newest first, as the page and the store list them. */
internal val NewestFirst: Comparator<HistoryEntry> = compareByDescending<HistoryEntry> { it.at }.thenByDescending { it.id }
