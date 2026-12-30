package dev.bridgey.android.ui

import android.app.Activity
import android.app.KeyguardManager
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.bridgey.android.R
import dev.bridgey.android.account.AccountController
import dev.bridgey.android.account.AccountPage
import dev.bridgey.android.account.AccountWay
import dev.bridgey.android.account.BoxProblem
import dev.bridgey.android.account.JoinStep
import dev.bridgey.android.account.LockAnswer
import dev.bridgey.android.account.restartedTitle
import dev.bridgey.android.ownCopy
import dev.bridgey.android.webLinkIntent
import java.io.IOException

/** Route.Account: the controller's state on the account pages. [onClose] leaves them. */
@Composable
internal fun AccountRoute(controller: AccountController, nearby: List<AccountNearby>, onAskNearby: (String) -> Unit, onClose: () -> Unit) {
    val context = LocalContext.current
    val state by controller.state.collectAsStateWithLifecycle()
    val (_, tailscale) = rememberTailscaleSetup()
    val key = (state.page as? AccountPage.NewKey)?.key
    val pdfTitle = stringResource(R.string.account_key_field)
    fun toast(text: Int) = android.widget.Toast.makeText(context, context.getString(text), android.widget.Toast.LENGTH_SHORT).show()
    val pdf = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/pdf")) { uri ->
        if (uri != null && key != null) {
            val saved = runCatching { context.contentResolver.openOutputStream(uri)?.use { writeRecoveryPdf(it, pdfTitle, key) } ?: throw IOException("closed") }.isSuccess
            toast(if (saved) R.string.account_copy_saved else R.string.account_problem_failed)
        }
    }
    val copy = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/json")) { uri ->
        if (uri != null) controller.saveCopy { bytes -> context.contentResolver.openOutputStream(uri)?.use { it.write(bytes) } ?: throw IOException("closed") }
    }
    fun back() {
        if (!controller.back()) onClose()
    }
    PageBackHandler(enabled = state.pages.isNotEmpty() || state.approval != null || state.invitation != null || state.keyFirst, onBack = ::back)
    LaunchedEffect(controller) { controller.loadOffer() }
    LifecycleResumeEffect(controller) {
        controller.resumed()
        onPauseOrDispose { }
    }
    AccountScreen(
        state = state,
        nearby = nearby,
        actions = AccountActions(
            back = ::back,
            close = onClose,
            google = controller::google,
            tailscale = controller::continueWithTailscale,
            openTailscale = tailscale.open,
            create = controller::createAccount,
            signIn = controller::signInWith,
            openSignIn = controller::openSignIn,
            openReset = controller::openReset,
            reset = controller::resetPassword,
            verify = controller::verify,
            sendAgain = controller::sendCodeAgain,
            openStored = controller::openStored,
            joinTailscale = { controller.joinOthers(AccountWay.TAILSCALE) },
            startTailscale = { controller.startHere(AccountWay.TAILSCALE) },
            startAccount = { controller.startHere(AccountWay.ACCOUNT) },
            // Marked as Bridgey's own copy and as sensitive, so it is not sent to other devices, kept in the history or previewed.
            copyKey = { text ->
                context.getSystemService(ClipboardManager::class.java).setPrimaryClip(ownCopy(text, sensitive = true))
                toast(R.string.account_key_copied)
            },
            savePdf = { pdf.launch("bridgey-recovery-key.pdf") },
            keySaved = controller::recoverySaved,
            openEnterKey = controller::openEnterKey,
            enterKey = controller::enterKey,
            showKey = controller::showKey,
            replaceKey = controller::replaceKey,
            openStartsAgain = controller::openStartsAgain,
            startAgain = controller::startListAgain,
            openStartClean = controller::openStartClean,
            keepEntry = controller::keepEntry,
            restore = controller::acceptRestore,
            askPaired = controller::askPaired,
            askNearby = onAskNearby,
            joinMatch = controller::confirmJoin,
            joinDiffer = controller::rejectJoin,
            joinAgain = controller::joinAgain,
            // From the welcome screen, setup goes on with the devices back.
            joinDone = {
                val restoring = state.restoring
                controller.finishJoin()
                if (restoring || (state.page as? AccountPage.Join)?.step.let { it is JoinStep.Done && it.deviceOnly }) onClose()
            },
            acceptRequest = controller::acceptRequest,
            notMe = controller::notMe,
            approveMatch = controller::codesMatch,
            approveQuestion = controller::answerQuestion,
            closeApproval = controller::closeApproval,
            answerInvitation = controller::answerInvitation,
            openAgain = controller::openAgain,
            answerAgain = controller::answerAgain,
            openDeleted = controller::openDeleted,
            add = controller::addPaired,
            remove = controller::remove,
            keepBrought = controller::keepBrought,
            stayBrought = controller::stayBrought,
            removeBrought = controller::removeWithBrought,
            signOutOthers = controller::signOutOthers,
            skipSignOut = controller::skipSignOut,
            confirmSignIn = controller::confirmSignIn,
            confirmGoogle = controller::confirmGoogle,
            putBack = controller::putBack,
            leaveDeleted = controller::leaveDeleted,
            leave = controller::leave,
            newKey = controller::openNewKey,
            makeAccount = controller::openMakeAccount,
            saveCopy = { copy.launch("bridgey-account.json") },
            signOut = controller::signOut,
            delete = controller::deleteAccount,
            copyProblem = { problem ->
                when (problem) {
                    BoxProblem.GONE -> controller.makeNewCopy()
                    BoxProblem.OTHER_LIST -> controller.signOut()
                    BoxProblem.REPLACE -> controller.replaceCopy()
                    BoxProblem.SIGN_IN -> controller.signInForCopy()
                    else -> controller.checkCopy()
                }
            },
            openSecurity = { runCatching { context.startActivity(Intent(Settings.ACTION_SECURITY_SETTINGS)) } },
        ),
    )
}

/** Android's screen lock when the core needs a yes, the browser for Google, and what is asked wherever Bridgey is open. */
@Composable
internal fun AccountHostEffects(controller: AccountController) {
    val context = LocalContext.current
    val state by controller.state.collectAsStateWithLifecycle()
    val asked by controller.lockRequest.collectAsStateWithLifecycle()
    // Android may make the activity again while its lock is in front: ask once.
    var showing by rememberSaveable { mutableStateOf(false) }
    val lock = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        showing = false
        controller.lockAnswered(if (result.resultCode == Activity.RESULT_OK) LockAnswer.UNLOCKED else LockAnswer.REFUSED)
    }
    LaunchedEffect(asked) {
        if (asked == null || showing) return@LaunchedEffect
        val intent = lockIntent(context)
        if (intent == null) return@LaunchedEffect controller.lockAnswered(LockAnswer.NO_LOCK)
        showing = true
        runCatching { lock.launch(intent) }.onFailure {
            showing = false
            controller.lockAnswered(LockAnswer.REFUSED)
        }
    }
    LaunchedEffect(controller) {
        controller.browse.collect { url ->
            if (runCatching { context.startActivity(webLinkIntent(url)) }.isFailure) {
                android.widget.Toast.makeText(context, R.string.quick_no_browser, android.widget.Toast.LENGTH_SHORT).show()
            }
        }
    }
    state.restartedBy?.let { by ->
        AlertDialog(
            onDismissRequest = controller::closeRestarted,
            title = { Text(restartedTitle(context, by)) },
            text = { Text(stringResource(R.string.account_restarted_detail)) },
            confirmButton = { TextButton(onClick = controller::closeRestarted) { Text(stringResource(R.string.action_close)) } },
        )
    }
}

/** The phone's own lock screen: PIN, pattern, password or fingerprint. Null when the phone has none. */
private fun lockIntent(context: Context): Intent? {
    val keyguard = context.getSystemService(KeyguardManager::class.java)?.takeIf { it.isDeviceSecure } ?: return null
    // One call that works on every Android this app runs on; its replacement needs three different ones.
    @Suppress("DEPRECATION")
    return keyguard.createConfirmDeviceCredentialIntent(context.getString(R.string.account_title), null)
}
