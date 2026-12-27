package dev.bridgey.android.ui

import android.content.Context
import android.os.Build
import android.view.HapticFeedbackConstants
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.coerceAtMost
import androidx.compose.ui.unit.dp
import dev.bridgey.android.BridgeyFeature
import dev.bridgey.android.R
import dev.bridgey.android.ui.theme.BridgeyType
import kotlinx.coroutines.delay

/** Why Home's send bar cannot send to its device right now. */
enum class SendBlock { NO_DEVICE, OFFLINE, OFF_HERE, OFF_THERE }

/** [here] and [there]: the feature is on for this device on the phone, and at the other end. */
fun sendBlock(target: DeviceRing?, connected: Boolean, here: Boolean, there: Boolean): SendBlock? = when {
    target == null -> SendBlock.NO_DEVICE
    !connected -> SendBlock.OFFLINE
    !here -> SendBlock.OFF_HERE
    !there -> SendBlock.OFF_THERE
    else -> null
}

/** The sentence behind a greyed button, for [BridgeyFeature.CLIPBOARD] or [BridgeyFeature.FILES]. */
fun sendBlockMessage(context: Context, feature: BridgeyFeature, block: SendBlock, device: String): String {
    val files = feature == BridgeyFeature.FILES
    return when (block) {
        SendBlock.NO_DEVICE -> context.getString(R.string.composer_blocked_no_device)
        SendBlock.OFFLINE -> context.getString(R.string.composer_unavailable, device)
        SendBlock.OFF_HERE -> context.getString(if (files) R.string.composer_blocked_files_here else R.string.composer_blocked_clipboard_here, device)
        SendBlock.OFF_THERE -> context.getString(if (files) R.string.file_status_off_on else R.string.clip_status_off_on, device)
    }
}

/** What the send button says: "Send clipboard" where it fits beside the device's name, else "Send", else its icon. */
internal enum class SendLabel { LONG, SHORT, ICON }

internal val SendBarGap = 4.dp
internal val PickerMaxWidth = 220.dp

/** The picker without its text: 6 dp either side, a 36 dp ring, a 20 dp arrow and two 8 dp gaps. */
private val PickerChrome = 84.dp

/** A long device name may be cut short; this much of it always shows. */
private val PickerMinText = 56.dp

/** The button without its text: 16 dp either side, a 20 dp icon and an 8 dp gap. */
private val ButtonChrome = 60.dp

/** [available] is the room for the picker and the button; the others are the widths of their texts. */
internal fun chooseSendLabel(available: Dp, pickerText: Dp, longText: Dp, shortText: Dp): SendLabel {
    val room = available - SendBarGap - ButtonChrome - PickerChrome
    return when {
        room >= longText + pickerText.coerceAtMost(PickerMaxWidth - PickerChrome) -> SendLabel.LONG
        room >= shortText + pickerText.coerceAtMost(PickerMinText) -> SendLabel.SHORT
        else -> SendLabel.ICON
    }
}

@Composable
internal fun sendLabel(available: Dp, name: String, detail: String): SendLabel {
    // Large text: the icon alone (its name is read out), so the device picker keeps its room.
    if (largeText()) return SendLabel.ICON
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    // One more dp than measured: rounding must not cut the last letter.
    fun width(text: String, style: TextStyle): Dp = with(density) { measurer.measure(text, style, softWrap = false, maxLines = 1).size.width.toDp() } + 1.dp
    val label = BridgeyType.label
    val nameWidth = width(name, label)
    val detailWidth = width(detail, BridgeyType.tinyLabel)
    return chooseSendLabel(
        available,
        pickerText = if (nameWidth > detailWidth) nameWidth else detailWidth,
        longText = width(stringResource(R.string.composer_send_clipboard), label),
        shortText = width(stringResource(R.string.composer_send), label),
    )
}

/** Send clipboard. Its icon turns into a tick for a moment, with a haptic, once the device has confirmed the clip. */
@Composable
internal fun SendClipboardButton(state: HomeState, label: SendLabel, actions: HomeActions) {
    val spoken = stringResource(R.string.composer_send_clipboard)
    val delivered = stringResource(R.string.status_delivered)
    val sent = rememberSentTick(state.clipboardDeliveries)
    val icon = if (sent) BridgeyIcons.Check else BridgeyIcons.ContentPaste
    val explain: (() -> Unit)? = state.clipboardBlock?.let { block -> { actions.explainBlock(BridgeyFeature.CLIPBOARD, block) } }
    val modifier = Modifier.semantics { if (sent) stateDescription = delivered }
    if (label == SendLabel.ICON) {
        GradientCircleButton(icon, spoken, actions.sendClipboard, enabled = state.canSendClipboard, modifier = modifier, onDisabledClick = explain)
    } else {
        GradientButton(
            text = if (label == SendLabel.LONG) spoken else stringResource(R.string.composer_send),
            icon = icon,
            onClick = actions.sendClipboard,
            modifier = modifier,
            enabled = state.canSendClipboard,
            height = 48.dp,
            textStyle = BridgeyType.label,
            contentPadding = PaddingValues(horizontal = 16.dp),
            label = spoken.takeIf { label == SendLabel.SHORT },
            onDisabledClick = explain,
        )
    }
}

/** True for a moment after [deliveries] goes up. Coming back to Home does not repeat the last one. */
@Composable
private fun rememberSentTick(deliveries: Int): Boolean {
    val view = LocalView.current
    val atStart = remember { deliveries }
    var shown by remember { mutableStateOf(false) }
    LaunchedEffect(deliveries) {
        if (deliveries == atStart) return@LaunchedEffect
        view.performHapticFeedback(if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.CONFIRM else HapticFeedbackConstants.CONTEXT_CLICK)
        shown = true
        delay(1_200)
        shown = false
    }
    return shown
}
