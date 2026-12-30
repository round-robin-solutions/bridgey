package dev.bridgey.android.account

import org.json.JSONArray
import org.json.JSONObject

/*
 * Optional accounts and Continue with Tailscale (docs/protocol.md "Accounts", account_draft1), as the shared Rust code
 * answers. Nothing here checks a signature, merges a list or reads the stored state: that is rust/proto/src/account, and
 * this phone only does what its answers say.
 */

/** Shown to one's own paired devices only while this phone is on a list, joining or waiting; never to a server or a guest. */
const val ACCOUNT_FEATURE_KEY = "account_draft1"

/** The account.* kinds (the contract scan reads this object). */
object AccountKinds {
    const val INVITE = "account.invite"
    const val JOIN = "account.join"
    const val JOINED = "account.joined"
    const val LIST = "account.list"
    const val KEY = "account.key"
}

val ACCOUNT_KINDS = setOf(AccountKinds.INVITE, AccountKinds.JOIN, AccountKinds.JOINED, AccountKinds.LIST, AccountKinds.KEY)

/**
 * All that passes, either way, on a connection with a computer that may only check this phone: it is not paired, so nothing
 * else is on.
 */
val ACCOUNT_ONLY_KINDS = ACCOUNT_KINDS + setOf("heartbeat.ping", "heartbeat.pong", "features.update", "pairing.cancel")

const val ACCOUNT_MAX_MESSAGE_BYTES = 45_056

/** What an account rests on: our sign-in and the locked box, or the person's own Tailscale. */
enum class AccountWay(val wire: String) { ACCOUNT("account"), TAILSCALE("tailscale") }

enum class AccountScope(val wire: String) { ALL("all"), DEVICE("device") }

/** `status.state`. */
enum class AccountPhase(val wire: String) {
    OFF("off"), JOINING("joining"), WAITING("waiting"), ON("on"),
    /** One device alone trusts this phone. */
    DEVICE("device"),
    REMOVED("removed"),
    /** The list was started again without this phone. */
    RESET("reset"),
    ;

    /** This phone shows [ACCOUNT_FEATURE_KEY] (the core's `shows`). */
    val shows: Boolean get() = this != OFF && this != REMOVED && this != RESET

    /** From here a list can start or be joined. */
    val free: Boolean get() = this != ON && this != WAITING

    companion object {
        fun from(wire: String): AccountPhase = entries.firstOrNull { it.wire == wire } ?: OFF
    }
}

enum class RecoveryState { NONE, UNSAVED, SET }

/** A new recovery key made on another device: [deviceId] made it (null when it is off the list), and the old one ends at [endsAt]. */
data class RecoveryNotice(val deviceId: String?, val name: String, val endsAt: Long)

data class AccountStatus(
    val phase: AccountPhase = AccountPhase.OFF,
    val ways: Set<AccountWay> = emptySet(),
    val lastChange: Long = 0L,
    val recovery: RecoveryState = RecoveryState.NONE,
    val notice: RecoveryNotice? = null,
    /** Restored with the recovery key alone, and not compared with another listed device yet. */
    val unconfirmed: Boolean = false,
    /** The box key has not arrived yet. */
    val keyMissing: Boolean = false,
    /** The box at the service is out of date. */
    val write: Boolean = false,
) {
    companion object {
        fun read(json: JSONObject): AccountStatus {
            val notice = json.optJSONObject("recoveryNotice")
            val by = notice?.optJSONObject("by")
            return AccountStatus(
                phase = AccountPhase.from(json.optString("state")),
                ways = json.optJSONArray("via").strings().mapNotNullTo(HashSet()) { wire -> AccountWay.entries.firstOrNull { it.wire == wire } },
                lastChange = json.optLong("lastChange"),
                recovery = when (json.optString("recovery")) {
                    "set" -> RecoveryState.SET
                    "unsaved" -> RecoveryState.UNSAVED
                    else -> RecoveryState.NONE
                },
                notice = notice?.let { RecoveryNotice(by?.text("deviceId"), by?.text("name").orEmpty(), it.optLong("endsAt")) },
                unconfirmed = json.optBoolean("unconfirmed"),
                keyMissing = json.optBoolean("keyMissing"),
                write = json.optBoolean("write"),
            )
        }
    }
}

/** A device ID with the identity key (standard base64) it is pinned to. */
data class AccountPin(val deviceId: String, val key: String)

/** A device on the list. */
data class AccountMember(
    val deviceId: String,
    val key: String,
    val name: String,
    val platform: String,
    val addedAt: Long = 0L,
    val addedBy: String? = null,
    val self: Boolean = false,
) {
    val pin: AccountPin get() = AccountPin(deviceId, key)

    companion object {
        fun read(json: JSONObject): AccountMember? {
            return AccountMember(
                json.text("deviceId") ?: return null, json.text("key") ?: return null,
                dev.bridgey.android.sanitizedPeerName(json.optString("name"), "Bridgey device"), json.optString("platform"),
                json.optLong("addedAt"), json.text("addedBy"), json.optBoolean("self"),
            )
        }
    }
}

/** `trust`: the whole picture each time, so applying it twice changes nothing. */
data class AccountTrust(
    val members: List<AccountMember> = emptyList(),
    val waiting: List<AccountPin> = emptyList(),
    val removed: List<AccountPin> = emptyList(),
) {
    companion object {
        fun read(json: JSONObject) = AccountTrust(
            json.optJSONArray("members").objects().mapNotNull(AccountMember::read),
            json.optJSONArray("waiting").objects().mapNotNull(::pin),
            json.optJSONArray("removed").objects().mapNotNull(::pin),
        )

        private fun pin(json: JSONObject): AccountPin? = AccountPin(json.text("deviceId") ?: return null, json.text("key") ?: return null)
    }
}

/** A message the core wants sent: to a connected device now, or not at all (the next connection repairs it). */
data class AccountSend(val to: String, val kind: String, val plaintext: String)

internal fun accountSends(json: JSONObject): List<AccountSend> = json.optJSONArray("send").objects().mapNotNull { send ->
    val kind = send.optString("kind").takeIf { it in ACCOUNT_KINDS } ?: return@mapNotNull null
    AccountSend(send.text("to") ?: return@mapNotNull null, kind, send.text("plaintext") ?: return@mapNotNull null)
}

internal fun JSONArray?.objects(): List<JSONObject> = this?.let { array -> (0 until array.length()).mapNotNull(array::optJSONObject) }.orEmpty()

internal fun JSONArray?.strings(): List<String> = this?.let { array -> (0 until array.length()).mapNotNull { array.opt(it) as? String } }.orEmpty()

/** A string field, or null when it is absent, null or empty. */
internal fun JSONObject.text(name: String): String? = (opt(name) as? String)?.takeIf(String::isNotEmpty)
