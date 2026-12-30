package dev.bridgey.android.ui

import android.app.Application
import android.content.ComponentName
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.test.core.app.ActivityScenario
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import com.github.takahirom.roborazzi.captureScreenRoboImage
import dev.bridgey.android.account.AccountMember
import dev.bridgey.android.account.AccountPage
import dev.bridgey.android.account.AccountPaired
import dev.bridgey.android.account.AccountPeer
import dev.bridgey.android.account.AccountPhase
import dev.bridgey.android.account.AccountProblem
import dev.bridgey.android.account.AccountStatus
import dev.bridgey.android.account.AccountUiState
import dev.bridgey.android.account.AccountWay
import dev.bridgey.android.account.Approval
import dev.bridgey.android.account.ApprovalStep
import dev.bridgey.android.account.BoxProblem
import dev.bridgey.android.account.CopyFrom
import dev.bridgey.android.account.DeletedCopy
import dev.bridgey.android.account.Departure
import dev.bridgey.android.account.JoinStep
import dev.bridgey.android.account.RecoveryState
import dev.bridgey.android.account.RemoveTarget
import dev.bridgey.android.account.SignedCall
import dev.bridgey.android.account.SignedIn
import dev.bridgey.android.ui.theme.BridgeyTheme
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** The account pages, light and dark and in Russian. PNGs are written only with -Pscreenshots=<dir>. */
@OptIn(ExperimentalRoborazziApi::class)
@RunWith(AndroidJUnit4::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], application = Application::class, qualifiers = "w412dp-h915dp-port-xxhdpi")
class AccountScreenshotTest {
    private val at = 1_798_600_000_000L
    private val phone = AccountMember("p", "kp", "Pixel 10", "android", at, self = true)
    private val mac = AccountMember("m", "km", "Work MacBook", "macos", at, addedBy = "p", entry = "e1")
    private val tablet = AccountMember("t", "kt", "Tablet", "android", at, addedBy = "m")
    private val macPeer = AccountPeer("m", "km", "Work MacBook", "macos")
    private val deleted = DeletedCopy("9", at, listOf("Pixel 10", "Work MacBook"), SignedCall("POST", "", "", "", ""))
    private val desk = AccountPaired(AccountPeer("d", "kd", "Desk PC", "windows"), connected = true, shows = false, restricted = false)
    private val on = AccountUiState(
        available = true, service = true, status = AccountStatus(AccountPhase.ON, setOf(AccountWay.ACCOUNT), at, RecoveryState.SET),
        signedIn = SignedIn("asha@example.com", google = false), members = listOf(phone, mac), paired = listOf(desk),
    )
    private val off = AccountUiState(available = true, service = true)
    private fun join(step: JoinStep) = off.copy(pages = listOf(AccountPage.Join(step)), signedIn = on.signedIn, paired = listOf(desk))

    private val pages = mapOf(
        "start" to off,
        "start-tailscale-only" to off.copy(service = false),
        "restore" to off.copy(restoring = true, problem = AccountProblem.WRONG_PASSWORD),
        "key" to off.copy(pages = listOf(AccountPage.NewKey("7K2M-Q9XR-4TBV-H3WN-8PDC-J5FY-6ZGA"))),
        "key-restore" to off.copy(pages = listOf(AccountPage.Restore(listOf(phone, mac), emptyList(), at))),
        "tailscale-missing" to off.copy(pages = listOf(AccountPage.TailscaleMissing)),
        "join-looking" to join(JoinStep.Looking),
        "join-code" to join(JoinStep.Code("Work MacBook", "macos", "482913", "t", confirmed = false)),
        "join-stopped" to join(JoinStep.Stopped(AccountProblem.NO_ANSWER)),
        "approve-code" to on.copy(approval = Approval(ApprovalStep.CODE, "r", platform = "macos", name = "MacBook Air", code = "605271", token = "t")),
        "manage" to on,
        "manage-full" to on.copy(status = on.status.copy(full = true), following = mapOf("t" to "Tablet")),
        "key-save" to on.copy(status = on.status.copy(recovery = RecoveryState.UNSAVED)),
        "key-present" to on.copy(pages = listOf(AccountPage.PresentKey)),
        "starts-again" to on.copy(pages = listOf(AccountPage.StartsAgain)),
        "start-clean" to off.copy(pages = listOf(AccountPage.StartClean(listOf(mac), listOf(tablet), CopyFrom.NOW, keep = setOf("e1")))),
        "brought" to on.copy(pages = listOf(AccountPage.Brought(RemoveTarget.Device("m"), "Work MacBook", listOf(tablet), unlockedAt = 0L))),
        "sign-out-others" to on.copy(pages = listOf(AccountPage.SignOutOthers)),
        "sign-in-again" to on.copy(pages = listOf(AccountPage.SignInAgain(google = false))),
        "manage-questions" to on.copy(again = listOf(macPeer), deleted = deleted),
        "manage-second-device" to on.copy(
            boxProblem = BoxProblem.REPLACE, departures = listOf(Departure("o", "Old phone", listOf(tablet))),
            doubles = listOf(mac.copy(key = "other", entry = "e9", addedBy = "m", addedByName = "Work MacBook")),
        ),
        "started-again" to on.copy(pages = listOf(AccountPage.StartedAgain(macPeer))),
        "copy-deleted" to on.copy(pages = listOf(AccountPage.Deleted(deleted))),
    )

    @Before
    fun setUp() {
        val context = ApplicationProvider.getApplicationContext<Application>()
        shadowOf(context.packageManager).addActivityIfNotPresent(ComponentName(context, ComponentActivity::class.java))
    }

    private fun captureAll(suffix: String) = pages.forEach { (name, state) ->
        ActivityScenario.launch(ComponentActivity::class.java).use { scenario ->
            scenario.onActivity { activity ->
                activity.enableEdgeToEdge()
                activity.setContent { BridgeyTheme { AccountScreen(state, AccountActions(), nearby = listOf(AccountNearby("n", "Office Mac", "macos"))) } }
                val density = activity.resources.displayMetrics.density
                ViewCompat.dispatchApplyWindowInsets(
                    activity.window.decorView,
                    WindowInsetsCompat.Builder()
                        .setInsets(WindowInsetsCompat.Type.statusBars(), Insets.of(0, (40 * density).toInt(), 0, 0))
                        .setInsets(WindowInsetsCompat.Type.navigationBars(), Insets.of(0, 0, 0, (24 * density).toInt()))
                        .build(),
                )
            }
            repeat(3) { shadowOf(Looper.getMainLooper()).idle() }
            captureScreenRoboImage("${System.getProperty("bridgey.screenshots") ?: "build/outputs/roborazzi"}/account-$name-$suffix.png")
        }
    }

    @Test fun light() = captureAll("light")

    @Test fun dark() {
        RuntimeEnvironment.setQualifiers("+night")
        captureAll("dark")
    }

    @Test fun russianWithLargeText() {
        RuntimeEnvironment.setQualifiers("+ru")
        RuntimeEnvironment.setFontScale(1.3f)
        captureAll("ru-large")
    }
}
