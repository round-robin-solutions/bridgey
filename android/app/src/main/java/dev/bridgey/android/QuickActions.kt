package dev.bridgey.android

import android.content.Context
import java.net.URI
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONArray
import org.json.JSONObject

internal class QuickRequestSequence {
    private val last = mutableMapOf<String, Long>()
    @Synchronized fun accept(feature: String, sequence: Long): Boolean {
        if (feature !in setOf("links", "media") || sequence !in 1..9_007_199_254_740_991L || sequence <= (last[feature] ?: 0)) return false
        last[feature] = sequence
        return true
    }
}

internal fun validatedWebLink(value: String): String? {
    val text = value.trim()
    if (text.toByteArray(Charsets.UTF_8).size > 4096 || text.any { it.isWhitespace() || it.code < 32 || it == '\\' }) return null
    val uri = runCatching { URI(text) }.getOrNull() ?: return null
    return text.takeIf { uri.scheme?.lowercase() in setOf("https", "http") &&
        !uri.host.isNullOrBlank() && uri.rawUserInfo == null && (uri.port == -1 || uri.port in 1..65535) }
}

/** What a Mac reports about its player. [controls] null: a Mac from before `controls`, so every command is allowed. */
data class MacMediaState(
    val player: String = "", val title: String = "", val artist: String = "",
    val playing: Boolean = false, val position: Int = 0, val duration: Int = 0, val volume: Int = 0,
    /** The Mac's own explanation, in the Mac's language; empty before it reports (the card says to choose a player). */
    val detail: String = "",
    val artwork: String? = null,
    val controls: Set<String>? = null,
) {
    /** The Mac named a player and has nothing to explain, whichever app it is. */
    val ready: Boolean get() = player.isNotBlank() && player != "Off" && detail.isEmpty()

    /** [control] (toggle, pause, next, previous, seek or volume) can be sent now. */
    fun allows(control: String): Boolean = ready && (controls?.contains(control) ?: true)

    companion object {
        val CONTROLS = setOf("toggle", "pause", "next", "previous", "seek", "volume")

        /** A `media.state` payload, or null when it is malformed. Unknown control names are dropped. */
        fun parse(payload: JSONObject): MacMediaState? {
            if (payload.opt("version") != 1) return null
            val position = payload.opt("position") as? Int ?: return null
            val duration = payload.opt("duration") as? Int ?: return null
            val volume = payload.opt("volume") as? Int ?: return null
            val playing = payload.opt("playing") as? Boolean ?: return null
            if (position !in 0..604800 || duration !in 0..604800 || volume !in 0..100) return null
            val controls = when (val list = payload.opt("controls")) {
                null, JSONObject.NULL -> null
                is JSONArray -> (0 until minOf(list.length(), 16)).mapNotNull { list.opt(it) as? String }
                    .filter { it in CONTROLS }.toSet()
                else -> return null
            }
            return MacMediaState(
                payload.optString("player").take(64), payload.optString("title").take(256),
                payload.optString("artist").take(256), playing,
                position, duration, volume, payload.optString("detail").take(256),
                (payload.opt("artwork") as? String)?.takeIf { it.length <= 21848 },
                controls,
            )
        }
    }
}

/** How a link sent with Open on Mac ended. [serial] tells two equal results apart. */
data class LinkSendResult(val outcome: Outcome, val serial: Long) {
    enum class Outcome { OPENED, QUEUED, DECLINED, NOT_CONFIRMED, NOT_SENT }
}

/** A link another device sent here. */
data class ReceivedLink(val url: String, val deviceId: String?, val deviceName: String, val atMillis: Long)

/** A link this phone sent that reached [deviceId], opened there or waiting to be. */
data class SentLink(val url: String, val deviceId: String, val deviceName: String)

class QuickActions(
    private val context: Context,
    private val scope: CoroutineScope,
    private val available: (BridgeyFeature) -> Boolean,
    private val send: (String, JSONObject) -> Boolean,
    /** The selected Mac understands `action: "open"` (draft links_open_draft1). */
    private val linksOpenSupported: () -> Boolean = { false },
    /** [BridgeyFeature] is on for one device, whether or not it is the selected one. */
    private val availableFor: (BridgeyFeature, String) -> Boolean = { feature, _ -> available(feature) },
    private val sendTo: (String, String, JSONObject) -> Boolean = { _, kind, payload -> send(kind, payload) },
    private val linksOpenFor: (String) -> Boolean = { linksOpenSupported() },
    private val sessionIdFor: (String) -> String? = { null },
    /** This phone allows [BridgeyFeature] for a device, connected or not: a link stays when its sender goes away. */
    private val allowedHere: (BridgeyFeature, String) -> Boolean = availableFor,
    private val nameFor: (String) -> String? = { null },
    /** The device [send] goes to. */
    private val selectedDevice: () -> String? = { null },
) {
    data class DirectedLink(
        val id: String, val deviceId: String, val sessionId: String?, val result: kotlinx.coroutines.CompletableDeferred<LinkSendResult.Outcome>,
        val url: String = "",
    )
    private val directedLinks = mutableMapOf<String, DirectedLink>()

    /** Each share owns its request and cannot consume another share's reply. */
    suspend fun sendSharedLink(value: String, deviceId: String, sessionId: String): Pair<LinkSendResult.Outcome, String?> {
        val url = validatedWebLink(value) ?: return LinkSendResult.Outcome.NOT_SENT to "invalid_link"
        val id = UUID.randomUUID().toString()
        val deferred = kotlinx.coroutines.CompletableDeferred<LinkSendResult.Outcome>()
        synchronized(this) {
            if (!availableFor(BridgeyFeature.LINKS, deviceId) || sessionIdFor(deviceId) != sessionId)
                return LinkSendResult.Outcome.NOT_SENT to "unavailable"
            directedLinks[id] = DirectedLink(id, deviceId, sessionId, deferred, url)
            sequence += 1
            if (!sendTo(deviceId, "quick.request", JSONObject().put("version", 1).put("requestId", id)
                    .put("feature", "links").put("action", if (linksOpenFor(deviceId)) "open" else "offer")
                    .put("value", url).put("sequence", sequence))) {
                directedLinks.remove(id)
                return LinkSendResult.Outcome.NOT_SENT to "unavailable"
            }
        }
        return try {
            val result = kotlinx.coroutines.withTimeoutOrNull(8_000) { deferred.await() } ?: LinkSendResult.Outcome.NOT_CONFIRMED
            result to synchronized(this) { directedReasons.remove(id) }
        } finally { synchronized(this) { directedLinks.remove(id); directedReasons.remove(id) } }
    }
    private val directedReasons = mutableMapOf<String, String>()
    private val mutableLinkResult = MutableStateFlow<LinkSendResult?>(null)

    /** The outcome of the latest link this phone sent, for Open on Mac. */
    val linkResult = mutableLinkResult.asStateFlow()
    private var linkSerial = 0L
    private fun linkResult(outcome: LinkSendResult.Outcome) {
        linkSerial += 1
        mutableLinkResult.value = LinkSendResult(outcome, linkSerial)
    }
    private val mutableLink = MutableStateFlow<ReceivedLink?>(null)

    /** The newest link received, for the card on Home; a newer one replaces it. */
    val receivedLink: StateFlow<ReceivedLink?> = mutableLink.asStateFlow()
    private val mutableReceivedLinks = MutableSharedFlow<ReceivedLink>(extraBufferCapacity = 32, onBufferOverflow = BufferOverflow.DROP_OLDEST)

    /** Every link received, once. */
    val receivedLinks: SharedFlow<ReceivedLink> = mutableReceivedLinks.asSharedFlow()
    private val mutableSentLinks = MutableSharedFlow<SentLink>(extraBufferCapacity = 32, onBufferOverflow = BufferOverflow.DROP_OLDEST)

    /** Every link this phone sent that was delivered or opened, by any route. */
    val sentLinks: SharedFlow<SentLink> = mutableSentLinks.asSharedFlow()

    /** Web links must stay on for the device a waiting link came from. */
    private fun linkAllowed(): Boolean =
        mutableLink.value?.deviceId?.let { allowedHere(BridgeyFeature.LINKS, it) } ?: available(BridgeyFeature.LINKS)
    private val mutableStatus = MutableStateFlow<String?>(null)
    /** The last request's result, as the snackbar says it (in the phone's language). */
    val status = mutableStatus.asStateFlow()
    private val mutableMedia = MutableStateFlow(MacMediaState())
    val media = mutableMedia.asStateFlow()
    /** Requests without an answer, one per feature and device ([pendingKey]). */
    private val pending = mutableMapOf<String, Pair<String, Job>>()
    private fun pendingKey(feature: BridgeyFeature, deviceId: String?) = "${feature.key} ${(deviceId ?: selectedDevice()).orEmpty()}"
    private var sequence = 0L

    /** The link of the pending `links` request, and the device it went to: the selected one may change before the answer. */
    private var pendingLink: SentLink? = null

    /** [deviceId] null: the selected device. */
    @Synchronized fun request(feature: BridgeyFeature, action: String, value: String = "", deviceId: String? = null) {
        if (!(if (deviceId == null) available(feature) else availableFor(feature, deviceId))) { mutableStatus.value = context.getString(R.string.quick_unavailable); return }
        val key = pendingKey(feature, deviceId)
        if (key in pending) return
        val id = UUID.randomUUID().toString()
        val expiry = scope.launch {
            delay(8000)
            synchronized(this@QuickActions) {
                if (pending[key]?.first == id) {
                    pending.remove(key)
                    mutableStatus.value = context.getString(R.string.quick_not_confirmed)
                    if (feature == BridgeyFeature.LINKS) linkResult(LinkSendResult.Outcome.NOT_CONFIRMED)
                }
            }
        }
        pending[key] = id to expiry
        if (feature == BridgeyFeature.LINKS) pendingLink = (deviceId ?: selectedDevice())?.let { SentLink(value, it, nameFor(it).orEmpty()) }
        sequence += 1
        mutableStatus.value = context.getString(R.string.status_sending)
        val payload = JSONObject().put("version", 1).put("requestId", id)
            .put("feature", feature.key).put("action", action).put("value", value).put("sequence", sequence)
        if (!(if (deviceId == null) send("quick.request", payload) else sendTo(deviceId, "quick.request", payload))) {
            pending.remove(key)?.second?.cancel()
            mutableStatus.value = context.getString(R.string.quick_not_sent)
            if (feature == BridgeyFeature.LINKS) linkResult(LinkSendResult.Outcome.NOT_SENT)
        }
    }

    /**
     * Sends a link to the selected Mac. With [open] (Open on Mac) and a Mac that understands it,
     * the request asks the Mac to open it right away; the Mac's own setting decides, and otherwise
     * queues it like any link.
     */
    fun sendLink(value: String, open: Boolean = false) {
        val url = validatedWebLink(value)
        if (url == null) {
            mutableStatus.value = context.getString(R.string.quick_invalid_link)
            if (open) linkResult(LinkSendResult.Outcome.NOT_SENT)
            return
        }
        if (open && (!available(BridgeyFeature.LINKS) || pendingKey(BridgeyFeature.LINKS, null) in pending)) linkResult(LinkSendResult.Outcome.NOT_SENT)
        request(BridgeyFeature.LINKS, if (open && linksOpenSupported()) "open" else "offer", url)
    }

    /**
     * A message from [sender] (null: the selected device). A link offer is checked against the sender's own
     * Web links setting, and [reply] answers on the sender's session.
     */
    @Synchronized fun receive(kind: String, payload: JSONObject, sender: String? = null, reply: (String, JSONObject) -> Boolean = send) {
        if (payload.opt("version") != 1) return
        when (kind) {
            "quick.request" -> {
                val id = payload.optString("requestId")
                if (runCatching { UUID.fromString(id) }.isFailure) return
                val link = validatedWebLink(payload.optString("value"))
                val linksOn = if (sender != null) availableFor(BridgeyFeature.LINKS, sender) else available(BridgeyFeature.LINKS)
                val accepted = link != null && linksOn && payload.optString("feature") == "links" &&
                    payload.optString("action") == "offer"
                if (accepted && link != null) {
                    val received = ReceivedLink(link, sender, sender?.let(nameFor).orEmpty(), System.currentTimeMillis())
                    mutableLink.value = received
                    mutableReceivedLinks.tryEmit(received)
                }
                reply("quick.result", JSONObject().put("version", 1).put("requestId", id).put("feature", "links")
                    .put("accepted", accepted))
            }
            "quick.result" -> {
                val directed = directedLinks[payload.optString("requestId")]
                if (directed != null) {
                    if (sender != directed.deviceId || sessionIdFor(directed.deviceId) != directed.sessionId || payload.optString("feature") != "links") return
                    val accepted = payload.opt("accepted") == true
                    directedReasons[directed.id] = payload.optString("reason")
                    if (accepted) mutableSentLinks.tryEmit(SentLink(directed.url, directed.deviceId, nameFor(directed.deviceId).orEmpty()))
                    directed.result.complete(when {
                        accepted && payload.opt("opened") == true -> LinkSendResult.Outcome.OPENED
                        accepted -> LinkSendResult.Outcome.QUEUED
                        else -> LinkSendResult.Outcome.DECLINED
                    })
                    return
                }
                val feature = payload.optString("feature")
                val key = pending.entries.firstOrNull { (key, operation) ->
                    key.substringBefore(' ') == feature && operation.first == payload.optString("requestId")
                }?.key ?: return
                pending.remove(key)?.second?.cancel()
                val accepted = payload.opt("accepted") == true
                val opened = feature == "links" && accepted && payload.opt("opened") == true
                if (feature == "links") {
                    linkResult(
                        when {
                            opened -> LinkSendResult.Outcome.OPENED
                            accepted -> LinkSendResult.Outcome.QUEUED
                            else -> LinkSendResult.Outcome.DECLINED
                        },
                    )
                }
                if (accepted && feature == "links") pendingLink?.let(mutableSentLinks::tryEmit)
                mutableStatus.value = context.getString(
                    if (accepted) {
                        if (opened) R.string.quick_link_opened
                        else if (feature == "links") R.string.quick_link_delivered else R.string.quick_media_done
                    } else if (feature == "media") R.string.quick_media_failed
                    else R.string.quick_link_declined,
                )
            }
            "media.state" -> {
                if (!available(BridgeyFeature.MEDIA)) return
                mutableMedia.value = MacMediaState.parse(payload) ?: return
            }
        }
    }

    fun openLink() {
        val link = mutableLink.value ?: return
        if (!linkAllowed()) { dismissLink(); return }
        runCatching { context.startActivity(webLinkIntent(link.url)) }
            .onSuccess { linkDone(link) }
            .onFailure { mutableStatus.value = context.getString(R.string.quick_no_browser) }
    }
    fun dismissLink() { mutableLink.value?.let(::linkDone) }

    /** Its notification opened [url]: the card for it goes. */
    fun linkOpened(url: String) { mutableLink.value?.takeIf { it.url == url }?.let(::linkDone) }

    /** Opened or dismissed, on the card or on the notification: both go. A newer link stays. */
    private fun linkDone(link: ReceivedLink) {
        mutableLink.compareAndSet(link, null)
        LinkNotifier.cancel(context, link)
    }
    @Synchronized fun policyChanged() {
        if (!linkAllowed()) mutableLink.value?.let(::linkDone)
        if (!available(BridgeyFeature.MEDIA)) mutableMedia.value = MacMediaState()
        pending.entries.removeAll { (key, operation) ->
            val disabled = BridgeyFeature.entries.find { it.key == key.substringBefore(' ') }?.let { !available(it) } ?: true
            if (disabled) { operation.second.cancel(); mutableStatus.value = null }
            disabled
        }
    }
    /** The selected device changed: pending requests end, and its own media state (if known) shows. */
    @Synchronized fun targetChanged(media: JSONObject?) {
        pending.values.forEach { it.second.cancel() }; pending.clear()
        mutableMedia.value = MacMediaState()
        media?.let { receive("media.state", it) }
    }
    @Synchronized fun reset() {
        pending.values.forEach { it.second.cancel() }; pending.clear()
        mutableLink.value = null; mutableMedia.value = MacMediaState(); mutableStatus.value = null
    }
}
