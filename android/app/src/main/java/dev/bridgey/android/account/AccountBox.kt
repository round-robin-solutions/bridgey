package dev.bridgey.android.account

import org.json.JSONObject

/** The locked box as the service holds it. */
class StoredBox(val revision: String, val box: String, val writtenAt: Long)

enum class BoxWrite { WRITTEN, CHANGED, NOT_A_WRITER }

/** A new device's request, as the service passes it on. */
class ApprovalRequest(val id: String, val state: String, val offer: String, val expiresAt: Long)

/** The box service (section B of the accounts contract). It sees locked bytes, and a link that names nobody. */
class AccountBox(
    private val base: String,
    private val signIn: AccountSignIn,
    private val http: AccountHttp = UrlAccountHttp,
    private val pause: (Long) -> Unit = Thread::sleep,
) {
    private var seen: StoredBox? = null

    private fun call(method: String, path: String, body: JSONObject? = null, extra: Map<String, String> = emptyMap(), raw: ByteArray? = null): HttpReply {
        val bytes = raw ?: body?.toString()?.toByteArray() ?: if (method == "POST") ByteArray(0) else null
        fun once() = signIn.authorised { headers ->
            http.send(method, base + path, headers + extra + if (bytes != null && bytes.isNotEmpty()) mapOf("Content-Type" to "application/json") else emptyMap(), bytes)
        }
        val reply = once()
        if (reply.status != 410) return reply
        // The token is older than a deletion. If the sign-in still works, only the box was deleted.
        seen = null
        pause(DELETED_PAUSE_MILLIS)
        signIn.accessToken(fresh = true)
        return once()
    }

    private fun fail(reply: HttpReply): Nothing = throw AccountException(
        when (reply.error) {
            "approval_waiting" -> AccountProblem.REQUEST_WAITING
            "approvals_blocked" -> AccountProblem.REQUESTS_BLOCKED
            "no_box" -> AccountProblem.NOTHING_YET
            "not_found", "already_answered" -> AccountProblem.EXPIRED
            else -> AccountProblem.FAILED
        },
    )

    /** The box now, or null when there is none. */
    fun read(): StoredBox? {
        val last = seen
        val reply = call("GET", "/v1/box", extra = last?.let { mapOf("If-None-Match" to "\"${it.revision}\"") }.orEmpty())
        return when {
            reply.status == 304 && last != null -> last
            reply.status == 200 -> box(reply.json).also { seen = it }
            reply.status == 404 && reply.error == "no_box" -> null.also { seen = null }
            else -> fail(reply)
        }
    }

    private fun box(json: JSONObject) = StoredBox(json.optString("revision"), json.optString("box"), json.optLong("writtenAt"))

    /** Older versions, newest first. */
    fun versions(): List<String> {
        val reply = call("GET", "/v1/box/versions")
        if (reply.status != 200) fail(reply)
        return reply.json.optJSONArray("versions").objects().mapNotNull { it.text("revision") }
    }

    fun version(revision: String): StoredBox? = call("GET", "/v1/box/versions/$revision").takeIf { it.status == 200 }?.let { box(it.json) }

    /** Sends [write] exactly as the core signed it. The new revision comes back with [BoxWrite.WRITTEN]. */
    fun write(write: JSONObject): Pair<BoxWrite, String?> {
        val signed = mapOf("Bridgey-Writer" to write.optString("writer"), "Bridgey-Signature" to write.optString("signature"))
        val reply = call("PUT", "/v1/box", extra = signed, raw = write.optString("body").toByteArray())
        return when {
            reply.status == 200 -> BoxWrite.WRITTEN to reply.json.text("revision").also { seen = null }
            reply.status == 412 -> BoxWrite.CHANGED to null.also { seen = null }
            reply.status == 403 -> BoxWrite.NOT_A_WRITER to null
            else -> fail(reply)
        }
    }

    /** Start fresh: the box goes, the sign-in stays. Everything signed before it is refused, so the token is renewed. */
    fun deleteBox() {
        val reply = call("DELETE", "/v1/account")
        if (reply.status != 204) fail(reply)
        seen = null
        pause(DELETED_PAUSE_MILLIS)
        signIn.accessToken(fresh = true)
    }

    fun ask(offer: String): ApprovalRequest {
        val reply = call("POST", "/v1/approvals", JSONObject().put("offer", offer))
        if (reply.status != 201) fail(reply)
        return ApprovalRequest(reply.json.optString("id"), "waiting", offer, reply.json.optLong("expiresAt"))
    }

    /** Requests waiting for a yes: none or one. */
    fun requests(): List<ApprovalRequest> {
        val reply = call("GET", "/v1/approvals")
        if (reply.status != 200) fail(reply)
        return reply.json.optJSONArray("approvals").objects().map(::request).filter { it.state == "waiting" }
    }

    /** This phone's own request; null when it is over. */
    fun request(id: String): ApprovalRequest? {
        val reply = call("GET", "/v1/approvals/$id")
        return when (reply.status) {
            200 -> request(reply.json)
            404 -> null
            else -> fail(reply)
        }
    }

    private fun request(json: JSONObject) = ApprovalRequest(json.optString("id"), json.optString("state"), json.optString("offer"), json.optLong("expiresAt"))

    fun answer(id: String) {
        val reply = call("POST", "/v1/approvals/$id/answer", JSONObject().put("reply", REPLY))
        if (reply.status != 204) fail(reply)
    }

    fun decline(id: String) {
        val reply = call("POST", "/v1/approvals/$id/decline")
        if (reply.status != 204 && reply.status != 404) fail(reply)
    }

    fun cancel(id: String) {
        call("DELETE", "/v1/approvals/$id")
    }

    fun export(): JSONObject {
        val reply = call("GET", "/v1/export")
        if (reply.status != 200) fail(reply)
        return reply.json
    }

    private companion object {
        /** {"v":1}: the two devices find each other through the link, so there is nothing to say. */
        const val REPLY = "eyJ2IjoxfQ"
        const val DELETED_PAUSE_MILLIS = 6_000L
    }
}
