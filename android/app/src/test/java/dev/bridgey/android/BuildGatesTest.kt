package dev.bridgey.android

import android.app.Application
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import dev.bridgey.android.account.accountAdvertised
import dev.bridgey.android.setup.PermissionCatalog
import dev.bridgey.android.setup.PermissionFacts
import dev.bridgey.android.setup.PermissionKind
import dev.bridgey.android.setup.SetupFeatures
import dev.bridgey.android.setup.SetupQuestions
import dev.bridgey.android.setup.SetupBundles
import dev.bridgey.android.setup.SetupTyped
import dev.bridgey.android.setup.SetupSummary
import dev.bridgey.android.setup.SetupState
import dev.bridgey.android.setup.SummaryItem
import dev.bridgey.android.setup.Answers
import dev.bridgey.android.setup.SetupFlow
import dev.bridgey.android.setup.SetupSetting
import dev.bridgey.android.sync.SyncUiState
import dev.bridgey.android.ui.SettingsCard
import dev.bridgey.android.ui.SettingsSection
import dev.bridgey.android.ui.cardsOn
import dev.bridgey.android.ui.sampleSettingsState
import dev.bridgey.android.ui.search.SearchDevice
import dev.bridgey.android.ui.search.SettingsSearchRegistry
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.assertThrows
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config

/** Runs in Debug, Play and QA: saved settings cannot restore a feature absent from this build. */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = Application::class)
class BuildGatesTest {
    private val context: Context get() = ApplicationProvider.getApplicationContext()
    private val play: Boolean get() = BuildConfig.BUILD_TYPE == "play"

    @Before
    fun clear() {
        listOf("bridgey.settings", "bridgey.updates").forEach {
            context.getSharedPreferences(it, Context.MODE_PRIVATE).edit().clear().commit()
        }
    }

    /** `ACCOUNTS_ENABLED=0`: no search result, no page's card, no address the browser could open, and no key in features.update. */
    @Test
    fun withoutAccountsNothingOfThemShowsOrIsAdvertised() {
        val found = SettingsSearchRegistry.resolve(context, developerMenu = true, sync = SyncUiState(), devices = emptyList())
        assertEquals(BuildGates.accounts, found.any { it.id == "devices.account" })
        assertEquals(BuildGates.accounts, SettingsCard.ACCOUNT in cardsOn(SettingsCard.ACCOUNT.group, sampleSettingsState(now = 0).copy(accountBuilt = true)))
        val browser = Intent(Intent.ACTION_VIEW, Uri.parse("in.roundrobin.bridgey:/oauth/callback?code=1")).addCategory(Intent.CATEGORY_BROWSABLE)
        assertEquals(BuildGates.accounts, context.packageManager.queryIntentActivities(browser, 0).any { it.activityInfo.name.endsWith("AccountRedirectActivity") })
        assertNull("not even as off", accountAdvertised(null, protocol2 = true))
    }

    /** Google Play gets plain numbers (1.0.0-beta.3 is 1.0.0 there); the build number stays the versionCode. */
    @Test
    fun playVersionNameIsPlainNumbers() {
        if (play) {
            assertTrue(BuildConfig.VERSION_NAME, Regex("""^\d+\.\d+\.\d+$""").matches(BuildConfig.VERSION_NAME))
        } else {
            assertTrue(BuildConfig.VERSION_NAME, BuildConfig.VERSION_NAME.matches(Regex("""^\d+\.\d+\.\d+.*""")))
        }
        assertTrue(BuildConfig.VERSION_CODE > 0)
    }

    @Test
    fun smsCannotBeEnabledByAnUpgradeOrPairedDeviceInPlay() {
        context.getSharedPreferences("bridgey.settings", Context.MODE_PRIVATE).edit()
            .putBoolean("global.${BridgeyFeature.SMS.key}", true)
            .putBoolean("device.mac.${BridgeyFeature.SMS.key}", true).commit()
        val settings = BridgeySettings(context, "Phone")
        assertEquals(!play, settings.smsOn())
        assertEquals(!play, settings.isEnabled(BridgeyFeature.SMS, "mac"))
        settings.setGlobal(BridgeyFeature.SMS, enabled = true)
        settings.setForDevice("mac", BridgeyFeature.SMS, true)
        assertEquals(!play, settings.state.value.globalFeatures[BridgeyFeature.SMS])
        assertEquals(!play, settings.isEnabled(BridgeyFeature.SMS, "mac"))
        settings.setGlobal(BridgeyFeature.CLIPBOARD, enabled = true)
        assertTrue(settings.isEnabled(BridgeyFeature.CLIPBOARD, "mac"))
    }

    /** The Play build's Calls window has the keypad and SIM choice only: no contacts, no call log, never asked for. */
    @Test
    fun callsWindowLeavesContactsAndTheCallLogOutOfPlay() {
        assertEquals(!play, BuildGates.contacts)
        assertEquals(!play, BuildGates.callLog)
        val facts = PermissionFacts(sdkInt = 35, labBuild = false, granted = emptySet(), dialerOn = true)
        val kinds = PermissionCatalog.entries(facts).map { it.kind }
        assertEquals(!play, PermissionKind.CALL_LOG in kinds)
        assertEquals(!play, PermissionKind.CONTACTS in kinds)
        assertTrue(PermissionKind.PHONE_CALLS in kinds)
        // The feature itself is in every build, off by default and needing each Mac's own permission.
        val settings = BridgeySettings(context, "Phone", dev.bridgey.android.setup.DefaultsGeneration.FEATURES_ON)
        assertFalse(settings.state.value.globalFeatures[BridgeyFeature.DIALER] == true)
        settings.setGlobal(BridgeyFeature.DIALER, enabled = true)
        assertFalse("on, but this Mac is not allowed yet", settings.isEnabled(BridgeyFeature.DIALER, "mac"))
        settings.setForDevice("mac", BridgeyFeature.DIALER, true)
        assertTrue(settings.isEnabled(BridgeyFeature.DIALER, "mac"))
        assertFalse("another Mac still needs its own", settings.isEnabled(BridgeyFeature.DIALER, "other"))
    }

    /** Contacts and call history on computers: off by default, each computer on its own, and not in the Play build at all. */
    @Test
    fun contactsAndCallHistoryOnComputersNeedBothSwitchesAndAreNotInPlay() {
        val settings = BridgeySettings(context, "Phone", dev.bridgey.android.setup.DefaultsGeneration.FEATURES_ON)
        listOf(BridgeyFeature.CONTACTS_SYNC, BridgeyFeature.CALL_HISTORY_SYNC).forEach { feature ->
            assertFalse(settings.state.value.globalFeatures[feature] == true)
            settings.setForDevice("mac", feature, true)
            assertFalse("allowed, but the switch is off", settings.isEnabled(feature, "mac"))
            settings.setGlobal(feature, true)
            assertEquals(!play, settings.isEnabled(feature, "mac"))
            assertFalse(settings.isEnabled(feature, "other"))
        }
        assertEquals(!play, SetupFeatures.all.any { it.id == "contacts_sync" })
        assertEquals(!play, SetupFeatures.all.any { it.id == "call_history" })
    }

    @Test
    fun setupAndSettingsOnlyOfferBuiltFeatures() {
        assertEquals(!play, SetupFeatures.all.any { it.id == "messages" })
        assertEquals(!play, SetupQuestions.all.any { it.id == "messages" })
        assertEquals(!play, SetupBundles.all.any { it.id == "messages" })
        val state = dev.bridgey.android.ui.sampleSettingsState(0L)
        assertEquals(!play, dev.bridgey.android.ui.SettingsCard.MESSAGES in dev.bridgey.android.ui.cardsOn(dev.bridgey.android.ui.SettingsGroup.PHONE, state))
        assertEquals(!play, dev.bridgey.android.ui.SettingsCard.UPDATES in dev.bridgey.android.ui.cardsOn(dev.bridgey.android.ui.SettingsGroup.APP, state))
        assertEquals(!play, SettingsSection.MESSAGES.built)
        assertEquals(!play, SettingsSection.UPDATES.built)
        if (play) assertFalse(BuildConfig.CODE_TEST_AVAILABLE)
    }

    @Test
    fun removedPermissionsAreAbsentFromTheCatalogAndSearch() {
        val catalog = PermissionCatalog.entries(PermissionFacts(35, false, emptySet(), smsOn = true))
        for (kind in listOf(PermissionKind.SMS, PermissionKind.CONTACTS, PermissionKind.INSTALL_PACKAGES)) {
            assertEquals(kind.name, !play, catalog.any { it.kind == kind })
        }
        assertTrue(catalog.any { it.kind == PermissionKind.NOTIFICATION_ACCESS })
        val results = SettingsSearchRegistry.resolve(context, true, SyncUiState(), listOf(SearchDevice("mac", "Test Mac", false)))
        for (id in listOf("permissions.sms", "permissions.contacts", "permissions.install", "messages.switch", "updates.status")) {
            assertEquals(id, !play, results.any { it.id == id })
        }
        assertEquals(!play, results.any { it.id.startsWith("device.mac.") && it.title == context.getString(R.string.feature_sms) })
    }

    @Test
    fun playUpdaterDoesNotCheckOrInstall() {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        try {
            val updater = AppUpdater(context, scope)
            assertEquals(!play, updater.canUpdate)
            if (play) {
                updater.checkNow()
                updater.commitPrepared()
                updater.install()
                assertFalse(updater.state.value.checking)
                assertFalse(updater.state.value.installing)
                assertEquals(0L, updater.state.value.lastCheckedAt)
            }
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun typedAndSavedUpdateChoicesCannotExposeAnUnbuiltUpdater() {
        val chosen = SetupTyped.match("beta and automatic updates")
        assertEquals(!play, "updates" in chosen)
        assertEquals(!play, "updates_auto" in chosen)
        val saved = SetupState(answers = mapOf("updates" to Answers.EARLY, "updates_auto" to Answers.YES))
        assertEquals(!play, SetupSummary.items(saved).filterIsInstance<SummaryItem.Chosen>().any { it.page == "UPDATES" })
        val changes = SetupFlow.startChanges(saved.answers)
        assertEquals(!play, changes.any { it.setting == SetupSetting.UPDATE_CHANNEL })
        assertEquals(!play, changes.any { it.setting == SetupSetting.AUTO_UPDATES })
    }

    @Test
    fun startupOnlyProbesInstallPermissionWhenSelfUpdateIsBuilt() {
        val settings = sampleSettingsState(1_000L)
        val noInstallApi = object : ContextWrapper(context) {
            override fun getPackageManager(): PackageManager =
                throw SecurityException("REQUEST_INSTALL_PACKAGES is not declared")
        }
        if (play) {
            val facts = permissionFacts(noInstallApi, settings)
            assertFalse(PermissionKind.INSTALL_PACKAGES in facts.granted)
        } else {
            assertThrows(SecurityException::class.java) { permissionFacts(noInstallApi, settings) }
        }
    }
}
