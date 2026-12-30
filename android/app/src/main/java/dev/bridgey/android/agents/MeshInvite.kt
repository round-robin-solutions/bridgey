package dev.bridgey.android.agents

import dev.bridgey.android.connect.ConnectCore
import dev.bridgey.android.sanitizedPeerName
import java.util.Base64
import org.json.JSONObject

/*
 * Invites `v: 2` (docs/protocol.md "Invites for every device"): any two of a person's own devices pair away from each
 * other, by a link or its QR code. The shared Rust code makes and reads the links (rust/proto/src/invite.rs); a server's
 * `v: 1` invite keeps its own reader (AgentInvite.kt), and neither falls back to the other.
 */

/** This phone's kind, as it signs it. */
const val OWN_PLATFORM = "android"

/** The kinds a signed confirm may name. The Rust reader holds links to the same list. */
val INVITE_PLATFORMS = setOf("android", "macos", "windows", "linux", "cli")

/** What only a `v: 2` invite has: the core's label for it, and the hash of its link, which both ends sign. */
class SecondInvite(val label: String, val hash: String)

/** An invite made here: the link to send, and its QR code row by row (`1` is dark). Never logged. */
class MadeInvite(val invite: AgentInvite, val link: String, val qr: List<String>)

object MeshInvites {
    /** One JSON command to the shared code; null when this build has no core. Tests put the vectors here. */
    @Volatile internal var command: (String) -> String? = { json ->
        if (ConnectCore.loaded) runCatching { ConnectCore.nativeCommand(0, json) }.getOrNull() else null
    }

    private fun run(json: JSONObject): JSONObject? = command(json.toString())?.let { runCatching { JSONObject(it) }.getOrNull() }

    fun make(controlUrl: String, name: String): MadeInvite? {
        val reply = run(JSONObject().put("c", "invite.make").put("controlUrl", controlUrl).put("name", name).put("platform", OWN_PLATFORM)) ?: return null
        val invite = invite(reply, controlUrl) ?: return null
        val rows = reply.optJSONArray("qr") ?: return null
        return MadeInvite(invite, reply.optString("link"), List(rows.length()) { rows.optString(it) })
    }

    /** A link of either version, for a phone whose control service is [ownControlUrl]. */
    fun read(text: String, ownControlUrl: String, nowMillis: Long): InviteParse {
        val reply = run(JSONObject().put("c", "invite.read").put("controlUrl", ownControlUrl).put("text", text).put("now", nowMillis))
            ?: return parseInvite(text, ownControlUrl, nowMillis)
        invite(reply, ownControlUrl)?.let { return InviteParse.Ok(it) }
        return when (reply.optString("error")) {
            "version_1" -> parseInvite(text, ownControlUrl, nowMillis)
            "expired" -> InviteParse.Expired
            "other_service" -> InviteParse.OtherService
            else -> InviteParse.Invalid
        }
    }

    private fun invite(reply: JSONObject, controlUrl: String): AgentInvite? {
        if (!reply.optBoolean("ok") || reply.optInt("version") != 2) return null
        val secret = runCatching { Base64.getDecoder().decode(reply.optString("secret")) }.getOrNull()?.takeIf { it.size == 32 } ?: return null
        return AgentInvite(
            secret, controlUrl, sanitizedPeerName(reply.optString("name"), "Bridgey device"), reply.optString("platform"), reply.optLong("expiresAt"),
            second = SecondInvite(reply.optString("label"), reply.optString("hash")),
        )
    }
}

/** What both ends of a `v: 2` invite sign: the tunnel's transcript, the link's hash, then both kinds of device. */
fun meshInviteTranscript(tunnelTranscript: ByteArray, inviteHash: String, initiatorPlatform: String, responderPlatform: String): ByteArray =
    tunnelTranscript + "\u0000$inviteHash\u0000$initiatorPlatform\u0000$responderPlatform".toByteArray(Charsets.UTF_8)

/**
 * The kind of device the other end of a `v: 2` invite says it is, or null to end the pairing: it must be on the fixed
 * list, and the one the link named ([expected]) when this phone joined.
 */
fun acceptedInvitePlatform(platform: String?, expected: String?): String? =
    platform?.takeIf { it in INVITE_PLATFORMS && (expected == null || it == expected) }
