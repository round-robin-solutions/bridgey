package dev.bridgey.android.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import dev.bridgey.android.R
import dev.bridgey.android.guest.GuestTime
import dev.bridgey.android.guest.GuestView
import dev.bridgey.android.ui.motion.LocalMotion
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType

/** What a guest's label says: the whole minutes left, or that it is ending. */
data class GuestLeft(val minutes: Int, val ending: Boolean)

fun guestLeft(guest: GuestView, now: Long): GuestLeft {
    val millis = guest.endsAt - now
    return GuestLeft(((millis + 59_999) / 60_000).coerceAtLeast(0).toInt(), ending = guest.ending || millis <= 0)
}

/** "Guest, 48 min left". */
@Composable
fun guestLabel(left: GuestLeft): String {
    val (hours, minutes) = left.minutes / 60 to left.minutes % 60
    return when {
        left.ending -> stringResource(R.string.guest_ending)
        hours == 0 -> stringResource(R.string.guest_left_minutes, minutes)
        minutes == 0 -> stringResource(R.string.guest_left_hours, hours)
        else -> stringResource(R.string.guest_left_hours_minutes, hours, minutes)
    }
}

/** Under the code: pair as a guest, and for how long. Null: the device stays paired. */
@Composable
fun GuestChoice(time: GuestTime?, onChange: (GuestTime?) -> Unit) {
    val colors = BridgeyTheme.colors
    val moves = LocalMotion.current.moves
    Column(Modifier.fillMaxWidth()) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(time != null, role = Role.Switch) { onChange(if (it) GuestTime.HOUR else null) },
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(stringResource(R.string.guest_pair_as), style = BridgeyType.rowTitle, color = colors.onSurface, modifier = Modifier.weight(1f))
            BridgeySwitch(checked = time != null, onCheckedChange = null)
        }
        AnimatedVisibility(
            visible = time != null,
            enter = if (moves) fadeIn() + expandVertically() else EnterTransition.None,
            exit = if (moves) fadeOut() + shrinkVertically() else ExitTransition.None,
        ) { GuestTimes(time ?: GuestTime.HOUR, onChange) }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun GuestTimes(time: GuestTime, onPick: (GuestTime) -> Unit) {
    val colors = BridgeyTheme.colors
    FlowRow(
        Modifier.fillMaxWidth().padding(top = 4.dp).selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        GuestTime.entries.forEach { choice ->
            val selected = choice == time
            Box(
                Modifier.heightIn(min = 48.dp).clip(RoundedCornerShape(24.dp))
                    .background(if (selected) colors.tintBlue else colors.surface3)
                    .selectable(selected, role = Role.RadioButton) { onPick(choice) }
                    .padding(horizontal = 14.dp),
                contentAlignment = Alignment.Center,
            ) {
                val label = when (choice) {
                    GuestTime.HOUR -> R.string.guest_hour
                    GuestTime.FOUR_HOURS -> R.string.guest_four_hours
                    GuestTime.MIDNIGHT -> R.string.guest_midnight
                }
                Text(stringResource(label), style = BridgeyType.label, color = if (selected) colors.onTintBlue else colors.onSurfaceVariant)
            }
        }
    }
}

class GuestActions(
    val extend: () -> Unit = {},
    val end: () -> Unit = {},
    val acceptAll: (Boolean) -> Unit = {},
)

/** A guest's page, in place of the actions and switches of a paired device. */
@Composable
fun GuestPanel(guest: GuestView, actions: GuestActions, modifier: Modifier = Modifier) {
    Column(modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (guest.own) OutlinePillButton(stringResource(R.string.guest_extend), BridgeyIcons.Timer, actions.extend, Modifier.weight(1f))
            OutlinePillButton(stringResource(R.string.guest_end), BridgeyIcons.PowerSettingsNew, actions.end, Modifier.weight(1f))
        }
        if (guest.own) {
            SwitchRow(
                RoundedCornerShape(20.dp), stringResource(R.string.guest_accept_all_files), null, BridgeyIcons.Description, Tint.GREEN,
                checked = guest.acceptAll, onCheckedChange = actions.acceptAll,
            )
        }
    }
}

/** Decline, Accept all and Accept: on two lines where one is too short (large text, longer languages). */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun GuestFileActions(onDecline: () -> Unit, onAcceptAll: () -> Unit, onAccept: () -> Unit) {
    FlowRow(Modifier.fillMaxWidth().padding(top = 2.dp), horizontalArrangement = Arrangement.spacedBy(4.dp, Alignment.End)) {
        TonalPillButton(stringResource(R.string.guest_decline), onDecline, tint = Tint.NEUTRAL)
        TonalPillButton(stringResource(R.string.guest_accept_all), onAcceptAll, tint = Tint.NEUTRAL)
        TonalPillButton(stringResource(R.string.guest_accept), onAccept, tint = Tint.GREEN)
    }
}
