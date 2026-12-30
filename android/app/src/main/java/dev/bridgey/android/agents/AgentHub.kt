package dev.bridgey.android.agents

import android.app.AlarmManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import dev.bridgey.android.BridgeyLogging
import dev.bridgey.android.LogCategory
import dev.bridgey.android.R
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/** What the hub needs from the session layer (PairingCoordinator). */
interface AgentTransport {
    /** Enqueue one reply to a connected session; true means accepted, not acknowledged socket delivery. */
    fun send(deviceId: String, kind: String, payload: ByteArray): Boolean

    /** Local opaque identity of the authenticated session, never a peer-chosen protocol ID. */
    fun currentSessionToken(deviceId: String): String?

    /** Atomically check identity and enqueue to that exact session; false when closed, replaced, or full. */
    fun sendIfCurrent(deviceId: String, sessionToken: String, kind: String, payload: ByteArray): Boolean

    /** Active on-demand notification snapshot, unavailable without the phone listener. */
    fun notificationSnapshot(limit: Int): AgentNotificationsSnapshot = AgentNotificationsSnapshot(available = false)

    /** Connected agent devices. */
    fun connectedAgents(): List<String>

    /** Connected Macs whose latest map shows agents_mirror_draft1 (this phone always advertises it to Macs). */
    fun mirrorMacs(): List<String>

    /** Every connected device as the Detect codes rule sees it (CodeDetections.ReaderLink). */
    fun readerLinks(): List<ReaderLink>

    /** The agent advertised codes_detect_draft1 in this session: it has the code model and can read candidates. */
    fun canDetect(deviceId: String): Boolean = false

    fun deviceName(deviceId: String): String

    /** Every paired agent device. */
    fun agentIds(): List<String>

    /** How the agent is reached now (lan, vpn, direct, relay), or null. */
    fun route(deviceId: String): String?

    /** Sends features.update (the grants changed) to a connected agent. */
    fun refreshFeatures(deviceId: String)

    /** Stops the phone ringing if [deviceId] started it. */
    fun stopRing(deviceId: String)
}

/** What the device page shows about an agent besides grants and activity. */
data class AgentInfo(val app: String?, val os: String?, val pairedAt: Long?, val lastSeenAt: Long?)

/**
 * Agent devices on this phone: grants with windows, rate limits, the activity list, notifications and questions,
 * clipboard requests, the codes broker and the mirror for the Macs. Grants are decided and enforced here; the
 * agent only learns what it was granted (agent.grants, features.update).
 */
class AgentHub(
    private val context: Context,
    private val scope: CoroutineScope,
    private val transport: AgentTransport,
    private val clock: () -> Long = System::currentTimeMillis,
    private val freshnessClock: () -> Long = { android.os.SystemClock.elapsedRealtime() },
) {
    private val directory = File(context.noBackupFilesDir, "agents")
    private val preferences = context.getSharedPreferences("bridgey.agents", Context.MODE_PRIVATE)
    val grants = AgentGrantBook(SharedPreferencesGrantStore(context), clock)
    private val limits = AgentRateLimits(clock)
    val audit = AgentAuditLog(File(directory, "audit"), clock)
    private val asks = AgentAskBook(File(directory, "asks.json"), clock)
    val codes = CodesBroker(clock, freshnessClock)
    private val detections = CodeDetections(clock)

    /** Codes over cloud (CloudCodes.kt), set by the application; null in tests and builds without a relay. */
    @Volatile var cloud: CloudCodes? = null

    /** One cloud read happened: its word (CloudRead) and the app's name, for the phone's activity list. */
    @Volatile var onCloudRead: (outcome: String, appName: String) -> Unit = { _, _ -> }

    /** This phone reads code messages itself now (codes/PhoneCodes.kt): it has the reader and Android shows it the text. */
    @Volatile var phoneReads: () -> Boolean = { false }

    /** Show codes on this phone is on: codes are wanted here, whatever the agents may read. */
    @Volatile var codesShownHere: () -> Boolean = { false }

    /** A code a server or the cloud found for this phone, for Show codes on this phone. */
    @Volatile var onCodeFound: (CodeFound) -> Unit = {}
    private val notifier = AgentNotifier(context)
    private data class QueryOwner(val deviceId: String, val sessionToken: String, val queryId: String)
    private data class PendingCodeQuery(val messageId: String, val timer: Job)
    private data class PendingClipboard(val deviceId: String, val sessionToken: String, val messageId: String, val request: ClipboardRequest, val timer: Job)
    // These maps and every authority mutation/delivery are protected by this Hub's monitor.
    private val heldTimers = HashMap<QueryOwner, PendingCodeQuery>()
    // A fresh phone-local action ID prevents an old PendingIntent approving a reused wire requestId.
    private val clipRequests = HashMap<String, PendingClipboard>()
    private var expiryJob: Job? = null
    private var scheduledAt: Long? = null
    private var stateJob: Job? = null
    private val mutableChanges = MutableStateFlow(0L)

    /** Bumped on every change the device page shows (grants, activity, hello). */
    val changes: StateFlow<Long> = mutableChanges.asStateFlow()

    init {
        scope.launch {
            // Questions whose expiry passed while Bridgey was not running.
            expireAsks()
            checkExpiry()
        }
    }

    private fun changed() {
        mutableChanges.value = mutableChanges.value + 1
        scheduleAgentsState()
    }

    fun info(deviceId: String): AgentInfo = AgentInfo(
        app = preferences.getString("$deviceId.app", null),
        os = preferences.getString("$deviceId.os", null),
        pairedAt = preferences.getLong("$deviceId.pairedAt", 0L).takeIf { it > 0 },
        lastSeenAt = preferences.getLong("$deviceId.lastSeen", 0L).takeIf { it > 0 },
    )

    /** Download/Bridgey/<device name>, the folder Send you files lands in (also the grant's scope). */
    fun filesFolder(deviceId: String): String = "Download/Bridgey/${agentFolderName(transport.deviceName(deviceId))}"

    fun views(deviceId: String): List<GrantView> = grants.views(deviceId, filesFolder(deviceId))

    fun isOn(deviceId: String, grant: AgentGrant): Boolean = grants.isOn(deviceId, grant).also { if (!it) checkExpirySoon() }

    // MARK: pairing and sessions

    /** A first pairing by invite finished: everything off, whatever this server was allowed before, and recorded. */
    fun paired(deviceId: String) {
        grants.forget(deviceId)
        preferences.edit().putLong("$deviceId.pairedAt", clock()).apply()
        audit.record(deviceId, AuditAction.PAIR, AuditOutcome.OK)
        changed()
    }

    /** The agent's session authenticated: last seen, and the endings of questions it may have missed. */
    @Synchronized fun sessionStarted(deviceId: String, sessionToken: String) {
        if (transport.currentSessionToken(deviceId) != sessionToken) return
        cancelSessionWork(deviceId, exceptSession = sessionToken)
        preferences.edit().putLong("$deviceId.lastSeen", clock()).apply()
        asks.endedFor(deviceId).forEach(::sendEnding)
        changed()
    }

    @Synchronized fun sessionEnded(deviceId: String, sessionToken: String) {
        preferences.edit().putLong("$deviceId.lastSeen", clock()).apply()
        cancelSessionWork(deviceId, onlySession = sessionToken)
        changed()
    }

    private fun cancelSessionWork(deviceId: String, onlySession: String? = null, exceptSession: String? = null) {
        heldTimers.keys.filter { it.deviceId == deviceId && (onlySession == null || it.sessionToken == onlySession) && it.sessionToken != exceptSession }
            .forEach { key ->
                codes.release(key.deviceId, key.sessionToken, key.queryId)
                heldTimers.remove(key)?.timer?.cancel()
            }
        clipRequests.filterValues { it.deviceId == deviceId && (onlySession == null || it.sessionToken == onlySession) && it.sessionToken != exceptSession }
            .keys.toList().forEach(::removeClipboardRequest)
    }

    private fun cancelGrantWork(deviceId: String, grant: AgentGrant) {
        if (grant == AgentGrant.CODES) codes.releaseAll(deviceId).forEach {
            val key = QueryOwner(it.deviceId, it.sessionToken, it.query.queryId)
            val pending = heldTimers.remove(key) ?: return@forEach
            pending.timer.cancel()
            transport.sendIfCurrent(deviceId, it.sessionToken, AgentKinds.REQUEST_RESULT,
                requestResultPayload(pending.messageId, AgentKinds.CODES_QUERY, AgentStatus.NOT_GRANTED, grant = grant))
        }
        if (grant == AgentGrant.CLIPBOARD_REQUEST) clipRequests.filterValues { it.deviceId == deviceId }.keys.toList().forEach { actionId ->
            val pending = removeClipboardRequest(actionId) ?: return@forEach
            transport.sendIfCurrent(deviceId, pending.sessionToken, AgentKinds.REQUEST_RESULT,
                requestResultPayload(pending.messageId, AgentKinds.CLIPBOARD_REQUEST, AgentStatus.NOT_GRANTED, grant = grant))
        }
    }

    /** After features.update to the agent: the grants as it should show them. */
    fun sendGrants(deviceId: String) {
        transport.send(deviceId, AgentKinds.GRANTS, agentGrantsPayload(views(deviceId)))
    }

    /** The phone's features.update to an agent: what Rahul granted (all other keys false, notifications always false). */
    fun featureValues(deviceId: String): Map<String, Boolean> {
        val now = clock()
        return mapOf(
            "clipboard" to grants.isOn(deviceId, AgentGrant.CLIPBOARD, now),
            "files" to grants.isOn(deviceId, AgentGrant.FILES, now),
            "notifications" to false,
            "battery" to grants.isOn(deviceId, AgentGrant.BATTERY, now),
            "find_device" to grants.isOn(deviceId, AgentGrant.RING, now),
            "ping" to grants.isOn(deviceId, AgentGrant.RING, now),
            AGENT_FEATURE_KEY to true,
            NOTIFY_FEATURE_KEY to grants.isOn(deviceId, AgentGrant.NOTIFY, now),
            ASK_FEATURE_KEY to grants.isOn(deviceId, AgentGrant.ASK, now),
            CLIPBOARD_REQUEST_FEATURE_KEY to grants.isOn(deviceId, AgentGrant.CLIPBOARD_REQUEST, now),
            AGENT_CODES_FEATURE_KEY to grants.isOn(deviceId, AgentGrant.CODES, now),
            AGENT_NOTIFICATIONS_FEATURE_KEY to grants.isOn(deviceId, AgentGrant.NOTIFICATIONS, now),
            CODES_DETECT_FEATURE_KEY to grants.isOn(deviceId, AgentGrant.CODES_DETECT, now),
        )
    }

    @Synchronized fun forget(deviceId: String) {
        asks.forget(deviceId)
        grants.forget(deviceId)
        limits.forget(deviceId)
        cancelSessionWork(deviceId)
        codes.releaseAll(deviceId)
        detections.forget(deviceId)
        notifier.cancelAll(deviceId)
        audit.clear(deviceId)
        preferences.edit().remove("$deviceId.app").remove("$deviceId.os").remove("$deviceId.pairedAt").remove("$deviceId.lastSeen").apply()
        changed()
    }

    // MARK: grants

    /**
     * Rahul switched [grant] on (for [window]) or off, on this phone or on [macName]. Sends features.update and
     * agent.grants to the agent and agents.state to the Macs.
     */
    @Synchronized fun setGrant(deviceId: String, grant: AgentGrant, on: Boolean, window: GrantWindow?, macName: String? = null) {
        if (!grants.set(deviceId, grant, on, window)) return
        val detail = buildString {
            append(grant.key).append(' ').append(if (on) window?.wire ?: "on" else "off")
            // As the spec words it, the same on every surface (the activity list is data, not UI text).
            macName?.let { append(", changed on ").append(it) }
        }
        audit.record(deviceId, AuditAction.GRANT_CHANGE, AuditOutcome.OK, detail)
        if (!on) cancelGrantWork(deviceId, grant)
        if (!on && grant == AgentGrant.RING) transport.stopRing(deviceId)
        if (!on && grant == AgentGrant.CODES && transport.agentIds().none { grants.isOn(it, AgentGrant.CODES) }) codes.clear().forEach { heldTimers.remove(QueryOwner(it.deviceId, it.sessionToken, it.query.queryId))?.timer?.cancel() }
        if (grants.views(deviceId, "").none { it.state == GrantShown.WAITING }) notifier.cancelGrantRequest(deviceId)
        grantsChanged(deviceId)
    }

    private fun grantsChanged(deviceId: String) {
        transport.refreshFeatures(deviceId)
        checkExpiry()
        changed()
    }

    /** Ends every window that is over; reschedules the next check (a coroutine while running, an alarm in Doze). */
    @Synchronized fun checkExpiry() {
        val ended = grants.expireDue()
        ended.forEach { expired ->
            cancelGrantWork(expired.deviceId, expired.grant)
            audit.record(expired.deviceId, AuditAction.GRANT_EXPIRED, AuditOutcome.EXPIRED, "${expired.grant.key} ${expired.window?.wire.orEmpty()}".trim())
            if (expired.grant == AgentGrant.RING) transport.stopRing(expired.deviceId)
        }
        ended.map { it.deviceId }.distinct().forEach { deviceId ->
            transport.refreshFeatures(deviceId)
            BridgeyLogging.i(LogCategory.CONNECTION, "AGENT grants expired peer=${deviceId.take(8)}")
        }
        // A request nobody decided within 24 hours: the agent sees it off again.
        val unwaited = grants.takeWaitingCleared() - ended.map { it.deviceId }.toSet()
        unwaited.forEach(::sendGrants)
        if (ended.isNotEmpty() || unwaited.isNotEmpty()) changed()
        expireAsks()
        val next = listOfNotNull(grants.nextChangeAt(), asks.nextExpiry()).minOrNull()
        if (next == scheduledAt && expiryJob?.isActive == true) return
        scheduledAt = next
        expiryJob?.cancel()
        if (next != null) {
            val wait = (next - clock()).coerceAtLeast(0) + 50
            expiryJob = scope.launch {
                delay(wait)
                checkExpiry()
            }
            scheduleAlarm(next)
        }
    }

    private fun checkExpirySoon() {
        val next = grants.nextChangeAt() ?: return
        if (next <= clock()) scope.launch { checkExpiry() }
    }

    private fun scheduleAlarm(at: Long) {
        runCatching {
            val alarms = context.getSystemService(AlarmManager::class.java)
            val intent = Intent(context, AgentActionReceiver::class.java).setAction(AgentNotifier.ACTION_EXPIRY)
            val pending = PendingIntent.getBroadcast(context, 71_010, intent, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
            // Inexact is enough: every use checks the time too; this makes features.update go out near the end.
            alarms.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pending)
        }
    }

    /** A preset after an invite pairing: its grants on for [window] (asked like any switch). Codes is never in one. */
    fun applyPreset(deviceId: String, preset: GrantPreset, window: GrantWindow) {
        preset.grants.forEach { setGrant(deviceId, it, on = true, window = window) }
    }

    /** Clear activity on the device page. */
    fun clearActivity(deviceId: String) {
        audit.clear(deviceId)
        changed()
    }

    // MARK: messages from an agent

    /** One decrypted agent.* (and notify.*, ask.*, clipboard.request, codes.*) message from agent [deviceId]. */
    @Synchronized fun receive(deviceId: String, sessionToken: String, kind: String, messageId: String, plaintext: ByteArray) {
        if (transport.currentSessionToken(deviceId) != sessionToken) return
        checkExpiry()
        when (kind) {
            AgentKinds.HELLO -> hello(deviceId, plaintext)
            AgentKinds.GRANT_REQUEST -> grantRequest(deviceId, messageId, plaintext)
            AgentKinds.NOTIFY_POST -> notifyPost(deviceId, messageId, plaintext)
            AgentKinds.ASK_REQUEST -> askRequest(deviceId, messageId, plaintext)
            AgentKinds.ASK_CANCEL -> askCancel(deviceId, messageId, plaintext)
            AgentKinds.ASK_STATUS -> askStatus(deviceId, messageId, plaintext)
            AgentKinds.CLIPBOARD_REQUEST -> clipboardRequest(deviceId, sessionToken, messageId, plaintext)
            AgentKinds.CODES_QUERY -> codesQuery(deviceId, sessionToken, messageId, plaintext)
            AgentKinds.NOTIFICATIONS_QUERY -> notificationsQuery(deviceId, sessionToken, messageId, plaintext)
            AgentKinds.CODES_CANCEL -> decodeCodesCancel(plaintext)?.let { queryId ->
                codes.release(deviceId, sessionToken, queryId)?.let { heldTimers.remove(QueryOwner(deviceId, sessionToken, queryId))?.timer?.cancel() }
            }
            AgentKinds.CODES_DETECTED -> codesDetected(deviceId, plaintext)
        }
    }

    private fun result(deviceId: String, ref: String, kind: String, status: String, retryAfterMs: Long? = null, grant: AgentGrant? = null) {
        transport.send(deviceId, AgentKinds.REQUEST_RESULT, requestResultPayload(ref, kind, status, retryAfterMs, grant))
    }

    /**
     * The grant and rate check for an agent request of [kind] (ref [messageId]): true when it may go ahead;
     * otherwise refused with not_granted or rate_limited, and recorded as [action] when given.
     */
    fun admit(deviceId: String, messageId: String, kind: String, grant: AgentGrant, rate: AgentAction?, action: String? = null, detail: String? = null): Boolean {
        if (!isOn(deviceId, grant)) {
            result(deviceId, messageId, kind, AgentStatus.NOT_GRANTED, grant = grant)
            action?.let { audit.record(deviceId, it, AuditOutcome.NOT_GRANTED, detail) }
            transport.refreshFeatures(deviceId)
            changed()
            return false
        }
        val wait = rate?.let { limits.acquire(deviceId, it) }
        if (wait != null) {
            result(deviceId, messageId, kind, AgentStatus.RATE_LIMITED, retryAfterMs = wait)
            action?.let { audit.record(deviceId, it, AuditOutcome.RATE_LIMITED, detail) }
            changed()
            return false
        }
        return true
    }

    /** A kind an agent may not send (or this version does not know): refused, so the agent can say why. */
    fun unsupported(deviceId: String, messageId: String, kind: String) {
        result(deviceId, messageId, kind, AgentStatus.UNSUPPORTED)
    }

    fun invalid(deviceId: String, messageId: String, kind: String) {
        result(deviceId, messageId, kind, AgentStatus.INVALID)
    }

    fun record(deviceId: String, action: String, outcome: String, detail: String? = null) {
        audit.record(deviceId, action, outcome, detail)
        changed()
    }

    private fun hello(deviceId: String, plaintext: ByteArray) {
        val hello = decodeAgentHello(plaintext) ?: return
        if (hello.platform != AGENT_PLATFORM) return
        preferences.edit().putString("$deviceId.app", hello.app).putString("$deviceId.os", hello.os).apply()
        changed()
    }

    private fun grantRequest(deviceId: String, messageId: String, plaintext: ByteArray) {
        val request = decodeGrantRequest(plaintext) ?: return invalid(deviceId, messageId, AgentKinds.GRANT_REQUEST)
        val wait = limits.acquire(deviceId, AgentAction.GRANT_REQUEST)
        if (wait != null) {
            audit.record(deviceId, AuditAction.GRANT_REQUEST, AuditOutcome.RATE_LIMITED, request.grants.joinToString(" ") { it.key })
            changed()
            return result(deviceId, messageId, AgentKinds.GRANT_REQUEST, AgentStatus.RATE_LIMITED, retryAfterMs = wait)
        }
        val waiting = grants.markWaiting(deviceId, request.grants)
        audit.record(deviceId, AuditAction.GRANT_REQUEST, AuditOutcome.OK, request.grants.joinToString(" ") { it.key })
        result(deviceId, messageId, AgentKinds.GRANT_REQUEST, AgentStatus.OK)
        if (waiting.isNotEmpty()) {
            notifier.grantRequest(deviceId, transport.deviceName(deviceId), waiting.map { grantTitle(context, it) }, request.note)
            sendGrants(deviceId)
        }
        checkExpiry()
        changed()
    }

    private fun notifyPost(deviceId: String, messageId: String, plaintext: ByteArray) {
        val post = decodeNotifyPost(plaintext) ?: return invalid(deviceId, messageId, AgentKinds.NOTIFY_POST)
        val rate = if (post.priority == NotifyPriority.HIGH) AgentAction.NOTIFY_HIGH else AgentAction.NOTIFY
        if (!admit(deviceId, messageId, AgentKinds.NOTIFY_POST, AgentGrant.NOTIFY, rate, AuditAction.NOTIFY, post.title)) return
        notifier.post(deviceId, transport.deviceName(deviceId), post)
        audit.record(deviceId, AuditAction.NOTIFY, AuditOutcome.DELIVERED, post.title)
        transport.send(deviceId, AgentKinds.NOTIFY_RESULT, notifyResultPayload(post.notifyId))
        changed()
    }

    // MARK: questions

    private fun askRequest(deviceId: String, messageId: String, plaintext: ByteArray) {
        val request = decodeAskRequest(plaintext, clock()) ?: return invalid(deviceId, messageId, AgentKinds.ASK_REQUEST)
        // A retry after a reconnect: the ask's current state, never a second notification.
        asks.get(deviceId, request.askId)?.let { return sendState(it) }
        if (!isOn(deviceId, AgentGrant.ASK)) {
            admit(deviceId, messageId, AgentKinds.ASK_REQUEST, AgentGrant.ASK, null, AuditAction.ASK, request.title)
            return
        }
        if (asks.openCount(deviceId) >= ASKS_PENDING_PER_AGENT || asks.openCount() >= ASKS_PENDING_ON_PHONE) {
            return result(deviceId, messageId, AgentKinds.ASK_REQUEST, AgentStatus.BUSY)
        }
        if (!admit(deviceId, messageId, AgentKinds.ASK_REQUEST, AgentGrant.ASK, AgentAction.ASK, AuditAction.ASK, request.title)) return
        val record = AskRecord(
            deviceId = deviceId, askId = request.askId, title = request.title, body = request.body, options = request.options,
            allowText = request.allowText, textHint = request.textHint, requireUnlock = request.requireUnlock,
            expiresAt = request.expiresAt, from = request.from, postedAt = clock(),
            notificationId = "$deviceId/${request.askId}".hashCode(),
        )
        asks.add(record)
        notifier.ask(transport.deviceName(deviceId), record)
        audit.record(deviceId, AuditAction.ASK, AuditOutcome.DELIVERED, request.title)
        transport.send(deviceId, AgentKinds.ASK_POSTED, askRefPayload(request.askId))
        checkExpiry()
        changed()
    }

    /** The ask's latest message: ask.posted while open, else how it ended. */
    private fun sendState(record: AskRecord) {
        when (record.state) {
            AskState.OPEN -> transport.send(record.deviceId, AgentKinds.ASK_POSTED, askRefPayload(record.askId))
            AskState.CANCELLED -> transport.send(record.deviceId, AgentKinds.ASK_CANCELLED, askRefPayload(record.askId))
            else -> sendEnding(record)
        }
    }

    private fun sendEnding(record: AskRecord) {
        when (record.state) {
            AskState.ANSWERED -> askAnswerPayload(record.askId, record.option, record.text, record.endedAt ?: clock())
                ?.let { transport.send(record.deviceId, AgentKinds.ASK_ANSWER, it) }
            AskState.DISMISSED -> transport.send(record.deviceId, AgentKinds.ASK_DISMISSED, askRefPayload(record.askId))
            AskState.EXPIRED -> transport.send(record.deviceId, AgentKinds.ASK_EXPIRED, askRefPayload(record.askId))
            AskState.CANCELLED -> transport.send(record.deviceId, AgentKinds.ASK_CANCELLED, askRefPayload(record.askId))
            AskState.OPEN -> Unit
        }
    }

    private fun askCancel(deviceId: String, messageId: String, plaintext: ByteArray) {
        val askId = decodeAskRef(plaintext) ?: return invalid(deviceId, messageId, AgentKinds.ASK_CANCEL)
        val record = asks.get(deviceId, askId) ?: return result(deviceId, messageId, AgentKinds.ASK_CANCEL, AgentStatus.UNKNOWN)
        if (record.state != AskState.OPEN) return sendState(record)
        asks.end(deviceId, askId, AskState.CANCELLED)
        notifier.cancelAsk(deviceId, askId)
        transport.send(deviceId, AgentKinds.ASK_CANCELLED, askRefPayload(askId))
        changed()
    }

    private fun askStatus(deviceId: String, messageId: String, plaintext: ByteArray) {
        val askId = decodeAskRef(plaintext) ?: return invalid(deviceId, messageId, AgentKinds.ASK_STATUS)
        val record = asks.get(deviceId, askId) ?: return result(deviceId, messageId, AgentKinds.ASK_STATUS, AgentStatus.UNKNOWN)
        sendState(record)
    }

    /** An open ask, for the in-app answer dialog (older Android with requireUnlock, or a tap on the notification). */
    fun openAsk(deviceId: String, askId: String): AskRecord? = asks.get(deviceId, askId)?.takeIf { it.state == AskState.OPEN && clock() < it.expiresAt }

    /** Rahul answered on the notification or in Bridgey: [option], or [text] when the ask allows text. */
    fun answer(deviceId: String, askId: String, option: String?, text: String?) {
        val record = asks.get(deviceId, askId) ?: return
        if (record.state != AskState.OPEN) return
        if (clock() >= record.expiresAt) return expireAsks()
        val cleanText = text?.trim()?.takeIf { it.isNotEmpty() }?.let { if (it.codePointCount(0, it.length) > ASK_TEXT_MAX_CHARS) it.take(ASK_TEXT_MAX_CHARS) else it }
        val chosen = option?.takeIf { id -> record.options.any { it.id == id } }
        if (chosen == null && (cleanText == null || !record.allowText)) return
        val ended = asks.end(deviceId, askId, AskState.ANSWERED, option = chosen, text = if (chosen == null) cleanText else null) ?: return
        notifier.cancelAsk(deviceId, askId)
        // The answer's text never goes in the activity list.
        audit.record(deviceId, AuditAction.ANSWER, AuditOutcome.answered(chosen ?: "text"), record.title)
        sendEnding(ended)
        changed()
    }

    /** The question was swiped away (an expired one counts as expired). */
    fun dismissed(deviceId: String, askId: String) {
        val record = asks.get(deviceId, askId)?.takeIf { it.state == AskState.OPEN } ?: return
        if (clock() >= record.expiresAt) return expireAsks()
        val ended = asks.end(deviceId, askId, AskState.DISMISSED) ?: return
        audit.record(deviceId, AuditAction.ANSWER, AuditOutcome.DISMISSED, record.title)
        sendEnding(ended)
        changed()
    }

    private fun expireAsks() {
        asks.expiredOpen().forEach { record ->
            val ended = asks.end(record.deviceId, record.askId, AskState.EXPIRED) ?: return@forEach
            notifier.cancelAsk(record.deviceId, record.askId)
            audit.record(record.deviceId, AuditAction.ANSWER, AuditOutcome.EXPIRED, record.title)
            sendEnding(ended)
            changed()
        }
    }

    /** One ephemeral snapshot; no content in activity, persistence, diagnostics, or mirrored state. */
    private fun notificationsQuery(deviceId: String, sessionToken: String, messageId: String, plaintext: ByteArray) {
        val query = decodeAgentNotificationsQuery(plaintext) ?: return invalid(deviceId, messageId, AgentKinds.NOTIFICATIONS_QUERY)
        if (!admit(deviceId, messageId, AgentKinds.NOTIFICATIONS_QUERY, AgentGrant.NOTIFICATIONS, null, AuditAction.NOTIFICATIONS_READ)) return
        val snapshot = runCatching { transport.notificationSnapshot(query.limit) }.getOrElse { AgentNotificationsSnapshot(available = false) }
        // Source access can race with grant expiry or a transport replacement; never send to a replacement session.
        if (!grants.isOn(deviceId, AgentGrant.NOTIFICATIONS)) return
        if (!transport.sendIfCurrent(deviceId, sessionToken, AgentKinds.NOTIFICATIONS_RESULT, agentNotificationsResultPayload(query.queryId, snapshot, query.limit))) return
        audit.record(deviceId, AuditAction.NOTIFICATIONS_READ, if (snapshot.available) AuditOutcome.DELIVERED else AuditOutcome.DECLINED)
        changed()
    }

    // MARK: clipboard requests

    private fun clipboardRequest(deviceId: String, sessionToken: String, messageId: String, plaintext: ByteArray) {
        val request = decodeClipboardRequest(plaintext, clock()) ?: return invalid(deviceId, messageId, AgentKinds.CLIPBOARD_REQUEST)
        if (!isOn(deviceId, AgentGrant.CLIPBOARD_REQUEST)) {
            admit(deviceId, messageId, AgentKinds.CLIPBOARD_REQUEST, AgentGrant.CLIPBOARD_REQUEST, null, AuditAction.CLIPBOARD_REQUEST)
            return
        }
        // A replacement session cannot be kept busy by a stale approval.
        cancelSessionWork(deviceId, exceptSession = sessionToken)
        if (clipRequests.values.any { it.deviceId == deviceId }) return result(deviceId, messageId, AgentKinds.CLIPBOARD_REQUEST, AgentStatus.BUSY)
        if (!admit(deviceId, messageId, AgentKinds.CLIPBOARD_REQUEST, AgentGrant.CLIPBOARD_REQUEST, AgentAction.CLIP_GET, AuditAction.CLIPBOARD_REQUEST)) return
        val actionId = java.util.UUID.randomUUID().toString()
        val timer = scope.launch {
            delay((request.expiresAt - clock()).coerceAtLeast(0))
            clipboardAnswered(deviceId, actionId, ClipResponseStatus.EXPIRED)
        }
        clipRequests[actionId] = PendingClipboard(deviceId, sessionToken, messageId, request, timer)
        notifier.clipboardRequest(deviceId, transport.deviceName(deviceId), actionId, request.expiresAt)
    }

    private fun removeClipboardRequest(actionId: String): PendingClipboard? = clipRequests.remove(actionId)?.also {
        it.timer.cancel()
        notifier.cancelClipboardRequest(it.deviceId, actionId)
    }

    private fun validClipboardRequest(deviceId: String, actionId: String): PendingClipboard? {
        val pending = clipRequests[actionId]?.takeIf { it.deviceId == deviceId } ?: return null
        if (clock() >= pending.request.expiresAt || !grants.isOn(deviceId, AgentGrant.CLIPBOARD_REQUEST) ||
            transport.currentSessionToken(deviceId) != pending.sessionToken) {
            removeClipboardRequest(actionId)
            return null
        }
        return pending
    }

    /** Validate before touching the clipboard; revalidate on the IO scope at the serialized send boundary. */
    @Synchronized fun clipboardReadAndSend(deviceId: String, actionId: String, read: () -> Pair<String, String?>) {
        if (validClipboardRequest(deviceId, actionId) == null) return
        val (text, html) = read()
        val bounded = boundedClip(text, html)
        scope.launch {
            clipboardAnswered(deviceId, actionId, ClipResponseStatus.SENT, bounded.first, bounded.second)
        }
    }

    @Synchronized fun clipboardDeny(deviceId: String, actionId: String) = clipboardAnswered(deviceId, actionId, ClipResponseStatus.DECLINED)

    @Synchronized private fun clipboardAnswered(deviceId: String, actionId: String, status: ClipResponseStatus, text: String? = null, html: String? = null) {
        val pending = clipRequests[actionId]?.takeIf { it.deviceId == deviceId } ?: return
        val authorized = grants.isOn(deviceId, AgentGrant.CLIPBOARD_REQUEST) && transport.currentSessionToken(deviceId) == pending.sessionToken
        val entry = removeClipboardRequest(actionId) ?: return
        if (!authorized) return
        val final = if (clock() >= entry.request.expiresAt) ClipResponseStatus.EXPIRED else status
        val delivered = clipboardResponsePayload(entry.request.requestId, final, text.takeIf { final == ClipResponseStatus.SENT }, html.takeIf { final == ClipResponseStatus.SENT })
            ?.let { transport.sendIfCurrent(deviceId, entry.sessionToken, AgentKinds.CLIPBOARD_RESPONSE, it) } == true
        val outcome = when {
            !delivered -> AuditOutcome.EXPIRED
            final == ClipResponseStatus.SENT -> AuditOutcome.DELIVERED
            final == ClipResponseStatus.DECLINED -> AuditOutcome.DECLINED
            else -> AuditOutcome.EXPIRED
        }
        // Never the clipboard's content.
        audit.record(deviceId, AuditAction.CLIPBOARD_REQUEST, outcome)
        changed()
    }

    @Synchronized fun clipboardPending(deviceId: String, actionId: String): Boolean = validClipboardRequest(deviceId, actionId) != null

    // MARK: codes

    private fun codesQuery(deviceId: String, sessionToken: String, messageId: String, plaintext: ByteArray) {
        val query = decodeCodesQuery(plaintext) ?: return invalid(deviceId, messageId, AgentKinds.CODES_QUERY)
        if (!admit(deviceId, messageId, AgentKinds.CODES_QUERY, AgentGrant.CODES, null, AuditAction.CODES_READ, query.service)) return
        val answer = codes.answer(query)
        if (answer.codes.isNotEmpty() || query.waitMs == 0L) return answerQuery(deviceId, sessionToken, messageId, query, answer, timedOut = false)
        cancelSessionWork(deviceId, exceptSession = sessionToken)
        if (!codes.hold(deviceId, sessionToken, query)) return result(deviceId, messageId, AgentKinds.CODES_QUERY, AgentStatus.BUSY)
        val key = QueryOwner(deviceId, sessionToken, query.queryId)
        heldTimers.remove(key)?.timer?.cancel()
        val timer = scope.launch {
            delay(query.waitMs)
            synchronized(this@AgentHub) {
                if (heldTimers[key]?.timer !== coroutineContext[Job]) return@synchronized
                codes.release(deviceId, sessionToken, query.queryId)?.let { answerQuery(deviceId, sessionToken, messageId, query, CodesAnswer(emptyList()), timedOut = true) }
                heldTimers.remove(key)
            }
        }
        heldTimers[key] = PendingCodeQuery(messageId, timer)
    }

    private fun answerQuery(deviceId: String, sessionToken: String, messageId: String, query: CodesQuery, answer: CodesAnswer, timedOut: Boolean) {
        // Grant state and transport enqueue are serialized with setGrant/forget/expiry.
        if (!grants.isOn(deviceId, AgentGrant.CODES)) {
            transport.sendIfCurrent(deviceId, sessionToken, AgentKinds.REQUEST_RESULT,
                requestResultPayload(messageId, AgentKinds.CODES_QUERY, AgentStatus.NOT_GRANTED, grant = AgentGrant.CODES))
            return
        }
        if (!transport.sendIfCurrent(deviceId, sessionToken, AgentKinds.CODES_RESULT, codesResultPayload(query.queryId, answer.codes, readers(), timedOut))) return
        val newest = answer.codes.firstOrNull() ?: return
        val service = answer.service(query.service)
        val entry = audit.record(deviceId, AuditAction.CODES_READ, AuditOutcome.DELIVERED, "$service, ${answer.codes.size}")
        val payload = codesReadPayload(deviceId, transport.deviceName(deviceId), service, newest.source, newest.app, entry.at, answer.codes.size)
        transport.mirrorMacs().forEach { mac -> transport.send(mac, AgentKinds.CODES_READ, payload) }
        changed()
    }

    /** Some agent may read codes, connected now or not. */
    fun codesWanted(): Boolean = transport.agentIds().any { grants.isOn(it, AgentGrant.CODES) }

    /** A code this phone read itself, for the agents that may read codes. */
    fun codeReadHere(found: CodeFound) = addFound(found)

    /** A code from a Mac (codes.found), an agent that detected it, or this phone: kept only while some agent can read codes. */
    @Synchronized private fun addFound(found: CodeFound) {
        if (!codesWanted()) return
        codes.add(found).forEach { held ->
            val pending = heldTimers.remove(QueryOwner(held.deviceId, held.sessionToken, held.query.queryId)) ?: return@forEach
            pending.timer.cancel()
            answerQuery(held.deviceId, held.sessionToken, pending.messageId, held.query, codes.answer(held.query), timedOut = false)
        }
    }

    // MARK: Detect codes (codes_detect_draft1, docs/mesh-and-codes.md)

    /** Connected agents that can read candidates and hold Detect codes now, the one Rahul allowed first first. */
    fun detectors(): List<String> {
        val now = clock()
        return transport.connectedAgents()
            .filter { transport.canDetect(it) && grants.isOn(it, AgentGrant.CODES_DETECT, now) }
            .sortedWith(compareBy({ grants.record(it, AgentGrant.CODES_DETECT).grantedAt ?: Long.MAX_VALUE }, { it }))
    }

    /** How many devices find codes for agents now: this phone, Macs that send them back, and agents with Detect codes. */
    fun readers(): Int = (if (phoneReads()) 1 else 0) + macsReportingCodes(transport.readerLinks()) + detectors().size

    /**
     * A notification from the default SMS app (not hidden, not a summary, not a call). [phoneRead] is this phone's own
     * read of it, or null when it does not read: another device is asked only when that could not tell. Then it goes to
     * one agent with Detect codes when no Mac reads codes and some agent has Read codes on (CodeDetections), as
     * `codes.candidate`, with one activity entry for that agent. The text is never logged or kept beyond the 30 second wait.
     */
    fun smsCandidate(
        notificationId: String, title: String, applicationName: String, text: String, postedAt: Long,
        phoneRead: kotlinx.coroutines.Deferred<dev.bridgey.android.codes.PhoneRead>? = null,
        readerLinks: () -> List<ReaderLink> = { transport.readerLinks() },
    ) {
        val joined = dev.bridgey.android.codes.smsCandidateText(text) ?: return
        if (!detections.firstSight(notificationId, joined)) return
        if (phoneRead == null) return askElsewhere(notificationId, title, applicationName, joined, postedAt, readerLinks)
        scope.launch {
            if (phoneRead.await() is dev.bridgey.android.codes.PhoneRead.Unread) {
                askElsewhere(notificationId, title, applicationName, joined, postedAt, readerLinks)
            }
        }
    }

    /** This phone could not read the message: a Mac that reads it anyway, else a server, else the cloud if it was turned on. */
    private fun askElsewhere(notificationId: String, title: String, applicationName: String, joined: String, postedAt: Long, readerLinks: () -> List<ReaderLink>) {
        val shownHere = codesShownHere()
        val anyReader = shownHere || codesWanted()
        val macs = macsReadingCodes(readerLinks())
        val servers = detectors()
        val target = detections.pick(macs, anyReader, servers) ?: run {
            // The order after this phone: an awake Mac, then a server with Detect codes, then the cloud (servers are your
            // own machines; the cloud is a third party). The cloud only when no server can read it at all.
            // The cloud only for codes shown here, or for a server that is connected now and reads codes (an offline one
            // would not see it soon); and only for a message with a number next to a word for a code.
            val reads = shownHere || transport.connectedAgents().any { grants.isOn(it, AgentGrant.CODES) }
            if (cloudReads(macs, reads, servers.size, cloud?.isOn() == true) && cloudWorthy(joined)) {
                readOverCloud(joined, title, applicationName, notificationId, postedAt)
            }
            return
        }
        val sender = dev.bridgey.android.codes.shownCodeSender(title, applicationName)
        val candidate = PendingCandidate(java.util.UUID.randomUUID().toString(), target, joined, sender, CodeSource.SMS, "messages", notificationId.take(512), postedAt, clock())
        val payload = codesCandidatePayload(candidate.candidateId, candidate.source, candidate.app, candidate.sender, candidate.text, candidate.postedAt)
        if (!transport.send(target, AgentKinds.CODES_CANDIDATE, payload)) return detections.release()
        detections.sent(candidate)
        audit.record(target, AuditAction.CODES_DETECT, AuditOutcome.DELIVERED, applicationName.take(64))
        changed()
    }

    private fun readOverCloud(joined: String, title: String, applicationName: String, notificationId: String, postedAt: Long) {
        val reader = cloud ?: return
        val sender = dev.bridgey.android.codes.shownCodeSender(title, applicationName)
        scope.launch(kotlinx.coroutines.Dispatchers.IO) {
            // The sender stays here: it can be a contact's name, and the phone names the service itself.
            val (outcome, code) = reader.read(cloudText(joined), null)
            onCloudRead(outcome.word, applicationName.take(64))
            if (code != null) {
                val found = CodeFound(java.util.UUID.randomUUID().toString(), code, sender, dev.bridgey.android.codes.brokerServiceKey(sender),
                    CodeSource.SMS, "messages", notificationId.take(512), postedAt)
                addFound(found)
                onCodeFound(found)
            }
        }
    }

    private fun codesDetected(deviceId: String, plaintext: ByteArray) {
        val detected = decodeCodesDetected(plaintext) ?: return
        if (!grants.isOn(deviceId, AgentGrant.CODES_DETECT)) return
        when (val answer = detections.answer(deviceId, detected)) {
            is DetectAnswer.Found -> {
                addFound(answer.found)
                onCodeFound(answer.found)
            }
            DetectAnswer.Refused -> {
                // The agent named a code that is not in the message: kept out, and on its activity list.
                audit.record(deviceId, AuditAction.CODES_DETECT, AuditOutcome.INVALID)
                changed()
            }
            else -> Unit
        }
    }

    // MARK: the Macs (agents_mirror_draft1)

    /** codes.found or agents.grant_set from Mac [macId]. */
    fun receiveFromMac(macId: String, macName: String, kind: String, plaintext: ByteArray) {
        when (kind) {
            AgentKinds.CODES_FOUND -> decodeCodesFound(plaintext)?.let(::addFound)
            AgentKinds.AGENTS_GRANT_SET -> {
                val set = decodeAgentsGrantSet(plaintext) ?: return
                if (set.deviceId !in transport.agentIds()) return
                // Detect codes sends message text to a server: only a tap on this phone turns it on or off.
                if (!grantSettableFromMac(set.grant)) return sendAgentsState(macId)
                setGrant(set.deviceId, set.grant, set.on, set.window, macName = macName)
                sendAgentsState(macId)
            }
        }
    }

    /** A Mac's map shows the mirror key: it hears the agents now. */
    fun macReady(macId: String) = sendAgentsState(macId)

    private fun scheduleAgentsState() {
        if (stateJob?.isActive == true) return
        stateJob = scope.launch {
            delay(1_000)
            transport.mirrorMacs().forEach(::sendAgentsState)
        }
    }

    private fun sendAgentsState(macId: String) {
        transport.send(macId, AgentKinds.AGENTS_STATE, agentsStatePayload())
    }

    /** agents.state: every agent with its grants and newest activity, cut down to fit 44 KiB (one frame once sealed). */
    internal fun agentsStatePayload(): ByteArray {
        val online = transport.connectedAgents().toSet()
        return agentsStatePayload(transport.agentIds().map { id ->
            AgentState(id, transport.deviceName(id), info(id), id in online, transport.route(id), views(id), audit.entries(id))
        }, AGENTS_STATE_MAX_BYTES)
    }

    companion object {
        const val AGENTS_STATE_MAX_BYTES = 45_056
    }
}

/** One agent as agents.state describes it to a Mac. [activity] is newest first. */
internal data class AgentState(
    val deviceId: String,
    val name: String,
    val info: AgentInfo,
    val online: Boolean,
    val route: String?,
    val grants: List<GrantView>,
    val activity: List<AuditEntry>,
)

/**
 * agents.state (protocol/test-vectors/agents-mirror-v1.json): every agent with its grants and its newest 50 activity
 * entries, halving the entries until the plaintext fits [maxBytes].
 */
internal fun agentsStatePayload(agents: List<AgentState>, maxBytes: Int): ByteArray {
    var activity = 50
    while (true) {
        val list = JSONArray(agents.map { agent ->
            JSONObject()
                .put("deviceId", agent.deviceId)
                .put("name", agent.name)
                .put("platform", AGENT_PLATFORM)
                .put("app", agent.info.app.orEmpty())
                .put("os", agent.info.os.orEmpty())
                .put("pairedAt", agent.info.pairedAt ?: 0)
                .put("online", agent.online)
                .apply {
                    agent.info.lastSeenAt?.let { put("lastSeenAt", it) }
                    agent.route?.let { put("route", it) }
                }
                .put("grants", JSONArray(agent.grants.map(::grantJson)))
                .put("activity", JSONArray(agent.activity.take(activity).map(::auditJson)))
        })
        val bytes = JSONObject().put("version", 1).put("agents", list).toString().toByteArray(Charsets.UTF_8)
        if (bytes.size <= maxBytes || activity == 0) return bytes
        activity /= 2
    }
}

/** The folder name for an agent's files: its name without path separators or control characters. */
fun agentFolderName(name: String): String =
    cleanAgentText(name).replace(Regex("[/\\\\:*?\"<>|]"), "_").trim('.', ' ').take(64).ifEmpty { "Agent" }

/** Text at most 32 KiB together with HTML: HTML goes first when too long, then the text is cut. */
internal fun boundedClip(text: String, html: String?): Pair<String, String?> {
    val textBytes = text.toByteArray(Charsets.UTF_8).size
    val htmlBytes = html?.toByteArray(Charsets.UTF_8)?.size ?: 0
    if (textBytes + htmlBytes <= CLIPBOARD_RESPONSE_MAX_BYTES) return text to html
    if (textBytes <= CLIPBOARD_RESPONSE_MAX_BYTES) return text to null
    var cut = text.take(CLIPBOARD_RESPONSE_MAX_BYTES / 4)
    var end = cut.length
    while (end < text.length && text.substring(0, end + 1).toByteArray(Charsets.UTF_8).size <= CLIPBOARD_RESPONSE_MAX_BYTES) end++
    cut = text.substring(0, end)
    if (cut.isNotEmpty() && cut.last().isHighSurrogate()) cut = cut.dropLast(1)
    return cut to null
}

fun grantTitle(context: Context, grant: AgentGrant): String = context.getString(
    when (grant) {
        AgentGrant.FILES -> R.string.agent_grant_files
        AgentGrant.CLIPBOARD -> R.string.agent_grant_clipboard
        AgentGrant.CLIPBOARD_REQUEST -> R.string.agent_grant_clipboard_request
        AgentGrant.NOTIFY -> R.string.agent_grant_notify
        AgentGrant.ASK -> R.string.agent_grant_ask
        AgentGrant.RING -> R.string.agent_grant_ring
        AgentGrant.BATTERY -> R.string.agent_grant_battery
        AgentGrant.CODES -> R.string.agent_grant_codes
        AgentGrant.CODES_DETECT -> R.string.agent_grant_codes_detect
        AgentGrant.NOTIFICATIONS -> R.string.agent_grant_notifications
    },
)

/** Grants in SharedPreferences ("bridgey.agents.grants"), one JSON text per device. */
private class SharedPreferencesGrantStore(context: Context) : GrantStore {
    private val preferences = context.getSharedPreferences("bridgey.agents.grants", Context.MODE_PRIVATE)
    override fun load(): Map<String, String> = preferences.all.mapNotNull { (key, value) -> (value as? String)?.let { key to it } }.toMap()
    override fun save(deviceId: String, json: String) {
        preferences.edit().putString(deviceId, json).apply()
    }
    override fun remove(deviceId: String) {
        preferences.edit().remove(deviceId).apply()
    }
}
