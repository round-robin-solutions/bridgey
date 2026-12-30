package dev.bridgey.android.ui

import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import dev.bridgey.android.R
import dev.bridgey.android.account.AccountProblem
import dev.bridgey.android.account.AccountScope
import dev.bridgey.android.ui.motion.LocalMotion
import dev.bridgey.android.ui.theme.BridgeyTheme
import dev.bridgey.android.ui.theme.BridgeyType
import dev.bridgey.android.ui.theme.OnBand
import dev.bridgey.android.ui.theme.ScreenBackdrop

/** An account page: the icon and one heading on the band, what it holds, and its buttons at the bottom. */
@Composable
internal fun AccountFrame(
    title: String,
    icon: ImageVector,
    tint: Tint,
    /** Null: the page has only one way on. */
    onBack: (() -> Unit)?,
    detail: String? = null,
    busy: Boolean = false,
    footer: (@Composable ColumnScope.() -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit = {},
) {
    val density = LocalDensity.current
    var headerHeight by remember { mutableStateOf(260.dp) }
    val colors = BridgeyTheme.colors
    ScreenBackdrop(bandHeight = headerHeight) {
        Column(Modifier.fillMaxSize().imePadding()) {
            Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()), horizontalAlignment = Alignment.CenterHorizontally) {
                OnBand {
                    Column(
                        Modifier.fillMaxWidth().onSizeChanged { headerHeight = with(density) { it.height.toDp() } }.padding(bottom = 28.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        if (onBack != null) PageBar(null, onBack) else Box(Modifier.statusBarsPadding().height(56.dp))
                        IconTile(icon, tint, size = 56.dp, corner = 18.dp, iconSize = 30.dp)
                        Text(
                            title, style = BridgeyType.deviceName, color = BridgeyTheme.colors.onSurface, textAlign = TextAlign.Center,
                            modifier = Modifier.capWidth().padding(start = 28.dp, end = 28.dp, top = 16.dp).semantics { heading(); liveRegion = LiveRegionMode.Polite },
                        )
                        if (detail != null) {
                            Text(
                                detail, style = BridgeyType.bodyText, color = BridgeyTheme.colors.onSurfaceVariant, textAlign = TextAlign.Center,
                                modifier = Modifier.capWidth().padding(start = 28.dp, end = 28.dp, top = 8.dp),
                            )
                        }
                    }
                }
                Column(
                    Modifier.capWidth().fillMaxWidth().padding(horizontal = 16.dp, vertical = 20.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    content = content,
                )
            }
            // Its place is kept, so nothing moves when work starts.
            Box(Modifier.fillMaxWidth().height(4.dp)) { if (busy) Working() }
            if (footer != null) {
                Column(
                    Modifier.fillMaxWidth().background(colors.background).navigationBarsPadding().padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    content = footer,
                )
            }
        }
    }
}

/** A bar while something is under way; still when motion is reduced. */
@Composable
internal fun Working(modifier: Modifier = Modifier) {
    val colors = BridgeyTheme.colors
    val bar = modifier.fillMaxWidth().height(4.dp)
    if (LocalMotion.current.moves) {
        LinearProgressIndicator(modifier = bar, color = colors.primary, trackColor = colors.surface3, strokeCap = StrokeCap.Round)
    } else {
        LinearProgressIndicator(progress = { 0.5f }, modifier = bar, color = colors.primary, trackColor = colors.surface3, strokeCap = StrokeCap.Round, drawStopIndicator = {})
    }
}

/** What went wrong, spoken when it appears. */
@Composable
internal fun ProblemText(text: String?, modifier: Modifier = Modifier) {
    if (text != null) {
        Text(
            text, style = BridgeyType.bodyText, color = BridgeyTheme.colors.warn, textAlign = TextAlign.Center,
            modifier = modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite },
        )
    }
}

@Composable
internal fun problemText(problem: AccountProblem?, name: String = ""): String? = problem?.let { stringResource(problemRes(it), name) }

@StringRes
private fun problemRes(problem: AccountProblem): Int = when (problem) {
    AccountProblem.OFFLINE -> R.string.account_problem_offline
    AccountProblem.SERVER -> R.string.account_problem_server
    AccountProblem.SIGN_IN_AGAIN -> R.string.account_problem_signed_out
    AccountProblem.OTHER_ACCOUNT -> R.string.account_problem_other_account
    AccountProblem.SIGNED_OUT -> R.string.account_problem_signed_out
    AccountProblem.WRONG_PASSWORD -> R.string.account_problem_password
    AccountProblem.WRONG_CODE -> R.string.account_problem_code
    AccountProblem.CHECK_DETAILS -> R.string.account_problem_details
    AccountProblem.SLOW_DOWN -> R.string.account_problem_slow
    AccountProblem.EMAILS_USED_UP -> R.string.account_problem_emails
    AccountProblem.SIGN_UP_CLOSED -> R.string.account_problem_closed
    AccountProblem.WEB_ONLY -> R.string.account_problem_web
    AccountProblem.GOOGLE_STOPPED -> R.string.account_problem_google
    AccountProblem.NO_LOCK -> R.string.account_problem_lock
    AccountProblem.NEEDS_CONNECT -> R.string.account_problem_connect
    AccountProblem.KEY_LENGTH -> R.string.account_problem_key_length
    AccountProblem.KEY_CHARACTERS -> R.string.account_problem_key_characters
    AccountProblem.KEY_CHECK -> R.string.account_problem_key_check
    AccountProblem.WRONG_KEY -> R.string.account_problem_key_wrong
    AccountProblem.CANNOT_OPEN -> R.string.account_problem_open
    AccountProblem.EXPIRED -> R.string.account_problem_expired
    AccountProblem.DECLINED -> R.string.account_problem_declined
    AccountProblem.NO_ANSWER -> R.string.account_problem_no_answer
    AccountProblem.REQUEST_WAITING -> R.string.account_problem_waiting
    AccountProblem.REQUESTS_BLOCKED -> R.string.account_problem_blocked
    AccountProblem.NOT_ON_A_LIST -> R.string.account_problem_not_listed
    AccountProblem.NOTHING_YET -> R.string.account_nothing_title
    AccountProblem.OTHER_LIST -> R.string.account_problem_other_list
    AccountProblem.FULL -> R.string.account_problem_full
    AccountProblem.TOO_MANY -> R.string.account_problem_too_many
    AccountProblem.NOT_CONNECTED -> R.string.account_problem_not_connected
    AccountProblem.REMOVE_FIRST -> R.string.account_problem_remove_first
    AccountProblem.NEWER -> R.string.account_problem_newer
    AccountProblem.STATE -> R.string.account_problem_state
    AccountProblem.FAILED -> R.string.account_problem_failed
}

/** Continue with Google or Tailscale: its mark, in its own colours or the text's. */
@Composable
internal fun ProviderButton(@StringRes text: Int, @DrawableRes mark: Int, tinted: Boolean, enabled: Boolean, onClick: () -> Unit) {
    val colors = BridgeyTheme.colors
    Row(
        Modifier.fillMaxWidth().heightIn(min = 52.dp).clip(RoundedCornerShape(26.dp)).background(colors.surface1)
            .border(1.dp, colors.outline, RoundedCornerShape(26.dp))
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick).padding(horizontal = 20.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterHorizontally),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(painterResource(mark), contentDescription = null, tint = if (tinted) colors.onSurface else Color.Unspecified, modifier = Modifier.size(20.dp))
        Text(stringResource(text), style = BridgeyType.button, color = colors.onSurface)
    }
}

@Composable
internal fun AccountField(
    value: String,
    onChange: (String) -> Unit,
    @StringRes label: Int,
    keyboard: KeyboardOptions = KeyboardOptions.Default,
    hidden: Boolean = false,
    error: String? = null,
    onDone: () -> Unit = {},
) {
    OutlinedTextField(
        value = value, onValueChange = onChange, label = { Text(stringResource(label)) }, singleLine = true, isError = error != null,
        supportingText = error?.let { { Text(it) } },
        visualTransformation = if (hidden) PasswordVisualTransformation() else VisualTransformation.None,
        keyboardOptions = keyboard, keyboardActions = KeyboardActions(onDone = { onDone() }),
        shape = RoundedCornerShape(16.dp), colors = bridgeyTextFieldColors(), modifier = Modifier.fillMaxWidth(),
    )
}

internal val EmailKeyboard = KeyboardOptions(keyboardType = KeyboardType.Email, autoCorrectEnabled = false)
internal val PasswordKeyboard = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false)

/** A quiet button that is only its words. */
@Composable
internal fun LinkButton(text: String, onClick: () -> Unit, modifier: Modifier = Modifier) {
    Box(
        modifier.heightIn(min = 48.dp).clip(RoundedCornerShape(24.dp)).clickable(role = Role.Button, onClick = onClick).padding(horizontal = 16.dp),
        contentAlignment = Alignment.Center,
    ) { Text(text, style = BridgeyType.label, color = BridgeyTheme.colors.primary, textAlign = TextAlign.Center) }
}

/** A page's main button. */
@Composable
internal fun MainButton(text: String, onClick: () -> Unit, enabled: Boolean = true) =
    GradientButton(text, null, onClick, Modifier.fillMaxWidth(), enabled = enabled, height = 52.dp)

/** Two answers side by side, or one above the other with large text. [warning] marks the one on the left. */
@Composable
internal fun TwoAnswers(first: String, onFirst: () -> Unit, second: String, onSecond: () -> Unit, enabled: Boolean = true, warning: Boolean = false) {
    val colors = BridgeyTheme.colors
    @Composable
    fun quiet(modifier: Modifier) = Box(
        modifier.heightIn(min = 52.dp).clip(RoundedCornerShape(26.dp)).background(colors.surface1).border(1.dp, colors.outline, RoundedCornerShape(26.dp))
            .clickable(role = Role.Button, onClick = onFirst).padding(horizontal = 12.dp, vertical = 12.dp),
        contentAlignment = Alignment.Center,
    ) { Text(first, style = BridgeyType.button, color = if (warning) colors.warn else colors.onSurface, textAlign = TextAlign.Center) }
    if (largeText()) {
        MainButton(second, onSecond, enabled)
        quiet(Modifier.fillMaxWidth())
    } else {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            quiet(Modifier.weight(1f))
            GradientButton(second, null, onSecond, Modifier.weight(1f), enabled = enabled, height = 52.dp)
        }
    }
}

/** All my devices, or Only this phone. */
@Composable
internal fun ScopeChoice(scope: AccountScope, onChange: (AccountScope) -> Unit) {
    val colors = BridgeyTheme.colors
    @Composable
    fun choice(value: AccountScope, @StringRes label: Int, modifier: Modifier) {
        val on = value == scope
        Box(
            modifier.heightIn(min = 48.dp).clip(RoundedCornerShape(24.dp)).background(if (on) colors.tintBlue else colors.surface1)
                .selectable(on, role = Role.RadioButton) { onChange(value) }.padding(horizontal = 12.dp, vertical = 10.dp),
            contentAlignment = Alignment.Center,
        ) { Text(stringResource(label), style = BridgeyType.label, color = if (on) colors.onTintBlue else colors.onSurfaceVariant, textAlign = TextAlign.Center) }
    }
    if (largeText()) {
        Column(Modifier.fillMaxWidth().selectableGroup(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            choice(AccountScope.ALL, R.string.account_scope_all, Modifier.fillMaxWidth())
            choice(AccountScope.DEVICE, R.string.account_scope_one, Modifier.fillMaxWidth())
        }
    } else {
        Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(26.dp)).background(colors.surface1).padding(4.dp).selectableGroup()) {
            choice(AccountScope.ALL, R.string.account_scope_all, Modifier.weight(1f))
            choice(AccountScope.DEVICE, R.string.account_scope_one, Modifier.weight(1f))
        }
    }
}
