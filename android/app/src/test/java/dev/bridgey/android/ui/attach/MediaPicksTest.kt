package dev.bridgey.android.ui.attach

import dev.bridgey.android.browse.MediaItem
import org.junit.Assert.assertEquals
import org.junit.Test

class MediaPicksTest {
    private fun media(id: Long) =
        MediaItem(id, "IMG_$id.jpg", 1_000 + id, id, id, "image/jpeg", 100, 100, null, "Camera", "content://media/external/images/media/$id")

    /** B5: a new photo reloads the grid from its first page, and older picks must still be sent. */
    @Test fun picksBeyondTheLoadedPageAreLookedUp() {
        val asked = ArrayList<Long>()
        val found = MediaPicks.resolve(listOf("m:900", "d:content://docs/a", "m:1", "m:404"), listOf(media(1), media(2))) { id ->
            asked += id
            if (id == 900L) media(900) else null
        }
        assertEquals(listOf("m:900", "m:1"), found.keys.toList())
        assertEquals(listOf(900L, 404L), asked)
        val state = AttachState(media = listOf(media(1)), pickedMedia = found.values.toList(), selection = listOf("m:900", "m:1"))
        assertEquals("counted once each", media(900).size + media(1).size, state.selectedBytes)
    }

    @Test fun theLauncherOpensOnAComputerNotAServer() {
        val targets = listOf(AttachTarget("a", "Mac A"), AttachTarget("b", "Mac B"), AttachTarget("s", "Server", server = true))
        val computers = setOf("a", "b")
        assertEquals("b", requestedTarget("b", targets, "a", null, computers))
        assertEquals("a", requestedTarget("forged", targets, null, "a", computers))
        assertEquals(null, requestedTarget(null, targets, null, "s", computers))
        assertEquals("a", requestedTarget(null, targets, null, null, setOf("a")))
    }
}
