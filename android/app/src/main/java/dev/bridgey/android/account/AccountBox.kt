package dev.bridgey.android.account

import org.json.JSONArray
import org.json.JSONObject

/** The locked box as the service holds it. */
class StoredBox(val revision: String, private val answer: JSONObject) {
    val box: String get() = answer.optString("box")

    /** The service's whole answer, for the core: who may write the box says whether it is still this list's. */
    fun into(cmd: JSONObject): JSONObject = cmd.apply {
        listOf("box", "writers", "recoveryWriter").forEach { name -> answer.opt(name)?.let { put(name, it) } }
        revision.takeIf(String::isNotEmpty)?.let { put("revision", it) }
    }

    /** The same box, to be written over the one with [revision]. */
    fun over(revision: String) = StoredBox(revision, answer)
}

/** A call only a listed device may make, signed by the core before it is sent. */
class SignedCall(val method: String, val path: String, val body: String, val writer: String, val signature: String) {
    val headers: Map<String, String> get() = mapOf("Bridgey-Writer" to writer, "Bridgey-Signature" to signature)

    companion object {
        fun read(json: JSONObject) = SignedCall(
            json.optString("method"), json.optString("path"), json.optString("body"), json.optString("writer"), json.optString("signature"),
        )
    }
}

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

    /** Signs what the service answers only to a listed device. Null when this phone is not one. Set by the controller. */
    @Volatile var signer: (method: String, path: String, body: String) -> SignedCall? = { _, _, _ -> null }

    /** Only for a listed device: a removed one is still signed in, and this is what it has not. */
    private fun listed(method: String, path: String, body: JSONObject? = null): HttpReply {
        val text = body?.toString().orEmpty()
        val signed = signer(method, path, text) ?: throw AccountException(AccountProblem.FAILED)
        return send(signed)
    }

    private fun send(signed: SignedCall): HttpReply =
        call(signed.method, signed.path, extra = signed.headers, raw = signed.body.takeIf(String::isNotEmpty)?.toByteArray())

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
        signIn.renew()
        return once()
    }

    private fun fail(reply: HttpReply): Nothing = throw AccountException(
        when (reply.error) {
            "approval_waiting" -> AccountProblem.REQUEST_WAITING
            "approvals_blocked" -> AccountProblem.REQUESTS_BLOCKED
            "no_box" -> AccountProblem.NOTHING_YET
            "sign_in_again" -> AccountProblem.SIGN_IN_AGAIN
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

    private fun box(json: JSONObject) = StoredBox(json.optString("revision"), json)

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
            reply.error == "not_a_writer" || reply.error == "recovery_key_only" -> BoxWrite.NOT_A_WRITER to null
            else -> fail(reply)
        }
    }

    /**
     * The box goes, and is kept there for 7 days. The sign-in stays. With [signed] as a listed device of the box; without, as a
     * person who signed in within the last ten minutes. False when that device may not, or the box changed since.
     */
    fun deleteBox(signed: SignedCall?): Boolean {
        val reply = if (signed != null) send(signed) else call("DELETE", "/v1/account")
        if (reply.status == 412 || reply.error == "not_a_writer") return false
        if (reply.status != 204) fail(reply)
        seen = null
        // Tokens from before the deletion are refused.
        pause(DELETED_PAUSE_MILLIS)
        signIn.renew()
        return true
    }

    /** Deleted boxes still kept, as the core reads them. */
    fun deleted(): JSONArray {
        val reply = call("GET", "/v1/box/deleted")
        if (reply.status != 200) fail(reply)
        return reply.json.optJSONArray("boxes") ?: JSONArray()
    }

    /** Puts a deleted box back, exactly as the core signed it. */
    fun putBack(signed: SignedCall) {
        val reply = send(signed)
        if (reply.status != 200) fail(reply)
        seen = null
    }

    fun ask(offer: String): ApprovalRequest {
        val reply = call("POST", "/v1/approvals", JSONObject().put("offer", offer))
        if (reply.status != 201) fail(reply)
        return ApprovalRequest(reply.json.optString("id"), "waiting", offer, reply.json.optLong("expiresAt"))
    }

    /** Requests waiting for a yes: none or one. */
    fun requests(): List<ApprovalRequest> {
        val reply = listed("GET", "/v1/approvals")
        // Not in the box yet, or not any more: there is nothing here for this phone to answer.
        if (reply.error == "not_a_writer") return emptyList()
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
        val reply = listed("POST", "/v1/approvals/$id/answer", JSONObject().put("reply", REPLY))
        if (reply.status != 204) fail(reply)
    }

    fun decline(id: String) {
        val reply = listed("POST", "/v1/approvals/$id/decline")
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
