package dev.bridgey.android.sharing

import dev.bridgey.android.TrustedDevice
import dev.bridgey.android.agents.AGENT_PLATFORM
import dev.bridgey.android.remote.RemoteShortcutTarget
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class AppShortcutsTest {
    private val work = TrustedDevice("w", "Work Mac")
    private val personal = TrustedDevice("p", "Personal Mac")
    private val server = TrustedDevice("s", "Server", AGENT_PLATFORM)

    @Test fun computersByNameLastSharedFirstAndNeverAServer() {
        val ids = appShortcuts(listOf(work, server, personal), listOf(RemoteShortcutTarget("w", "Work Mac")), lastShared = "w").map { it.id }
        assertEquals(listOf("copied", "files", "remote:w", "share:w", "share:p"), ids)
        assertEquals(listOf("copied", "files", "share:p", "share:w"), appShortcuts(listOf(work, personal), emptyList(), null).map { it.id })
        assertEquals(3, appShortcuts(listOf(work, personal), emptyList(), null, max = 3).size)
        assertTrue(appShortcuts(listOf(server), emptyList(), null).isEmpty())
    }
}
