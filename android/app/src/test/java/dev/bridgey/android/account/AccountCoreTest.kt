package dev.bridgey.android.account

import java.util.Base64
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The state holds the box key: it is on disk before an answer is acted on, and an unreadable one is never replaced. */
class AccountCoreTest {
    private val store = MemoryAccountStore()
    private val asked = mutableListOf<JSONObject>()
    private var answers = ArrayDeque<JSONObject>()
    private fun core(store: AccountStore = this.store) = AccountCore(store, { AccountSelf("id", "key", "Phone") }, { it.reversedArray() }, { 5L }) { json ->
        asked += JSONObject(json)
        answers.removeFirst().toString()
    }

    private fun op(name: String) = JSONObject().put("op", name)
    private fun ok() = JSONObject().put("ok", true)

    @Test fun signsWhatIsAskedAndStoresTheStateItEndsWith() {
        val bytes = byteArrayOf(1, 2, 3)
        answers.add(ok().put("sign", JSONArray(listOf(Base64.getEncoder().encodeToString(bytes)))).put("resume", "tape"))
        answers.add(ok().put("state", "s1"))
        assertTrue(core().run(op("start")) is AccountReply.Ok)
        assertEquals("s1", store.files[KeystoreAccountStore.STATE])
        assertEquals("account.signed", asked[1].getString("c"))
        assertEquals("tape", asked[1].getString("resume"))
        assertEquals(Base64.getEncoder().encodeToString(bytes.reversedArray()), asked[1].getJSONArray("signatures").getString(0))
    }

    @Test fun anAnswerWhoseStateCannotBeKeptIsRefused() {
        store.broken = true
        answers.add(ok().put("state", "s1"))
        assertEquals(AccountReply.Refused("state"), core().run(op("start")))
    }

    @Test fun anUnreadableStateIsNeverAskedAboutOrReplaced() {
        val unreadable = object : AccountStore by store {
            override fun read(name: String): String? = throw java.io.IOException("no key")
        }
        assertEquals(AccountReply.Refused("state"), core(unreadable).run(op("start")))
        assertTrue(asked.isEmpty() && store.files.isEmpty())
    }

    @Test fun aPreviewKeepsNothingUntilItIsAccepted() {
        val core = core()
        answers.add(ok().put("state", "restored"))
        val answer = core.preview(op("restore")) as AccountReply.Ok
        assertNull(store.files[KeystoreAccountStore.STATE])
        assertTrue(core.keep(answer))
        assertEquals("restored", store.files[KeystoreAccountStore.STATE])
    }

    @Test fun aLibraryWithoutAccountsReadsAsUnavailable() {
        answers.add(JSONObject().put("ok", false).put("error", "no such node"))
        assertEquals(AccountReply.Refused(AccountCore.UNAVAILABLE), core().run(op("status")))
    }
}
