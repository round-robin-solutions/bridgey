package dev.bridgey.android.agents

import dev.bridgey.android.connect.TunnelRules
import java.io.File
import java.util.Base64
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Invites `v: 2` on the phone, against protocol/test-vectors/invite-v2.json. The links themselves are read by the Rust code. */
class MeshInviteTest {
    private val vectors = JSONObject(
        generateSequence(File("").absoluteFile) { it.parentFile }.map { File(it, "protocol/test-vectors/invite-v2.json") }.first { it.exists() }.readText(),
    )
    private val command = MeshInvites.command

    @After fun restore() {
        MeshInvites.command = command
    }

    @Test fun signsTheLinkAndBothKindsOfDevice() {
        val t = vectors.getJSONObject("transcript")
        val signed = meshInviteTranscript(
            Base64.getDecoder().decode(t.getString("tunnel")), vectors.getJSONObject("invite").getString("hash"),
            t.getString("initiatorPlatform"), t.getString("responderPlatform"),
        )
        assertEquals(t.getString("expected"), Base64.getEncoder().encodeToString(signed))
    }

    @Test fun takesOnlyKnownKindsAndTheOneTheLinkNamed() {
        val listed = vectors.getJSONArray("platforms").let { list -> List(list.length()) { list.getString(it) } }
        assertEquals(listed.toSet(), INVITE_PLATFORMS)
        listed.forEach { assertEquals(it, acceptedInvitePlatform(it, null)) }
        assertEquals("macos", acceptedInvitePlatform("macos", "macos"))
        assertNull("the link said a Mac", acceptedInvitePlatform("cli", "macos"))
        assertNull(acceptedInvitePlatform("ios", null))
        assertNull(acceptedInvitePlatform(null, null))
    }

    @Test fun anInviteTunnelNeverCarriesAReconnectOrATrustedDevice() {
        assertTrue(TunnelRules.madeInviteOfferAllowed(trusted = false, committed = true, protocolVersion = 2))
        assertFalse(TunnelRules.madeInviteOfferAllowed(trusted = true, committed = true, protocolVersion = 2))
        assertFalse(TunnelRules.madeInviteOfferAllowed(trusted = false, committed = false, protocolVersion = 2))
        assertFalse(TunnelRules.madeInviteOfferAllowed(trusted = false, committed = true, protocolVersion = 1))
    }

    @Test fun aRefusedLinkNeverFallsBackToTheOtherVersion() {
        val link = vectors.getJSONObject("invite").getString("link")
        for ((error, expected) in listOf("invalid" to InviteParse.Invalid, "expired" to InviteParse.Expired, "other_service" to InviteParse.OtherService)) {
            MeshInvites.command = { """{"ok":false,"error":"$error"}""" }
            assertEquals(expected, MeshInvites.read(link, vectors.getString("controlUrl"), vectors.getLong("nowMs")))
        }
        // Even handed to the `v: 1` reader, a `v: 2` link is refused.
        assertEquals(InviteParse.Invalid, parseInvite(link, vectors.getString("controlUrl"), vectors.getLong("nowMs")))
    }
}
