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

data class AccountStatus(
    val phase: AccountPhase = AccountPhase.OFF,
    val ways: Set<AccountWay> = emptySet(),
    val lastChange: Long = 0L,
    val recovery: RecoveryState = RecoveryState.NONE,
    /** Restored with the recovery key alone, and not compared with another listed device yet. */
    val unconfirmed: Boolean = false,
    /** The box key has not arrived yet. */
    val keyMissing: Boolean = false,
    /** The box at the service is out of date. */
    val write: Boolean = false,
    /** Too large for the box, which only a listed device doing harm brings about: nothing goes up until it is off. */
    val full: Boolean = false,
    /** Started again without the present key, and the new box is not at the service yet. */
    val startedAgain: Boolean = false,
) {
    companion object {
        fun read(json: JSONObject): AccountStatus {
            return AccountStatus(
                phase = AccountPhase.from(json.optString("state")),
                ways = json.optJSONArray("via").strings().mapNotNullTo(HashSet()) { wire -> AccountWay.entries.firstOrNull { it.wire == wire } },
                lastChange = json.optLong("lastChange"),
                recovery = when (json.optString("recovery")) {
                    "set" -> RecoveryState.SET
                    "unsaved" -> RecoveryState.UNSAVED
                    else -> RecoveryState.NONE
                },
                unconfirmed = json.optBoolean("unconfirmed"),
                keyMissing = json.optBoolean("keyMissing"),
                write = json.optBoolean("write"),
                full = json.optBoolean("full"),
                startedAgain = json.optBoolean("startedAgain"),
            )
        }
    }
}

/** A device ID with the identity key (standard base64) it is pinned to. */
data class AccountPin(val deviceId: String, val key: String)

/** Why a device that is not paired may still connect: for account.* and nothing else. */
enum class WaitingWhy(val wire: String) {
    /** A computer that can check this phone. */
    HELPER("helper"),

    /** This phone was asked to a list started again, or asked that device. The only one this phone dials. */
    AGAIN("again"),

    /** It is off the list, and only hears that. */
    REMOVED("removed"),
}

data class AccountWaiting(val pin: AccountPin, val why: WaitingWhy)

/** A device on the list. */
data class AccountMember(
    val deviceId: String,
    val key: String,
    val name: String,
    val platform: String,
    val addedAt: Long = 0L,
    val addedBy: String? = null,
    val self: Boolean = false,
    /** Only in the answer to `remove`: this phone itself stands on it, so it stays. */
    val needed: Boolean = false,
    /** This membership. A device that was taken off and added once more has another one. */
    val entry: String = "",
    /** The name to show for [addedBy], which may be gone. */
    val addedByName: String? = null,
    /** The device that added it took itself off. */
    val adderLeft: Boolean = false,
    /** Only in the answer to `restore`: another row claims the same device ID. */
    val same: Boolean = false,
) {
    val pin: AccountPin get() = AccountPin(deviceId, key)

    companion object {
        fun read(json: JSONObject): AccountMember? {
            return AccountMember(
                // Only the list itself names keys; a question about devices does not.
                json.text("deviceId") ?: return null, json.optString("key"),
                dev.bridgey.android.sanitizedPeerName(json.optString("name"), "Bridgey device"), json.optString("platform"),
                json.optLong("addedAt"), json.text("addedBy"), json.optBoolean("self"), json.optBoolean("needed"), json.optString("entry"),
                json.text("addedByName")?.let { dev.bridgey.android.sanitizedPeerName(it, "Bridgey device") },
                json.optBoolean("adderLeft"), json.optBoolean("same"),
            )
        }
    }
}

/** `trust`: the whole picture each time, so applying it twice changes nothing. */
data class AccountTrust(
    val members: List<AccountMember> = emptyList(),
    val waiting: List<AccountWaiting> = emptyList(),
    val removed: List<AccountPin> = emptyList(),
    /** They claim the ID of another device. Shown, and never trusted, paired or connected to because of it. */
    val doubles: List<AccountMember> = emptyList(),
) {
    companion object {
        fun read(json: JSONObject) = AccountTrust(
            json.optJSONArray("members").objects().mapNotNull(AccountMember::read).filter { it.key.isNotEmpty() },
            // A reason this build does not know (or `check`, which only computers have) opens nothing.
            json.optJSONArray("waiting").objects().mapNotNull { waiting ->
                val why = WaitingWhy.entries.firstOrNull { it.wire == waiting.optString("why") } ?: return@mapNotNull null
                pin(waiting)?.let { AccountWaiting(it, why) }
            },
            json.optJSONArray("removed").objects().mapNotNull(::pin),
            json.optJSONArray("doubles").objects().mapNotNull(AccountMember::read),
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
