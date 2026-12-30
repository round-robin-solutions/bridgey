package dev.bridgey.android.account

import dev.bridgey.android.PairingState
import dev.bridgey.android.sync.ListSettings
import dev.bridgey.android.sync.SettingsSyncController
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.json.JSONObject

enum class TailscaleReach { MISSING, OFF, ON }

enum class LockAnswer { UNLOCKED, REFUSED, NO_LOCK }

/** What a person should hear about without opening Bridgey. */
interface AccountNotices {
    fun request(platform: String?)
    fun requestOver()
    fun invited(name: String)
    fun added(name: String, by: String?)

    /** A second device claims to be [name]. */
    fun sameId(name: String, by: String?)

    /** [name] took itself off, and [brought] is still there. */
    fun left(name: String, brought: List<String>)

    /** This phone is off the list. */
    fun removed()

    /** A listed device started the person's list again, and asks whether this phone follows. */
    fun startedAgain(name: String)

    /** The recovery key is another one now. */
    fun restarted(by: String)
    fun saveKey()
    fun keySaved()
    fun copyDeleted()
}

/**
 * Accounts on this phone: runs the core's ops one at a time, does what each answer says in the contract's order (store,
 * trust, send, show), talks to the sign-in and box services, and holds what the account pages show.
 */
class AccountController(
    private val host: AccountHost,
    private val core: AccountCore,
    /** Null while this build has no service addresses. */
    private val signIn: AccountSignIn?,
    private val box: AccountBox?,
    private val settings: AccountSettings,
    /** A switch for one device or an app choice may have changed here. */
    private val settingsChanged: Flow<Unit>,
    /** Settings sync, which decides what the list's settings change here and what goes on the list. Given once the list is read. */
    private val sync: SettingsSyncController,
    private val notices: AccountNotices,
    private val tailscale: () -> TailscaleReach,
    private val controlUrl: () -> String,
    /** The phone sleeps, or Bridgey is off: nothing to look for now. */
    private val resting: () -> Boolean,
    private val scope: CoroutineScope,
    private val notes: AccountNotes,
    private val clock: () -> Long = System::currentTimeMillis,
) : AccountLink {
    private val ui = MutableStateFlow(AccountUiState(service = signIn != null))
    val state: StateFlow<AccountUiState> = ui.asStateFlow()

    private val browser = MutableSharedFlow<String>(extraBufferCapacity = 1)

    /** Pages to open in the browser. */
    val browse: SharedFlow<String> = browser.asSharedFlow()

    private val lockAsked = MutableStateFlow<CompletableDeferred<LockAnswer>?>(null)

    /** The screen lock is wanted now: the activity shows it and calls [lockAnswered]. */
    val lockRequest: StateFlow<CompletableDeferred<LockAnswer>?> = lockAsked.asStateFlow()

    /** One op at a time, and its trust applied before the next. Never taken by the coordinator while it holds its own lock. */
    private val ops = Any()
    private val sending = Dispatchers.IO.limitedParallelism(1)
    private val telling = Dispatchers.IO.limitedParallelism(1)
    private val writing = Any()

    @Volatile private var status = AccountStatus()
    override val shows: Boolean get() = status.phase.shows

    private var work: Job? = null
    private var asking: Job? = null
    private var answerTimer: Job? = null
    private var writeJob: Job? = null
    private var lastStatus = 0L
    private var lastLook = 0L
    private var lastRead = 0L
    private var lastWrite = 0L
    private var wentBackAt = 0L

    /** The core's last answer to `data`, and what settings sync last heard about the list. */
    @Volatile private var listData: JSONObject? = null
    private var told: String? = null

    /** The settings this phone keeps different (settings sync's part of its own data); null until it said so. */
    @Volatile private var keeps: JSONObject? = null

    /** This phone was set up again and has just joined: an older phone's own choices come next. */
    @Volatile private var takesOver = false

    /** The device whose code was compared for this phone to join, until its session is ready. */
    @Volatile private var joinWith: AccountPeer? = null
    @Volatile private var joinedThrough: AccountPeer? = null
    @Volatile private var ownRequest: String? = null
    private var lastWay: AccountWay? = null
    private var holding = false

    /** Asked for once each: see [introduce]. */
    private val introduced = java.util.concurrent.ConcurrentHashMap.newKeySet<AccountPin>()

    /** Codes compared here, by device ID, with when. */
    private val compared = java.util.concurrent.ConcurrentHashMap<String, Pair<AccountPin, Long>>()

    /** The answer given with the code, for the two minutes the other device has to ask. */
    private class Promise(val scope: AccountScope, val at: Long)
    @Volatile private var promise: Promise? = null

    /** Why the box is not this list's any more, until that is settled. */
    @Volatile private var lost: String? = null

    /** Waits for the person to sign in once more. */
    @Volatile private var signingInAgain: CompletableDeferred<Unit>? = null

    /** A sign-up between its two pages, and a recovery key while it is being used. Memory only. */
    private var password: String? = null
    private var recoveryKey: String? = null

    // MARK: running

    fun start() {
        box?.signer = ::signed
        scope.launch(Dispatchers.IO) {
            val reply = op("status")
            ui.update { it.copy(available = (reply as? AccountReply.Refused)?.error != AccountCore.UNAVAILABLE, signedIn = signIn?.signedIn()) }
            if ((reply as? AccountReply.Refused)?.error == AccountCore.STATE) ui.update { it.copy(problem = AccountProblem.STATE) }
            if (!ui.value.available) return@launch
            if (reply is AccountReply.Ok) {
                sync.list = listSettings
                sync.listChanged()
            }
            launch { host.pairingFlow.collect(::pairingChanged) }
            launch { settingsChanged.collectLatest { delay(SETTLE_MILLIS); shareOwn() } }
            // The delay stands still while the phone sleeps, so this never wakes it.
            while (isActive) {
                if (!resting()) tick()
                delay(LOOK_MILLIS)
            }
        }
    }

    private fun tick() {
        // Some things end with time (a request, a device that has to hear that it is off); once a day is enough.
        if (clock() - lastStatus >= STATUS_MILLIS) op("status")
        if (ui.value.keyFirst && clock() - notes.reminded >= DAY_MILLIS) {
            notes.reminded = clock()
            notices.saveKey()
        }
        look()
    }

    /** Bridgey came to the front, or the phone reached a network again. */
    fun awake() {
        scope.launch(Dispatchers.IO) { if (ui.value.available && !resting()) tick() }
    }

    /** Runs one op and carries its answer out: stored by the core already, then trust, then what to send, then what to show. */
    private fun op(name: String, fields: JSONObject.() -> Unit = {}): AccountReply = synchronized(ops) {
        core.run(JSONObject().put("op", name).apply(fields)).also { if (it is AccountReply.Ok) take(it.json) }
    }

    private fun take(json: JSONObject) {
        val before = status.phase
        json.optJSONObject("status")?.let { status = AccountStatus.read(it) }
        lastStatus = clock()
        val trust = json.optJSONObject("trust")?.let(AccountTrust::read)
        val applied = trust?.let(host::applyAccountTrust)
        val sends = accountSends(json)
        val over = applied?.over.orEmpty()
        if (sends.isNotEmpty() || over.isNotEmpty()) scope.launch(sending) {
            sends.forEach(host::sendAccount)
            // Not before: the last thing sent may be that it is off.
            host.closeAccountOnly(over)
        }
        val key = json.text("recoveryKey")
        if (key != null) notes.reminded = clock()
        if (before.shows != status.phase.shows) scope.launch(sending) { host.advertiseAccount() }
        ui.update { old ->
            val members = trust?.members ?: old.members
            val listed = members.mapTo(HashSet()) { it.deviceId }
            old.copy(
                status = status, members = members, clashes = applied?.clashes?.mapTo(HashSet()) { it.deviceId } ?: old.clashes,
                doubles = trust?.doubles ?: old.doubles, departures = old.departures.still(listed),
                asked = old.asked - listed, checking = old.checking - listed,
                following = if (status.phase == AccountPhase.ON) old.following - listed else emptyMap(),
                // Shown at once, and before anything else: see AccountUiState.keyFirst.
                pages = if (key != null) listOf(AccountPage.NewKey(key)) else old.pages,
            )
        }
        refresh()
        if (status.phase == AccountPhase.ON) scope.launch(telling) { introduce() }
        if (readList()) scope.launch(telling) { sync.listChanged(); shareOwn() }
        json.optJSONArray("news").objects().forEach { news -> scope.launch(telling) { heard(news) } }
        if (status.write) writeSoon()
    }

    /** Reads the settings and own data again. True when settings sync has to hear of it. Only under [ops]. */
    private fun readList(): Boolean {
        listData = if (status.phase == AccountPhase.ON) (core.run(JSONObject().put("op", "data")) as? AccountReply.Ok)?.json else null
        val now = "${status.phase} ${ui.value.members.map { it.deviceId }} ${listData?.optJSONObject("settings")} ${listData?.optJSONObject("own")} ${listData?.optBoolean("pending")}"
        return (now != told).also { told = now }
    }

    private val listSettings = object : ListSettings {
        override fun on() = status.phase == AccountPhase.ON
        override fun others() = ui.value.members.filterNot { it.self }.map { it.deviceId }
        override fun name(deviceId: String) = nameOf(deviceId)
        // Just joined, and the others' settings are still on their way: an empty list would look as if nobody had chosen any.
        override fun data() = listData?.takeUnless { it.optBoolean("pending") }
        override fun put(values: Map<String, Any>) {
            scope.launch(telling) { op("settings.put") { put("values", JSONObject(values)) } }
        }
        override fun keep(values: Map<String, Any>) {
            keeps = JSONObject(values)
            scope.launch(telling) { shareOwn() }
        }
        override fun joining() = status.phase == AccountPhase.JOINING
    }

    /** Listed devices that never met find each other away from home with a secret both work out for themselves. */
    private fun introduce() = ui.value.members.filter { !it.self && it.deviceId !in ui.value.clashes && host.needsPairSecret(it.deviceId) && introduced.add(it.pin) }.forEach { member ->
        val answer = op("pair.secret") { put("deviceId", member.deviceId) } as? AccountReply.Ok ?: return@forEach
        answer.json.text("pairSecret")?.let { host.setPairSecret(member.deviceId, java.util.Base64.getDecoder().decode(it)) }
    }

    /** A paired device came, went or changed. */
    fun refresh() = ui.update { it.copy(paired = host.accountPaired()) }

    private fun heard(news: JSONObject) {
        val id = news.text("deviceId")
        when (news.optString("what")) {
            "join_request" -> id?.let { asksToJoin(it, news.text("platform")) }
            "invited" -> ui.value.paired.firstOrNull { it.peer.deviceId == id && !it.restricted }?.let { from ->
                val again = news.optBoolean("again")
                ui.update { old ->
                    if (again) old.copy(again = old.again.filterNot { it.deviceId == from.peer.deviceId } + from.peer) else old.copy(invitation = Invitation(from.peer))
                }
                if (again) notices.startedAgain(from.peer.name) else notices.invited(from.peer.name)
            }
            // It had come off, and the recovery key brought it back by itself: nothing to decide here.
            "joined" -> if (!news.optBoolean("again")) joined(news.optString("scope") == AccountScope.DEVICE.wire, news.optBoolean("waiting"))
            "added" -> if (!news.optBoolean("here")) notices.added(news.optString("name"), nameOf(news.text("by")))
            "removed" -> if (id == host.self().deviceId) offTheList() else if (news.optBoolean("left")) wentByItself(news)
            "same_id" -> notices.sameId(news.optString("name"), news.text("byName"))
            // Not me there: to this phone's request, or to an invitation from here.
            "declined" -> if (joinStep() is JoinStep.Answer) stopJoin(AccountProblem.DECLINED) else ui.update { it.copy(asked = it.asked - id.orEmpty(), following = it.following - id.orEmpty()) }
            "expired" -> if (joinStep().let { it is JoinStep.Answer || it is JoinStep.Looking }) stopJoin(AccountProblem.NO_ANSWER)
            "reset" -> offTheList()
            "restarted" -> nameOf(news.text("by")).orEmpty().let { by ->
                ui.update { it.copy(restartedBy = by) }
                notices.restarted(by)
            }
            "box_lost" -> boxLost(news.optString("why"))
            "conflict" -> ui.update { it.copy(conflict = true) }
            "own" -> takeOver()
        }
    }

    private fun nameOf(deviceId: String?): String? = ui.value.members.firstOrNull { it.deviceId == deviceId }?.name

    private fun wentByItself(news: JSONObject) {
        val gone = Departure(news.optString("deviceId"), news.optString("name"), news.optJSONArray("brought").objects().mapNotNull(AccountMember::read))
        ui.update { old ->
            val now = old.departures.filterNot { it.deviceId == gone.deviceId } + gone
            old.copy(departures = now.still(old.members.mapTo(HashSet()) { it.deviceId }))
        }
        ui.value.departures.firstOrNull { it.deviceId == gone.deviceId }?.let { left -> notices.left(left.name, left.brought.map { it.name }) }
    }

    /** Only what is still on the list is a question. */
    private fun List<Departure>.still(listed: Set<String>) = map { it.copy(brought = it.brought.filter { device -> device.deviceId in listed }) }.filter { it.brought.isNotEmpty() }

    /** What a device that left had added stays. */
    fun keepBrought(deviceId: String) = ui.update { old -> old.copy(departures = old.departures.still(old.members.mapTo(HashSet()) { it.deviceId } - deviceId)) }

    private fun offTheList() {
        ui.update { it.copy(pages = emptyList(), boxProblem = null, conflict = false, departures = emptyList()) }
        notices.removed()
    }

    // MARK: sessions (AccountLink)

    override fun peerReady(peer: AccountPeer, shows: Boolean) {
        if (joinWith?.pin == peer.pin && status.phase == AccountPhase.JOINING) {
            joinWith = null
            return askToJoin(peer, shows)
        }
        if (status.phase.shows) op("connected") { put("device", device(peer)) }
    }

    override fun received(peer: AccountPeer, kind: String, plaintext: String) {
        val reply = op("receive") { put("device", device(peer)).put("kind", kind).put("plaintext", plaintext) }
        if ((reply as? AccountReply.Refused)?.error == "conflict") ui.update { it.copy(conflict = true) }
    }

    override fun paired(peer: AccountPeer) {
        if (core.kept) op("paired") { put("device", device(peer)) }
    }

    override fun codeCompared(peer: AccountPeer) {
        compared[peer.deviceId] = peer.pin to clock()
        val step = joinStep()
        if (status.phase != AccountPhase.JOINING || step == null || step is JoinStep.Check || step is JoinStep.Done) return
        joinWith = peer
        scope.launch { if (joinWith === peer) awaitAnswer(peer.name) }
    }

    override fun forgotten(deviceId: String) {
        scope.launch(Dispatchers.IO) { if (status.phase == AccountPhase.ON) op("forget") { put("deviceId", deviceId) } }
    }

    private fun device(peer: AccountPeer) = JSONObject().put("deviceId", peer.deviceId).put("key", peer.key)

    // MARK: pages

    private fun open(page: AccountPage) = ui.update { it.copy(pages = it.pages + page, problem = null) }

    private fun replace(page: AccountPage) = ui.update { it.copy(pages = it.pages.dropLast(1) + page, problem = null) }

    private fun home() = ui.update { it.copy(pages = emptyList(), problem = null) }

    fun openStored() = open(AccountPage.Stored)
    fun openSignIn() = open(AccountPage.SignIn)
    fun openReset(email: String) = open(AccountPage.Reset(email, sent = false))
    fun openEnterKey() {
        stopJoining()
        open(AccountPage.EnterKey)
    }

    /** From the account page of a list that has no account yet. */
    fun openMakeAccount() = open(AccountPage.Start)
    fun openNewKey() = open(AccountPage.PresentKey)
    fun openAgain(peer: AccountPeer) = open(AccountPage.StartedAgain(peer))
    fun openDeleted() {
        ui.value.deleted?.let { open(AccountPage.Deleted(it)) }
    }
    fun openStartsAgain() = open(AccountPage.StartsAgain)
    fun closeRestarted() = ui.update { it.copy(restartedBy = null) }

    /** The welcome screen's way in. */
    fun openRestore() = ui.update { if (it.status.phase.free) it.copy(restoring = true, pages = emptyList(), problem = null) else it }

    /** What the service offers, when the sign-in page shows. */
    fun loadOffer() {
        val service = signIn ?: return
        scope.launch(Dispatchers.IO) { runCatching(service::offer).onSuccess { offer -> ui.update { it.copy(offer = offer) } } }
    }

    /** One step back on the account pages; false when the page itself closes. */
    fun back(): Boolean {
        val now = ui.value
        // The last four characters are the only way on from the key; the page before it closes the account pages.
        if (now.keyFirst) return now.page is AccountPage.NewKey
        if (now.page is AccountPage.SignInAgain) {
            signingInAgain?.cancel()
            cancelWork()
            ui.update { old -> old.copy(pages = old.pages.filterNot { it is AccountPage.SignInAgain }, problem = null) }
            return true
        }
        now.approval?.let { approval ->
            if (approval.step == ApprovalStep.CONNECTING || approval.step == ApprovalStep.CODE) host.cancelPairing()
            closeApproval()
            return true
        }
        if (now.invitation != null) return true.also { ui.update { it.copy(invitation = null) } }
        if (now.pages.isEmpty()) return false
        cancelWork()
        if (now.page is AccountPage.Join) stopJoining()
        if (now.page is AccountPage.EnterKey) recoveryKey = null
        // Closing a question that came from a card is no answer: the card stays.
        ui.update { it.copy(pages = it.pages.dropLast(1), problem = null) }
        return true
    }

    /** The account pages closed. What waits for the other device's answer goes on. */
    fun left() {
        val now = ui.value
        signingInAgain?.cancel()
        cancelWork()
        if ((now.page as? AccountPage.Join)?.step.let { it is JoinStep.Looking || it is JoinStep.Connecting || it is JoinStep.Code || it is JoinStep.Stopped }) stopJoining()
        if (now.approval?.step == ApprovalStep.CONNECTING || now.approval?.step == ApprovalStep.CODE) host.cancelPairing()
        password = null
        recoveryKey = null
        ui.update { it.copy(pages = emptyList(), restoring = false, problem = null, approval = it.approval?.takeIf { a -> a.step == ApprovalStep.ASKED || a.step == ApprovalStep.QUESTION }) }
    }

    private fun cancelWork() {
        work?.cancel()
        ui.update { it.copy(busy = false) }
    }

    /** What the person just asked for. One at a time; its failure is one sentence on the page. */
    private fun task(block: suspend CoroutineScope.() -> Unit) {
        if (work?.isActive == true) return
        ui.update { it.copy(busy = true, problem = null) }
        work = scope.launch(Dispatchers.IO) {
            try {
                block()
            } catch (stopped: CancellationException) {
                throw stopped
            } catch (error: AccountException) {
                if (isActive) ui.update { it.copy(problem = error.problem) }
            } catch (_: Exception) {
                if (isActive) ui.update { it.copy(problem = AccountProblem.FAILED) }
            } finally {
                ui.update { it.copy(busy = false, signedIn = signIn?.signedIn()) }
            }
        }
    }

    private fun fail(problem: AccountProblem): Nothing = throw AccountException(problem)

    private fun AccountReply.orFail(): JSONObject = when (this) {
        is AccountReply.Ok -> json
        is AccountReply.Refused -> fail(
            when (error) {
                "length" -> AccountProblem.KEY_LENGTH
                "characters" -> AccountProblem.KEY_CHARACTERS
                "check" -> AccountProblem.KEY_CHECK
                "wrong_key" -> AccountProblem.WRONG_KEY
                "cannot_open", "no_key" -> AccountProblem.CANNOT_OPEN
                "other_list" -> AccountProblem.OTHER_LIST
                "full" -> AccountProblem.FULL
                "too_many" -> AccountProblem.TOO_MANY
                "expired" -> AccountProblem.EXPIRED
                "not_connected" -> AccountProblem.NOT_CONNECTED
                "remove_first" -> AccountProblem.REMOVE_FIRST
                "newer" -> AccountProblem.NEWER
                AccountCore.STATE -> AccountProblem.STATE
                else -> AccountProblem.FAILED
            },
        )
    }

    /** Android's own screen lock, right before an op that needs it. */
    private suspend fun unlock() {
        val asked = CompletableDeferred<LockAnswer>()
        lockAsked.value = asked
        val answer = try { asked.await() } finally { lockAsked.compareAndSet(asked, null) }
        when (answer) {
            LockAnswer.UNLOCKED -> Unit
            LockAnswer.REFUSED -> throw CancellationException("lock")
            LockAnswer.NO_LOCK -> fail(AccountProblem.NO_LOCK)
        }
    }

    fun lockAnswered(answer: LockAnswer) {
        lockAsked.value?.complete(answer)
    }

    // MARK: signing in

    fun createAccount(email: String, password: String) = task {
        this@AccountController.password = password
        signIn!!.signUp(email)
        if (ui.value.page !is AccountPage.Verify) open(AccountPage.Verify(email))
    }

    fun sendCodeAgain() {
        val email = (ui.value.page as? AccountPage.Verify)?.email ?: return
        task { signIn!!.signUp(email) }
    }

    fun verify(code: String) {
        val email = (ui.value.page as? AccountPage.Verify)?.email ?: return
        val chosen = password ?: return home()
        task {
            signIn!!.verify(email, code, chosen)
            password = null
            signedIn()
        }
    }

    fun signInWith(email: String, password: String) = task {
        signIn!!.signIn(email, password)
        signedIn()
    }

    fun resetPassword(email: String) = task {
        signIn!!.resetPassword(email)
        replace(AccountPage.Reset(email, sent = true))
    }

    fun google() = task { browser.emit(signIn!!.googlePage()) }

    /** Runs [call], and once more after the person signed in again when the service asks for that. */
    private suspend fun <T> sure(call: () -> T): T = try {
        call()
    } catch (error: AccountException) {
        if (error.problem != AccountProblem.SIGN_IN_AGAIN) throw error
        signInAgain()
        call()
    }

    private suspend fun signInAgain() {
        val asked = CompletableDeferred<Unit>()
        signingInAgain = asked
        open(AccountPage.SignInAgain(signIn?.signedIn()?.google == true))
        ui.update { it.copy(busy = false) }
        try {
            asked.await()
        } finally {
            if (signingInAgain === asked) signingInAgain = null
            ui.update { old -> old.copy(pages = old.pages.filterNot { it is AccountPage.SignInAgain }) }
        }
        ui.update { it.copy(busy = true) }
    }

    /** The password on that page. What waits for it goes on. */
    fun confirmSignIn(password: String) = answerSignIn { it.signInAgain(password) }

    /** Google there. The browser answers through [returned]. */
    fun confirmGoogle() {
        val service = signIn ?: return
        scope.launch(Dispatchers.IO) { browser.emit(service.googlePage()) }
    }

    private fun answerSignIn(call: (AccountSignIn) -> Unit) {
        val service = signIn ?: return
        val waiting = signingInAgain ?: return
        ui.update { it.copy(busy = true, problem = null) }
        scope.launch(Dispatchers.IO) {
            try {
                call(service)
                waiting.complete(Unit)
            } catch (error: AccountException) {
                ui.update { it.copy(busy = false, problem = error.problem) }
            }
        }
    }

    /** The browser came back to the app. */
    fun returned(uri: String) {
        val service = signIn ?: return
        if (signingInAgain != null) return answerSignIn { it.returned(uri) }
        work?.cancel()
        work = null
        task {
            service.returned(uri)
            signedIn()
        }
    }

    /** Signed in: join the devices the account holds, or start with this one. */
    private suspend fun signedIn() {
        // The page was left while the service answered: signed in, and nothing more.
        currentCoroutineContext().ensureActive()
        ui.update { it.copy(signedIn = signIn?.signedIn(), boxProblem = null) }
        val stored = box!!.read()
        currentCoroutineContext().ensureActive()
        val listed = status.phase == AccountPhase.ON
        when {
            stored != null && listed -> {
                home()
                pull(stored, asked = true)
            }
            stored != null -> join(AccountWay.ACCOUNT)
            // An account has a recovery key, and a list gets one only by starting again.
            listed && status.recovery == RecoveryState.NONE -> if (ui.value.members.any { !it.self }) replace(AccountPage.StartsAgain) else startAgain()
            listed -> {
                home()
                noBox()
            }
            ui.value.restoring -> open(AccountPage.Empty)
            else -> begin(AccountWay.ACCOUNT)
        }
    }

    // MARK: starting

    fun startHere(way: AccountWay) = task { begin(way) }

    private fun begin(way: AccountWay) {
        if (op("start") { put("via", way.wire) }.orFail().text("recoveryKey") == null) home()
    }

    fun continueWithTailscale() {
        when (tailscale()) {
            TailscaleReach.MISSING -> open(AccountPage.TailscaleMissing)
            TailscaleReach.OFF -> open(AccountPage.TailscaleOff)
            TailscaleReach.ON -> tailscaleReady()
        }
    }

    private fun tailscaleReady() {
        // A paired device that is on a list says so. One that is away cannot, so the person is asked.
        if (ui.value.restoring || ui.value.paired.any { it.shows && !it.restricted }) task { join(AccountWay.TAILSCALE) } else open(AccountPage.Elsewhere)
    }

    /** Back from the Tailscale app. */
    fun resumed() {
        val page = ui.value.page
        if (page != AccountPage.TailscaleMissing && page != AccountPage.TailscaleOff) return
        val now = tailscale()
        if (now == TailscaleReach.MISSING && page == AccountPage.TailscaleMissing || now == TailscaleReach.OFF && page == AccountPage.TailscaleOff) return
        ui.update { it.copy(pages = it.pages.dropLast(1)) }
        continueWithTailscale()
    }

    // MARK: recovery key

    /** The key was written down: its last four characters were typed back. The core forgets it now. */
    fun recoverySaved() = task {
        op("recovery.saved").orFail()
        notices.keySaved()
        home()
        // Whoever got this far was told that the list starts again, so the earlier copy goes without another question.
        if ((notes.oldBox || status.startedAgain) && signIn?.signedIn() != null) replaceBox() else writeNow()
    }

    /** The key once more, for a phone where the page with it was closed. */
    fun showKey() = task {
        unlock()
        op("recovery.show") { put("unlocked", true) }.orFail()
    }

    /** With the present key the list goes on and nobody is asked. */
    fun replaceKey(present: String) = task {
        op("recovery.check") { put("recoveryKey", present) }.orFail()
        unlock()
        op("recovery.new") { put("unlocked", true).put("oldKey", present) }.orFail()
    }

    fun startListAgain() = task { startAgain() }

    /**
     * Without it nobody can tell the owner from a thief, so this phone starts a list of its own and the others are asked.
     * The box of the list it leaves stays until the new key is written down: whoever stops at the key has lost nothing.
     */
    private suspend fun startAgain() {
        val others = ui.value.members.filterNot { it.self }.associate { it.deviceId to it.name }
        unlock()
        val answer = op("recovery.new") { put("unlocked", true) }.orFail()
        val asked = answer.optJSONArray("asked").strings().toSet()
        ui.update { it.copy(following = others.filterKeys(asked::contains), boxProblem = null) }
    }

    /** Opens a copy with a typed key, and shows what is in it before anything changes. */
    fun enterKey(typed: String) = task { tryKey(typed) }

    private fun tryKey(typed: String) {
        op("recovery.check") { put("recoveryKey", typed) }.orFail()
        if (signIn?.signedIn() == null) fail(AccountProblem.SIGNED_OUT)
        val service = box!!
        // A phone that is on the list can only start it again.
        val listed = status.phase == AccountPhase.ON
        fun preview(stored: StoredBox?) = core.preview(restore(typed, stored) { if (listed || stored == null) put("clean", true) })
        val stored = service.read()
        val now = stored?.let(::preview)
        recoveryKey = typed
        if (now is AccountReply.Ok) return open(if (listed) startClean(now.json, CopyFrom.NOW) else restorePage(now.json))
        // Not the copy there. What this phone holds or held, a deleted copy, then an older one.
        (preview(null) as? AccountReply.Ok)?.let { return open(startClean(it.json, CopyFrom.HERE)) }
        findDeleted(typed)?.let { found -> return open(AccountPage.Deleted(found)) }
        olderCopy(typed)?.let { return open(startClean(it, CopyFrom.OLDER)) }
        recoveryKey = null
        now?.orFail()
        fail(AccountProblem.NOTHING_YET)
    }

    private fun olderCopy(typed: String): JSONObject? = box!!.versions().drop(1).take(MAX_VERSIONS).firstNotNullOfOrNull { revision ->
        box.version(revision)?.let { (core.preview(restore(typed, it) { put("clean", true) }) as? AccountReply.Ok)?.json }
    }

    /** All but this phone. Something else with this phone's ID is shown like any other. */
    private fun devices(json: JSONObject, name: String): List<AccountMember> {
        val self = host.self()
        return json.optJSONArray(name).objects().mapNotNull(AccountMember::read)
            .filterNot { it.self || it.pin == AccountPin(self.deviceId, self.key) }
    }

    private fun restorePage(json: JSONObject) = AccountPage.Restore(devices(json, "devices"), devices(json, "removed"), json.optLong("lastChange"), devices(json, "doubles"))

    private fun startClean(json: JSONObject, from: CopyFrom) = AccountPage.StartClean(devices(json, "devices"), devices(json, "removed"), from, doubles = devices(json, "doubles"))

    private fun restore(typed: String, stored: StoredBox?, more: JSONObject.() -> Unit = {}): JSONObject =
        JSONObject().put("op", "restore").put("recoveryKey", typed).apply { stored?.into(this) }.apply(more)

    /** Something was stolen: the list starts again with the devices the person still has. */
    fun openStartClean() {
        val page = ui.value.page as? AccountPage.Restore ?: return
        open(AccountPage.StartClean(page.devices, page.removed, CopyFrom.NOW, doubles = page.doubles))
    }

    fun keepEntry(entry: String, on: Boolean) = ui.update { old ->
        // Without its membership named there is nothing to send, so it cannot come along.
        val page = (old.page as? AccountPage.StartClean)?.takeIf { entry.isNotEmpty() } ?: return@update old
        val rows = page.devices + page.removed
        val id = rows.firstOrNull { it.entry == entry }?.deviceId ?: return@update old
        // One device has one key for good, so of two that claim an ID only one can come along.
        val others = rows.filter { it.deviceId == id }.mapTo(HashSet()) { it.entry }
        old.copy(pages = old.pages.dropLast(1) + page.copy(keep = if (on) page.keep - others + entry else page.keep - entry))
    }

    fun acceptRestore() {
        val page = ui.value.page
        val typed = recoveryKey ?: return home()
        when (page) {
            is AccountPage.Restore -> task { accept(typed, CopyFrom.NOW, keep = null) }
            is AccountPage.StartClean -> task { if (page.replace) acceptOver(typed, page) else accept(typed, page.from, page.keep) }
            else -> Unit
        }
    }

    private fun JSONObject.accepting(keep: Set<String>?) {
        put("accept", true).put("unlocked", true)
        // An empty choice is a choice: this phone alone.
        if (keep != null) put("keep", org.json.JSONArray(keep.toList()))
    }

    private fun copyFrom(from: CopyFrom, typed: String): StoredBox? = when (from) {
        CopyFrom.NOW -> box!!.read() ?: fail(AccountProblem.NOTHING_YET)
        CopyFrom.OLDER -> openable(typed) ?: fail(AccountProblem.NOTHING_YET)
        CopyFrom.HERE -> null
    }

    /**
     * The answer counts only once the service took the box: on any failure it is thrown away, state included, and the next try
     * starts with a new read.
     */
    private suspend fun accept(typed: String, from: CopyFrom, keep: Set<String>?) {
        unlock()
        repeat(MAX_TRIES) {
            val answer = core.preview(restore(typed, copyFrom(from, typed)) { accepting(keep) })
            val json = answer.orFail()
            val (result, revision) = sure { box!!.write(json.getJSONObject("write")) }
            if (result == BoxWrite.WRITTEN) {
                commit(answer as AccountReply.Ok)
                op("box.wrote") { put("revision", revision) }
                return restored()
            }
            // The copy there belongs to another key, so this one can only take its place. That is asked first.
            if (result == BoxWrite.NOT_A_WRITER || from == CopyFrom.HERE) {
                val page = ui.value.page
                return when (page) {
                    is AccountPage.StartClean -> replace(page.copy(replace = true))
                    is AccountPage.Restore -> replace(AccountPage.StartClean(page.devices, page.removed, from, replace = true, doubles = page.doubles))
                    else -> Unit
                }
            }
        }
        fail(AccountProblem.SERVER)
    }

    /** The copy there goes, after the person said so. The new list is kept first: a crash in between must not leave nothing. */
    private suspend fun acceptOver(typed: String, page: AccountPage.StartClean) {
        unlock()
        val answer = core.preview(restore(typed, copyFrom(page.from, typed)) { accepting(page.keep) })
        answer.orFail()
        notes.oldBox = true
        commit(answer as AccountReply.Ok)
        restored()
    }

    /** An older copy the key opens, to be written over what is there now. */
    private fun openable(typed: String): StoredBox? {
        val now = box!!.read()?.revision.orEmpty()
        return box.versions().take(MAX_VERSIONS + 1).firstNotNullOfOrNull { revision ->
            box.version(revision)?.takeIf { core.preview(restore(typed, it) { put("clean", true) }) is AccountReply.Ok }
        }?.over(now)
    }

    /** The copy there goes, and this list's own takes its place. */
    fun replaceCopy() = task { replaceBox() }

    private suspend fun replaceBox() {
        val service = box ?: return
        if (ui.value.keyFirst) return
        ui.update { it.copy(boxProblem = BoxProblem.REPLACE) }
        service.read()?.let { stored ->
            // The core knows the box of the earlier list, and signs its deletion as the device this phone was there.
            val deletion = earlier(core(stored))
            if (deletion == null && !notes.oldBox) return pull(stored, asked = true)
            if (deletion == null || !sure { service.deleteBox(deletion) }) {
                service.read()?.let { if (it.revision != stored.revision) return pull(it, asked = true) }
                // That device may not any more: the person signs in again, and it goes on their word.
                sure { service.deleteBox(null) }
            }
        }
        notes.oldBox = false
        op("box.gone").orFail()
        ui.update { it.copy(boxProblem = null) }
        sure { writeBox() }
    }

    private fun commit(answer: AccountReply.Ok) = synchronized(ops) {
        if (!core.keep(answer)) fail(AccountProblem.STATE)
        take(answer.json)
    }

    private fun restored() {
        recoveryKey = null
        takesOver = true
        takeOver()
        // A list started again shows its new key first.
        if (!ui.value.keyFirst) ui.update { it.copy(pages = listOf(AccountPage.Join(JoinStep.Done("", deviceOnly = false))), problem = null) }
    }

    // MARK: joining, on this phone

    fun joinOthers(way: AccountWay) = task { join(way) }

    private suspend fun join(way: AccountWay) {
        currentCoroutineContext().ensureActive()
        host.cancelPairing()
        lastWay = way
        op("join.start") { put("via", way.wire) }.orFail()
        joinWith = null
        joinedThrough = null
        ui.update { it.copy(pages = it.pages.filterNot { page -> page is AccountPage.Join || page == AccountPage.Elsewhere } + AccountPage.Join(JoinStep.Looking), problem = null) }
        hold(true)
        if (way == AccountWay.ACCOUNT) requestApproval()
    }

    fun joinAgain() {
        val way = lastWay ?: return home()
        task { join(way) }
    }

    /** Asks at the service, and watches for the answer only while this page shows. Nothing is pushed. */
    private fun requestApproval() {
        asking?.cancel()
        asking = scope.launch(Dispatchers.IO) {
            try {
                // Without the invite, a device on this network can still say yes.
                val made = host.makeAccountInvite(controlUrl()) ?: fail(AccountProblem.NEEDS_CONNECT)
                val request = box!!.ask(op("request.make") { put("link", made.link) }.orFail().getString("offer"))
                ownRequest = request.id
                val end = minOf(made.invite.expiresAtMillis, request.expiresAt)
                while (isActive && ownRequest == request.id) {
                    delay(POLL_MILLIS)
                    val now = try {
                        box.request(request.id)
                    } catch (error: AccountException) {
                        if (error.problem != AccountProblem.OFFLINE && error.problem != AccountProblem.SLOW_DOWN && error.problem != AccountProblem.SERVER) throw error
                        continue
                    }
                    when {
                        now?.state == "answered" -> {
                            // Its yes is on the way: the code shows once that device has found this one.
                            delay(FIND_MILLIS)
                            return@launch stopped(AccountProblem.NO_ANSWER)
                        }
                        now?.state == "declined" -> return@launch stopped(AccountProblem.DECLINED)
                        now == null || clock() >= end -> return@launch stopped(AccountProblem.NO_ANSWER)
                    }
                }
            } catch (error: AccountException) {
                if (joinStep() is JoinStep.Looking) ui.update { it.copy(problem = error.problem) }
            }
        }
    }

    /** Takes pairings while the join page waits. Holds are counted, so this one is given back once. */
    @Synchronized private fun hold(on: Boolean) {
        if (holding == on) return
        holding = on
        host.holdPairingArmed(on)
    }

    private fun joinStep(): JoinStep? = (ui.value.page as? AccountPage.Join)?.step

    private fun joinAt(step: JoinStep) = ui.update { old ->
        if (old.page !is AccountPage.Join) old else old.copy(pages = old.pages.dropLast(1) + AccountPage.Join(step), problem = null)
    }

    /** Ends the wait with [problem], unless a device answered meanwhile. */
    private fun stopped(problem: AccountProblem) {
        if (joinStep() !is JoinStep.Looking) return
        withdraw()
        joinAt(JoinStep.Stopped(problem))
    }

    /** Takes back what this phone asked at the service. */
    private fun withdraw() {
        asking?.cancel()
        ownRequest?.let { id ->
            ownRequest = null
            scope.launch(Dispatchers.IO) { runCatching { box?.cancel(id) } }
        }
    }

    private fun stopJoining() {
        withdraw()
        answerTimer?.cancel()
        joinWith = null
        hold(false)
        host.cancelPairing()
        scope.launch(Dispatchers.IO) { if (status.phase == AccountPhase.JOINING) op("join.cancel") }
    }

    /** A device this phone is paired with already: they compared a code then. */
    fun askPaired(deviceId: String) {
        val paired = ui.value.paired.firstOrNull { it.peer.deviceId == deviceId && it.connected } ?: return
        withdraw()
        scope.launch(Dispatchers.IO) { askToJoin(paired.peer, paired.shows) }
    }

    private fun askToJoin(peer: AccountPeer, shows: Boolean) {
        if (!shows) return joinAt(JoinStep.Stopped(AccountProblem.NOT_ON_A_LIST, name = peer.name))
        joinedThrough = peer
        awaitAnswer(peer.name)
        if (op("join.paired") { put("device", device(peer)) } is AccountReply.Refused) joinAt(JoinStep.Stopped(AccountProblem.FAILED))
    }

    private fun awaitAnswer(name: String) {
        joinAt(JoinStep.Answer(name))
        answerTimer?.cancel()
        answerTimer = scope.launch(Dispatchers.IO) {
            // The core gives up ten minutes after the start, and says so when it is asked.
            while (joinStep() is JoinStep.Answer) {
                delay(GIVE_UP_CHECK_MILLIS)
                op("status")
            }
        }
    }

    /** Over without a yes: the core is off again, so the next try starts from the beginning. */
    private fun stopJoin(problem: AccountProblem) {
        withdraw()
        answerTimer?.cancel()
        hold(false)
        joinAt(JoinStep.Stopped(problem))
    }

    fun confirmJoin() {
        (joinStep() as? JoinStep.Code)?.let { host.confirmForAccount(it.token) }
    }

    fun rejectJoin() {
        (joinStep() as? JoinStep.Code)?.let { host.reject(it.token) }
    }

    private fun joined(deviceOnly: Boolean, waiting: Boolean) {
        answerTimer?.cancel()
        withdraw()
        hold(false)
        takesOver = !deviceOnly && !waiting && ui.value.restoring
        val done = if (waiting) JoinStep.Check else JoinStep.Done(joinedThrough?.name.orEmpty(), deviceOnly)
        ui.update { it.copy(pages = listOf(AccountPage.Join(done)), problem = null, invitation = null, again = emptyList()) }
        takeOver()
    }

    /** Done on the last page. */
    fun finishJoin() = home()

    // MARK: a paired device offers its list

    fun answerInvitation(yes: Boolean) {
        val invitation = ui.value.invitation ?: return
        task {
            ui.update { it.copy(invitation = null) }
            answer(invitation.peer, yes) { it.copy(invitation = invitation) }
        }
    }

    /** The list was started again on another device, and this phone follows it, or does not. */
    fun answerAgain(yes: Boolean) {
        val peer = (ui.value.page as? AccountPage.StartedAgain)?.from ?: return
        task {
            ui.update { it.copy(pages = emptyList()) }
            answer(peer, yes) { it }
            ui.update { old -> old.copy(again = old.again.filterNot { it.deviceId == peer.deviceId }) }
            if (yes) lost = null else if (lost != null) lookForDeleted()
        }
    }

    /** Not answered when it fails: [asked] brings the question back. */
    private fun answer(peer: AccountPeer, yes: Boolean, asked: (AccountUiState) -> AccountUiState) {
        if (yes) {
            joinedThrough = peer
            ui.update { it.copy(pages = listOf(AccountPage.Join(JoinStep.Answer(peer.name)))) }
            awaitAnswer(peer.name)
        }
        try {
            op("invite.answer") { put("device", device(peer)).put("yes", yes) }.orFail()
        } catch (error: AccountException) {
            answerTimer?.cancel()
            ui.update { asked(it).copy(pages = emptyList()) }
            throw error
        }
    }

    // MARK: approving, on this phone

    /** Looks for a new device's request. There is no push: at most every half minute, and only when something else woke the app. */
    private fun look() {
        val service = box ?: return
        if (status.phase != AccountPhase.ON || AccountWay.ACCOUNT !in status.ways || signIn?.signedIn() == null) return
        if (clock() - lastLook < LOOK_SPACING_MILLIS) return
        lastLook = clock()
        try {
            service.requests().firstOrNull()?.let(::requested)
            if (lost != null) lookForDeleted()
            if (clock() - lastRead >= READ_MILLIS) {
                lastRead = clock()
                service.read()?.let(::pull) ?: noBox()
            } else if (status.write) {
                // What could not go up before.
                writeSoon()
            }
        } catch (error: AccountException) {
            if (error.problem == AccountProblem.SIGNED_OUT) ui.update { it.copy(signedIn = null) }
        }
    }

    private fun requested(request: ApprovalRequest) {
        if (ui.value.approval != null) return
        val answer = (op("request.read") { put("offer", request.offer) } as? AccountReply.Ok)?.json ?: return
        val approval = Approval(ApprovalStep.ASKED, request.id, answer.getString("link"), answer.text("platform"))
        ui.update { it.copy(approval = approval) }
        notices.request(approval.platform)
        scope.launch {
            delay((answer.optLong("expiresAt") - clock()).coerceAtLeast(0))
            if (ui.value.approval === approval) closeApproval()
        }
    }

    private fun updateApproval(change: (Approval) -> Approval?) = ui.update { old -> old.approval?.let { old.copy(approval = change(it)) } ?: old }

    fun closeApproval() {
        promise = null
        notices.requestOver()
        ui.update { it.copy(approval = null) }
    }

    /** Yes, it is mine: take its invite, and tell the service that somebody did. */
    fun acceptRequest() {
        val asked = ui.value.approval?.takeIf { it.step == ApprovalStep.ASKED } ?: return
        notices.requestOver()
        updateApproval { it.at(ApprovalStep.CONNECTING) }
        task {
            if (!host.startAccountInvite(asked.link, controlUrl())) return@task updateApproval { it.at(ApprovalStep.STOPPED, problem = AccountProblem.NEEDS_CONNECT) }
            try {
                box!!.answer(asked.requestId!!)
            } catch (error: AccountException) {
                host.cancelPairing()
                updateApproval { it.at(ApprovalStep.STOPPED, problem = error.problem) }
            }
        }
    }

    fun notMe() {
        val approval = ui.value.approval ?: return
        when (approval.step) {
            ApprovalStep.ASKED -> scope.launch(Dispatchers.IO) { runCatching { box?.decline(approval.requestId!!) } }
            ApprovalStep.CODE -> {
                host.reject(approval.token)
                host.cancelPairing()
            }
            ApprovalStep.QUESTION -> approval.peer?.let { peer -> scope.launch(Dispatchers.IO) { op("decline") { put("device", device(peer)) } } }
            else -> Unit
        }
        closeApproval()
    }

    /** Codes match, with the scope chosen beside the code. */
    fun codesMatch(scope: AccountScope) {
        val approval = ui.value.approval?.takeIf { it.step == ApprovalStep.CODE } ?: return
        task {
            unlock()
            promise = Promise(scope, clock())
            updateApproval { it.at(ApprovalStep.FINISHING) }
            host.confirmForAccount(approval.token)
            delay(ANSWER_MILLIS)
            if (ui.value.approval?.step == ApprovalStep.FINISHING) updateApproval { it.at(ApprovalStep.STOPPED, problem = AccountProblem.NO_ANSWER) }
        }
    }

    /** The question without a code: they compared one a moment ago, in the pairing sheet, or when they were paired. */
    fun answerQuestion(scope: AccountScope) {
        val peer = ui.value.approval?.takeIf { it.step == ApprovalStep.QUESTION }?.peer ?: return
        task {
            unlock()
            approve(peer, scope)
        }
    }

    private fun asksToJoin(deviceId: String, platform: String?) {
        val paired = host.accountPaired().firstOrNull { it.peer.deviceId == deviceId && !it.restricted } ?: return
        val peer = paired.peer.copy(platform = platform)
        val given = promise?.takeIf { clock() - it.at < ANSWER_MILLIS && compared[deviceId]?.let { (pin, at) -> pin == peer.pin && at >= it.at } == true }
        promise = null
        if (given == null) {
            ui.update { it.copy(approval = Approval(ApprovalStep.QUESTION, platform = platform, name = peer.name, peer = peer)) }
            notices.request(platform)
            return
        }
        work?.cancel()
        work = null
        task { approve(peer, given.scope) }
    }

    private fun approve(peer: AccountPeer, scope: AccountScope) {
        val reply = op("approve") {
            put("device", device(peer)).put("name", peer.name).put("platform", peer.platform).put("scope", scope.wire)
            put("restricted", host.accountPaired().firstOrNull { it.peer.pin == peer.pin }?.restricted ?: true).put("unlocked", true)
        }
        try {
            val answer = reply.orFail()
            if (answer.optBoolean("waiting")) ui.update { it.copy(checking = it.checking + peer.deviceId) }
            closeApproval()
        } catch (error: AccountException) {
            if (ui.value.approval == null) throw error
            updateApproval { it.at(ApprovalStep.STOPPED, problem = error.problem) }
        }
    }

    /**
     * A paired device joins the list too. One that asked before and got "Only this phone" is added at once; any other hears
     * the question and says yes there.
     */
    fun addPaired(deviceId: String) = task {
        val paired = ui.value.paired.firstOrNull { it.peer.deviceId == deviceId } ?: return@task
        if (!paired.connected) fail(AccountProblem.NOT_CONNECTED)
        unlock()
        fun JSONObject.about(): JSONObject = put("device", device(paired.peer)).put("name", paired.peer.name)
            // The core only makes sure that it is no server; the device says itself what it is.
            .put("platform", paired.peer.platform ?: "macos").put("restricted", paired.restricted).put("unlocked", true)
        val asked = op("approve") { about().put("scope", AccountScope.ALL.wire) }
        if (asked is AccountReply.Ok) {
            if (asked.json.optBoolean("waiting")) ui.update { it.copy(checking = it.checking + deviceId) }
            return@task
        }
        if ((asked as AccountReply.Refused).error != "unknown_device" && asked.error != "invalid") asked.orFail()
        op("invite.paired") { about() }.orFail()
        ui.update { it.copy(asked = it.asked + deviceId) }
    }

    /** Takes a device off for good. If it added others, nothing happens yet: the person says which of them go too. */
    fun remove(target: RemoveTarget) = task {
        unlock()
        val unlockedAt = clock()
        val reply = op("remove") { of(target).put("unlocked", true) }
        if (reply is AccountReply.Refused && reply.error == AccountCore.BROUGHT) {
            val name = when (target) {
                is RemoveTarget.Device -> nameOf(target.deviceId)
                is RemoveTarget.Double -> ui.value.doubles.firstOrNull { it.entry == target.entry }?.name
            }
            // This phone itself stands on the needed ones: they stay whatever is chosen, so there is nothing to ask.
            open(AccountPage.Brought(target, name.orEmpty(), reply.devices.filterNot { it.needed }, unlockedAt))
            return@task
        }
        reply.orFail()
        afterRemoval()
    }

    private fun JSONObject.of(target: RemoveTarget): JSONObject = when (target) {
        is RemoveTarget.Device -> put("deviceId", target.deviceId)
        is RemoveTarget.Double -> put("entry", target.entry)
    }

    fun stayBrought(deviceId: String, stays: Boolean) = ui.update { old ->
        val page = old.page as? AccountPage.Brought ?: return@update old
        old.copy(pages = old.pages.dropLast(1) + page.copy(stay = if (stays) page.stay + deviceId else page.stay - deviceId))
    }

    /** The second half of the same Remove: one yes at the screen lock does for both, for a minute. */
    fun removeWithBrought() {
        val page = ui.value.page as? AccountPage.Brought ?: return
        task {
            if (clock() - page.unlockedAt !in 0..ONE_REMOVE_MILLIS) unlock()
            op("remove") { of(page.target).put("keep", org.json.JSONArray(page.stay.toList())).put("unlocked", true) }.orFail()
            afterRemoval()
        }
    }

    /** Until the box is written, the service still takes the removed device's word: so that comes before anything else online. */
    private suspend fun afterRemoval() {
        home()
        if (signIn?.signedIn() == null || AccountWay.ACCOUNT !in status.ways) return
        writeJob?.cancel()
        try {
            writeBox()
        } catch (_: AccountException) {
            // Offline: it goes up as soon as there is a connection.
            writeSoon()
        }
        currentCoroutineContext().ensureActive()
        open(AccountPage.SignOutOthers)
    }

    /** They sign in again, and stay on the list. */
    fun signOutOthers() = task {
        sure { signIn!!.signOutOthers() }
        home()
    }

    fun skipSignOut() = home()

    /** This phone leaves the list. Devices it compared a code with stay paired. */
    fun leave() = task {
        op("leave").orFail()
        signIn?.signOut()
        home()
    }

    // MARK: the pairing in progress

    private fun pairingChanged(flow: PairingState) {
        val now = ui.value
        val approving = now.approval?.step
        if (approving == ApprovalStep.CONNECTING || approving == ApprovalStep.CODE || approving == ApprovalStep.FINISHING) {
            when (flow) {
                is PairingState.Verification -> updateApproval {
                    it.at(if (flow.localConfirmed) ApprovalStep.FINISHING else ApprovalStep.CODE, name = flow.peerName, platform = flow.invitedPlatform ?: it.platform, code = flow.code, token = flow.token)
                }
                is PairingState.Failed -> {
                    promise = null
                    cancelWork()
                    updateApproval { it.at(ApprovalStep.STOPPED, name = flow.peerName, pairing = flow.reason) }
                }
                else -> Unit
            }
            return
        }
        val step = (now.page as? AccountPage.Join)?.step ?: return
        if (step is JoinStep.Answer || step is JoinStep.Check || step is JoinStep.Done) return
        when (flow) {
            is PairingState.Connecting -> joinAt(JoinStep.Connecting(flow.peerName))
            is PairingState.WaitingForAllow -> joinAt(JoinStep.Connecting(flow.peerName))
            is PairingState.Verification -> joinAt(JoinStep.Code(flow.peerName, flow.invitedPlatform, flow.code, flow.token, flow.localConfirmed))
            is PairingState.Failed -> {
                withdraw()
                joinAt(JoinStep.Stopped(null, flow.reason, flow.peerName))
            }
            is PairingState.Paired -> {
                awaitAnswer(flow.peerName)
                // The pairing sheet has nothing left to say.
                host.cancelPairing()
            }
            is PairingState.Connected, PairingState.Idle -> if (step is JoinStep.Connecting) joinAt(JoinStep.Looking)
        }
    }

    // MARK: own data

    /** This phone's own data goes on the list when it changed: its name, switches and app choices, and what it keeps different. */
    private fun shareOwn() {
        if (status.phase != AccountPhase.ON) return
        val self = host.self()
        val there = listData?.optJSONObject("own")?.optJSONObject(self.deviceId)
        val own = settings.own(self.name.trim(), ui.value.members.filterNot { it.self }.map { it.deviceId }, keeps ?: there?.optJSONObject("keeps"))
        // A name the list cannot carry as it is stays out: the other devices keep the one they know.
        for (data in listOf(own, JSONObject(own.toString()).apply { remove("name") })) {
            if (same(there, data) || op("own.put") { put("data", data) } is AccountReply.Ok) return
        }
    }

    /** Equal whatever the order of the fields. */
    private fun same(a: Any?, b: Any?): Boolean = when {
        a is JSONObject && b is JSONObject -> a.length() == b.length() && a.keys().asSequence().all { same(a.opt(it), b.opt(it)) }
        else -> a == b
    }

    /** What the person's newest other phone kept for itself, its switches and its notification apps, once that has arrived. */
    private fun takeOver() {
        if (!takesOver) return
        val members = ui.value.members
        val older = members.filter { !it.self && it.platform == "android" }.sortedByDescending { it.addedAt }
        val own = older.firstNotNullOfOrNull { listData?.optJSONObject("own")?.optJSONObject(it.deviceId) } ?: return
        takesOver = false
        settings.takeOver(own, members.filterNot { it.self }.map { it.deviceId })
    }

    // MARK: the box

    /** Signs a call that only a listed device may make. */
    private fun signed(method: String, path: String, body: String): SignedCall? =
        (op("box.call") { put("method", method).put("path", path).put("body", body) } as? AccountReply.Ok)?.json
            ?.let { SignedCall(method, path, body, it.optString("writer"), it.optString("signature")) }

    /** Takes what the box has that this phone does not. [asked]: the person just signed in, and hears why nothing came of it. */
    private fun pull(stored: StoredBox, asked: Boolean = false) {
        lastRead = clock()
        val reply = core(stored)
        if (reply is AccountReply.Refused) {
            if (reply.error !in setOf("not_listed", "other_list", "cannot_open", "wrong_key")) return
            if (notes.oldBox) return ui.update { it.copy(boxProblem = BoxProblem.REPLACE) }
            if (asked) ui.update { it.copy(boxProblem = if (reply.error == "other_list") BoxProblem.OTHER_LIST else BoxProblem.CANNOT_OPEN) }
            return boxLost(reply.error)
        }
        if (earlier(reply) != null) return ui.update { it.copy(boxProblem = BoxProblem.REPLACE) }
        val back = (reply as AccountReply.Ok).json.optBoolean("rolledBack")
        // Once can be a restored backup. Twice within a day is worth saying.
        val again = back && clock() - wentBackAt < DAY_MILLIS
        if (back) wentBackAt = clock()
        ui.update { it.copy(boxProblem = if (again) BoxProblem.WENT_BACK else null) }
    }

    private fun core(stored: StoredBox): AccountReply = op("box.read") { stored.into(this) }

    /** The box is that of the list this phone left by starting again. Nothing was taken from it; this is the call that deletes it. */
    private fun earlier(reply: AccountReply): SignedCall? =
        (reply as? AccountReply.Ok)?.json?.takeIf { it.optBoolean("earlier") }?.optJSONObject("call")?.let(SignedCall::read)

    /** The service has no box. The core knows whether there was one, and says so with `box_lost`. */
    private fun noBox() {
        val reply = op("box.none") as? AccountReply.Ok ?: return
        if (!reply.json.optBoolean("lost") && status.write) writeNow()
    }

    private fun boxGone() = ui.update { it.copy(boxProblem = BoxProblem.GONE) }

    /**
     * A listed device that was stolen can delete the box and make another. Nothing is lost by that, since every device has the
     * list, and the real one can be put back for 7 days. The person decides; nothing is put back or made anew by itself.
     */
    private fun boxLost(why: String) {
        if (notes.oldBox) return
        lost = why
        scope.launch(Dispatchers.IO) { lookForDeleted() }
    }

    private fun lookForDeleted() {
        val why = lost ?: return
        if (status.phase != AccountPhase.ON || signIn?.signedIn() == null) return
        val found = try {
            findDeleted(null)
        } catch (_: AccountException) {
            // Looked for again the next time Bridgey opens or gets a network.
            return
        }
        if (found != null) {
            if (ui.value.deleted?.revision != found.revision) notices.copyDeleted()
            return ui.update { it.copy(deleted = found, boxProblem = null) }
        }
        // The list was started again on another device: that may be why it went, and that question is still open.
        if (ui.value.again.isNotEmpty()) return
        lost = null
        if (why == "no_box") boxGone()
    }

    /** The newest deleted copy that was this list's, or that [typed] opens. */
    private fun findDeleted(typed: String?): DeletedCopy? {
        val boxes = box!!.deleted()
        val answer = (op("box.deleted") { put("boxes", boxes); typed?.let { put("recoveryKey", it) } } as? AccountReply.Ok)?.json ?: return null
        // A device started the list again and still waits for an answer. After a restart of the app only the core knows.
        answer.optJSONObject("asked")?.text("deviceId")?.let { id ->
            host.accountPaired().firstOrNull { it.peer.deviceId == id && !it.restricted }?.let { from ->
                ui.update { old -> if (old.again.any { it.deviceId == id }) old else old.copy(again = old.again + from.peer) }
            }
        }
        val found = answer.optJSONObject("found") ?: return null
        return DeletedCopy(found.optString("revision"), found.optLong("deletedAt"), found.optJSONArray("devices").strings(), SignedCall.read(found.getJSONObject("call")))
    }

    fun putBack() {
        val copy = (ui.value.page as? AccountPage.Deleted)?.copy ?: return
        task {
            sure { box!!.putBack(copy.call) }
            lost = null
            ui.update { old -> old.copy(deleted = null, pages = old.pages.filterNot { it is AccountPage.Deleted }) }
            // Found with a typed key: now that key opens it.
            recoveryKey?.let { return@task tryKey(it) }
            box!!.read()?.let(::pull)
            // The list of devices, so that the one that did it can be removed.
            home()
        }
    }

    fun leaveDeleted() {
        val copy = (ui.value.page as? AccountPage.Deleted)?.copy ?: return
        recoveryKey = null
        ui.update { old -> old.copy(deleted = null, pages = old.pages.filterNot { it is AccountPage.Deleted }) }
        scope.launch(Dispatchers.IO) {
            if (op("box.deleted") { put("no", copy.revision) } is AccountReply.Ok) lookForDeleted()
        }
    }

    private fun writeSoon() {
        if (box == null || writeJob?.isActive == true) return
        writeJob = scope.launch(Dispatchers.IO) {
            // Changes come in bursts, and the service takes 60 writes an hour.
            delay(maxOf(SETTLE_MILLIS, lastWrite + WRITE_SPACING_MILLIS - clock()))
            writeQuietly()
        }
    }

    private fun writeNow() {
        writeJob?.cancel()
        writeJob = null
        if (box != null) writeJob = scope.launch(Dispatchers.IO) { writeQuietly() }
    }

    private fun writeQuietly() {
        try {
            writeBox()
        } catch (error: AccountException) {
            // Tried again with the next look, except for what only the person can do.
            if (error.problem == AccountProblem.SIGN_IN_AGAIN) ui.update { it.copy(boxProblem = BoxProblem.SIGN_IN) }
        }
    }

    private fun writeBox() {
        val service = box ?: return
        synchronized(writing) { writeBox(service) }
    }

    private fun writeBox(service: AccountBox) {
        if (signIn?.signedIn() == null || ui.value.boxProblem.let { it != null && it != BoxProblem.WENT_BACK }) return
        repeat(MAX_TRIES) {
            if (status.phase != AccountPhase.ON || !status.write) return
            // Nothing goes up before the recovery key is written down, nor over the box of the list from before.
            if (ui.value.keyFirst) return
            if (notes.oldBox) return ui.update { it.copy(boxProblem = BoxProblem.REPLACE) }
            val write = (op("box.write") as? AccountReply.Ok)?.json?.optJSONObject("write") ?: return
            lastWrite = clock()
            val (result, revision) = service.write(write)
            when (result) {
                BoxWrite.WRITTEN -> {
                    op("box.wrote") { put("revision", revision) }
                    return
                }
                BoxWrite.CHANGED -> {
                    val stored = service.read() ?: return noBox()
                    pull(stored)
                    if (ui.value.boxProblem.let { it != null && it != BoxProblem.WENT_BACK }) return
                }
                // Off the list, or the box is somebody else's now: reading it says which. Never tried again as it is.
                BoxWrite.NOT_A_WRITER -> {
                    service.read()?.let(::pull) ?: noBox()
                    return
                }
            }
        }
    }

    /** Looks again after a problem with the copy at the service. */
    fun checkCopy() = task {
        ui.update { it.copy(boxProblem = null) }
        box!!.read()?.let(::pull) ?: noBox()
        if (status.write) writeNow()
    }

    /** The copy at the service is gone, and the person wants a new one. */
    fun makeNewCopy() = task {
        op("box.gone").orFail()
        ui.update { it.copy(boxProblem = null) }
        sure { writeBox() }
    }

    /** The first copy goes up only right after signing in. */
    fun signInForCopy() = task {
        signInAgain()
        ui.update { it.copy(boxProblem = null) }
        writeBox()
    }

    // MARK: the account

    fun signOut() = task {
        signIn?.signOut()
        lost = null
        ui.update { it.copy(boxProblem = null, deleted = null) }
    }

    /** Someone with only Google confirms it in the browser. */
    fun deleteAccount(password: String?) = task {
        val service = signIn ?: return@task
        if (password == null) browser.emit(service.deletePage) else service.delete(password)
        ui.update { it.copy(boxProblem = null) }
    }

    /** Everything held about the person, as readable JSON: the list here, and what both services have. No keys. */
    fun saveCopy(write: (ByteArray) -> Unit) = task {
        val copy = JSONObject().put("devices", op("export").orFail().getJSONObject("copy"))
        if (signIn?.signedIn() != null) copy.put("signIn", signIn.export()).put("box", box!!.export())
        runCatching { write(copy.toString(2).toByteArray()) }.onFailure { fail(AccountProblem.FAILED) }
    }

    private companion object {
        const val ONE_REMOVE_MILLIS = 60_000L
        const val DAY_MILLIS = 24 * 3_600_000L
        const val LOOK_MILLIS = 5 * 60_000L
        const val LOOK_SPACING_MILLIS = 30_000L
        const val STATUS_MILLIS = 20 * 3_600_000L
        const val READ_MILLIS = 3_600_000L
        const val POLL_MILLIS = 3_000L
        const val ANSWER_MILLIS = 120_000L
        const val FIND_MILLIS = 60_000L
        const val GIVE_UP_CHECK_MILLIS = 60_000L
        const val SETTLE_MILLIS = 3_000L
        const val WRITE_SPACING_MILLIS = 60_000L
        const val MAX_TRIES = 4
        const val MAX_VERSIONS = 10
    }
}
