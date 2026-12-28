package dev.bridgey.android.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import dev.bridgey.android.R
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** How long an empty list says it is looking before it says what to check. */
private const val LOOKING_MILLIS = 10_000L

/** No device nearby yet: [searching], then after ten seconds what to check and Look again, which starts over. */
@Composable
internal fun NothingNearby(searching: String, modifier: Modifier = Modifier, style: TextStyle = BridgeyType.itemBody, onLookAgain: (() -> Unit)? = null) {
    var attempt by remember { mutableIntStateOf(0) }
    var late by remember(attempt) { mutableStateOf(false) }
    LaunchedEffect(attempt) {
        delay(LOOKING_MILLIS)
        late = true
    }
    Column(modifier, verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            if (late) stringResource(R.string.pair_nothing_found) else searching,
            style = style,
            color = BridgeyTheme.colors.onSurfaceVariant,
            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        )
        if (late && onLookAgain != null) {
            OutlinePillButton(stringResource(R.string.pair_look_again), BridgeyIcons.Refresh, {
                attempt++
                onLookAgain()
            })
        }
    }
}

/**
 * Pairing over the tailnet (docs/mesh-and-codes.md, phase 2): with Tailscale on, a device's tailnet name (MagicDNS) or
 * address, dialled like a device found on this Wi-Fi. The other device taps Allow pairing (or runs
 * `bridgey pair --allow`); both then show the same code. [onPair] looks the name up and is false when it is not on the
 * tailnet: the text stays, with the reason under it.
 */
@Composable
internal fun TailnetAddressRow(onPair: suspend (String) -> Boolean) {
    val colors = BridgeyTheme.colors
    val scope = rememberCoroutineScope()
    var address by rememberSaveable { mutableStateOf("") }
    var notFound by rememberSaveable { mutableStateOf(false) }
    var looking by remember { mutableStateOf(false) }
    fun pair() {
        val typed = address.trim()
        if (typed.isEmpty() || looking) return
        looking = true
        notFound = false
        scope.launch {
            try {
                notFound = !onPair(typed)
            } finally {
                looking = false
            }
        }
    }
    Column(Modifier.padding(top = 8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(stringResource(R.string.pair_tailnet_title), style = BridgeyType.itemTitle)
        Text(stringResource(R.string.pair_tailnet_detail), style = BridgeyType.itemBody, color = colors.onSurfaceVariant)
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedTextField(
                value = address,
                onValueChange = {
                    address = it.take(253)
                    notFound = false
                },
                singleLine = true,
                readOnly = looking,
                isError = notFound,
                placeholder = { Text(stringResource(R.string.pair_tailnet_hint)) },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Go),
                keyboardActions = KeyboardActions(onGo = { pair() }),
                colors = bridgeyTextFieldColors(),
                modifier = Modifier.weight(1f).testTag("pair-tailnet-address"),
            )
            TextButton(onClick = ::pair, enabled = address.isNotBlank() && !looking) {
                Text(stringResource(if (looking) R.string.pair_tailnet_looking else R.string.pair_tailnet_pair))
            }
        }
        if (notFound) {
            Text(
                stringResource(R.string.pair_tailnet_not_found),
                style = BridgeyType.itemBody,
                color = colors.warn,
                modifier = Modifier.testTag("pair-tailnet-error").semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
    }
}
