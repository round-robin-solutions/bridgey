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

    /** This phone is off the list. */
    fun removed()
    fun recoveryChanged(by: String, endsAt: Long)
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

    /** A sign-up between its two pages, and a recovery key while it is being used. Memory only. */
    private var password: String? = null
    private var recoveryKey: String? = null

    // MARK: running

    fun start() {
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
        // The core settles a replaced recovery key when it is asked; once a day is enough.
        if (clock() - lastStatus >= STATUS_MILLIS) op("status")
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
        val clashes = trust?.let(host::applyAccountTrust)
        val sends = accountSends(json)
        if (sends.isNotEmpty()) scope.launch(sending) { sends.forEach(host::sendAccount) }
        if (before.shows != status.phase.shows) scope.launch(sending) { host.advertiseAccount() }
        ui.update { old ->
            val members = trust?.members ?: old.members
            val listed = members.mapTo(HashSet()) { it.deviceId }
            old.copy(
                status = status, members = members, clashes = clashes?.mapTo(HashSet()) { it.deviceId } ?: old.clashes,
                asked = old.asked - listed, checking = old.checking - listed,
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
                ui.update { it.copy(invitation = Invitation(from.peer)) }
                notices.invited(from.peer.name)
            }
            "joined" -> joined(news.optString("scope") == AccountScope.DEVICE.wire, news.optBoolean("waiting"))
            "added" -> if (!news.optBoolean("here")) notices.added(news.optString("name"), nameOf(news.text("by")))
            "removed" -> if (id == host.self().deviceId) offTheList()
            // Not me there: to this phone's request, or to an invitation from here.
            "declined" -> if (joinStep() is JoinStep.Answer) stopJoin(AccountProblem.DECLINED) else ui.update { it.copy(asked = it.asked - id.orEmpty()) }
            "expired" -> if (joinStep().let { it is JoinStep.Answer || it is JoinStep.Looking }) stopJoin(AccountProblem.NO_ANSWER)
            "reset" -> offTheList()
            "recovery_changed" -> news.optLong("endsAt").takeIf { it > 0 }?.let { notices.recoveryChanged(nameOf(news.text("by")).orEmpty(), it) }
            "conflict" -> ui.update { it.copy(conflict = true) }
            "own" -> takeOver()
        }
    }

    private fun nameOf(deviceId: String?): String? = ui.value.members.firstOrNull { it.deviceId == deviceId }?.name

    private fun offTheList() {
        ui.update { it.copy(pages = emptyList(), boxProblem = null, conflict = false) }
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
        now.approval?.let { approval ->
            if (approval.step == ApprovalStep.CONNECTING || approval.step == ApprovalStep.CODE) host.cancelPairing()
            closeApproval()
            return true
        }
        if (now.invitation != null) return true.also { ui.update { it.copy(invitation = null) } }
        if (now.pages.isEmpty()) return false
        cancelWork()
        if (now.page is AccountPage.Join) stopJoining()
        if (now.page is AccountPage.EnterKey || now.page is AccountPage.Restore) recoveryKey = null
        ui.update { it.copy(pages = it.pages.dropLast(1), problem = null) }
        return true
    }

    /** The account pages closed. What waits for the other device's answer goes on. */
    fun left() {
        val now = ui.value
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

    /** The browser came back to the app. */
    fun returned(uri: String) {
        val service = signIn ?: return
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
                pull(stored)
            }
            stored != null -> join(AccountWay.ACCOUNT)
            listed && status.recovery == RecoveryState.NONE -> newRecoveryKey(null)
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
        val answer = op("start") { put("via", way.wire) }.orFail()
        val key = answer.text("recoveryKey")
        ui.update { it.copy(pages = if (key == null) emptyList() else listOf(AccountPage.NewKey(key)), problem = null) }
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

    /** The key was written down: its last four characters were typed back. */
    fun recoverySaved() = task {
        op("recovery.saved").orFail()
        home()
        writeNow()
    }

    fun makeRecoveryKey(old: String?) = task { newRecoveryKey(old) }

    private suspend fun newRecoveryKey(old: String?) {
        old?.let { op("recovery.check") { put("recoveryKey", it) }.orFail() }
        unlock()
        val answer = op("recovery.new") { put("unlocked", true); old?.let { put("oldKey", it) } }.orFail()
        ui.update { it.copy(pages = listOf(AccountPage.NewKey(answer.getString("recoveryKey"))), problem = null) }
    }

    fun closeNotice() = ui.update { it.copy(noticeClosed = it.status.notice?.endsAt ?: 0L) }

    /** Opens the box with a typed key, and shows what is in it before anything changes. */
    fun enterKey(typed: String) = task {
        op("recovery.check") { put("recoveryKey", typed) }.orFail()
        val stored = box!!.read() ?: fail(AccountProblem.NOTHING_YET)
        val answer = core.preview(restore(typed, stored))
        val older = (answer as? AccountReply.Refused)?.takeIf { it.error == "wrong_key" || it.error == "cannot_open" }?.let { olderCopy(typed) }
        val page = older ?: restorePage(answer.orFail(), clean = false, older = false)
        recoveryKey = typed
        open(page)
    }

    /** The newest older copy this key opens. From one of those only a clean list is right: it lacks what happened since. */
    private fun olderCopy(typed: String): AccountPage.Restore? {
        box!!.versions().drop(1).take(MAX_VERSIONS).forEach { revision ->
            val stored = box.version(revision) ?: return@forEach
            val answer = core.preview(restore(typed, stored) { put("clean", true) })
            if (answer is AccountReply.Ok) return restorePage(answer.json, clean = true, older = true)
        }
        return null
    }

    private fun restorePage(json: JSONObject, clean: Boolean, older: Boolean) =
        AccountPage.Restore(json.optJSONArray("devices").objects().mapNotNull(AccountMember::read), json.optLong("lastChange"), clean, older)

    private fun restore(typed: String, stored: StoredBox, more: JSONObject.() -> Unit = {}): JSONObject =
        JSONObject().put("op", "restore").put("recoveryKey", typed).put("box", stored.box).apply { stored.revision.takeIf(String::isNotEmpty)?.let { put("revision", it) } }.apply(more)

    /** Only this phone: every other device has to join again. */
    fun chooseClean(clean: Boolean) = ui.update { old ->
        val page = old.page as? AccountPage.Restore ?: return@update old
        old.copy(pages = old.pages.dropLast(1) + page.copy(clean = clean || page.older || page.replace))
    }

    /**
     * Yes on the restore page. The answer counts only once the service took the box: on any failure it is thrown away, state
     * included, and the next try starts with a new read.
     */
    fun acceptRestore() {
        val page = ui.value.page as? AccountPage.Restore ?: return
        val typed = recoveryKey ?: return home()
        task {
            unlock()
            repeat(MAX_TRIES) {
                val stored = if (page.older) openable(typed) else box!!.read()
                val answer = core.preview(restore(typed, stored ?: fail(AccountProblem.NOTHING_YET)) { put("clean", page.clean).put("accept", true).put("unlocked", true) })
                val json = answer.orFail()
                if (page.replace) {
                    // The copy there belongs to a key this one cannot write over: it goes, and the clean list takes its
                    // place. The clean list is kept first, or a crash between the two would leave nothing.
                    accept(answer as AccountReply.Ok)
                    ui.update { it.copy(boxProblem = BoxProblem.REPLACE) }
                    restored(json)
                    return@task replaceBox()
                }
                val (result, revision) = box!!.write(json.getJSONObject("write"))
                when (result) {
                    BoxWrite.WRITTEN -> {
                        accept(answer as AccountReply.Ok)
                        op("box.wrote") { put("revision", revision) }
                        return@task restored(json)
                    }
                    BoxWrite.CHANGED -> Unit
                    BoxWrite.NOT_A_WRITER -> return@task replace(page.copy(clean = true, replace = true))
                }
            }
            fail(AccountProblem.SERVER)
        }
    }

    /** An older copy the key opens, to be written over what is there now. */
    private fun openable(typed: String): StoredBox? {
        val now = box!!.read()?.revision.orEmpty()
        return box.versions().take(MAX_VERSIONS + 1).firstNotNullOfOrNull { revision ->
            box.version(revision)?.takeIf { core.preview(restore(typed, it) { put("clean", true) }) is AccountReply.Ok }
        }?.let { StoredBox(now, it.box, it.writtenAt) }
    }

    /** After a clean start whose copy could not go up: the old copy goes and the new one takes its place. */
    fun replaceCopy() = task { replaceBox() }

    private fun replaceBox() {
        box!!.deleteBox()
        op("box.gone").orFail()
        ui.update { it.copy(boxProblem = null) }
        writeNow()
    }

    private fun accept(answer: AccountReply.Ok) = synchronized(ops) {
        if (!core.keep(answer)) fail(AccountProblem.STATE)
        take(answer.json)
    }

    private fun restored(json: JSONObject) {
        recoveryKey = null
        takesOver = true
        takeOver()
        val key = json.text("recoveryKey")
        ui.update { it.copy(pages = listOf(if (key != null) AccountPage.NewKey(key) else AccountPage.Join(JoinStep.Done("", deviceOnly = false))), problem = null) }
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
        ui.update { it.copy(pages = listOf(AccountPage.Join(done)), problem = null, invitation = null) }
        takeOver()
    }

    /** Done on the last page. */
    fun finishJoin() = home()

    // MARK: a paired device offers its list

    fun answerInvitation(yes: Boolean) {
        val invitation = ui.value.invitation ?: return
        ui.update { it.copy(invitation = null) }
        task {
            if (yes) {
                joinedThrough = invitation.peer
                ui.update { it.copy(pages = listOf(AccountPage.Join(JoinStep.Answer(invitation.peer.name)))) }
                awaitAnswer(invitation.peer.name)
            }
            op("invite.answer") { put("device", device(invitation.peer)).put("yes", yes) }.orFail()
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

    fun remove(deviceId: String) = task {
        unlock()
        op("remove") { put("deviceId", deviceId) }.orFail()
        closeNotice()
        writeNow()
    }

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

    /** Takes what the box has that this phone does not. */
    private fun pull(stored: StoredBox) {
        lastRead = clock()
        val reply = op("box.read") { put("box", stored.box).put("revision", stored.revision) }
        if (reply is AccountReply.Refused) {
            val problem = when (reply.error) {
                "other_list" -> BoxProblem.OTHER_LIST
                "wrong_key", "cannot_open", "newer" -> BoxProblem.CANNOT_OPEN
                else -> return
            }
            return ui.update { it.copy(boxProblem = problem) }
        }
        val back = (reply as AccountReply.Ok).json.optBoolean("rolledBack")
        // Once can be a restored backup. Twice within a day is worth saying.
        val again = back && clock() - wentBackAt < DAY_MILLIS
        if (back) wentBackAt = clock()
        ui.update { it.copy(boxProblem = if (again) BoxProblem.WENT_BACK else null) }
    }

    /** The service has no box: the first is still to be written, or it was deleted. The core knows which when it writes. */
    private fun noBox() {
        if (status.write) writeNow() else boxGone()
    }

    private fun boxGone() = ui.update { it.copy(boxProblem = BoxProblem.GONE) }

    private fun writeSoon() {
        if (box == null || writeJob?.isActive == true) return
        writeJob = scope.launch(Dispatchers.IO) {
            // Changes come in bursts, and the service takes 60 writes an hour.
            delay(maxOf(SETTLE_MILLIS, lastWrite + WRITE_SPACING_MILLIS - clock()))
            runCatching { writeBox() }
        }
    }

    private fun writeNow() {
        writeJob?.cancel()
        writeJob = null
        if (box != null) writeJob = scope.launch(Dispatchers.IO) { runCatching { writeBox() } }
    }

    private fun writeBox() {
        val service = box ?: return
        synchronized(writing) { writeBox(service) }
    }

    private fun writeBox(service: AccountBox) {
        if (signIn?.signedIn() == null || ui.value.boxProblem.let { it != null && it != BoxProblem.WENT_BACK }) return
        repeat(MAX_TRIES) {
            if (status.phase != AccountPhase.ON || !status.write) return
            // The first box waits until the recovery key is written down.
            if (status.recovery == RecoveryState.UNSAVED && service.read() == null) return
            val write = (op("box.write") as? AccountReply.Ok)?.json?.optJSONObject("write") ?: return
            lastWrite = clock()
            val (result, revision) = service.write(write)
            when (result) {
                BoxWrite.WRITTEN -> {
                    op("box.wrote") { put("revision", revision) }
                    return
                }
                BoxWrite.CHANGED -> {
                    val stored = service.read() ?: return boxGone()
                    pull(stored)
                    if (ui.value.boxProblem.let { it != null && it != BoxProblem.WENT_BACK }) return
                }
                BoxWrite.NOT_A_WRITER -> return ui.update { it.copy(boxProblem = BoxProblem.NOT_A_WRITER) }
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
        writeNow()
    }

    // MARK: the account

    fun signOut() = task {
        signIn?.signOut()
        ui.update { it.copy(boxProblem = null) }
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
