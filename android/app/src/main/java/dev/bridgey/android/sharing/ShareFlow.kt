package dev.bridgey.android.sharing

import dev.bridgey.android.FileTransferState
import dev.bridgey.android.TransferEnd
import dev.bridgey.android.routing.ObservedPresence

data class ShareMac(
    val id: String,
    val name: String,
    val sessionId: String?,
    val allowed: Boolean,
    val presence: ObservedPresence? = null,
    /** This phone's own switch is off for it, so the sheet can offer to turn it on. */
    val offHere: Boolean = false,
    /** Away, and files can wait here until it reconnects. */
    val canWait: Boolean = false,
    /** A server: listed for files, after the computers, and only ever picked by hand. */
    val server: Boolean = false,
) {
    val eligible: Boolean get() = sessionId != null && allowed

    /** It can be chosen: the button then sends, waits, or turns the feature on. */
    val pickable: Boolean get() = eligible || offHere || canWait
}

/** Caller supplies trusted devices only. No wall clock or selected-device preference is used. */
fun shareDestination(macs: List<ShareMac>, lastShared: String?, now: Long): String? {
    val eligible = macs.filter { it.eligible && !it.server }
    val active = eligible.mapNotNull { mac -> mac.presence?.activeAge(now)?.let { mac.id to it } }
        .sortedWith(compareBy<Pair<String, Long>> { it.second }.thenBy { it.first }).firstOrNull()
    return active?.first ?: eligible.firstOrNull { it.id == lastShared }?.id ?: eligible.singleOrNull()?.id
}

/** OFF: Bridgey is turned off on this phone. PARKED: it stays on screen until closed (a parked link, or files that wait). */
enum class SharePhase { OFF, CHOOSING, GRACE, SENDING, SUCCEEDED, PARKED, FAILED, CANCELLED }
data class ShareFlow(
    val phase: SharePhase,
    val target: String? = null,
    val sessionId: String? = null,
    val message: String? = null,
) {
    companion object {
        /**
         * [wanted]: the device the person tapped before the sheet opened. The intent that names it is not proof of that
         * tap, so it only skips the list, and never for a server or with Always ask.
         */
        fun begin(macs: List<ShareMac>, lastShared: String?, alwaysAsk: Boolean, now: Long, wanted: String? = null): ShareFlow {
            val mac = if (wanted != null) macs.firstOrNull { it.id == wanted }
                else shareDestination(macs, lastShared, now)?.let { id -> macs.firstOrNull { it.id == id } }
            val sends = mac != null && mac.eligible && !mac.server && !alwaysAsk
            return ShareFlow(if (sends) SharePhase.GRACE else SharePhase.CHOOSING, mac?.id, mac?.sessionId)
        }
    }

    fun choose(mac: ShareMac): ShareFlow = if (phase == SharePhase.CHOOSING && mac.pickable)
        copy(target = mac.id, sessionId = mac.sessionId) else this

    /** Nothing was picked and a device has just connected: selected, not sent. */
    fun suggest(mac: ShareMac?): ShareFlow = if (phase == SharePhase.CHOOSING && target == null && mac != null)
        copy(target = mac.id, sessionId = mac.sessionId) else this
    fun change(): ShareFlow = if (phase in setOf(SharePhase.GRACE, SharePhase.FAILED))
        copy(phase = SharePhase.CHOOSING, message = null) else this
    fun cancel(): ShareFlow = if (phase != SharePhase.SENDING) copy(phase = SharePhase.CANCELLED) else this
    fun send(macs: List<ShareMac>, unavailable: String): ShareFlow {
        if (phase !in setOf(SharePhase.GRACE, SharePhase.CHOOSING, SharePhase.FAILED)) return this
        val mac = macs.firstOrNull { it.id == target && it.sessionId == sessionId && it.eligible }
        return if (mac == null) copy(phase = SharePhase.FAILED, message = unavailable)
            else copy(phase = SharePhase.SENDING, message = null)
    }

    /** Send when it reconnects. Always a tap: the countdown never leads here. */
    fun sendLater(macs: List<ShareMac>): ShareFlow =
        if (phase in setOf(SharePhase.CHOOSING, SharePhase.FAILED) && macs.any { it.id == target && !it.eligible && it.canWait })
            copy(phase = SharePhase.SENDING, sessionId = null, message = null) else this
    fun finish(success: Boolean, message: String, parked: Boolean = false): ShareFlow = if (phase == SharePhase.SENDING)
        copy(phase = if (!success) SharePhase.FAILED else if (parked) SharePhase.PARKED else SharePhase.SUCCEEDED, message = message) else this
}

/** How far the sheet's own files are. [fraction] is null until the first byte goes. */
data class ShareProgress(val total: Int, val sent: Int, val fraction: Float?, val detail: String?)

/** [ended]: how files that are done ended, kept by the sheet because old rows are pruned. */
fun shareProgress(ids: List<String>, rows: Map<String, FileTransferState>, ended: Map<String, FileTransferState?>): ShareProgress {
    val sent = ids.count { ended[it]?.outcome == TransferEnd.SENT }
    val running = ids.filterNot(ended::containsKey).mapNotNull(rows::get)
    val moved = sent * 100 + running.sumOf { it.progressPercent ?: 0 }
    // "Sending film.mov: 45% · 12 MB of 40 MB": the sheet does not repeat the name.
    val detail = if (ids.size == 1) running.firstOrNull()?.status?.substringAfterLast(": ") else null
    return ShareProgress(ids.size, sent, if (moved == 0) null else (moved / (ids.size * 100f)).coerceIn(0f, 1f), detail)
}
