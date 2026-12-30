package dev.bridgey.android.account

import dev.bridgey.android.connect.ConnectCore
import java.util.Base64
import org.json.JSONArray
import org.json.JSONObject

/** What an op answered. */
sealed interface AccountReply {
    class Ok(val json: JSONObject) : AccountReply

    /** One of the contract's error words, or [AccountCore.UNAVAILABLE]. */
    data class Refused(val error: String, /** What else it said: only `remove` with `brought`. */ val devices: List<AccountMember> = emptyList()) : AccountReply
}

/** This phone, as it pairs. */
class AccountSelf(val deviceId: String, val key: String, val name: String)

/**
 * The accounts code in the connect library (rust/proto/src/account): one command at a time on the stored state, signed
 * with the identity key in the Keystore. A new state is on disk before anybody sees the answer it came with.
 */
class AccountCore(
    private val store: AccountStore,
    private val self: () -> AccountSelf,
    /** The identity key's DER signature (SHA-256) of these bytes. */
    private val sign: (ByteArray) -> ByteArray,
    private val clock: () -> Long = System::currentTimeMillis,
    private val command: (String) -> String? = ::nativeCommand,
) {
    private var state: String? = null
    private var loaded = false

    /** Runs [cmd] and keeps the state it answers with. */
    @Synchronized fun run(cmd: JSONObject): AccountReply = call(cmd).also { reply ->
        if (reply is AccountReply.Ok && !keep(reply)) return AccountReply.Refused(STATE)
    }

    /**
     * Runs [cmd] and keeps nothing: a restore counts only once the service took the box it wrote. [keep] its answer then,
     * or drop it.
     */
    @Synchronized fun preview(cmd: JSONObject): AccountReply = call(cmd)

    /** False when the state did not reach the disk; the answer must not be acted on then. */
    @Synchronized fun keep(reply: AccountReply.Ok): Boolean {
        val next = reply.json.text("state") ?: return true
        return runCatching { store.write(KeystoreAccountStore.STATE, next) }.onSuccess { state = next }.isSuccess
    }

    /** There is a list, or was one, on this phone. False also while its file cannot be opened. */
    val kept: Boolean @Synchronized get() = load() && state != null

    private fun load(): Boolean {
        if (!loaded) {
            // Kept as it is when it cannot be opened: a new state in its place would lose the list.
            state = runCatching { store.read(KeystoreAccountStore.STATE) }.getOrElse { return false }
            loaded = true
        }
        return true
    }

    private fun call(cmd: JSONObject): AccountReply {
        if (!load()) return AccountReply.Refused(STATE)
        val me = self()
        val first = JSONObject()
            .put("c", "account")
            .put("state", state ?: JSONObject.NULL)
            .put("me", JSONObject().put("deviceId", me.deviceId).put("key", me.key).put("platform", "android").put("name", me.name))
            .put("now", clock())
            .put("cmd", cmd)
        var answer = ask(first) ?: return AccountReply.Refused(UNAVAILABLE)
        answer.optJSONArray("sign")?.let { asked ->
            val signatures = asked.strings().map { Base64.getEncoder().encodeToString(sign(Base64.getDecoder().decode(it))) }
            val signed = JSONObject().put("c", "account.signed").put("resume", answer.optString("resume")).put("signatures", JSONArray(signatures))
            answer = ask(signed) ?: return AccountReply.Refused(UNAVAILABLE)
        }
        if (answer.optBoolean("ok")) return AccountReply.Ok(answer)
        val error = answer.text("error")?.takeIf { it in ERRORS } ?: UNAVAILABLE
        return AccountReply.Refused(error, if (error == BROUGHT) answer.optJSONArray("devices").objects().mapNotNull(AccountMember::read) else emptyList())
    }

    private fun ask(call: JSONObject): JSONObject? = command(call.toString())?.let { runCatching { JSONObject(it) }.getOrNull() }

    companion object {
        /** This build's library has no accounts, or none loaded. */
        const val UNAVAILABLE = "unavailable"
        const val STATE = "state"

        /** The device to remove brought others: nothing happened, and the person says which of them go too. */
        const val BROUGHT = "brought"

        private val ERRORS = setOf(
            "invalid", "needs_unlock", "off", "not_listed", "unknown_device", "restricted", "not_connected", "remove_first", "full",
            "too_many", "length", "characters", "check", "wrong_key", "cannot_open", "no_key", "other_list", "conflict", "newer", "expired", STATE, BROUGHT,
        )
    }
}

/** Accounts need no running node, so any handle (0) does. */
private fun nativeCommand(json: String): String? = if (ConnectCore.loaded) runCatching { ConnectCore.nativeCommand(0, json) }.getOrNull() else null
