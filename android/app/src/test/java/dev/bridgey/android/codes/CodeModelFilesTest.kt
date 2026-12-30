package dev.bridgey.android.codes

import java.io.File
import java.io.IOException
import java.security.MessageDigest
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** The model's download: only a file with the pinned SHA-256 is ever used, and a broken one carries on. */
class CodeModelFilesTest {
    @get:Rule val temp = TemporaryFolder()

    private val content = ByteArray(200_000) { (it % 251).toByte() }
    private val spec = CodeModelSpec(
        1, "https://example.com/model.gguf", content.size.toLong(),
        MessageDigest.getInstance("SHA-256").digest(content).joinToString("") { "%02x".format(it.toInt() and 0xff) }, "terms",
    )
    private val asked = mutableListOf<Long>()

    private fun files(space: Long = Long.MAX_VALUE, answer: (Long) -> ModelResponse) =
        CodeModelFiles(File(temp.root, "code-model"), spec, { _, from -> asked += from; answer(from) }, { space })

    private fun CodeModelFiles.run(stopped: () -> Boolean = { false }) = download(stopped, {}, {})
    private fun from(offset: Long, bytes: ByteArray = content) = if (offset == 0L) {
        ModelResponse(200, null, bytes.inputStream())
    } else {
        ModelResponse(206, "bytes $offset-${bytes.size - 1}/${bytes.size}", bytes.copyOfRange(offset.toInt(), bytes.size).inputStream())
    }

    @Test fun aDamagedFileIsFetchedOnceMoreAndNeverUsed() {
        val damaged = content.copyOf().also { it[100_000] = 0x7f }
        val files = files { from(it, damaged) }
        assertEquals(ModelTransfer.DAMAGED, files.run())
        assertNull(files.installed())
        assertEquals(listOf(0L, 0L), asked)
        assertEquals(0L, files.received())
    }

    @Test fun aBrokenDownloadCarriesOn() {
        var first = true
        val files = files { offset ->
            if (first) { first = false; ModelResponse(200, null, content.copyOf(70_000).inputStream()) } else from(offset)
        }
        assertEquals(ModelTransfer.OFFLINE, files.run())
        assertNull(files.installed())
        assertEquals(ModelTransfer.DONE, files.run())
        assertEquals(listOf(0L, 70_000L), asked)
        assertArrayEquals(content, files.installed()!!.readBytes())
    }

    @Test fun noSpaceAndNoConnectionAreSaid() {
        assertEquals(ModelTransfer.NO_SPACE, files(space = 1_000) { from(it) }.run())
        assertEquals(ModelTransfer.OFFLINE, files { throw IOException("offline") }.run())
        assertEquals(ModelTransfer.CANCELLED, files { from(it) }.run(stopped = { true }))
    }
}
