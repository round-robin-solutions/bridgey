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

    /** The recovery key, shown once. Not a data class: it must never end up in a log line. */
    class NewKey(val key: String) : AccountPage
    data object EnterKey : AccountPage

    /**
     * What a recovery key opened. [clean]: only this phone will be on the list. [older]: it opened an older copy.
     * [replace]: the service does not know this key, so the copy there goes first.
     */
    data class Restore(val devices: List<AccountMember>, val lastChange: Long, val clean: Boolean, val older: Boolean = false, val replace: Boolean = false) : AccountPage
    data class Join(val step: JoinStep) : AccountPage

    /** Signed in, and the account holds no devices yet. */
    data object Empty : AccountPage
    data object Manage : AccountPage
}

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

/** Something about the copy at the service that only the person can settle. */
enum class BoxProblem { GONE, OTHER_LIST, CANNOT_OPEN, NOT_A_WRITER, WENT_BACK, REPLACE }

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
    val paired: List<AccountPaired> = emptyList(),
    /** Paired devices asked to join, and ones a computer still has to check. */
    val asked: Set<String> = emptySet(),
    val checking: Set<String> = emptySet(),
    val pages: List<AccountPage> = emptyList(),
    val approval: Approval? = null,
    val invitation: Invitation? = null,
    /** "Use the same settings as your other devices?" */
    val sameSettings: Boolean = false,
    /** The recovery key notice was closed; it stays on the account page. */
    val noticeClosed: Long = 0L,
    val boxProblem: BoxProblem? = null,
    val conflict: Boolean = false,
    val busy: Boolean = false,
    val problem: AccountProblem? = null,
) {
    val page: AccountPage
        get() = pages.lastOrNull() ?: when (status.phase) {
            AccountPhase.ON -> AccountPage.Manage
            AccountPhase.WAITING -> AccountPage.Join(JoinStep.Check)
            else -> AccountPage.Start
        }

    /** A pairing on the account pages: its code shows there, and not in the pairing sheet. */
    val ownsPairing: Boolean
        get() = approval?.step in setOf(ApprovalStep.CONNECTING, ApprovalStep.CODE, ApprovalStep.FINISHING) || approval?.pairing != null ||
            (page as? AccountPage.Join)?.step.let { it != null && it !is JoinStep.Check && it !is JoinStep.Done }

    /** Paired for good and not on the list. */
    val unlisted: List<AccountPaired> get() = members.mapTo(HashSet()) { it.deviceId }.let { listed -> paired.filterNot { it.restricted || it.peer.deviceId in listed } }

    val openNotice: RecoveryNotice? get() = status.notice?.takeIf { it.endsAt != noticeClosed }
}
