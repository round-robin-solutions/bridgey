package dev.bridgey.android.account

import java.net.URLDecoder
import java.net.URLEncoder
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Base64
import org.json.JSONObject

/** The redirect our sign-in service knows this app by. */
const val ACCOUNT_REDIRECT = "in.roundrobin.bridgey:/oauth/callback"

/** What the service offers now; asked for each time the sign-in page opens. */
data class SignInOffer(val signUp: Boolean = true, val google: Boolean = true, val passwordMin: Int = 1)

/** Who is signed in, for the account page. */
data class SignedIn(val email: String, val google: Boolean)

/**
 * Signing in (section C of the accounts contract). The password goes straight to the service in one request and is not kept.
 * The refresh token is kept sealed; it works once, so the new one is on disk before the old one's answer is used. The access
 * token stays in memory. None of them is ever logged.
 */
class AccountSignIn(
    private val base: String,
    /** The box service's address, which the tokens are for. */
    private val resource: String,
    private val store: AccountStore,
    private val http: AccountHttp = UrlAccountHttp,
    private val clock: () -> Long = System::currentTimeMillis,
) {
    private var access: String? = null
    private var accessUntil = 0L
    private val issuer = "$base/api/auth"

    fun signedIn(): SignedIn? = session()?.let { SignedIn(it.optString("email"), it.optBoolean("google")) }

    fun offer(): SignInOffer {
        val reply = reaching { http.send("GET", "$base/native/v1/config?client_id=$CLIENT", emptyMap(), null) }
        if (reply.status != 200) throw AccountException(AccountProblem.SERVER)
        val password = reply.json.optJSONObject("password")
        return SignInOffer(reply.json.optBoolean("sign_up"), reply.json.optBoolean("google"), password?.optInt("min_length") ?: 1)
    }

    /** Emails a code. The answer is the same whoever has the address. */
    fun signUp(email: String) = native("/native/v1/sign-up", JSONObject().put("email", email))

    fun resetPassword(email: String) = native("/native/v1/password-reset", JSONObject().put("email", email))

    fun signIn(email: String, password: String) =
        authorize(JSONObject().put("type", "password").put("email", email).put("password", password), AccountProblem.WRONG_PASSWORD)

    /**
     * The same person once more, because the service wants to know that it is them now (a refresh does not say that). The
     * sign-in from before ends.
     */
    fun signInAgain(password: String) = signIn(session()?.text("email") ?: throw AccountException(AccountProblem.SIGNED_OUT), password)

    /** Finishes a sign-up with the emailed code. */
    fun verify(email: String, code: String, password: String) =
        authorize(JSONObject().put("type", "email_code").put("email", email).put("code", code).put("password", password), AccountProblem.WRONG_CODE)

    private fun authorize(credential: JSONObject, wrong: AccountProblem) {
        val verifier = random()
        val state = random()
        val body = JSONObject()
            .put("redirect_uri", ACCOUNT_REDIRECT).put("scope", SCOPE).put("resource", resource)
            .put("code_challenge", challenge(verifier)).put("code_challenge_method", "S256").put("state", state).put("credential", credential)
        val reply = native("/native/v1/authorize", body, wrong)
        if (!same(reply.json.optString("state"), state) || reply.json.optString("iss") != issuer) throw AccountException(AccountProblem.FAILED)
        redeem(reply.json.optString("authorization_code"), verifier, google = false)
    }

    private fun native(path: String, body: JSONObject, refused: AccountProblem = AccountProblem.CHECK_DETAILS): HttpReply {
        val reply = reaching { http.send("POST", base + path, JSON, body.put("client_id", CLIENT).toString().toByteArray()) }
        if (reply.status == 200) return reply
        throw AccountException(
            when {
                reply.error == "invalid_grant" -> refused
                reply.error == "interaction_required" -> AccountProblem.WEB_ONLY
                reply.json.optString("code") == "SIGN_UP_DISABLED" -> AccountProblem.SIGN_UP_CLOSED
                reply.status == 400 -> AccountProblem.CHECK_DETAILS
                else -> AccountProblem.FAILED
            },
        )
    }

    // MARK: Google, in the browser

    /**
     * The page to open. What its answer must match is sealed on disk, because Android may end Bridgey while the browser is
     * in front. A new one replaces it.
     */
    fun googlePage(): String {
        val verifier = random()
        val state = random()
        store.write(KeystoreAccountStore.SIGN_IN, JSONObject().put("verifier", verifier).put("state", state).put("at", clock()).toString())
        return "$issuer/oauth2/authorize?" + form(
            "response_type" to "code", "client_id" to CLIENT, "redirect_uri" to ACCOUNT_REDIRECT, "scope" to SCOPE, "resource" to resource,
            "code_challenge" to challenge(verifier), "code_challenge_method" to "S256", "state" to state,
        )
    }

    /**
     * The browser came back with [uri]. Another app can claim the same address or open this one with anything, so it counts
     * once, only for a sign-in that left from here in the last quarter of an hour, and only with its state and our issuer.
     * The code is worth nothing without the verifier.
     */
    fun returned(uri: String) {
        val pending = runCatching { store.read(KeystoreAccountStore.SIGN_IN)?.let(::JSONObject) }.getOrNull()
        val query = uri.takeIf { it.substringBefore('?') == ACCOUNT_REDIRECT }?.substringAfter('?', "")?.substringBefore('#')?.let(::parse)
        if (pending == null || query == null || !same(query["state"].orEmpty(), pending.optString("state"))) throw AccountException(AccountProblem.GOOGLE_STOPPED)
        store.delete(KeystoreAccountStore.SIGN_IN)
        val code = query["code"]
        if (clock() - pending.optLong("at") !in 0..SIGN_IN_MILLIS || query["iss"] != issuer || code.isNullOrEmpty()) {
            throw AccountException(AccountProblem.GOOGLE_STOPPED)
        }
        redeem(code, pending.optString("verifier"), google = true)
    }

    // MARK: tokens

    @Synchronized private fun redeem(code: String, verifier: String, google: Boolean) {
        val reply = token("grant_type" to "authorization_code", "code" to code, "code_verifier" to verifier, "redirect_uri" to ACCOUNT_REDIRECT)
        if (reply.status != 200) throw AccountException(AccountProblem.FAILED)
        val old = session()
        val person = subject(reply.json)
        if (old != null && old.text("sub").let { it != null && it != person }) {
            // Another account, while this one is still signed in here: the new sign-in ends at once.
            reply.json.text("refresh_token")?.let(::revoke)
            throw AccountException(AccountProblem.OTHER_ACCOUNT)
        }
        // Saved before the old one ends, so there is never a moment without either.
        keep(reply.json, JSONObject().put("google", google).put("sub", person))
        old?.text("refresh")?.let(::revoke)
    }

    private fun claims(json: JSONObject): JSONObject? =
        json.text("id_token")?.let { runCatching { JSONObject(String(Base64.getUrlDecoder().decode(it.split('.')[1]))) }.getOrNull() }

    private fun subject(json: JSONObject): String? = claims(json)?.text("sub")

    /** Ends one sign-in, and only that one. It is over here whether or not the service hears it. */
    private fun revoke(refresh: String) {
        runCatching { http.send("POST", "$issuer/oauth2/revoke", FORM, form("token" to refresh, "client_id" to CLIENT).toByteArray()) }
    }

    private fun token(vararg fields: Pair<String, String>): HttpReply = reaching {
        http.send("POST", "$issuer/oauth2/token", FORM, form(*fields, "client_id" to CLIENT, "resource" to resource).toByteArray())
    }

    /** Saves the new refresh token first: the old one is used up. */
    private fun keep(json: JSONObject, session: JSONObject) {
        val refresh = json.text("refresh_token") ?: session.text("refresh")
        val token = json.text("access_token")
        if (refresh == null || token == null) throw AccountException(AccountProblem.FAILED)
        session.put("refresh", refresh)
        // For the account page only: nothing is decided by it.
        claims(json)?.text("email")?.let { session.put("email", it) }
        runCatching { store.write(KeystoreAccountStore.SESSION, session.toString()) }.onFailure { throw AccountException(AccountProblem.STATE) }
        access = token
        accessUntil = clock() + (json.optLong("expires_in", 300L) - EARLY_SECONDS) * 1_000
    }

    private fun session(): JSONObject? = runCatching { store.read(KeystoreAccountStore.SESSION)?.let(::JSONObject) }.getOrNull()

    /**
     * An access token: the last one, unless it is over or is the [refused] one. One refresh at a time, whoever asks: the
     * refresh token works once, and using it twice looks like theft and ends the sign-in. An answer that did not come in time
     * is dropped with its connection, and the same token is sent again.
     */
    @Synchronized fun accessToken(refused: String? = null): String {
        access?.takeIf { it != refused && clock() < accessUntil }?.let { return it }
        val session = session() ?: throw AccountException(AccountProblem.SIGNED_OUT)
        val reply = token("grant_type" to "refresh_token", "refresh_token" to session.optString("refresh"))
        if (reply.status != 200) {
            // Signed out elsewhere, or a new password. Pairings and the list stay.
            if (reply.error == "invalid_grant") forget()
            throw AccountException(if (reply.error == "invalid_grant") AccountProblem.SIGNED_OUT else AccountProblem.SERVER)
        }
        keep(reply.json, session)
        return access!!
    }

    /** [send] with a token: a refused one is replaced once. */
    fun authorised(send: (Map<String, String>) -> HttpReply): HttpReply {
        val token = accessToken()
        val reply = reaching { send(bearer(token)) }
        if (reply.status != 401) return reply
        val again = reaching { send(bearer(accessToken(refused = token))) }
        if (again.status == 401) throw AccountException(AccountProblem.SIGNED_OUT)
        return again
    }

    /** The next call gets a new access token: the last one is older than something the service just did. */
    @Synchronized fun renew() {
        access = null
        accessToken()
    }

    /** Ends every other sign-in of the account. Those devices sign in again and stay on the list. */
    fun signOutOthers() {
        val body = JSONObject().put("client_id", CLIENT).put("keep_this", true).toString().toByteArray()
        val reply = authorised { headers -> http.send("POST", "$base/native/v1/sign-out", headers + JSON, body) }
        if (reply.status != 200) throw AccountException(if (reply.json.optString("code") == "SIGN_IN_AGAIN") AccountProblem.SIGN_IN_AGAIN else AccountProblem.FAILED)
    }

    /** Ends this phone's sign-in here even when the service cannot be told. */
    @Synchronized fun signOut() {
        val session = session()
        forget()
        session?.text("refresh")?.let(::revoke)
    }

    @Synchronized fun forget() {
        access = null
        accessUntil = 0
        store.delete(KeystoreAccountStore.SESSION)
    }

    fun export(): JSONObject {
        val reply = authorised { headers -> http.send("GET", "$base/native/v1/account/export?client_id=$CLIENT", headers, null) }
        if (reply.status != 200) throw AccountException(AccountProblem.SERVER)
        return reply.json
    }

    /** Deletes the account and its box for good. [password] confirms it; someone with only Google uses [deletePage]. */
    fun delete(password: String) {
        val credential = JSONObject().put("type", "password").put("password", password)
        val body = JSONObject().put("client_id", CLIENT).put("credential", credential).toString().toByteArray()
        val reply = authorised { headers -> http.send("POST", "$base/native/v1/account/delete", headers + JSON, body) }
        if (reply.status != 200) throw AccountException(if (reply.error == "invalid_grant") AccountProblem.WRONG_PASSWORD else AccountProblem.FAILED)
        forget()
    }

    val deletePage: String get() = "$base/delete-account"

    private fun bearer(token: String) = mapOf("Authorization" to "Bearer $token")

    private fun random(): String = Base64.getUrlEncoder().withoutPadding().encodeToString(ByteArray(32).also(SecureRandom()::nextBytes))

    private fun challenge(verifier: String): String =
        Base64.getUrlEncoder().withoutPadding().encodeToString(MessageDigest.getInstance("SHA-256").digest(verifier.toByteArray()))

    private fun same(a: String, b: String): Boolean = b.isNotEmpty() && MessageDigest.isEqual(a.toByteArray(), b.toByteArray())

    private fun form(vararg fields: Pair<String, String>): String = fields.joinToString("&") { (name, value) -> "$name=${URLEncoder.encode(value, "UTF-8")}" }

    private fun parse(query: String): Map<String, String> = query.split('&').filter { '=' in it }.associate { field ->
        field.substringBefore('=') to runCatching { URLDecoder.decode(field.substringAfter('='), "UTF-8") }.getOrDefault("")
    }

    private companion object {
        const val CLIENT = "mobile"
        const val SCOPE = "openid email offline_access"
        const val SIGN_IN_MILLIS = 15 * 60_000L
        const val EARLY_SECONDS = 30L
        val JSON = mapOf("Content-Type" to "application/json")
        val FORM = mapOf("Content-Type" to "application/x-www-form-urlencoded")
    }
}
