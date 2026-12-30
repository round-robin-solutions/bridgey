package dev.bridgey.android.account

import dev.bridgey.android.PairingFailure

/** Where joining stands, on the phone that wants to join. */
sealed interface JoinStep {
    /** Waiting for a device the person has. */
    data object Looking : JoinStep
    data class Connecting(val name: String) : JoinStep
    class Code(val name: String, val platform: String?, val code: String, val token: String, val confirmed: Boolean) : JoinStep

    /** The codes matched; the other device's person chooses. */
    data class Answer(val name: String) : JoinStep

    /** Approved from a phone: a computer has to find this phone on its own Tailscale first. */
    data object Check : JoinStep
    data class Done(val name: String, val deviceOnly: Boolean) : JoinStep

    /** Why it stopped: [problem], or [pairing] with the other device's [name]. */
    data class Stopped(val problem: AccountProblem?, val pairing: PairingFailure? = null, val name: String = "") : JoinStep
}

sealed interface AccountPage {
    /** Google, Tailscale, email and password. */
    data object Start : AccountPage
    data object SignIn : AccountPage
    data class Verify(val email: String) : AccountPage
    data class Reset(val email: String, val sent: Boolean) : AccountPage

    /** What we store. */
    data object Stored : AccountPage

    /** Tailscale: whether another device has a list already, which this phone cannot find out. */
    data object Elsewhere : AccountPage
    data object TailscaleMissing : AccountPage
    data object TailscaleOff : AccountPage

    /** The recovery key is not written down yet. Before everything else here, and there is no way round it. */
    data object SaveKey : AccountPage

    /** The recovery key itself. Not a data class: it must never end up in a log line. */
    class NewKey(val key: String) : AccountPage
    data object EnterKey : AccountPage

    /** A new recovery key needs the present one. */
    data object PresentKey : AccountPage

    /** Without the present key the list starts again, and each other device asks its person. */
    data object StartsAgain : AccountPage

    /** What else goes with [name]: the devices it added, all of them unless the person says otherwise. */
    data class Brought(
        val target: RemoveTarget, val name: String, val devices: List<AccountMember>,
        /** When the person unlocked the phone for this one removal. */
        val unlockedAt: Long, val stay: Set<String> = emptySet(),
    ) : AccountPage

    /** After Remove: other sign-ins of the account can end too. */
    data object SignOutOthers : AccountPage

    /** The service wants to know that it is the person, now. */
    data class SignInAgain(val google: Boolean) : AccountPage

    /** What a recovery key opened, before anything changes. */
    data class Restore(val devices: List<AccountMember>, val removed: List<AccountMember>, val lastChange: Long, val doubles: List<AccountMember> = emptyList()) : AccountPage

    /**
     * The list starts again with this phone and the devices the person names ([keep]). Nobody is ticked beforehand: one of
     * them is why this is needed, and a ticked one is trusted without another yes. A row is one membership ([AccountMember.entry]),
     * not a device ID: two with the same ID are two rows, and only one of them can be ticked. [doubles] claim the ID of a device
     * this phone knows with another key, and never come along. [replace]: the copy on the account belongs to another key, and goes.
     */
    data class StartClean(
        val devices: List<AccountMember>, val removed: List<AccountMember>, val from: CopyFrom, val keep: Set<String> = emptySet(), val replace: Boolean = false,
        val doubles: List<AccountMember> = emptyList(),
    ) : AccountPage
    data class Join(val step: JoinStep) : AccountPage

    /** The question itself, opened from its card. It holds what it asks about, so nothing newer can take its place under a finger. */
    data class StartedAgain(val from: AccountPeer) : AccountPage
    class Deleted(val copy: DeletedCopy) : AccountPage

    /** Signed in, and the account holds no devices yet. */
    data object Empty : AccountPage
    data object Manage : AccountPage
}

/** What Remove takes off: a device, or only one membership of two that claim the same device. */
sealed interface RemoveTarget {
    data class Device(val deviceId: String) : RemoveTarget
    data class Double(val entry: String) : RemoveTarget
}

/** A device took itself off, and what it had added is still on the list until the person says otherwise. */
data class Departure(val deviceId: String, val name: String, val brought: List<AccountMember>)

/** Which copy a recovery key opened: the present one, an older one, or what this phone holds itself. */
enum class CopyFrom { NOW, OLDER, HERE }

enum class ApprovalStep { ASKED, CONNECTING, CODE, FINISHING, QUESTION, STOPPED }

/** A device that wants to join, on this phone, which is on the list. */
class Approval(
    val step: ApprovalStep,
    /** The request at the service; null when the device paired with this phone directly. */
    val requestId: String? = null,
    val link: String = "",
    val platform: String? = null,
    val name: String = "",
    val code: String = "",
    val token: String = "",
    val peer: AccountPeer? = null,
    val problem: AccountProblem? = null,
    val pairing: PairingFailure? = null,
) {
    fun at(
        step: ApprovalStep, name: String = this.name, platform: String? = this.platform, code: String = this.code, token: String = this.token,
        peer: AccountPeer? = this.peer, problem: AccountProblem? = null, pairing: PairingFailure? = null,
    ) = Approval(step, requestId, link, platform, name, code, token, peer, problem, pairing)
}

/** A paired device offers its list to this phone. */
data class Invitation(val peer: AccountPeer)

/** A deleted copy that was this list's, and the call that puts it back. */
class DeletedCopy(val revision: String, val deletedAt: Long, val devices: List<String>, val call: SignedCall)

/** Something about the copy at the service that only the person can settle. */
enum class BoxProblem {
    GONE, OTHER_LIST, CANNOT_OPEN, WENT_BACK,

    /** The copy of the earlier list, or of the one a recovery key took the place of, is still there. */
    REPLACE,

    /** The first copy goes up only right after signing in. */
    SIGN_IN,
}

data class AccountUiState(
    /** This build has the accounts code. */
    val available: Boolean = false,
    /** This build has the addresses of the sign-in and box services: Google and email are offered. */
    val service: Boolean = false,
    /** Opened from the welcome screen, on a phone that is being set up. */
    val restoring: Boolean = false,
    val status: AccountStatus = AccountStatus(),
    val signedIn: SignedIn? = null,
    val offer: SignInOffer = SignInOffer(),
    val members: List<AccountMember> = emptyList(),
    /** Listed with another key than the one confirmed here. */
    val clashes: Set<String> = emptySet(),
    /** Not trusted: they claim the ID of a listed device. */
    val doubles: List<AccountMember> = emptyList(),
    val departures: List<Departure> = emptyList(),
    val paired: List<AccountPaired> = emptyList(),
    /** Paired devices asked to join, and ones a computer still has to check. */
    val asked: Set<String> = emptySet(),
    val checking: Set<String> = emptySet(),
    val pages: List<AccountPage> = emptyList(),
    val approval: Approval? = null,
    val invitation: Invitation? = null,

    /** Devices that started the person's list again, and ask whether this phone follows. Each waits on a card, also while others do. */
    val again: List<AccountPeer> = emptyList(),
    /** Asked to follow this phone to the list it started again, by device ID with their names. */
    val following: Map<String, String> = emptyMap(),

    /** Who made a new recovery key, until the person has read it. Empty: nobody knows. */
    val restartedBy: String? = null,

    /** Waits on a card until it is answered. */
    val deleted: DeletedCopy? = null,
    val boxProblem: BoxProblem? = null,
    val conflict: Boolean = false,
    val busy: Boolean = false,
    val problem: AccountProblem? = null,
) {
    /** The key has to be written down first: it is the only way back after a theft, and no device is added before. */
    val keyFirst: Boolean get() = status.phase == AccountPhase.ON && status.recovery == RecoveryState.UNSAVED

    val page: AccountPage
        get() = if (keyFirst) (pages.lastOrNull() as? AccountPage.NewKey) ?: AccountPage.SaveKey else pages.lastOrNull() ?: when (status.phase) {
            AccountPhase.ON -> AccountPage.Manage
            AccountPhase.WAITING -> AccountPage.Join(JoinStep.Check)
            else -> AccountPage.Start
        }

    /** A pairing on the account pages: its code shows there, and not in the pairing sheet. */
    val ownsPairing: Boolean
        get() = approval?.step in setOf(ApprovalStep.CONNECTING, ApprovalStep.CODE, ApprovalStep.FINISHING) || approval?.pairing != null ||
            (page as? AccountPage.Join)?.step.let { it != null && it !is JoinStep.Check && it !is JoinStep.Done }

    /** Paired for good and not on the list. */
    val unlisted: List<AccountPaired> get() = members.mapTo(HashSet()) { it.deviceId }.let { listed -> paired.filterNot { it.restricted || it.peer.deviceId in listed || it.peer.deviceId in following } }
}
