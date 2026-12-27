package dev.bridgey.android.ui

import android.os.SystemClock
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.core.snap
import dev.bridgey.android.ui.motion.LocalMotion
import dev.bridgey.android.ui.motion.springIn
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.bridgey.android.BridgeyFeature
import dev.bridgey.android.R
import dev.bridgey.android.sharing.ShareFlow
import dev.bridgey.android.sharing.ShareMac
import dev.bridgey.android.sharing.SharePhase
import dev.bridgey.android.sharing.ShareProgress
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType

/** What the sheet needs besides its flow: how far the files are, and the switches it can turn on. */
class ShareExtras(
    val feature: BridgeyFeature = BridgeyFeature.LINKS,
    val progress: ShareProgress? = null,
    /** The files go on without the sheet. */
    val canLeave: Boolean = false,
    val leave: () -> Unit = {},
    val turnOnFeature: () -> Unit = {},
    val turnOnBridgey: () -> Unit = {},
)

/** Stream's existing bottom-sheet hierarchy: destination, state, one row of controls. */
@Composable
fun SendToMacSheet(
    state: ShareFlow, macs: List<ShareMac>, host: String?, files: Boolean,
    choose: (String) -> Unit, send: () -> Unit, change: () -> Unit, cancel: () -> Unit,
    extras: ShareExtras = ShareExtras(),
) {
    val colors = BridgeyTheme.colors
    val selected = macs.firstOrNull { it.id == state.target }
    val choosing = state.phase == SharePhase.CHOOSING
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.BottomCenter) {
        Column(
            Modifier.capWidth().fillMaxWidth().padding(12.dp).navigationBarsPadding()
                .springIn(fromScale = 0.98f, rise = 12.dp).clip(RoundedCornerShape(28.dp)).background(colors.surface1)
                .padding(20.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                IconTile(if (files) BridgeyIcons.Folder else BridgeyIcons.OpenInNew, Tint.BLUE)
                Column(Modifier.weight(1f)) {
                    Text(if (choosing || selected == null) stringResource(R.string.share_to_mac) else selected.name,
                        style = BridgeyType.cardTitle, color = colors.onSurface,
                        modifier = Modifier.semantics { heading() }, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    host?.let { Text(it, style = BridgeyType.itemBody, color = colors.onSurfaceVariant,
                        maxLines = 1, overflow = TextOverflow.Ellipsis) }
                }
            }
            if (choosing) {
                Column(Modifier.heightIn(max = 320.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    macs.forEach { mac ->
                        val chosen = mac.id == state.target
                        Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(colors.surface2)
                            .selectable(chosen, enabled = mac.pickable, role = Role.RadioButton) { choose(mac.id) }
                            .padding(14.dp).alpha(if (mac.pickable) 1f else 0.55f),
                            horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                            Box(Modifier.size(20.dp).clip(CircleShape).background(if (chosen) colors.primary else colors.outline), contentAlignment = Alignment.Center) {
                                Box(Modifier.size(if (chosen) 8.dp else 16.dp).clip(CircleShape).background(if (chosen) colors.onPrimary else colors.surface2))
                            }
                            Column(Modifier.weight(1f)) {
                                Text(mac.name, style = BridgeyType.itemTitle, color = colors.onSurface, maxLines = 2, overflow = TextOverflow.Ellipsis)
                                val label = when {
                                    mac.offHere -> stringResource(R.string.ux_share_off_here)
                                    mac.canWait -> stringResource(R.string.ux_share_offline_waits)
                                    mac.sessionId == null -> stringResource(R.string.share_offline)
                                    !mac.allowed -> stringResource(R.string.ux_share_off_there, mac.name)
                                    mac.server -> stringResource(R.string.ux_share_server)
                                    mac.presence?.activeAge(SystemClock.elapsedRealtime()) != null -> stringResource(R.string.destination_active)
                                    else -> null
                                }
                                label?.let { Text(it, style = BridgeyType.itemBody, color = colors.onSurfaceVariant) }
                            }
                        }
                    }
                }
                if (macs.none { it.pickable }) Text(stringResource(R.string.share_no_mac), style = BridgeyType.bodyText, color = colors.onSurfaceVariant)
            } else {
                val progress = extras.progress
                val text = when (state.phase) {
                    SharePhase.OFF -> stringResource(R.string.ux_share_bridgey_off)
                    SharePhase.GRACE -> stringResource(R.string.share_sending_soon)
                    SharePhase.SENDING -> when {
                        progress == null -> stringResource(R.string.share_sending)
                        progress.total > 1 -> stringResource(R.string.ux_share_progress, progress.sent, progress.total)
                        else -> progress.detail?.takeIf { it.isNotBlank() } ?: stringResource(R.string.share_sending)
                    }
                    else -> state.message.orEmpty()
                }
                // Progress changes several times a second: TalkBack reads it when asked, and every other state at once.
                Text(text, style = BridgeyType.bodyText, color = colors.onSurfaceVariant,
                    modifier = if (state.phase == SharePhase.SENDING && progress != null) Modifier
                        else Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                if (state.phase == SharePhase.GRACE) {
                    // A determinate grace indicator; no hidden dispatch or looping decorative animation.
                    var started by remember(state.phase) { mutableStateOf(false) }
                    LaunchedEffect(state.phase) { started = true }
                    val grace by animateFloatAsState(if (started) 1f else 0f, if (LocalMotion.current.moves) tween(1500) else snap(), label = "shareGrace")
                    LinearProgressIndicator(progress = { grace },
                        modifier = Modifier.fillMaxWidth(), color = colors.primary, trackColor = colors.surface2)
                } else if (state.phase == SharePhase.SENDING) {
                    val fraction = progress?.fraction
                    if (fraction != null) LinearProgressIndicator(progress = { fraction },
                        modifier = Modifier.fillMaxWidth(), color = colors.primary, trackColor = colors.surface2)
                    else LinearProgressIndicator(modifier = Modifier.fillMaxWidth(), color = colors.primary, trackColor = colors.surface2)
                    // Android let this app read the files only while the sheet shows, and there was no room for a copy.
                    if (progress != null && !extras.canLeave) Text(stringResource(R.string.ux_share_keep_open),
                        style = BridgeyType.itemBody, color = colors.onSurfaceVariant)
                }
            }
            ButtonRow {
                when (state.phase) {
                    SharePhase.OFF -> {
                        OutlinePillButton(stringResource(R.string.action_close), null, cancel)
                        GradientButton(stringResource(R.string.ux_share_turn_on_bridgey), null, extras.turnOnBridgey,
                            height = 48.dp, textStyle = BridgeyType.label)
                    }
                    SharePhase.CHOOSING -> {
                        OutlinePillButton(stringResource(R.string.action_cancel), null, cancel)
                        ShareButton(selected, stringResource(R.string.share_send), extras, send)
                    }
                    SharePhase.GRACE -> {
                        OutlinePillButton(stringResource(R.string.action_cancel), null, cancel)
                        OutlinePillButton(stringResource(R.string.share_change), null, change)
                    }
                    SharePhase.FAILED -> if (state.target == null) {
                        OutlinePillButton(stringResource(R.string.action_close), null, cancel)
                    } else {
                        OutlinePillButton(stringResource(R.string.share_another), null, change)
                        ShareButton(selected, stringResource(R.string.share_retry), extras, send)
                    }
                    SharePhase.SENDING -> if (files) {
                        OutlinePillButton(stringResource(R.string.action_cancel), null, cancel)
                        if (extras.canLeave) GradientButton(stringResource(R.string.ux_share_continue), null, extras.leave,
                            height = 48.dp, textStyle = BridgeyType.label)
                    }
                    else -> OutlinePillButton(stringResource(R.string.action_close), null, cancel)
                }
            }
        }
    }
}

/** The one main button: turn the feature on, send when the computer is back, or send now. */
@Composable
private fun ShareButton(selected: ShareMac?, label: String, extras: ShareExtras, send: () -> Unit) {
    val turnOn = selected?.offHere == true
    GradientButton(
        when {
            turnOn -> stringResource(when (extras.feature) {
                BridgeyFeature.FILES -> R.string.ux_share_turn_on_files
                BridgeyFeature.LINKS -> R.string.ux_share_turn_on_links
                else -> R.string.ux_share_turn_on_clipboard
            })
            selected != null && !selected.eligible && selected.canWait -> stringResource(R.string.ux_share_send_later)
            else -> label
        },
        null, if (turnOn) extras.turnOnFeature else send, enabled = selected?.pickable == true,
        height = 48.dp, textStyle = BridgeyType.label,
    )
}
