package dev.bridgey.android.ui

import android.content.Context
import android.content.Intent
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import dev.bridgey.android.R
import dev.bridgey.android.agents.MadeInvite
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType
import kotlin.math.ceil
import kotlinx.coroutines.delay

/** What a kind of device signed in an invite is called on the code screen and on its page. */
@Composable
fun invitedKindText(platform: String): String = stringResource(
    when (platform) {
        "macos" -> R.string.mesh_kind_macos
        "windows" -> R.string.mesh_kind_windows
        "linux" -> R.string.mesh_kind_linux
        "cli" -> R.string.mesh_kind_cli
        else -> R.string.mesh_kind_android
    },
)

/** The link in the system's share sheet. It is a secret for ten minutes, so it never goes to a log or a preview. */
fun shareInvite(context: Context, link: String) {
    val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, link)
    context.startActivity(Intent.createChooser(send, null))
}

/** An invite made here, while it waits: its QR code, the link to send, the time left and Cancel. */
@Composable
fun MadeInviteDialog(made: MadeInvite, onShare: () -> Unit, onCancel: () -> Unit) {
    val colors = BridgeyTheme.colors
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(made) {
        while (true) {
            now = System.currentTimeMillis()
            delay(1_000)
        }
    }
    val seconds = ((made.invite.expiresAtMillis - now) / 1_000).coerceAtLeast(0).toInt()
    AlertDialog(
        // Back or a tap outside must not end an invite by accident; Cancel does.
        onDismissRequest = {},
        containerColor = colors.surface2,
        title = {
            Text(stringResource(R.string.mesh_invite_made_title), style = BridgeyType.cardTitle, modifier = Modifier.semantics { heading() })
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                InviteQr(made.qr, Modifier.widthIn(max = 240.dp))
                Text(
                    stringResource(R.string.mesh_invite_made_time, pairingCountdown(seconds)),
                    style = BridgeyType.itemBody, color = colors.onSurfaceVariant,
                )
            }
        },
        confirmButton = {
            TextButton(onClick = onShare, modifier = Modifier.testTag("mesh-invite-share")) {
                Text(stringResource(R.string.mesh_invite_share), style = BridgeyType.label, color = colors.primary)
            }
        },
        dismissButton = {
            TextButton(onClick = onCancel, modifier = Modifier.testTag("mesh-invite-cancel")) {
                Text(stringResource(R.string.action_cancel), style = BridgeyType.label, color = colors.onSurfaceVariant)
            }
        },
    )
}

/** Dark on white in every theme, with the four quiet modules a scanner needs. */
@Composable
private fun InviteQr(rows: List<String>, modifier: Modifier = Modifier) {
    val label = stringResource(R.string.mesh_invite_qr)
    Canvas(
        modifier.fillMaxWidth().aspectRatio(1f).clip(RoundedCornerShape(16.dp)).background(Color.White)
            .semantics { contentDescription = label }.testTag("mesh-invite-qr"),
    ) {
        if (rows.isEmpty()) return@Canvas
        val module = size.width / (rows.size + 8)
        rows.forEachIndexed { y, row ->
            row.forEachIndexed { x, bit ->
                if (bit == '1') drawRect(Color.Black, Offset((x + 4) * module, (y + 4) * module), Size(ceil(module), ceil(module)))
            }
        }
    }
}
