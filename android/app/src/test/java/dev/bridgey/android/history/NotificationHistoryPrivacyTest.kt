package dev.bridgey.android.history

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Notification history never leaves the phone. Only the files below may touch it: the listener that feeds it, the page,
 * its settings and Reset. A new name here is a decision, so sessions, settings sync, diagnostics, agents and the browse
 * server cannot start to read it unnoticed.
 */
class NotificationHistoryPrivacyTest {
    private val sources = File(System.getProperty("bridgey.repoRoot"), "android/app/src/main/java/dev/bridgey/android")

    private fun kotlin(folder: File) = folder.walkTopDown().filter { it.extension == "kt" }

    @Test
    fun onlyThePageItsSettingsAndTheListenerUseIt() {
        val uses = Regex("""android\.history\b|\bnotificationHistory\b|\bHistoryStore\b|notification-history|bridgey\.notification_history""")
        val found = kotlin(sources).filter { it.parentFile.name != "history" && uses.containsMatchIn(it.readText()) }
            .map { it.relativeTo(sources).invariantSeparatorsPath }.toSortedSet()
        assertEquals(
            sortedSetOf(
                "BridgeyApplication.kt", "BridgeyNotificationListenerService.kt", "MainActivity.kt", "SetupHost.kt", "setup/LocalDataReset.kt",
                "ui/NotificationHistoryHost.kt", "ui/NotificationHistoryModel.kt", "ui/NotificationHistoryScreen.kt",
                "ui/SettingsGroupPages.kt", "ui/SettingsScreen.kt",
            ),
            found,
        )
    }

    @Test
    fun itLogsNothingAndKnowsNoDevice() {
        val outside = Regex("""BridgeyLogging|android\.util\.Log|println|PairingCoordinator|\bpairing\b|java\.net|ActivityLog|Diagnostics""")
        val files = kotlin(File(sources, "history")).toList()
        assertTrue(files.size >= 5)
        files.forEach { assertEquals(it.name, null, outside.find(it.readText())?.value) }
    }
}
