package dev.bridgey.android.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.bridgey.android.FileTransferState
import dev.bridgey.android.R
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType
import kotlin.math.roundToInt

/** At most this many files show when a batch's card is open; the rest is "and N more". */
private const val SHOWN_FILES = 12

/** Cancel for what waits to go on, which gives it up on both devices; Dismiss for what is over. */
private fun endLabel(rows: List<FileTransferState>): Int =
    if (rows.any { it.outcome == dev.bridgey.android.TransferEnd.INTERRUPTED }) R.string.action_cancel else R.string.action_dismiss

/** One file: its name, where it goes or comes from with how far it is, and Cancel, or Dismiss and Retry. */
@Composable
internal fun TransferCardContent(transfer: FileTransferState, cancelAll: Boolean, actions: LiveActions) {
    val status = transferStatus(transfer)
    // A status that names the device ("Waiting for Work Mac…") needs no second mention of it.
    val peer = transfer.deviceName.takeIf { it.isNotBlank() && it !in status }?.let { name ->
        when (transfer.outgoing) {
            true -> stringResource(R.string.live_transfer_to, name)
            false -> stringResource(R.string.live_transfer_from, name)
            null -> null
        }
    }
    CardText(transfer.name, listOfNotNull(peer, status).joinToString(" \u00B7 "), singleLineDetail = false)
    if (transfer.active && !transfer.queued) TransferProgressBar(transfer.progressPercent?.let { it / 100f })
    CardActions {
        if (transfer.active) {
            if (cancelAll) TonalPillButton(stringResource(R.string.transfers_cancel_all), actions.cancelAllTransfers, tint = Tint.NEUTRAL)
            TonalPillButton(stringResource(R.string.action_cancel), { actions.cancelTransfer(transfer.id) }, tint = Tint.NEUTRAL)
        } else {
            TonalPillButton(stringResource(endLabel(listOf(transfer))), { actions.dismissTransfer(transfer.id) }, tint = Tint.NEUTRAL)
            TonalPillButton(stringResource(R.string.action_retry), { actions.retryTransfer(transfer.id) })
        }
    }
}

/**
 * Files that move together: "Sending 30 photos to Work Mac", "4 of 30 sent" and one bar. Tap to open the files that
 * still run, wait or can be retried, each with its own button. Cancel and Retry act on all of them.
 */
@Composable
internal fun BatchCardContent(card: LiveCard.Batch, actions: LiveActions) {
    var expanded by rememberSaveable(card.batch.id) { mutableStateOf(card.expanded) }
    val toggleLabel = stringResource(if (expanded) R.string.live_folder_hide_files else R.string.live_folder_show_files)
    Column(Modifier.fillMaxWidth().clickable(onClickLabel = toggleLabel, role = Role.Button) { expanded = !expanded }) {
        Text(batchTitle(card), style = BridgeyType.itemTitle, maxLines = 2, overflow = TextOverflow.Ellipsis)
        Text(
            batchDetail(card),
            style = BridgeyType.itemBody,
            color = BridgeyTheme.colors.onSurfaceVariant,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(top = 2.dp),
        )
        if (card.active && !card.waiting) TransferProgressBar(card.progress)
        Text(toggleLabel, style = BridgeyType.smallStrong, color = BridgeyTheme.colors.primary, modifier = Modifier.padding(top = 8.dp))
    }
    if (expanded) BatchFiles(card.rows, actions)
    CardActions {
        if (card.active) {
            if (card.cancelAll) TonalPillButton(stringResource(R.string.transfers_cancel_all), actions.cancelAllTransfers, tint = Tint.NEUTRAL)
            TonalPillButton(stringResource(R.string.action_cancel), { actions.cancelTransfers(card.rows.filter { it.active }.map { it.id }) }, tint = Tint.NEUTRAL)
        } else {
            TonalPillButton(stringResource(endLabel(card.rows)), { card.rows.forEach { actions.dismissTransfer(it.id) } }, tint = Tint.NEUTRAL)
            // In the order they were picked.
            TonalPillButton(stringResource(R.string.action_retry), { card.rows.sortedBy { it.startedAtMillis }.forEach { actions.retryTransfer(it.id) } })
        }
    }
}

@Composable
private fun batchTitle(card: LiveCard.Batch): String {
    val total = card.batch.total
    return when {
        !card.active -> pluralStringResource(R.plurals.live_batch_not_sent, card.failed, card.failed, card.deviceName)
        card.waiting -> pluralStringResource(if (card.batch.photos) R.plurals.live_batch_waiting_photos else R.plurals.live_batch_waiting_files, total, total, card.deviceName)
        card.outgoing -> pluralStringResource(
            if (card.batch.photos) R.plurals.live_batch_sending_photos else R.plurals.live_batch_sending_files, total, total, card.deviceName,
        )
        else -> stringResource(if (card.batch.photos) R.string.live_batch_receiving_photos else R.string.live_batch_receiving_files, card.deviceName)
    }
}

/** "4 of 30 sent · 1 not sent", "4 received · IMG_2041.jpg", or why the files that are left did not go. */
@Composable
private fun batchDetail(card: LiveCard.Batch): String = when {
    !card.active || card.waiting -> card.rows.first().status
    card.outgoing -> listOfNotNull(
        stringResource(R.string.live_batch_sent_count, card.done, card.batch.total),
        if (card.failed > 0) stringResource(R.string.live_batch_failed_count, card.failed) else null,
    ).joinToString(" \u00B7 ")
    else -> listOfNotNull(stringResource(R.string.live_batch_received_count, card.done), card.current?.name).joinToString(" \u00B7 ")
}

@Composable
private fun BatchFiles(rows: List<FileTransferState>, actions: LiveActions) {
    val colors = BridgeyTheme.colors
    // Running, then failed, then waiting.
    val ordered = rows.sortedWith(compareBy({ if (it.active && !it.queued) 0 else if (!it.active) 1 else 2 }, { it.startedAtMillis }))
    Column(Modifier.fillMaxWidth().padding(top = 8.dp)) {
        ordered.take(SHOWN_FILES).forEach { row ->
            key(row.id) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Column(Modifier.weight(1f)) {
                        Text(row.name, style = BridgeyType.small, color = colors.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(
                            row.progressPercent?.let { "$it%" } ?: transferStatus(row),
                            style = BridgeyType.small,
                            color = colors.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    if (row.active) {
                        BarIconButton(BridgeyIcons.Close, stringResource(R.string.live_batch_cancel_file, row.name), { actions.cancelTransfer(row.id) })
                    } else {
                        BarIconButton(BridgeyIcons.Refresh, stringResource(R.string.live_batch_retry_file, row.name), { actions.retryTransfer(row.id) })
                    }
                }
            }
        }
        if (ordered.size > SHOWN_FILES) {
            Text(stringResource(R.string.live_batch_more, ordered.size - SHOWN_FILES), style = BridgeyType.small, color = colors.onSurfaceVariant)
        }
    }
}

/** The bar under a card: [progress] from 0 to 1 with its percentage, or a moving bar while nothing is known (null). */
@Composable
internal fun TransferProgressBar(progress: Float?) {
    val colors = BridgeyTheme.colors
    Row(Modifier.fillMaxWidth().padding(top = 10.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        if (progress != null) {
            LinearProgressIndicator(
                progress = { progress },
                modifier = Modifier.weight(1f).height(6.dp),
                color = colors.primary,
                trackColor = colors.surface3,
                strokeCap = StrokeCap.Round,
                drawStopIndicator = {},
            )
            // 100% only when everything is there.
            Text("${(progress * 100).roundToInt().coerceAtMost(if (progress < 1f) 99 else 100)}%", style = BridgeyType.smallStrong)
        } else {
            LinearProgressIndicator(
                modifier = Modifier.weight(1f).height(6.dp),
                color = colors.primary,
                trackColor = colors.surface3,
                strokeCap = StrokeCap.Round,
            )
        }
    }
}

@Composable
private fun transferStatus(transfer: FileTransferState): String {
    val preparing = stringResource(R.string.file_status_preparing)
    return if (transfer.status == stringResource(R.string.file_status_preparing_name, transfer.name)) preparing else compactTransferStatus(transfer, preparing)
}

private val LeadingPercent = Regex("^\\d{1,3}% \u00B7 ")

/** A running file's status without the name and the percentage its card already shows; why it ended, in full. */
internal fun compactTransferStatus(transfer: FileTransferState, preparing: String): String {
    if (!transfer.active) return transfer.status
    val name = "${transfer.name}: "
    val at = transfer.status.indexOf(name)
    val text = if (at >= 0) transfer.status.substring(at + name.length) else transfer.status
    return text.replace(LeadingPercent, "").ifBlank { preparing }
}
