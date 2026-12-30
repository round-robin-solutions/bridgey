package dev.bridgey.android.codes

import dev.bridgey.android.agents.CodeSource
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** The phone's own reader over a fake library: rules before the model, the guard, and the memory limit. */
class PhoneCodeReaderTest {
    private val calls = mutableListOf<JSONObject>()
    private var rules = """{"ok":true,"outcome":"unsure","code":null}"""
    private var model = """{"ok":true,"outcome":"none","code":null}"""
    private var path: String? = "/model.gguf"
    private var memory = CodeMemory(totalBytes = 7_800_000_000, availableBytes = 3_000_000_000, thresholdBytes = 300_000_000, low = false)
    private val marks = mutableListOf<String>()

    private val reader = PhoneCodeReader(
        { request ->
            val call = JSONObject(request).also(calls::add)
            when (call.getString("op")) {
                "rules" -> rules
                "read" -> model
                else -> """{"ok":true}"""
            }
        },
        { path }, { memory },
        object : ModelReadMarker {
            override fun begin() { marks += "begin" }
            override fun end() { marks += "end" }
        },
    )

    private fun found(code: String) = """{"ok":true,"outcome":"found","code":"$code"}"""
    private fun read(text: String = "Heads up! 927403 links your TV.") = runBlocking { reader.read(text, "ACME", CodeSource.SMS) }
    private fun ops() = calls.map { it.getString("op") }

    @Test fun aCertainRuleNeverStartsTheModel() {
        rules = found("482913")
        assertEquals(PhoneRead.Found("482913", byModel = false), read("OTP is 482913."))
        assertEquals(listOf("rules"), ops())
    }

    @Test fun theModelReadsWhatTheRulesLeaveAndIsFreedAfterwards() {
        model = found("927403")
        assertEquals(PhoneRead.Found("927403", byModel = true), read())
        assertEquals(listOf("rules", "read"), ops())
        assertTrue(calls.last().getBoolean("unload"))
        assertEquals(listOf("begin", "end"), marks)
    }

    @Test fun aCodeThatIsNotInTheMessageIsRefused() {
        rules = found("111111")
        model = found("222222")
        assertEquals(PhoneRead.NoCode, read())
        // Only in a link: refused too.
        model = found("551204")
        assertEquals(PhoneRead.NoCode, read("Open https://example.com/v/551204 for order 77120"))
    }

    @Test fun aPhoneShortOfMemoryNeverLoadsTheModel() {
        val fine = memory
        for (short in listOf(
            fine.copy(totalBytes = 2_900_000_000), fine.copy(low = true), fine.copy(availableBytes = fine.thresholdBytes + CODE_MODEL_HEADROOM_BYTES - 1),
        )) {
            calls.clear()
            memory = short
            assertEquals(PhoneRead.Unread(PhoneRead.Reason.LOW_MEMORY), read())
            assertTrue("$short", "read" !in ops())
        }
    }

    @Test fun withoutAModelAnUnsureMessageIsUnread() {
        path = null
        assertEquals(PhoneRead.Unread(PhoneRead.Reason.NO_MODEL), read())
        path = "/model.gguf"
        model = """{"ok":true,"outcome":"timeout","code":null}"""
        assertEquals(PhoneRead.Unread(PhoneRead.Reason.FAILED), read())
    }
}
