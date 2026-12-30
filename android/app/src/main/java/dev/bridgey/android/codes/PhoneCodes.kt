package dev.bridgey.android.codes

import dev.bridgey.android.agents.CodeFound
import dev.bridgey.android.agents.CodeSource
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.async

/** One code-like message from a notification this phone mirrors. */
data class CodeMessage(
    val notificationId: String,
    val source: CodeSource,
    /** `messages`, or the mail app's name on the wire (`gmail`, `outlook`, `proton`, `spark`). */
    val app: String,
    val title: String,
    val applicationName: String,
    /** Joined and gated: [smsCandidateText] or [mailCandidateText]. */
    val text: String,
    val postedAt: Long,
)

/** The four mail apps' names on the wire (codes.found `app`), as the shared reader names them. */
private val MAIL_APP_NAMES = mapOf(
    "com.google.android.gm" to "gmail",
    "com.microsoft.office.outlook" to "outlook",
    "ch.protonmail.android" to "proton",
    "com.readdle.spark" to "spark",
)

fun mailAppName(packageName: String): String? = MAIL_APP_NAMES[packageName]

/** The text read for a mail: its preview ([emailPreview], already capped and gated), with digit boxes joined. */
fun mailCandidateText(preview: String): String = joinCodeDigitBoxes(preview.trim())

/** The sender a code is shown and kept under: the notification's title, else the app's name, at most 64 characters. */
fun shownCodeSender(title: String, applicationName: String): String {
    val points = codeSender(title, applicationName).codePoints().limit(64).toArray()
    return String(points, 0, points.size)
}

/**
 * Reads the code messages this phone mirrors, on the phone. Each message is read once, whoever asks: a repeat of the
 * same notification with the same text gets the first read's answer. [onCode] gets every code found.
 */
class PhoneCodes(
    private val scope: CoroutineScope,
    private val reader: PhoneCodeReader,
    /** Someone wants the codes: Show codes on this phone is on, or a server may read codes. */
    private val wanted: () -> Boolean,
    private val clock: () -> Long = System::currentTimeMillis,
    private val onCode: (CodeFound) -> Unit,
) {
    private class Recent(val at: Long, val read: Deferred<PhoneRead>)

    private val recent = LinkedHashMap<String, Recent>()

    /** The read of [message], or null while nobody wants codes here. */
    @Synchronized fun posted(message: CodeMessage): Deferred<PhoneRead>? {
        if (!wanted()) return null
        val now = clock()
        recent.entries.removeAll { now - it.value.at >= SAME_MESSAGE_MILLIS }
        val key = message.notificationId + "\u0000" + message.text.hashCode()
        recent[key]?.let { return it.read }
        val read = scope.async { read(message) }
        recent[key] = Recent(now, read)
        while (recent.size > RECENT_MAX) recent.remove(recent.keys.first())
        return read
    }

    private suspend fun read(message: CodeMessage): PhoneRead {
        val sender = shownCodeSender(message.title, message.applicationName)
        val read = try {
            reader.read(message.text, sender, message.source)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            PhoneRead.Unread(PhoneRead.Reason.FAILED)
        }
        if (read is PhoneRead.Found) {
            onCode(
                CodeFound(
                    UUID.randomUUID().toString(), read.code, sender, brokerServiceKey(sender), message.source, message.app,
                    message.notificationId.take(512), message.postedAt,
                ),
            )
        }
        return read
    }

    private companion object {
        const val SAME_MESSAGE_MILLIS = 120_000L
        const val RECENT_MAX = 100
    }
}
