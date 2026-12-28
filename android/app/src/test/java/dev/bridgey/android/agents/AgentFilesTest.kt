package dev.bridgey.android.agents

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The one thing this phone starts towards a server: a file the person sends it. */
class AgentFilesTest {
    @Test fun onlyTheFramesOfAFileThePersonIsSendingPass() {
        val sending = setOf("mine")
        assertTrue(personsFileToAgent("files.offer", "mine", sending))
        assertTrue(personsFileToAgent("files.chunk", "mine", sending))
        assertTrue(personsFileToAgent("files.complete", null, sending))
        // A clipboard file, a folder's file or anything else that uses the same kinds.
        assertFalse(personsFileToAgent("files.offer", "other", sending))
        assertFalse(personsFileToAgent("files.chunk", null, sending))
        assertFalse(personsFileToAgent("files.offer", "mine", emptySet()))
        assertFalse(personsFileToAgent("files.complete", "mine", emptySet()))
        listOf("clipboard.update", "clipboard.rich", "clipboard.offer", "notifications.post", "quick.request", "folders.offer", "files.resume.ack",
            "screen.start", "sms.changed", "settings.update", "find.start", "ping.request")
            .forEach { assertFalse(it, personsFileToAgent(it, "mine", sending)) }
    }

    @Test fun aServerSaysWhyItCannotTakeAFile() {
        assertEquals(ServerFilesBlock.OFFLINE, serverFilesBlock(connected = false, filesOnHere = true, inbox = true))
        assertEquals(ServerFilesBlock.OFF_HERE, serverFilesBlock(connected = true, filesOnHere = false, inbox = true))
        assertEquals(ServerFilesBlock.NEEDS_UPDATE, serverFilesBlock(connected = true, filesOnHere = true, inbox = false))
        assertNull(serverFilesBlock(connected = true, filesOnHere = true, inbox = true))
    }
}
