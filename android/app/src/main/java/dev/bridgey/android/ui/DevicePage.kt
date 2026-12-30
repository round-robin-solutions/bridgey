package dev.bridgey.android.ui

import android.content.Context
import android.text.format.DateUtils
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.bridgey.android.BridgeyFeature
import dev.bridgey.android.R
import dev.bridgey.android.agents.ServerFilesBlock
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType
import java.time.Instant
import java.time.ZoneId

/** Why an action on a device page cannot run now. */
enum class ActionBlock { OFFLINE, OFF_EVERYWHERE, OFF_HERE, OFF_THERE }

/** The first reason in the order the person can act on it, or null when the action is available. */
internal fun actionBlock(connected: Boolean, onEverywhere: Boolean, onForDevice: Boolean, onThere: Boolean): ActionBlock? = when {
    !connected -> ActionBlock.OFFLINE
    !onEverywhere -> ActionBlock.OFF_EVERYWHERE
    !onForDevice -> ActionBlock.OFF_HERE
    !onThere -> ActionBlock.OFF_THERE
    else -> null
}

/** Nothing stops [feature]: it works now, or it is files and those can wait here for a computer that is away. */
internal fun canStart(feature: BridgeyFeature, available: Set<BridgeyFeature>, filesWait: Boolean): Boolean =
    feature in available || filesWait && feature == BridgeyFeature.FILES

/** What a greyed action answers when it is tapped; null while [feature] can start. */
@Composable
internal fun blockText(state: DeviceState, feature: BridgeyFeature): String? {
    if (canStart(feature, state.available, state.filesWait)) return null
    val name = state.ring.name
    return when (state.blocked[feature] ?: if (state.connected) ActionBlock.OFF_THERE else ActionBlock.OFFLINE) {
        ActionBlock.OFFLINE -> stringResource(R.string.device_action_offline, name)
        ActionBlock.OFF_EVERYWHERE -> stringResource(R.string.permission_off_everywhere)
        ActionBlock.OFF_HERE -> stringResource(R.string.device_action_off_here, name)
        ActionBlock.OFF_THERE -> stringResource(R.string.permission_off_remote, name)
    }
}

/** Why a server's page or its row in a file picker cannot take a file. */
internal fun serverFilesText(context: Context, block: ServerFilesBlock, name: String): String = when (block) {
    ServerFilesBlock.OFFLINE -> context.getString(R.string.destination_offline)
    ServerFilesBlock.OFF_HERE -> context.getString(R.string.agent_files_off)
    ServerFilesBlock.NEEDS_UPDATE -> context.getString(R.string.agent_files_update, name)
}

/**
 * The cards of [cards] that are about one device: its transfers, its ring and its link. Pairing and Update all belong
 * to Home, and a page adds its own Reconnecting and media cards.
 */
internal fun deviceLiveCards(cards: List<LiveCard>, deviceId: String, ringing: Boolean, linkFrom: String?): List<LiveCard> =
    cards.mapNotNull { card ->
        when (card) {
            // Cancel all would reach the other devices' files too.
            is LiveCard.Transfer -> card.takeIf { it.transfer.deviceId == deviceId }?.copy(cancelAll = false)
            is LiveCard.Batch -> card.takeIf { it.deviceId == deviceId }?.copy(cancelAll = false)
            is LiveCard.Ringing -> card.takeIf { ringing }
            is LiveCard.Link -> card.takeIf { linkFrom == deviceId }
            is LiveCard.GuestFile -> card.takeIf { it.ask.deviceId == deviceId }
            is LiveCard.GuestText -> card.takeIf { it.text.deviceId == deviceId }
            is LiveCard.Media, is LiveCard.Reconnecting, is LiveCard.PairingRequest, is LiveCard.PairingReady, is LiveCard.UpdateAll -> null
        }
    }

/**
 * The device picked on Home. It holds while Bridgey stays open (rotation included) and lapses when Bridgey is next
 * opened, so the send bar follows the computer in use again.
 */
@Stable
internal class TargetPick(deviceId: String? = null, private var left: Boolean = false) {
    var deviceId by mutableStateOf(deviceId)

    fun stopped(rotating: Boolean) { left = !rotating }

    fun started() {
        if (left) deviceId = null
        left = false
    }

    companion object {
        val Saver = listSaver<TargetPick, Any?>(save = { listOf(it.deviceId, it.left) }, restore = { TargetPick(it[0] as String?, it[1] as Boolean) })
    }
}

/** A time today, with its date on any other day. */
internal fun momentText(context: Context, at: Long, now: Long): String {
    val date = if (sameDay(at, now, ZoneId.systemDefault())) 0 else DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_ABBREV_MONTH
    return DateUtils.formatDateTime(context, at, DateUtils.FORMAT_SHOW_TIME or date)
}

internal fun sameDay(at: Long, now: Long, zone: ZoneId): Boolean =
    Instant.ofEpochMilli(at).atZone(zone).toLocalDate() == Instant.ofEpochMilli(now).atZone(zone).toLocalDate()

/** Remote control, See screen and Share screen, whichever both devices allow, as one row of buttons. */
@Composable
internal fun DeviceControls(state: DeviceState, actions: DeviceActions, modifier: Modifier = Modifier) {
    class Control(val label: String, val icon: ImageVector, val onClick: () -> Unit)
    val items = listOfNotNull(
        // This Mac granted this phone, and it is on here.
        if (BridgeyFeature.REMOTE_INPUT in state.available) Control(stringResource(R.string.remote_entry_title), BridgeyIcons.Mouse, actions.remoteControl) else null,
        // See Mac screens here, and this Mac lets the phone see its screen.
        if (BridgeyFeature.SCREEN_CONTROL in state.available) Control(stringResource(R.string.display_entry_title), BridgeyIcons.DesktopMac, actions.seeScreen) else null,
        // Share screen with other devices here, Show phone screens on the Mac. A running share has its own card with Stop.
        if (BridgeyFeature.SCREEN in state.available && state.screen?.active != true) {
            Control(stringResource(R.string.screen_entry_title), BridgeyIcons.ScreenShare, actions.shareScreen)
        } else {
            null
        },
    )
    if (items.isEmpty()) return
    val colors = BridgeyTheme.colors
    // With large text one under the other, so every label stays whole.
    val lines = if (largeText()) items.map { listOf(it) } else listOf(items)
    Column(modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        lines.forEachIndexed { line, controls ->
            Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min).heightIn(min = 64.dp), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
                controls.forEachIndexed { index, control ->
                    val top = if (line == 0) 24.dp else 6.dp
                    val bottom = if (line == lines.lastIndex) 24.dp else 6.dp
                    val first = index == 0
                    val last = index == controls.lastIndex
                    Column(
                        Modifier
                            .weight(1f)
                            .fillMaxSize()
                            .clip(
                                RoundedCornerShape(
                                    topStart = if (first) top else 6.dp, topEnd = if (last) top else 6.dp,
                                    bottomStart = if (first) bottom else 6.dp, bottomEnd = if (last) bottom else 6.dp,
                                ),
                            )
                            .background(colors.surface2)
                            .clickable(role = Role.Button, onClick = control.onClick)
                            .padding(horizontal = 6.dp, vertical = 10.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterVertically),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        Icon(control.icon, null, tint = colors.onTintBlue, modifier = Modifier.size(20.dp))
                        Text(control.label, style = BridgeyType.smallStrong, color = colors.onSurface, textAlign = TextAlign.Center, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
        }
    }
}
