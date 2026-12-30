package dev.bridgey.android.account

import java.io.ByteArrayOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import org.json.JSONObject

/** What went wrong, for one sentence on screen. */
enum class AccountProblem {
    OFFLINE, SERVER, SIGNED_OUT, WRONG_PASSWORD, WRONG_CODE, CHECK_DETAILS, SLOW_DOWN, EMAILS_USED_UP, SIGN_UP_CLOSED, WEB_ONLY,
    GOOGLE_STOPPED, NO_LOCK, NEEDS_CONNECT, KEY_LENGTH, KEY_CHARACTERS, KEY_CHECK, WRONG_KEY, CANNOT_OPEN, EXPIRED, DECLINED, NO_ANSWER,
    REQUEST_WAITING, REQUESTS_BLOCKED, NOT_ON_A_LIST, NOTHING_YET, OTHER_LIST, FULL, TOO_MANY, NOT_CONNECTED, SIGN_IN_AGAIN, OTHER_ACCOUNT, REMOVE_FIRST, NEWER, STATE, FAILED,
}

class AccountException(val problem: AccountProblem) : Exception(problem.name)

class HttpReply(val status: Int, val body: String) {
    val json: JSONObject by lazy { runCatching { JSONObject(body) }.getOrDefault(JSONObject()) }
    val error: String get() = json.optString("error")
}

/** One request; throws [IOException] when there was no answer. Bodies and headers are never logged. */
fun interface AccountHttp {
    fun send(method: String, url: String, headers: Map<String, String>, body: ByteArray?): HttpReply
}

object UrlAccountHttp : AccountHttp {
    /** A box, its older versions one at a time, or a copy of everything. */
    private const val MAX_REPLY_BYTES = 4 * 1024 * 1024

    override fun send(method: String, url: String, headers: Map<String, String>, body: ByteArray?): HttpReply {
        val connection = URL(url).openConnection() as HttpURLConnection
        try {
            connection.requestMethod = method
            connection.connectTimeout = 15_000
            connection.readTimeout = 20_000
            connection.useCaches = false
            // No call here is ever meant to go elsewhere, and a token must not follow a redirect.
            connection.instanceFollowRedirects = false
            headers.forEach(connection::setRequestProperty)
            if (body != null) {
                connection.doOutput = true
                connection.setFixedLengthStreamingMode(body.size)
                connection.outputStream.use { it.write(body) }
            }
            val status = connection.responseCode
            val stream = if (status >= 400) connection.errorStream else connection.inputStream
            return HttpReply(status, stream?.use(::readLimited).orEmpty())
        } finally {
            connection.disconnect()
        }
    }

    private fun readLimited(stream: java.io.InputStream): String {
        val out = ByteArrayOutputStream()
        val buffer = ByteArray(16 * 1024)
        while (true) {
            val count = stream.read(buffer)
            if (count < 0) return out.toString(Charsets.UTF_8.name())
            out.write(buffer, 0, count)
            if (out.size() > MAX_REPLY_BYTES) throw IOException("reply too long")
        }
    }
}

/** [call], with no answer and a busy service as the two things they mean to a person. */
internal inline fun reaching(call: () -> HttpReply): HttpReply {
    val reply = try {
        call()
    } catch (_: IOException) {
        throw AccountException(AccountProblem.OFFLINE)
    }
    if (reply.status == 429) {
        throw AccountException(if (reply.json.optString("code") == "SIGN_UP_DAILY_LIMIT") AccountProblem.EMAILS_USED_UP else AccountProblem.SLOW_DOWN)
    }
    if (reply.status >= 500) throw AccountException(AccountProblem.SERVER)
    return reply
}

/** An address from rr-edition.properties, or null while it is empty. Only https: a token never travels in the clear. */
fun accountAddress(text: String): String? = text.trim().trimEnd('/').takeIf { it.startsWith("https://") }
