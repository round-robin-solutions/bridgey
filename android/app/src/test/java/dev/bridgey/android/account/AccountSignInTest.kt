package dev.bridgey.android.account

import java.net.URLEncoder
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

internal class MemoryAccountStore : AccountStore {
    val files = LinkedHashMap<String, String>()
    var broken = false

    override fun read(name: String): String? = files[name]
    override fun write(name: String, text: String) {
        if (broken) throw java.io.IOException("full")
        files[name] = text
    }
    override fun delete(name: String) { files.remove(name) }
}

/** The browser's return address is open to every app on the phone, and the refresh token works once. */
class AccountSignInTest {
    private val store = MemoryAccountStore()
    private var now = 1_800_000_000_000L
    private val calls = mutableListOf<Pair<String, String>>()
    private var answer: (String) -> HttpReply = { tokens("r1") }
    private val signIn = AccountSignIn("https://auth.test", "https://box.test", store, { _, url, _, body ->
        calls += url to body?.toString(Charsets.UTF_8).orEmpty()
        answer(body?.toString(Charsets.UTF_8).orEmpty())
    }, { now })

    private fun tokens(refresh: String, person: String = "asha"): HttpReply {
        val claims = java.util.Base64.getUrlEncoder().withoutPadding().encodeToString(JSONObject().put("sub", person).toString().toByteArray())
        return HttpReply(200, JSONObject().put("access_token", "a-$refresh").put("refresh_token", refresh).put("expires_in", 300).put("id_token", "h.$claims.s").toString())
    }

    private fun state(page: String) = page.substringAfter("&state=")
    private fun back(state: String, issuer: String = "https://auth.test/api/auth") = "$ACCOUNT_REDIRECT?code=c&state=$state&iss=" + URLEncoder.encode(issuer, "UTF-8")

    private fun refused(uri: String) {
        try {
            signIn.returned(uri)
            fail("accepted $uri")
        } catch (error: AccountException) {
            assertEquals(AccountProblem.GOOGLE_STOPPED, error.problem)
        }
        assertNull(signIn.signedIn())
        assertTrue("a refused return reached the service", calls.isEmpty())
    }

    @Test fun onlyTheAnswerToThisPhonesOwnSignInCounts() {
        refused(back("anything"))
        val state = state(signIn.googlePage())
        refused(back("other"))
        refused("in.roundrobin.bridgey:/other?code=c&state=$state")
        refused(back(state, issuer = "https://evil.test/api/auth"))
        // It is used up, even with everything right.
        refused(back(state))
    }

    @Test fun anAnswerAfterAQuarterOfAnHourIsTooLate() {
        val state = state(signIn.googlePage())
        now += 16 * 60_000
        refused(back(state))
    }

    @Test fun aReturnSignsInOnce() {
        val state = state(signIn.googlePage())
        signIn.returned(back(state))
        assertEquals(true, signIn.signedIn()?.google)
        assertTrue(calls.single().second.contains("code_verifier="))
        calls.clear()
        store.files.remove(KeystoreAccountStore.SESSION)
        refused(back(state))
    }

    @Test fun aNewRefreshTokenIsOnDiskBeforeItsAccessTokenIsUsed() {
        signIn.returned(back(state(signIn.googlePage())))
        now += 301_000
        answer = { tokens("r2") }
        assertEquals("a-r2", signIn.accessToken())
        assertEquals("r2", JSONObject(store.files.getValue(KeystoreAccountStore.SESSION)).getString("refresh"))
        now += 301_000
        answer = { tokens("r3") }
        store.broken = true
        try {
            signIn.accessToken()
            fail("used a token whose successor was not saved")
        } catch (error: AccountException) {
            assertEquals(AccountProblem.STATE, error.problem)
        }
    }

    @Test fun aRevokedSignInEndsHere() {
        signIn.returned(back(state(signIn.googlePage())))
        now += 301_000
        answer = { HttpReply(400, """{"error":"invalid_grant"}""") }
        try {
            signIn.accessToken()
            fail("still signed in")
        } catch (error: AccountException) {
            assertEquals(AccountProblem.SIGNED_OUT, error.problem)
        }
        assertNull(signIn.signedIn())
    }

    @Test fun callsAtTheSameTimeShareOneRefresh() {
        signIn.returned(back(state(signIn.googlePage())))
        now += 301_000
        calls.clear()
        answer = {
            Thread.sleep(50)
            tokens("r2")
        }
        val got = java.util.Collections.synchronizedList(mutableListOf<String>())
        List(4) { Thread { got += signIn.accessToken() }.apply { start() } }.forEach { it.join() }
        assertEquals(List(4) { "a-r2" }, got)
        assertEquals(1, calls.size)
        // Two calls refused with the same token: the second one takes what the first one got.
        answer = { tokens("r3") }
        assertEquals("a-r3", signIn.accessToken(refused = "a-r2"))
        assertEquals("a-r3", signIn.accessToken(refused = "a-r2"))
        assertEquals(2, calls.size)
    }

    @Test fun signingInAgainEndsTheOldSignInOnceTheNewOneIsSaved() {
        signIn.returned(back(state(signIn.googlePage())))
        calls.clear()
        answer = { body ->
            if ("token=r1" in body) {
                assertEquals("r2", JSONObject(store.files.getValue(KeystoreAccountStore.SESSION)).getString("refresh"))
                HttpReply(200, "")
            } else tokens("r2")
        }
        signIn.returned(back(state(signIn.googlePage())))
        assertTrue(calls.last().first.endsWith("/oauth2/revoke") && "token=r1" in calls.last().second)
    }

    @Test fun signingInAgainAsSomebodyElseChangesNothing() {
        signIn.returned(back(state(signIn.googlePage())))
        calls.clear()
        answer = { tokens("r2", person = "ravi") }
        try {
            signIn.returned(back(state(signIn.googlePage())))
            fail("took another account")
        } catch (error: AccountException) {
            assertEquals(AccountProblem.OTHER_ACCOUNT, error.problem)
        }
        assertEquals("r1", JSONObject(store.files.getValue(KeystoreAccountStore.SESSION)).getString("refresh"))
        assertTrue("token=r2" in calls.last().second)
    }

    @Test fun onlyHttpsAddressesCount() {
        assertNull(accountAddress(""))
        assertNull(accountAddress("http://auth.test"))
        assertEquals("https://auth.test", accountAddress("https://auth.test/"))
    }
}
