package dev.bridgey.android.account

import dev.bridgey.android.PairingState
import dev.bridgey.android.agents.MadeInvite
import kotlinx.coroutines.flow.StateFlow

/** A device at the other end of an authenticated session. Its key comes from the session, never from a message. */
data class AccountPeer(val deviceId: String, val key: String, val name: String, val platform: String?) {
    val pin: AccountPin get() = AccountPin(deviceId, key)
}

/** A device paired with this phone for good, as the account page lists it. */
data class AccountPaired(
    val peer: AccountPeer,
    val connected: Boolean,
    /** It shows [ACCOUNT_FEATURE_KEY] now: it is on a list. */
    val shows: Boolean,
    /** A server, or paired by a link or over Tailscale without the usual features yet. */
    val restricted: Boolean,
)

/** [clashes]: listed with another key than the one confirmed here. [over]: connected for account.* alone, and not awaited any more. */
class AccountApplied(val clashes: List<AccountMember> = emptyList(), val over: List<String> = emptyList())

/** What accounts need from the coordinator, which owns the sessions, the pairing records and the identity key. */
interface AccountHost {
    val pairingFlow: StateFlow<PairingState>
    fun self(): AccountSelf
    fun sign(data: ByteArray): ByteArray

    /** Sends when the device is connected, and drops it otherwise. */
    fun sendAccount(message: AccountSend): Boolean

    /** Makes the pairing records match the list. */
    fun applyAccountTrust(trust: AccountTrust): AccountApplied

    /** Ends the account.* connections of devices that have nothing left to hear. Called once what was to be sent has gone. */
    fun closeAccountOnly(deviceIds: Collection<String>)
    fun accountPaired(): List<AccountPaired>
    fun advertiseAccount()

    fun makeAccountInvite(controlUrl: String): MadeInvite?
    fun startAccountInvite(link: String, controlUrl: String): Boolean

    /** Codes match on the prompt shown with [token], for a device of one's own. */
    fun confirmForAccount(token: String)
    fun reject(token: String)
    fun cancelPairing()
    fun holdPairingArmed(held: Boolean)

    /** A listed device this phone could not reach away from home yet. */
    fun needsPairSecret(deviceId: String): Boolean
    fun setPairSecret(deviceId: String, secret: ByteArray)
}

/** What `features.update` says about accounts, or null in a build without them ([link] is absent): then not even the key is sent. */
internal fun accountAdvertised(link: AccountLink?, protocol2: Boolean): Boolean? = link?.let { protocol2 && it.shows }

/** What the coordinator tells accounts. */
interface AccountLink {
    /** This phone shows [ACCOUNT_FEATURE_KEY]. */
    val shows: Boolean

    /** The first features.update of a session: before other features start on it. [shows]: that device is on a list too. */
    fun peerReady(peer: AccountPeer, shows: Boolean)
    fun received(peer: AccountPeer, kind: String, plaintext: String)

    /**
     * People compared a code with [peer], and its pairing is about to be written down. Returns once the list knows, so that no
     * earlier removal takes the new pairing away. Called without the coordinator's lock.
     */
    fun paired(peer: AccountPeer)

    /** Both people compared the code. Called while the coordinator holds its lock: it must not call back. */
    fun codeCompared(peer: AccountPeer)
    fun forgotten(deviceId: String)
}
