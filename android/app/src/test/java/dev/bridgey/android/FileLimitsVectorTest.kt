package dev.bridgey.android

import java.io.File
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * protocol/test-vectors/files-large-v1.json (generator protocol/tools/large_vectors.py): the limits with and without
 * files_large_draft1, when large files are on with a peer, and which sizes a single-file offer may have.
 */
class FileLimitsVectorTest {
    private val vectors = JSONObject(File(File(System.getProperty("bridgey.repoRoot") ?: "../.."), "protocol/test-vectors/files-large-v1.json").readText())

    @Test fun limits() {
        assertEquals(FILES_LARGE_FEATURE_KEY, vectors.getString("feature"))
        assertEquals(FileLimits.STANDARD, vectors.getJSONObject("limits").getLong("standard"))
        assertEquals(FileLimits.LARGE, vectors.getJSONObject("limits").getLong("large"))
        assertEquals(10L, FileLimits.gigabytes(FileLimits.STANDARD))
        assertEquals(256L, FileLimits.gigabytes(FileLimits.LARGE))
    }

    @Test fun negotiation() {
        val cases = vectors.getJSONArray("negotiation")
        for (i in 0 until cases.length()) {
            val case = cases.getJSONObject(i)
            val features = JSONObject().put("clipboard", true).put("files", true).put("notifications", true).put("battery", true).put("find_device", true)
            val peer = case.getJSONObject("peer")
            peer.keys().forEach { features.put(it, peer.get(it)) }
            val plaintext = JSONObject().put("version", 1).put("features", features).toString().toByteArray()
            assertEquals(case.getString("name"), case.getBoolean("expect"), FileLimits.largeOn(case.getBoolean("protocol2"), plaintext))
        }
    }

    @Test fun offerSize() {
        val cases = vectors.getJSONArray("offerSize")
        for (i in 0 until cases.length()) {
            val case = cases.getJSONObject(i)
            assertEquals(case.getString("name"), case.getBoolean("expect"), FileLimits.allows(case.getLong("size"), case.getBoolean("large")))
        }
    }
}
