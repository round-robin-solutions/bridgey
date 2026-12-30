package dev.bridgey.android.account

import android.app.Application
import android.content.Context
import androidx.test.core.app.ApplicationProvider
import dev.bridgey.android.BridgeySettings
import dev.bridgey.android.PairingState
import dev.bridgey.android.agents.MadeInvite
import dev.bridgey.android.sync.SettingsSyncController
import java.util.Collections
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.emptyFlow
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** What a person is asked, and in which order things happen (A15 and A16 of the accounts contract). The core and the services are played here. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class AccountControllerTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val store = MemoryAccountStore()
    private val mac = AccountPeer("mac", "key-mac", "Study Mac", "macos")

    /** Ops and calls in the order they came, and what they answer. */
    private val log: MutableList<String> = Collections.synchronizedList(mutableListOf())
    private val commands: MutableList<JSONObject> = Collections.synchronizedList(mutableListOf())
    @Volatile private var core: (JSONObject) -> JSONObject = { ok() }
    @Volatile private var service: (String) -> HttpReply = { HttpReply(404, """{"error":"no_box"}""") }
    private lateinit var accounts: AccountController
    @Volatile private var later = 0L

    private val host = object : AccountHost {
        override val pairingFlow = MutableStateFlow<PairingState>(PairingState.Idle)
        override fun self() = AccountSelf("phone", "key-phone", "Phone")
        override fun sign(data: ByteArray) = data
        override fun sendAccount(message: AccountSend) = true
        override fun applyAccountTrust(trust: AccountTrust) = AccountApplied()
        override fun closeAccountOnly(deviceIds: Collection<String>) = Unit
        override fun accountPaired() = listOf(AccountPaired(mac, connected = true, shows = true, restricted = false))
        override fun advertiseAccount() = Unit
        override fun makeAccountInvite(controlUrl: String): MadeInvite? = null
        override fun startAccountInvite(link: String, controlUrl: String) = false
        override fun confirmForAccount(token: String) = Unit
        override fun reject(token: String) = Unit
        override fun cancelPairing() = Unit
        override fun holdPairingArmed(held: Boolean) = Unit
        override fun needsPairSecret(deviceId: String) = false
        override fun setPairSecret(deviceId: String, secret: ByteArray) = Unit
    }

    private val notices = object : AccountNotices {
        override fun request(platform: String?) = Unit
        override fun requestOver() = Unit
        override fun invited(name: String) = Unit
        override fun added(name: String, by: String?) = Unit
        override fun sameId(name: String, by: String?) { log += "notice sameId $name $by" }
        override fun left(name: String, brought: List<String>) { log += "notice left $name $brought" }
        override fun removed() = Unit
        override fun startedAgain(name: String) { log += "notice startedAgain" }
        override fun restarted(by: String) = Unit
        override fun saveKey() = Unit
        override fun keySaved() = Unit
        override fun copyDeleted() { log += "notice copyDeleted" }
    }

    @Before fun start() {
        val context = ApplicationProvider.getApplicationContext<Application>()
        val settings = BridgeySettings(context, "Phone")
        val sync = SettingsSyncController(
            context.getSharedPreferences("sync", Context.MODE_PRIVATE), context.getSharedPreferences("answers", Context.MODE_PRIVATE), "phone", scope,
        )
        sync.attach(emptyMap())
        store.files[KeystoreAccountStore.SESSION] = """{"refresh":"r","sub":"asha","google":false}"""
        val http = AccountHttp { method, url, _, _ ->
            if (url.endsWith("/oauth2/token")) HttpReply(200, """{"access_token":"a","refresh_token":"r","expires_in":300}""")
            else "$method ${url.removePrefix("https://box.test").removePrefix("https://auth.test")}".let { log += it; service(it) }
        }
        val signIn = AccountSignIn("https://auth.test", "https://box.test", store, http)
        val runner = AccountCore(store, host::self, host::sign) { json ->
            val cmd = JSONObject(json).getJSONObject("cmd")
            if (cmd.getString("op") !in setOf("data", "own.put")) {
                log += cmd.getString("op")
                commands += cmd
            }
            (if (cmd.getString("op") == "box.call") signed(cmd) else core(cmd)).toString()
        }
        accounts = AccountController(
            host, runner, signIn, AccountBox("https://box.test", signIn, http) {}, AccountSettings(settings), emptyFlow(), sync, notices,
            { TailscaleReach.MISSING }, { "" }, { false }, scope, AccountNotes(store), { System.currentTimeMillis() + later },
        )
        accounts.start()
        eventually { "status" in log && accounts.state.value.available }
        log.clear()
    }

    @After fun stop() = scope.cancel()

    private fun ok() = JSONObject().put("ok", true)
    private fun signed(cmd: JSONObject) = ok().put("writer", "phone").put("signature", "s").put("method", cmd.getString("method"))
    private fun on(recovery: String = "set", write: Boolean = false) = ok()
        .put("status", JSONObject().put("state", "on").put("via", JSONArray(listOf("account"))).put("recovery", recovery).put("write", write))
        .put("trust", JSONObject().put("members", JSONArray(listOf(member("phone", "Phone").put("self", true), member("mac", "Study Mac")))))
    private fun member(id: String, name: String) = JSONObject().put("deviceId", id).put("key", "key-$id").put("name", name).put("platform", "macos").put("addedAt", 1)
    private fun news(what: String) = JSONArray(listOf(JSONObject().put("what", what).put("deviceId", "mac").put("again", true)))

    /** The core says [json], as it would after a message. */
    private fun heard(json: JSONObject) {
        val before = core
        core = { cmd -> if (cmd.getString("op") == "receive") json else before(cmd) }
        accounts.received(mac, AccountKinds.LIST, "{}")
        core = before
    }

    private fun eventually(what: () -> Boolean) {
        val end = System.nanoTime() + 5_000_000_000L
        while (!what()) {
            assertTrue("never came; so far: $log", System.nanoTime() < end)
            Thread.sleep(10)
        }
    }

    private fun page() = accounts.state.value.page
    private fun unlock() {
        eventually { accounts.lockRequest.value != null }
        accounts.lockAnswered(LockAnswer.UNLOCKED)
        eventually { accounts.lockRequest.value == null }
    }

    @Test fun removingAsksAboutWhatTheDeviceBroughtAndThenWritesTheCopyFirst() {
        heard(on())
        core = { cmd ->
            when {
                cmd.getString("op") != "remove" -> if (cmd.getString("op") == "box.write") ok().put("write", JSONObject().put("body", "{}")) else ok()
                cmd.has("keep") -> on(write = true)
                else -> JSONObject().put("ok", false).put("error", "brought").put("devices", JSONArray(listOf(member("tab", "Tablet"), member("pc", "Desk PC").put("needed", true))))
            }
        }
        service = { call -> if (call.startsWith("PUT")) HttpReply(200, """{"revision":"2"}""") else HttpReply(200, "{}") }
        accounts.remove(RemoveTarget.Device("mac"))
        unlock()
        eventually { page() is AccountPage.Brought }
        // All go unless the person says otherwise, and what this phone itself needs is not a question.
        assertEquals(listOf("tab"), (page() as AccountPage.Brought).devices.map { it.deviceId })
        assertFalse(log.any { it.startsWith("PUT") })
        accounts.stayBrought("tab", true)
        // The same Remove, a moment later: the phone is not unlocked twice for it.
        accounts.removeWithBrought()
        eventually { page() == AccountPage.SignOutOthers }
        assertEquals("""["tab"]""", commands.last { it.getString("op") == "remove" }.getJSONArray("keep").toString())
        assertTrue(log.any { it.startsWith("PUT /v1/box") })
        assertFalse(log.any { it.contains("sign-out") })
    }

    @Test fun theRecoveryKeyComesBeforeEverythingElse() {
        heard(on("unsaved", write = true).put("news", news("invited")))
        eventually { accounts.state.value.again.isNotEmpty() }
        assertEquals(AccountPage.SaveKey, page())
        heard(on("unsaved").put("recoveryKey", "AAAA-BBBB"))
        assertTrue(page() is AccountPage.NewKey)
        // Back does not leave it, and nothing goes up before it is written down.
        assertTrue(accounts.back())
        assertTrue(page() is AccountPage.NewKey)
        assertFalse(log.any { it.startsWith("PUT") })
    }

    @Test fun aListStartedAgainIsFollowedOnlyOnPurpose() {
        heard(on().put("news", news("invited")))
        eventually { "notice startedAgain" in log }
        // It waits on a card, and nothing opened by itself.
        assertEquals(AccountPage.Manage, page())
        assertEquals(listOf(mac), accounts.state.value.again)
        accounts.openAgain(mac)
        // Closing the question is no answer, and its card stays.
        assertTrue(accounts.back())
        accounts.openAgain(mac)
        accounts.left()
        assertEquals(listOf(mac), accounts.state.value.again)
        assertFalse("invite.answer" in log)
        accounts.openAgain(mac)
        accounts.answerAgain(false)
        eventually { "invite.answer" in log }
        assertFalse(commands.last { it.getString("op") == "invite.answer" }.getBoolean("yes"))
        eventually { accounts.state.value.again.isEmpty() }
    }

    @Test fun aDeletedCopyIsAskedAboutAndNothingTakesItsPlace() {
        val found = JSONObject().put("revision", "9").put("deletedAt", 5).put("devices", JSONArray(listOf("Phone", "Study Mac")))
            .put("call", JSONObject().put("method", "POST").put("path", "/v1/box/deleted/9/restore").put("body", "").put("writer", "phone").put("signature", "s"))
        core = { cmd ->
            if (cmd.getString("op") == "box.deleted" && !cmd.has("no")) ok().put("found", found).put("asked", JSONObject().put("deviceId", "mac").put("name", "Study Mac")) else ok()
        }
        service = { HttpReply(200, """{"boxes":[]}""") }
        // Somebody who deletes the copy can ask to be followed at the same time: neither question hides the other, also when only
        // the core still knows of the first.
        heard(on().put("news", JSONArray(listOf(JSONObject().put("what", "box_lost").put("why", "not_listed")))))
        eventually { accounts.state.value.deleted != null && accounts.state.value.again.isNotEmpty() }
        assertEquals(AccountPage.Manage, page())
        assertTrue("notice copyDeleted" in log)
        assertFalse(log.any { it.startsWith("PUT") || it.startsWith("POST") })
        core = { ok() }
        accounts.openDeleted()
        accounts.leaveDeleted()
        eventually { commands.any { it.optString("no") == "9" } }
        assertNull(accounts.state.value.deleted)
        assertFalse(log.any { it.startsWith("PUT") || it.startsWith("POST") })
    }

    @Test fun aRemovalLeftOpenForLongerThanAMinuteAsksForTheLockAgain() {
        heard(on())
        core = { cmd ->
            if (cmd.getString("op") == "remove" && !cmd.has("keep")) JSONObject().put("ok", false).put("error", "brought").put("devices", JSONArray(listOf(member("tab", "Tablet")))) else ok()
        }
        accounts.remove(RemoveTarget.Device("mac"))
        unlock()
        eventually { page() is AccountPage.Brought && !accounts.state.value.busy }
        later = 61_000
        accounts.removeWithBrought()
        eventually { accounts.lockRequest.value != null }
        assertFalse(commands.any { it.has("keep") })
        accounts.lockAnswered(LockAnswer.REFUSED)
        eventually { !accounts.state.value.busy }
        assertFalse(commands.any { it.has("keep") })
    }

    @Test fun aSecondDeviceUnderOneIdIsShownAndRemovedByItsMembership() {
        val twin = member("mac", "Study Mac").put("key", "key-other").put("entry", "e9").put("addedBy", "tab").put("addedByName", "Tablet")
        val told = on().put("news", JSONArray(listOf(JSONObject().put("what", "same_id").put("deviceId", "mac").put("name", "Study Mac").put("entry", "e9").put("byName", "Tablet"))))
        told.getJSONObject("trust").put("doubles", JSONArray(listOf(twin)))
        heard(told)
        eventually { "notice sameId Study Mac Tablet" in log }
        assertEquals(listOf("e9"), accounts.state.value.doubles.map { it.entry })
        // The one that is trusted is still the first.
        assertEquals("key-mac", accounts.state.value.members.single { it.deviceId == "mac" }.key)
        accounts.remove(RemoveTarget.Double("e9"))
        unlock()
        eventually { commands.any { it.getString("op") == "remove" } }
        val sent = commands.last { it.getString("op") == "remove" }
        assertEquals("e9", sent.getString("entry"))
        assertFalse(sent.has("deviceId"))
    }

    @Test fun whatADeviceThatLeftHadAddedStaysUnlessThePersonRemovesIt() {
        val left = JSONObject().put("what", "removed").put("deviceId", "old").put("name", "Old phone").put("left", true)
            .put("brought", JSONArray(listOf(JSONObject().put("deviceId", "mac").put("name", "Study Mac"), JSONObject().put("deviceId", "gone").put("name", "Gone"))))
        heard(on().put("news", JSONArray(listOf(left))))
        eventually { "notice left Old phone [Study Mac]" in log }
        assertEquals(listOf("mac"), accounts.state.value.departures.single().brought.map { it.deviceId })
        accounts.keepBrought("mac")
        assertTrue(accounts.state.value.departures.isEmpty())
        assertFalse("remove" in log)
    }

    private fun earlier() = ok().put("earlier", true)
        .put("call", JSONObject().put("method", "DELETE").put("path", "/v1/account").put("body", """{"revision":"4"}""").put("writer", "before").put("signature", "s"))

    private fun startedAgain(recovery: String = "set") = on(recovery, write = true).apply { getJSONObject("status").put("startedAgain", true) }

    private fun serviceWithAnEarlierCopy() {
        service = { call ->
            when {
                call == "GET /v1/box" -> HttpReply(200, """{"box":"b","revision":"4"}""")
                call.startsWith("DELETE") -> HttpReply(204, "")
                else -> HttpReply(200, """{"revision":"5"}""")
            }
        }
    }

    @Test fun startingAgainDeletesTheEarlierCopyOnlyOnceTheNewKeyIsWrittenDown() {
        heard(on())
        core = { cmd ->
            when (cmd.getString("op")) {
                "recovery.new" -> startedAgain("unsaved").put("recoveryKey", "AAAA-BBBB").put("asked", JSONArray(listOf("mac")))
                "recovery.saved" -> startedAgain()
                "box.read" -> earlier()
                "box.write" -> ok().put("write", JSONObject().put("body", "{}"))
                else -> ok()
            }
        }
        serviceWithAnEarlierCopy()
        accounts.startListAgain()
        unlock()
        eventually { page() is AccountPage.NewKey && !accounts.state.value.busy }
        assertFalse(log.any { it.startsWith("DELETE") })
        accounts.recoverySaved()
        eventually { log.any { it.startsWith("PUT") } }
        val order = listOf("recovery.saved", "DELETE /v1/account", "box.gone", "PUT /v1/box").map(log::indexOf)
        assertEquals(order.sorted(), order)
        assertTrue(order.first() >= 0)
    }

    @Test fun anEarlierCopyFoundLaterIsReplacedOnlyWhenThePersonSaysSo() {
        heard(startedAgain())
        core = { cmd ->
            when (cmd.getString("op")) {
                "box.read" -> earlier()
                "box.write" -> ok().put("write", JSONObject().put("body", "{}"))
                else -> ok()
            }
        }
        serviceWithAnEarlierCopy()
        accounts.checkCopy()
        eventually { accounts.state.value.boxProblem == BoxProblem.REPLACE && !accounts.state.value.busy }
        assertFalse(log.any { it.startsWith("DELETE") || it.startsWith("PUT") })
        accounts.replaceCopy()
        eventually { log.any { it.startsWith("PUT") } }
        assertTrue(log.indexOf("DELETE /v1/account") in 0 until log.indexOf("PUT /v1/box"))
    }

    @Test fun startingCleanTicksNobodyAndTakesMembershipsNotDevices() {
        fun entry(id: String, entry: String, at: Long) = member(id, "Tablet").put("entry", entry).put("addedAt", at)
        // The same device ID twice: the second one was signed by somebody else.
        val list = JSONArray(listOf(member("phone", "Phone").put("entry", "e0"), entry("tab", "e1", 1), entry("tab", "e2", 9)))
        core = { cmd -> if (cmd.getString("op") == "restore") ok().put("devices", list).put("removed", JSONArray(listOf(entry("pc", "e3", 2)))) else ok() }
        service = { HttpReply(200, """{"box":"b","revision":"4"}""") }
        accounts.enterKey("AAAA")
        eventually { page() is AccountPage.Restore }
        accounts.openStartClean()
        val clean = page() as AccountPage.StartClean
        assertEquals(listOf("e1", "e2", "e3"), (clean.devices + clean.removed).map { it.entry })
        assertTrue(clean.keep.isEmpty())
        accounts.keepEntry("e1", true)
        accounts.keepEntry("e3", true)
        // Only one of two that claim the same device can come along, and what is not a row never does.
        accounts.keepEntry("e2", true)
        accounts.keepEntry("", true)
        assertEquals(setOf("e2", "e3"), (page() as AccountPage.StartClean).keep)
        accounts.acceptRestore()
        unlock()
        eventually { commands.any { it.optBoolean("accept") } }
        assertEquals(setOf("e2", "e3"), commands.last { it.optBoolean("accept") }.getJSONArray("keep").let { keep -> List(keep.length(), keep::getString).toSet() })
    }

    @Test fun signingOutOthersAsksForTheSignInWhenTheServiceDoes() {
        heard(on())
        service = { HttpReply(403, """{"code":"SIGN_IN_AGAIN"}""") }
        accounts.signOutOthers()
        eventually { page() is AccountPage.SignInAgain }
        // Leaving it sends nothing more.
        assertTrue(accounts.back())
        assertEquals(AccountPage.Manage, page())
        assertEquals(1, log.count { it.contains("sign-out") })
    }
}
