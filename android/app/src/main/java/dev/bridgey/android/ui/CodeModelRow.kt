package dev.bridgey.android.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import dev.bridgey.android.R
import dev.bridgey.android.codes.BRIDGEY_MODEL_TERMS_URL
import dev.bridgey.android.codes.CODE_MODEL
import dev.bridgey.android.codes.CODE_MODEL_SPACE_MARGIN
import dev.bridgey.android.codes.CodeModelError
import dev.bridgey.android.codes.CodeModelState
import dev.bridgey.android.codes.GEMMA_PROHIBITED_USE_URL
import dev.bridgey.android.codes.GEMMA_TERMS_URL
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType

private fun megabytes(bytes: Long): Int = (bytes / 1_000_000).toInt()

@Composable
private fun codeModelText(state: CodeModelState): String {
    val size = megabytes(CODE_MODEL.size)
    return when (state) {
        CodeModelState.NotBuilt -> stringResource(R.string.codes_model_not_built)
        CodeModelState.PhoneTooSmall -> stringResource(R.string.codes_model_small)
        CodeModelState.Missing -> stringResource(R.string.codes_model_missing, size)
        is CodeModelState.Waiting -> stringResource(if (state.mobileData) R.string.codes_model_waiting_any else R.string.codes_model_waiting_wifi)
        is CodeModelState.Downloading -> stringResource(R.string.codes_model_downloading, megabytes(state.received), size)
        CodeModelState.Checking -> stringResource(R.string.codes_model_checking)
        CodeModelState.Ready -> stringResource(R.string.codes_model_ready, size)
        CodeModelState.Stopped -> stringResource(R.string.codes_model_stopped)
        is CodeModelState.Failed ->
            if (state.error == CodeModelError.NO_SPACE) stringResource(R.string.codes_model_no_space, megabytes(CODE_MODEL.size + CODE_MODEL_SPACE_MARGIN)) else stringResource(R.string.codes_model_failed)
    }
}

/** Read codes on this phone: download, progress with Cancel, and Delete. */
@Composable
internal fun CodeModelRow(shape: Shape, state: CodeModelState, actions: CodesSettingsActions) {
    var asking by rememberSaveable { mutableStateOf(false) }
    var deleting by rememberSaveable { mutableStateOf(false) }
    val offered = state == CodeModelState.Missing || state is CodeModelState.Failed
    val title = stringResource(R.string.codes_model)
    ListRow(
        shape, title, codeModelText(state),
        BridgeyIcons.Shield, if (state == CodeModelState.Ready) Tint.GREEN else Tint.NEUTRAL,
        detailWarning = state is CodeModelState.Failed || state == CodeModelState.Stopped,
        onClick = if (offered) ({ asking = true }) else null,
    ) {
        when (state) {
            CodeModelState.Missing, is CodeModelState.Failed -> Chevron()
            is CodeModelState.Waiting, is CodeModelState.Downloading, CodeModelState.Checking ->
                OutlinePillButton(stringResource(R.string.action_cancel), null, actions.deleteModel)
            CodeModelState.Ready, CodeModelState.Stopped ->
                OutlinePillButton(stringResource(R.string.codes_model_delete), null, { deleting = true })
            CodeModelState.NotBuilt, CodeModelState.PhoneTooSmall -> Unit
        }
    }
    if (asking) {
        CodeModelDownloadDialog(actions.openUrl, onDismiss = { asking = false }) { mobileData ->
            asking = false
            actions.downloadModel(mobileData)
        }
    }
    if (deleting) {
        AlertDialog(
            onDismissRequest = { deleting = false },
            containerColor = BridgeyTheme.colors.surface2,
            title = { Text(stringResource(R.string.codes_model_delete_title)) },
            confirmButton = {
                TextButton(onClick = { deleting = false; actions.deleteModel() }) { Text(stringResource(R.string.codes_model_delete)) }
            },
            dismissButton = { TextButton(onClick = { deleting = false }) { Text(stringResource(R.string.action_cancel)) } },
        )
    }
}

/** The size, Wi-Fi or mobile data too, and the model's terms: Download works once they are accepted. */
@Composable
private fun CodeModelDownloadDialog(openUrl: (String) -> Unit, onDismiss: () -> Unit, onDownload: (Boolean) -> Unit) {
    var mobileData by rememberSaveable { mutableStateOf(false) }
    var accepted by rememberSaveable { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = BridgeyTheme.colors.surface2,
        title = { Text(stringResource(R.string.codes_model_dialog_title, megabytes(CODE_MODEL.size))) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                CheckRow(stringResource(R.string.codes_model_mobile), mobileData) { mobileData = it }
                TextButton(onClick = { openUrl(GEMMA_TERMS_URL) }) { Text(stringResource(R.string.codes_model_terms_gemma)) }
                TextButton(onClick = { openUrl(GEMMA_PROHIBITED_USE_URL) }) { Text(stringResource(R.string.codes_model_terms_use)) }
                TextButton(onClick = { openUrl(BRIDGEY_MODEL_TERMS_URL) }) { Text(stringResource(R.string.codes_model_terms_bridgey)) }
                CheckRow(stringResource(R.string.codes_model_accept), accepted) { accepted = it }
            }
        },
        confirmButton = {
            TextButton(onClick = { onDownload(mobileData) }, enabled = accepted) { Text(stringResource(R.string.codes_model_download)) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_cancel)) } },
    )
}

@Composable
private fun CheckRow(text: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(value = checked, role = Role.Checkbox, onValueChange = onChange),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Checkbox(checked = checked, onCheckedChange = null)
        Text(text, style = BridgeyType.bodyText)
    }
}
