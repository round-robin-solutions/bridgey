package dev.bridgey.android.ui

import androidx.compose.animation.AnimatedContent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.background
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.toggleableState
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.bridgey.android.R
import dev.bridgey.android.account.AccountMember
import dev.bridgey.android.account.AccountPage
import dev.bridgey.android.account.AccountPaired
import dev.bridgey.android.account.AccountPeer
import dev.bridgey.android.account.AccountPhase
import dev.bridgey.android.account.AccountProblem
import dev.bridgey.android.account.AccountScope
import dev.bridgey.android.account.AccountUiState
import dev.bridgey.android.account.Approval
import dev.bridgey.android.account.ApprovalStep
import dev.bridgey.android.account.BoxProblem
import dev.bridgey.android.account.DeletedCopy
import dev.bridgey.android.account.Invitation
import dev.bridgey.android.account.JoinStep
import dev.bridgey.android.account.RecoveryState
import dev.bridgey.android.account.RemoveTarget
import dev.bridgey.android.account.accountDay
import dev.bridgey.android.account.accountTime
import dev.bridgey.android.account.doubleTitle
import dev.bridgey.android.account.requestTitle
import dev.bridgey.android.ui.motion.LocalMotion
import dev.bridgey.android.ui.motion.tabContentTransform
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType

/** A new device on this network, which a phone that joins can ask. */
data class AccountNearby(val key: String, val name: String, val platform: String?)

/** What the account pages do; the defaults are for screenshots. */
class AccountActions(
    val back: () -> Unit = {},
    val close: () -> Unit = {},
    val google: () -> Unit = {},
    val tailscale: () -> Unit = {},
    val openTailscale: () -> Unit = {},
    val create: (email: String, password: String) -> Unit = { _, _ -> },
    val signIn: (email: String, password: String) -> Unit = { _, _ -> },
    val openSignIn: () -> Unit = {},
    val openReset: (String) -> Unit = {},
    val reset: (String) -> Unit = {},
    val verify: (String) -> Unit = {},
    val sendAgain: () -> Unit = {},
    val openStored: () -> Unit = {},
    val joinTailscale: () -> Unit = {},
    val startTailscale: () -> Unit = {},
    val startAccount: () -> Unit = {},
    val copyKey: (String) -> Unit = {},
    val savePdf: () -> Unit = {},
    val keySaved: () -> Unit = {},
    val openEnterKey: () -> Unit = {},
    val enterKey: (String) -> Unit = {},
    val showKey: () -> Unit = {},
    val replaceKey: (String) -> Unit = {},
    val openStartsAgain: () -> Unit = {},
    val startAgain: () -> Unit = {},
    val openStartClean: () -> Unit = {},
    val keepEntry: (String, Boolean) -> Unit = { _, _ -> },
    val restore: () -> Unit = {},
    val askPaired: (String) -> Unit = {},
    val askNearby: (String) -> Unit = {},
    val joinMatch: () -> Unit = {},
    val joinDiffer: () -> Unit = {},
    val joinAgain: () -> Unit = {},
    val joinDone: () -> Unit = {},
    val acceptRequest: () -> Unit = {},
    val notMe: () -> Unit = {},
    val approveMatch: (AccountScope) -> Unit = {},
    val approveQuestion: (AccountScope) -> Unit = {},
    val closeApproval: () -> Unit = {},
    val answerInvitation: (Boolean) -> Unit = {},
    val openAgain: (AccountPeer) -> Unit = {},
    val answerAgain: (Boolean) -> Unit = {},
    val openDeleted: () -> Unit = {},
    val add: (String) -> Unit = {},
    val remove: (RemoveTarget) -> Unit = {},
    val keepBrought: (String) -> Unit = {},
    val stayBrought: (String, Boolean) -> Unit = { _, _ -> },
    val removeBrought: () -> Unit = {},
    val signOutOthers: () -> Unit = {},
    val skipSignOut: () -> Unit = {},
    val confirmSignIn: (String) -> Unit = {},
    val confirmGoogle: () -> Unit = {},
    val putBack: () -> Unit = {},
    val leaveDeleted: () -> Unit = {},
    val leave: () -> Unit = {},
    val newKey: () -> Unit = {},
    val makeAccount: () -> Unit = {},
    val saveCopy: () -> Unit = {},
    val signOut: () -> Unit = {},
    /** Null: the password is not known here, so the browser asks. */
    val delete: (String?) -> Unit = {},
    val copyProblem: (BoxProblem) -> Unit = {},
    val openSecurity: () -> Unit = {},
)

/** What shows now, with its depth, so the page slides the way it goes. */
private class Shown(val what: Any, val key: String, val depth: Int)

private fun shown(state: AccountUiState): Shown {
    val approval = state.approval
    val invitation = state.invitation
    val page = state.page
    return when {
        state.keyFirst || page is AccountPage.SignInAgain -> Shown(page, page::class.simpleName.orEmpty(), 100)
        approval != null -> Shown(approval, "approval:${approval.step}", 100)
        invitation != null -> Shown(invitation, "invitation", 100)
        page is AccountPage.Join -> Shown(page, "join:${page.step::class.simpleName}", state.pages.size)
        else -> Shown(page, page::class.simpleName.orEmpty(), state.pages.size)
    }
}

@Composable
fun AccountScreen(state: AccountUiState, actions: AccountActions, nearby: List<AccountNearby> = emptyList()) {
    val motion = LocalMotion.current
    AnimatedContent(
        targetState = shown(state), contentKey = { it.key },
        transitionSpec = { motion.tabContentTransform(forward = targetState.depth >= initialState.depth) }, label = "account",
    ) { now ->
        when (val what = now.what) {
            is Approval -> ApprovalPage(what, state, actions)
            is Invitation -> AccountFrame(
                stringResource(R.string.account_invited_title, what.peer.name), deviceIcon(what.peer.platform), Tint.BLUE, actions.back, busy = state.busy,
                footer = {
                    TwoAnswers(stringResource(R.string.account_not_me), { actions.answerInvitation(false) }, stringResource(R.string.account_add), { actions.answerInvitation(true) }, warning = true)
                },
            )
            is AccountPage.Join -> JoinPage(what.step, state, actions, nearby)
            is AccountPage -> Page(what, state, actions)
            else -> Unit
        }
    }
}

@Composable
private fun Page(page: AccountPage, state: AccountUiState, actions: AccountActions) {
    when (page) {
        AccountPage.Start -> StartPage(state, actions)
        AccountPage.SignIn -> SignInPage(state, actions)
        is AccountPage.Verify -> VerifyPage(page.email, state, actions)
        is AccountPage.Reset -> ResetPage(page, state, actions)
        AccountPage.Stored -> StoredPage(actions)
        AccountPage.Elsewhere -> AccountFrame(
            stringResource(R.string.account_elsewhere_title), BridgeyIcons.Devices, Tint.BLUE, actions.back, busy = state.busy,
            footer = {
                ProblemText(problemText(state.problem))
                TwoAnswers(stringResource(R.string.account_elsewhere_no), actions.startTailscale, stringResource(R.string.account_elsewhere_yes), actions.joinTailscale, enabled = !state.busy)
            },
        )
        AccountPage.TailscaleMissing -> TailscalePage(R.string.account_tailscale_missing, R.string.tailscale_install, actions)
        AccountPage.TailscaleOff -> TailscalePage(R.string.account_tailscale_off, R.string.tailscale_open, actions)
        AccountPage.SaveKey -> AccountFrame(
            stringResource(R.string.account_key_title), BridgeyIcons.Key, Tint.PURPLE, actions.back, detail = stringResource(R.string.account_key_warning), busy = state.busy,
            footer = {
                Problem(state, actions)
                MainButton(stringResource(R.string.account_key_show), actions.showKey, enabled = !state.busy)
            },
        )
        is AccountPage.NewKey -> KeyPage(page.key, state, actions)
        AccountPage.PresentKey -> PresentKeyPage(state, actions)
        is AccountPage.StartedAgain -> StartedAgainPage(page.from, state, actions)
        is AccountPage.Deleted -> DeletedPage(page.copy, state, actions)
        AccountPage.StartsAgain -> AccountFrame(
            stringResource(R.string.account_starts_title), BridgeyIcons.Devices, Tint.BLUE, actions.back, detail = stringResource(R.string.account_starts_detail), busy = state.busy,
            footer = {
                Problem(state, actions)
                TwoAnswers(stringResource(R.string.action_cancel), actions.back, stringResource(R.string.account_starts_yes), actions.startAgain, enabled = !state.busy)
            },
        )
        is AccountPage.Brought -> BroughtPage(page, state, actions)
        AccountPage.SignOutOthers -> AccountFrame(
            stringResource(R.string.account_others_title), BridgeyIcons.Lock, Tint.PURPLE, actions.back, detail = stringResource(R.string.account_others_detail), busy = state.busy,
            footer = {
                Problem(state, actions)
                TwoAnswers(stringResource(R.string.account_others_no), actions.skipSignOut, stringResource(R.string.account_others_yes), actions.signOutOthers, enabled = !state.busy)
            },
        )
        is AccountPage.SignInAgain -> SignInAgainPage(page, state, actions)
        AccountPage.EnterKey -> EnterKeyPage(state, actions)
        is AccountPage.Restore -> RestorePage(page, state, actions)
        is AccountPage.StartClean -> StartCleanPage(page, state, actions)
        AccountPage.Empty -> AccountFrame(
            stringResource(R.string.account_nothing_title), BridgeyIcons.Devices, Tint.BLUE, actions.back, busy = state.busy,
            footer = {
                Problem(state, actions)
                MainButton(stringResource(R.string.account_nothing_start), actions.startAccount, enabled = !state.busy)
            },
        )
        AccountPage.Manage -> ManagePage(state, actions)
        is AccountPage.Join -> Unit
    }
}

/** The page's problem; without a screen lock, with the way to set one. */
@Composable
private fun ColumnScope.Problem(state: AccountUiState, actions: AccountActions) {
    ProblemText(problemText(state.problem))
    if (state.problem == AccountProblem.NO_LOCK) LinkButton(stringResource(R.string.attach_media_open_settings), actions.openSecurity)
}

@Composable
private fun StartPage(state: AccountUiState, actions: AccountActions) {
    var email by rememberSaveable { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    val listed = state.status.phase == AccountPhase.ON
    // Why this phone is off the list, when somebody took it off.
    val reason = when (state.status.phase) {
        AccountPhase.REMOVED -> R.string.account_removed_notice
        AccountPhase.RESET -> R.string.account_reset_notice
        else -> null
    }
    AccountFrame(
        stringResource(if (listed) R.string.account_make else if (state.restoring) R.string.account_restore_title else R.string.account_start_title),
        BridgeyIcons.Devices, Tint.BLUE, actions.back, detail = reason?.let { stringResource(it) }, busy = state.busy,
    ) {
        QuestionCards(state, actions)
        if (state.service && state.offer.google) ProviderButton(R.string.account_google, R.drawable.ic_google, tinted = false, enabled = !state.busy, onClick = actions.google)
        if (!listed) ProviderButton(R.string.account_tailscale, R.drawable.ic_tailscale, tinted = true, enabled = !state.busy, onClick = actions.tailscale)
        if (state.service) {
            // A phone that comes back has an account already.
            if (state.restoring) {
                Credentials(email, { email = it }, password, { password = it }, null) { if (ready(email, password, 1)) actions.signIn(email.trim(), password) }
                Problem(state, actions)
                MainButton(stringResource(R.string.account_sign_in), { actions.signIn(email.trim(), password) }, enabled = ready(email, password, 1) && !state.busy)
                LinkButton(stringResource(R.string.account_forgot), { actions.openReset(email.trim()) })
            } else {
                val short = password.isNotEmpty() && password.length < state.offer.passwordMin
                if (state.offer.signUp) {
                    Credentials(
                        email, { email = it }, password, { password = it },
                        if (short) pluralStringResource(R.plurals.account_password_short, state.offer.passwordMin, state.offer.passwordMin) else null,
                    ) { if (ready(email, password, state.offer.passwordMin)) actions.create(email.trim(), password) }
                }
                Problem(state, actions)
                if (state.offer.signUp) {
                    MainButton(stringResource(R.string.account_create), { actions.create(email.trim(), password) }, enabled = ready(email, password, state.offer.passwordMin) && !state.busy)
                }
                LinkButton(stringResource(R.string.account_have), actions.openSignIn)
            }
        } else {
            Problem(state, actions)
        }
        LinkButton(stringResource(R.string.account_stored), actions.openStored)
    }
}

private fun ready(email: String, password: String, least: Int): Boolean = email.trim().let { '@' in it && it.length in 3..254 } && password.length >= maxOf(1, least)

@Composable
private fun Credentials(email: String, onEmail: (String) -> Unit, password: String, onPassword: (String) -> Unit, error: String?, onDone: () -> Unit) {
    AccountField(email, onEmail, R.string.account_email, EmailKeyboard)
    AccountField(password, onPassword, R.string.account_password, PasswordKeyboard, hidden = true, error = error, onDone = onDone)
}

@Composable
private fun SignInPage(state: AccountUiState, actions: AccountActions) {
    var email by rememberSaveable { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    AccountFrame(stringResource(R.string.account_sign_in), BridgeyIcons.Lock, Tint.PURPLE, actions.back, busy = state.busy) {
        Credentials(email, { email = it }, password, { password = it }, null) { if (ready(email, password, 1)) actions.signIn(email.trim(), password) }
        Problem(state, actions)
        MainButton(stringResource(R.string.account_sign_in), { actions.signIn(email.trim(), password) }, enabled = ready(email, password, 1) && !state.busy)
        LinkButton(stringResource(R.string.account_forgot), { actions.openReset(email.trim()) })
    }
}

@Composable
private fun VerifyPage(email: String, state: AccountUiState, actions: AccountActions) {
    var code by rememberSaveable { mutableStateOf("") }
    AccountFrame(stringResource(R.string.account_verify_title, email), BridgeyIcons.Sms, Tint.BLUE, actions.back, busy = state.busy) {
        AccountField(
            code, { typed -> code = typed.filter(Char::isDigit).take(6) }, R.string.account_verify_field,
            androidx.compose.foundation.text.KeyboardOptions(keyboardType = androidx.compose.ui.text.input.KeyboardType.Number),
        ) { if (code.length == 6) actions.verify(code) }
        Problem(state, actions)
        MainButton(stringResource(R.string.account_continue), { actions.verify(code) }, enabled = code.length == 6 && !state.busy)
        LinkButton(stringResource(R.string.account_verify_again), actions.sendAgain)
    }
}

@Composable
private fun ResetPage(page: AccountPage.Reset, state: AccountUiState, actions: AccountActions) {
    var email by rememberSaveable { mutableStateOf(page.email) }
    if (page.sent) {
        // The new password is chosen on the page the link opens; then they sign in here.
        AccountFrame(stringResource(R.string.account_reset_sent, page.email), BridgeyIcons.Sms, Tint.BLUE, actions.back, footer = {
            MainButton(stringResource(R.string.account_sign_in), actions.back)
        })
        return
    }
    AccountFrame(stringResource(R.string.account_reset_title), BridgeyIcons.Lock, Tint.PURPLE, actions.back, busy = state.busy) {
        AccountField(email, { email = it }, R.string.account_email, EmailKeyboard) { if (ready(email, "x", 1)) actions.reset(email.trim()) }
        Problem(state, actions)
        MainButton(stringResource(R.string.account_reset_send), { actions.reset(email.trim()) }, enabled = ready(email, "x", 1) && !state.busy)
    }
}

@Composable
private fun StoredPage(actions: AccountActions) {
    AccountFrame(stringResource(R.string.account_stored), BridgeyIcons.Shield, Tint.GREEN, actions.back) {
        val rows = listOf(
            R.string.account_store_email to BridgeyIcons.Contacts, R.string.account_store_box to BridgeyIcons.Lock,
            R.string.account_store_never to BridgeyIcons.Close, R.string.account_store_tailscale to BridgeyIcons.VpnLock,
        )
        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            rows.forEachIndexed { index, (text, icon) -> ListRow(groupShape(index, rows.size), stringResource(text), null, icon, Tint.NEUTRAL, searchable = false) }
        }
    }
}

@Composable
private fun TailscalePage(title: Int, button: Int, actions: AccountActions) {
    AccountFrame(stringResource(title), BridgeyIcons.VpnLock, Tint.NEUTRAL, actions.back, footer = { MainButton(stringResource(button), actions.openTailscale) })
}

/** The key, once. Out of screenshots and off a shared screen, because whoever has it can take the devices over. */
@Composable
private fun KeyPage(key: String, state: AccountUiState, actions: AccountActions) {
    SecureWindow()
    val groups = recoveryGroups(key)
    var typed by remember { mutableStateOf("") }
    val matches = typed.equals(groups.lastOrNull(), ignoreCase = true)
    AccountFrame(
        stringResource(R.string.account_key_title), BridgeyIcons.Key, Tint.PURPLE, onBack = null, detail = stringResource(R.string.account_key_warning), busy = state.busy,
        footer = { MainButton(stringResource(R.string.pairing_done), actions.keySaved, enabled = matches && !state.busy) },
    ) {
        Column(
            Modifier.fillMaxWidth().clip(RoundedCornerShape(24.dp)).background(BridgeyTheme.colors.surface1).padding(16.dp)
                .describedAs(groups.joinToString(", ") { it.toList().joinToString(" ") }),
            verticalArrangement = Arrangement.spacedBy(8.dp), horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            groups.chunked(if (largeText()) 1 else 2).forEach { line ->
                Row(horizontalArrangement = Arrangement.spacedBy(28.dp)) {
                    line.forEach { Text(it, style = BridgeyType.pageTitle.copy(fontFamily = FontFamily.Monospace, letterSpacing = 2.sp), color = BridgeyTheme.colors.onSurface) }
                }
            }
        }
        ButtonRow(horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally)) {
            OutlinePillButton(stringResource(R.string.action_copy), null, { actions.copyKey(key) })
            OutlinePillButton(stringResource(R.string.account_key_pdf), null, actions.savePdf)
        }
        AccountField(
            typed, { typed = it.filter(Char::isLetterOrDigit).take(4) }, R.string.account_key_last,
            androidx.compose.foundation.text.KeyboardOptions(capitalization = androidx.compose.ui.text.input.KeyboardCapitalization.Characters, autoCorrectEnabled = false),
            error = if (typed.length == 4 && !matches) stringResource(R.string.account_key_mismatch) else null,
        ) { if (matches) actions.keySaved() }
        Problem(state, actions)
    }
}

@Composable
private fun EnterKeyPage(state: AccountUiState, actions: AccountActions) {
    SecureWindow()
    var typed by remember { mutableStateOf("") }
    AccountFrame(
        stringResource(R.string.account_key_enter), BridgeyIcons.Key, Tint.PURPLE, actions.back, busy = state.busy,
        footer = { MainButton(stringResource(R.string.account_continue), { actions.enterKey(typed) }, enabled = typed.isNotBlank() && !state.busy) },
    ) {
        AccountField(typed, { typed = it.take(60) }, R.string.account_key_field, KeyKeyboard) { if (typed.isNotBlank()) actions.enterKey(typed) }
        Problem(state, actions)
    }
}

/** Never learned by the keyboard. */
private val KeyKeyboard = androidx.compose.foundation.text.KeyboardOptions(
    capitalization = androidx.compose.ui.text.input.KeyboardCapitalization.Characters, autoCorrectEnabled = false,
    keyboardType = androidx.compose.ui.text.input.KeyboardType.Password,
)

@Composable
private fun RestorePage(page: AccountPage.Restore, state: AccountUiState, actions: AccountActions) {
    val context = LocalContext.current
    val changed = accountDay(context, page.lastChange)
    AccountFrame(
        stringResource(R.string.account_preview_title), BridgeyIcons.Devices, Tint.BLUE, actions.back, busy = state.busy,
        detail = stringResource(R.string.account_preview_changed, changed),
        footer = {
            Problem(state, actions)
            TwoAnswers(stringResource(R.string.action_cancel), actions.back, stringResource(R.string.account_preview_yes), actions.restore, enabled = !state.busy)
        },
    ) {
        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            page.devices.forEachIndexed { index, device ->
                ListRow(groupShape(index, page.devices.size), device.name, addedLine(device), deviceIcon(device.platform), Tint.NEUTRAL, searchable = false)
            }
        }
        LinkButton(stringResource(R.string.account_clean_link), actions.openStartClean)
    }
}

/** Devices that come along are ticked by the person: one of them may be the stolen one. */
@Composable
private fun StartCleanPage(page: AccountPage.StartClean, state: AccountUiState, actions: AccountActions) {
    AccountFrame(
        stringResource(R.string.account_clean_title), BridgeyIcons.Devices, Tint.BLUE, actions.back, busy = state.busy,
        detail = if (page.replace) stringResource(R.string.account_preview_replace) else null,
        footer = {
            Problem(state, actions)
            TwoAnswers(stringResource(R.string.action_cancel), actions.back, stringResource(R.string.account_starts_yes), actions.restore, enabled = !state.busy)
        },
    ) {
        TickRows(
            page.devices + page.removed, { it.entry in page.keep }, enabled = !state.busy,
            detail = { device ->
                listOfNotNull(
                    addedLine(device), if (device in page.removed) stringResource(R.string.account_was_removed) else null,
                    if (device.same) stringResource(R.string.account_same) else null,
                ).joinToString(". ").ifEmpty { null }
            },
        ) { device, on -> actions.keepEntry(device.entry, on) }
        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            page.doubles.forEachIndexed { index, device ->
                ListRow(
                    groupShape(index, page.doubles.size), doubleTitle(LocalContext.current, device.name, device.addedByName), null, deviceIcon(device.platform), Tint.NEUTRAL, searchable = false,
                )
            }
        }
    }
}

/** What else goes with the device that is removed: everything it added, unless the person takes the tick away. */
@Composable
private fun BroughtPage(page: AccountPage.Brought, state: AccountUiState, actions: AccountActions) {
    AccountFrame(
        stringResource(R.string.account_brought_title, page.name),
        BridgeyIcons.Devices, Tint.NEUTRAL, actions.back, busy = state.busy,
        footer = {
            Problem(state, actions)
            TwoAnswers(stringResource(R.string.action_cancel), actions.back, stringResource(R.string.account_remove), actions.removeBrought, enabled = !state.busy)
        },
    ) { TickRows(page.devices, { it.deviceId !in page.stay }, enabled = !state.busy) { device, on -> actions.stayBrought(device.deviceId, !on) } }
}

/** "Added by Phone, 3 January, 14:05": what tells two devices of one name apart. */
@Composable
private fun addedLine(device: AccountMember): String? {
    if (device.addedAt <= 0) return device.addedByName?.let { stringResource(R.string.account_added_by, it) }
    val at = accountTime(LocalContext.current, device.addedAt)
    return device.addedByName?.let { stringResource(R.string.account_added_by_on, it, at) } ?: stringResource(R.string.account_added_on, at)
}

/** Questions that wait for the person, each on its own: one never hides another, and none opens by itself. */
@Composable
private fun QuestionCards(state: AccountUiState, actions: AccountActions, modifier: Modifier = Modifier) {
    val count = state.again.size + if (state.deleted != null) 1 else 0
    if (count == 0) return
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        // Why the copy went may be that somebody started again: that question comes first, and the offer stays under it.
        state.again.forEachIndexed { index, peer ->
            ListRow(
                groupShape(index, count), stringResource(R.string.account_again_title, peer.name), null, deviceIcon(peer.platform), Tint.NEUTRAL,
                onClick = { actions.openAgain(peer) }, searchable = false,
            ) { Chevron() }
        }
        state.deleted?.let { copy ->
            ListRow(
                groupShape(count - 1, count), stringResource(R.string.account_deleted_title, accountDay(LocalContext.current, copy.deletedAt)), null, BridgeyIcons.Cloud, Tint.NEUTRAL,
                onClick = actions.openDeleted, searchable = false,
            ) { Chevron() }
        }
    }
}

/** Devices with a tick each. */
@Composable
private fun TickRows(
    devices: List<AccountMember>, ticked: (AccountMember) -> Boolean, enabled: Boolean, detail: @Composable (AccountMember) -> String? = { null },
    onTick: (AccountMember, Boolean) -> Unit,
) {
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        devices.forEachIndexed { index, device ->
            val on = ticked(device)
            ListRow(
                groupShape(index, devices.size), device.name, detail(device),
                deviceIcon(device.platform), Tint.NEUTRAL, searchable = false, role = Role.Checkbox,
                modifier = Modifier.semantics(mergeDescendants = true) { toggleableState = ToggleableState(on) },
                onClick = if (enabled) ({ onTick(device, !on) }) else null,
            ) { Checkbox(checked = on, onCheckedChange = null, enabled = enabled) }
        }
    }
}

/** A new recovery key needs the present one, so that nobody but the owner makes it quietly. */
@Composable
private fun PresentKeyPage(state: AccountUiState, actions: AccountActions) {
    SecureWindow()
    var typed by remember { mutableStateOf("") }
    AccountFrame(
        stringResource(R.string.account_present_title), BridgeyIcons.Key, Tint.PURPLE, actions.back, busy = state.busy,
        footer = {
            MainButton(stringResource(R.string.account_continue), { actions.replaceKey(typed) }, enabled = typed.isNotBlank() && !state.busy)
            LinkButton(stringResource(R.string.account_present_none), actions.openStartsAgain)
        },
    ) {
        AccountField(typed, { typed = it.take(60) }, R.string.account_key_field, KeyKeyboard) { if (typed.isNotBlank()) actions.replaceKey(typed) }
        Problem(state, actions)
    }
}

/** The service asks once more before something that a stolen device must not do. */
@Composable
private fun SignInAgainPage(page: AccountPage.SignInAgain, state: AccountUiState, actions: AccountActions) {
    var password by remember { mutableStateOf("") }
    AccountFrame(stringResource(R.string.account_again_sign_in), BridgeyIcons.Lock, Tint.PURPLE, actions.back, busy = state.busy) {
        if (page.google) {
            ProviderButton(R.string.account_google, R.drawable.ic_google, tinted = false, enabled = !state.busy, onClick = actions.confirmGoogle)
            Problem(state, actions)
        } else {
            AccountField(password, { password = it }, R.string.account_password, PasswordKeyboard, hidden = true) { if (password.isNotEmpty()) actions.confirmSignIn(password) }
            Problem(state, actions)
            MainButton(stringResource(R.string.account_sign_in), { actions.confirmSignIn(password) }, enabled = password.isNotEmpty() && !state.busy)
        }
    }
}

/** Somebody with a stolen device can send this too, so Join asks once more, and only the two buttons answer. */
@Composable
private fun StartedAgainPage(from: AccountPeer, state: AccountUiState, actions: AccountActions) {
    var sure by remember(from) { mutableStateOf(false) }
    val title = stringResource(R.string.account_again_title, from.name)
    AccountFrame(
        title, deviceIcon(from.platform), Tint.NEUTRAL, actions.back, detail = stringResource(R.string.account_again_detail), busy = state.busy,
        footer = {
            Problem(state, actions)
            TwoAnswers(stringResource(R.string.account_not_me), { actions.answerAgain(false) }, stringResource(R.string.account_again_join), { sure = true }, enabled = !state.busy, warning = true)
        },
    )
    if (sure) AlertDialog(
        onDismissRequest = { sure = false }, title = { Text(stringResource(R.string.account_again_sure, from.name)) },
        confirmButton = { TextButton(onClick = { sure = false; actions.answerAgain(true) }) { Text(stringResource(R.string.account_again_join), color = BridgeyTheme.colors.warn) } },
        dismissButton = { TextButton(onClick = { sure = false }) { Text(stringResource(R.string.action_cancel)) } },
    )
}

/** Never put back by itself. */
@Composable
private fun DeletedPage(copy: DeletedCopy, state: AccountUiState, actions: AccountActions) {
    AccountFrame(
        stringResource(R.string.account_deleted_title, accountDay(LocalContext.current, copy.deletedAt)), BridgeyIcons.Cloud, Tint.NEUTRAL, actions.back, busy = state.busy,
        footer = {
            Problem(state, actions)
            TwoAnswers(stringResource(R.string.account_deleted_no), actions.leaveDeleted, stringResource(R.string.account_deleted_yes), actions.putBack, enabled = !state.busy)
        },
    ) {
        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            copy.devices.forEachIndexed { index, name -> ListRow(groupShape(index, copy.devices.size), name, null, namedDeviceIcon(name), Tint.NEUTRAL, searchable = false) }
        }
    }
}

@Composable
private fun JoinPage(step: JoinStep, state: AccountUiState, actions: AccountActions, nearby: List<AccountNearby>) {
    // Only an account has a recovery key, and with it no other device is needed.
    val useKey: @Composable () -> Unit = { if (state.signedIn != null) LinkButton(stringResource(R.string.account_key_use), actions.openEnterKey) }
    when (step) {
        JoinStep.Looking -> AccountFrame(
            stringResource(R.string.account_look_title), BridgeyIcons.Devices, Tint.BLUE, actions.back, busy = true,
            footer = {
                TextAnswer(stringResource(R.string.action_cancel), actions.back)
                useKey()
            },
        ) {
            val paired = state.paired.filter { it.connected && !it.restricted }
            val rows = paired.map { Triple(it.peer.name, it.peer.platform) { actions.askPaired(it.peer.deviceId) } } +
                nearby.map { Triple(it.name, it.platform) { actions.askNearby(it.key) } }
            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                rows.forEachIndexed { index, (name, platform, ask) ->
                    ListRow(groupShape(index, rows.size), name, null, deviceIcon(platform), Tint.BLUE, searchable = false) {
                        TonalPillButton(stringResource(R.string.account_ask), ask, label = stringResource(R.string.account_ask_named, name))
                    }
                }
            }
            ProblemText(problemText(state.problem))
        }
        is JoinStep.Connecting -> AccountFrame(
            stringResource(R.string.account_connecting, step.name), namedDeviceIcon(step.name), Tint.BLUE, actions.back, busy = true,
            footer = { TextAnswer(stringResource(R.string.action_cancel), actions.back) },
        )
        is JoinStep.Code -> AccountFrame(
            stringResource(R.string.account_code_question, step.name), deviceIcon(step.platform ?: devicePlatform(null, null, step.name)), Tint.GREEN, actions.back,
            busy = step.confirmed,
            footer = {
                TwoAnswers(
                    stringResource(R.string.pairing_codes_differ), actions.joinDiffer, stringResource(R.string.pairing_codes_match), actions.joinMatch, enabled = !step.confirmed,
                )
                useKey()
            },
        ) { PairingCode(step.code, quiet = step.confirmed) }
        is JoinStep.Answer -> AccountFrame(
            stringResource(R.string.account_answer_title, step.name), namedDeviceIcon(step.name), Tint.BLUE, actions.back, busy = true,
            footer = { TextAnswer(stringResource(R.string.action_cancel), actions.back) },
        )
        JoinStep.Check -> AccountFrame(
            stringResource(R.string.account_check_title), BridgeyIcons.VpnLock, Tint.BLUE, actions.back, detail = stringResource(R.string.account_check_detail),
            footer = { MainButton(stringResource(R.string.pairing_done), actions.close) },
        ) { QuestionCards(state, actions) }
        is JoinStep.Done -> AccountFrame(
            if (step.deviceOnly) stringResource(R.string.account_done_one, step.name) else stringResource(R.string.account_done_title),
            BridgeyIcons.CheckCircle, Tint.GREEN, actions.back,
            footer = { MainButton(stringResource(R.string.pairing_done), actions.joinDone) },
        )
        is JoinStep.Stopped -> AccountFrame(
            step.pairing?.let { pairingFailureText(it, step.name) } ?: problemText(step.problem, step.name).orEmpty(), BridgeyIcons.Error, Tint.NEUTRAL, actions.back,
            footer = {
                MainButton(stringResource(R.string.pairing_try_again), actions.joinAgain)
                useKey()
            },
        )
    }
}

/** One quiet answer across the page. */
@Composable
private fun TextAnswer(text: String, onClick: () -> Unit) = OutlinePillButton(text, null, onClick, Modifier.fillMaxWidth())

@Composable
private fun ApprovalPage(approval: Approval, state: AccountUiState, actions: AccountActions) {
    // The default; chosen again for every device.
    var scope by remember(approval.requestId, approval.peer?.deviceId) { mutableStateOf(AccountScope.ALL) }
    val named = approval.name.isNotEmpty()
    val title = if (named) stringResource(R.string.account_approve_title, approval.name) else stringResource(requestTitle(approval.platform))
    val icon = deviceIcon(approval.platform)
    when (approval.step) {
        ApprovalStep.ASKED -> AccountFrame(stringResource(requestTitle(approval.platform)), icon, Tint.BLUE, actions.back, footer = {
            TwoAnswers(stringResource(R.string.account_not_me), actions.notMe, stringResource(R.string.account_continue), actions.acceptRequest, warning = true)
        })
        ApprovalStep.CONNECTING -> AccountFrame(stringResource(requestTitle(approval.platform)), icon, Tint.BLUE, actions.back, busy = true, footer = {
            TextAnswer(stringResource(R.string.action_cancel), actions.back)
        })
        ApprovalStep.CODE -> AccountFrame(title, icon, Tint.BLUE, actions.back, busy = state.busy, footer = {
            Problem(state, actions)
            TwoAnswers(
                stringResource(R.string.account_not_me), actions.notMe, stringResource(R.string.pairing_codes_match), { actions.approveMatch(scope) },
                enabled = !state.busy, warning = true,
            )
        }) {
            PairingCode(approval.code)
            ScopeChoice(scope) { scope = it }
        }
        ApprovalStep.FINISHING -> AccountFrame(stringResource(R.string.account_finishing, approval.name), icon, Tint.BLUE, actions.back, busy = true) {
            if (approval.code.isNotEmpty()) PairingCode(approval.code, quiet = true)
        }
        ApprovalStep.QUESTION -> AccountFrame(title, icon, Tint.BLUE, actions.back, busy = state.busy, footer = {
            Problem(state, actions)
            TwoAnswers(
                stringResource(R.string.account_not_me), actions.notMe, stringResource(R.string.account_add), { actions.approveQuestion(scope) },
                enabled = !state.busy, warning = true,
            )
        }) { ScopeChoice(scope) { scope = it } }
        ApprovalStep.STOPPED -> AccountFrame(
            approval.pairing?.let { pairingFailureText(it, approval.name) } ?: problemText(approval.problem, approval.name).orEmpty(), BridgeyIcons.Error, Tint.NEUTRAL, actions.back,
            footer = { MainButton(stringResource(R.string.action_close), actions.closeApproval) },
        )
    }
}

private enum class Asking { LEAVE, DELETE }

@Composable
private fun ManagePage(state: AccountUiState, actions: AccountActions) {
    var removing by remember { mutableStateOf<AccountMember?>(null) }
    var asking by rememberSaveable { mutableStateOf<Asking?>(null) }
    val account = state.status.recovery != RecoveryState.NONE
    SettingsPage(stringResource(R.string.account_title), actions.back) {
        if (state.problem != null) item(key = "problem") {
            Column(Modifier.padding(start = 16.dp, end = 16.dp, top = 16.dp), horizontalAlignment = Alignment.CenterHorizontally) { Problem(state, actions) }
        }
        if (state.deleted != null || state.again.isNotEmpty()) item(key = "questions") { QuestionCards(state, actions, Modifier.padding(start = 16.dp, end = 16.dp, top = 16.dp)) }
        if (state.status.full) item(key = "full") {
            RowGroup(Modifier.padding(top = 16.dp)) {
                row { shape ->
                    ListRow(shape, stringResource(R.string.account_full), null, BridgeyIcons.Error, Tint.NEUTRAL, searchable = false) {
                        if (state.signedIn != null) TonalPillButton(stringResource(R.string.account_full_key), actions.openEnterKey)
                    }
                }
            }
        }
        copyLine(state)?.let { (text, button) ->
            item(key = "copy") {
                RowGroup(Modifier.padding(top = 16.dp)) {
                    row { shape ->
                        ListRow(shape, stringResource(text), null, BridgeyIcons.Cloud, Tint.NEUTRAL, searchable = false) {
                            TonalPillButton(stringResource(button), { actions.copyProblem(state.boxProblem!!) })
                        }
                    }
                }
            }
        }
        if (state.conflict) item(key = "conflict") {
            RowGroup(Modifier.padding(top = 16.dp)) { row { shape -> ListRow(shape, stringResource(R.string.account_conflict), null, BridgeyIcons.Error, Tint.NEUTRAL, searchable = false) } }
        }
        item(key = "devices.label") { SectionLabel(stringResource(R.string.account_devices), Modifier.padding(top = 20.dp, bottom = 8.dp)) }
        item(key = "devices") {
            RowGroup { state.members.sortedByDescending { it.self }.forEach { member -> row { shape -> MemberRow(shape, member, state) { if (member.self) asking = Asking.LEAVE else removing = member } } } }
        }
        state.doubles.forEach { double ->
            item(key = "double.${double.entry}") {
                RowGroup(Modifier.padding(top = 16.dp)) {
                    row { shape ->
                        ListRow(shape, doubleTitle(LocalContext.current, double.name, double.addedByName), null, deviceIcon(double.platform), Tint.NEUTRAL, searchable = false) {
                            TonalPillButton(stringResource(R.string.account_remove), { actions.remove(RemoveTarget.Double(double.entry)) }, tint = Tint.NEUTRAL)
                        }
                    }
                    // Whoever added it is the one to look at.
                    state.members.firstOrNull { it.deviceId == double.addedBy && !it.self }?.let { adder ->
                        row { shape ->
                            ListRow(
                                shape, stringResource(R.string.account_remove_named, adder.name), null, deviceIcon(adder.platform), Tint.NEUTRAL,
                                onClick = { removing = adder }, searchable = false,
                            ) { Chevron() }
                        }
                    }
                }
            }
        }
        state.departures.forEach { gone ->
            item(key = "left.${gone.deviceId}") {
                RowGroup(Modifier.padding(top = 16.dp)) {
                    row { shape ->
                        ListRow(
                            shape, stringResource(R.string.account_left, gone.name, gone.brought.joinToString(", ") { it.name }), null, namedDeviceIcon(gone.name), Tint.NEUTRAL,
                            searchable = false,
                        )
                    }
                    gone.brought.forEach { device ->
                        row { shape ->
                            ListRow(shape, device.name, null, namedDeviceIcon(device.name), Tint.NEUTRAL, searchable = false) {
                                TonalPillButton(stringResource(R.string.account_keep), { actions.keepBrought(device.deviceId) }, label = stringResource(R.string.account_keep_named, device.name))
                                TonalPillButton(
                                    stringResource(R.string.account_remove), { removing = device }, Modifier.padding(start = 8.dp), tint = Tint.NEUTRAL,
                                    label = stringResource(R.string.account_remove_named, device.name),
                                )
                            }
                        }
                    }
                }
            }
        }
        val others = state.unlisted.filter { it.peer.deviceId !in state.clashes }
        if (others.isNotEmpty()) {
            item(key = "unlisted.label") { SectionLabel(stringResource(R.string.account_unlisted), Modifier.padding(top = 20.dp, bottom = 8.dp)) }
            item(key = "unlisted") { RowGroup { others.forEach { paired -> row { shape -> UnlistedRow(shape, paired, state, actions) } } } }
        }
        if (state.following.isNotEmpty()) item(key = "following") {
            RowGroup(Modifier.padding(top = 20.dp)) {
                state.following.values.forEach { name -> row { shape -> ListRow(shape, name, stringResource(R.string.account_asked), namedDeviceIcon(name), Tint.NEUTRAL, searchable = false) } }
            }
        }
        item(key = "account") {
            RowGroup(Modifier.padding(top = 20.dp)) {
                if (account) row { shape ->
                    ListRow(shape, stringResource(R.string.account_new_key), null, BridgeyIcons.Key, Tint.PURPLE, onClick = actions.newKey, searchable = false) { Chevron() }
                }
                if (state.service && !account) row { shape -> ListRow(shape, stringResource(R.string.account_make), null, BridgeyIcons.Add, Tint.BLUE, onClick = actions.makeAccount, searchable = false) { Chevron() } }
                row { shape -> ListRow(shape, stringResource(R.string.account_save_copy), null, BridgeyIcons.Download, Tint.BLUE, onClick = actions.saveCopy, searchable = false) }
                row { shape -> ListRow(shape, stringResource(R.string.account_stored), null, BridgeyIcons.Shield, Tint.GREEN, onClick = actions.openStored, searchable = false) { Chevron() } }
                val signedIn = state.signedIn
                if (signedIn != null) {
                    row { shape -> ListRow(shape, stringResource(R.string.account_sign_out), signedIn.email.ifEmpty { null }, BridgeyIcons.PowerSettingsNew, Tint.NEUTRAL, onClick = actions.signOut, searchable = false) }
                    row { shape -> ListRow(shape, stringResource(R.string.account_delete), null, BridgeyIcons.Delete, Tint.NEUTRAL, onClick = { asking = Asking.DELETE }, searchable = false) }
                } else if (state.service && account) {
                    row { shape -> ListRow(shape, stringResource(R.string.account_sign_in), null, BridgeyIcons.Lock, Tint.BLUE, onClick = actions.makeAccount, searchable = false) { Chevron() } }
                }
            }
        }
    }
    removing?.let { member ->
        Question(
            stringResource(R.string.account_remove_title, member.name), stringResource(R.string.account_remove_body), stringResource(R.string.account_remove),
            onYes = { actions.remove(RemoveTarget.Device(member.deviceId)) }, onClose = { removing = null },
        )
    }
    when (asking) {
        Asking.LEAVE -> Question(
            stringResource(R.string.account_leave_title), stringResource(R.string.account_leave_body), stringResource(R.string.account_remove),
            onYes = actions.leave, onClose = { asking = null },
        )
        Asking.DELETE -> DeleteQuestion(google = state.signedIn?.google == true, actions.delete) { asking = null }
        null -> Unit
    }
}

private fun copyLine(state: AccountUiState): Pair<Int, Int>? = when (state.boxProblem) {
    BoxProblem.GONE -> R.string.account_copy_gone to R.string.account_copy_make
    BoxProblem.OTHER_LIST -> R.string.account_copy_other to R.string.account_sign_out
    BoxProblem.CANNOT_OPEN -> R.string.account_copy_unreadable to R.string.account_check_again
    BoxProblem.WENT_BACK -> R.string.account_copy_back to R.string.account_check_again
    BoxProblem.REPLACE -> R.string.account_copy_old to R.string.account_copy_replace
    BoxProblem.SIGN_IN -> R.string.account_copy_sign_in to R.string.account_sign_in
    null -> null
}

@Composable
private fun MemberRow(shape: androidx.compose.ui.graphics.Shape, member: AccountMember, state: AccountUiState, onRemove: () -> Unit) {
    val clash = member.deviceId in state.clashes
    val by = member.addedByName?.takeIf { member.addedBy != member.deviceId }
    val detail = when {
        clash -> stringResource(R.string.account_pair_again)
        member.self && state.status.unconfirmed -> stringResource(R.string.account_unconfirmed)
        member.self -> stringResource(R.string.account_this_phone)
        by != null && member.adderLeft -> stringResource(R.string.account_adder_left, by)
        by != null -> stringResource(R.string.account_added_by, by)
        else -> null
    }
    ListRow(shape, member.name, detail, deviceIcon(member.platform), Tint.BLUE, detailWarning = clash, searchable = false) {
        TonalPillButton(stringResource(R.string.account_remove), onRemove, tint = Tint.NEUTRAL, label = stringResource(R.string.account_remove_named, member.name))
    }
}

/** Paired here and not on the list: Add, or where that stands. */
@Composable
private fun UnlistedRow(shape: androidx.compose.ui.graphics.Shape, paired: AccountPaired, state: AccountUiState, actions: AccountActions) {
    val id = paired.peer.deviceId
    val detail = when (id) {
        in state.checking -> stringResource(R.string.account_checking)
        in state.asked -> stringResource(R.string.account_asked)
        else -> null
    }
    ListRow(shape, paired.peer.name, detail, deviceIcon(paired.peer.platform), Tint.NEUTRAL, searchable = false) {
        if (detail == null) TonalPillButton(stringResource(R.string.account_add), { actions.add(id) }, label = stringResource(R.string.account_approve_title, paired.peer.name))
    }
}

/** A choice that cannot be taken back. */
@Composable
private fun Question(title: String, body: String, yes: String, onYes: () -> Unit, onClose: () -> Unit) {
    AlertDialog(
        onDismissRequest = onClose, title = { Text(title) }, text = { Text(body) },
        confirmButton = { TextButton(onClick = { onClose(); onYes() }) { Text(yes, color = BridgeyTheme.colors.warn) } },
        dismissButton = { TextButton(onClick = onClose) { Text(stringResource(R.string.action_cancel)) } },
    )
}

@Composable
private fun DeleteQuestion(google: Boolean, onYes: (String?) -> Unit, onClose: () -> Unit) {
    var password by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onClose, title = { Text(stringResource(R.string.account_delete_title)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.account_delete_body))
                if (!google) AccountField(password, { password = it }, R.string.account_password, PasswordKeyboard, hidden = true)
            }
        },
        confirmButton = {
            TextButton(onClick = { onClose(); onYes(if (google) null else password) }, enabled = google || password.isNotEmpty()) {
                Text(stringResource(if (google) R.string.account_delete_browser else R.string.account_delete), color = BridgeyTheme.colors.warn)
            }
        },
        dismissButton = { TextButton(onClick = onClose) { Text(stringResource(R.string.action_cancel)) } },
    )
}
