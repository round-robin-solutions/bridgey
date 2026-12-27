package dev.bridgey.android.media

import android.app.Application
import dev.bridgey.android.BridgeyFeature
import dev.bridgey.android.BridgeySettings
import dev.bridgey.android.setup.DefaultsGeneration
import dev.bridgey.android.sync.SyncFeatureKeys
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class CallQuietSettingsTest {
    private val app = RuntimeEnvironment.getApplication()

    @Test fun everyInstallGenerationStartsOffAndOldPeersNeverEnableIt() {
        listOf(DefaultsGeneration.FEATURES_ON, DefaultsGeneration.OFF_UNTIL_CHOSEN).forEach { generation ->
            val settings = BridgeySettings(app, "Phone", generation)
            assertFalse(settings.isEnabled(BridgeyFeature.CALL_QUIET, null))
            assertFalse(dev.bridgey.android.featureEnabledByLegacyPeer(BridgeyFeature.CALL_QUIET))
        }
    }

    @Test fun explicitPeerOffSurvivesReload() {
        val settings = BridgeySettings(app, "Phone")
        settings.setGlobal(BridgeyFeature.CALL_QUIET, true)
        settings.setForDevice("mac", BridgeyFeature.CALL_QUIET, false)
        val restored = BridgeySettings(app, "Phone")
        assertTrue(restored.isEnabled(BridgeyFeature.CALL_QUIET, null))
        assertFalse(restored.isEnabled(BridgeyFeature.CALL_QUIET, "mac"))
    }

    @Test fun sensitiveFeatureAndPoliciesAreNotInGenericSync() {
        assertFalse(SyncFeatureKeys.values.contains(BridgeyFeature.CALL_QUIET))
        assertFalse(dev.bridgey.android.sync.SyncKey.entries.any { it.key.contains("quiet") })
    }

    @Test fun aGlobalOptInDoesNotGrantAPeerAndTheRealPermissionRowExists() {
        val settings = BridgeySettings(app, "Phone")
        settings.setGlobal(BridgeyFeature.CALL_QUIET, true)
        assertTrue(settings.isEnabled(BridgeyFeature.CALL_QUIET, null))
        assertFalse(settings.isEnabled(BridgeyFeature.CALL_QUIET, "mac"))
        assertTrue(dev.bridgey.android.PermissionOrder.flatten().contains(BridgeyFeature.CALL_QUIET))
        settings.setForDevice("mac", BridgeyFeature.CALL_QUIET, true)
        assertTrue(settings.isEnabled(BridgeyFeature.CALL_QUIET, "mac"))
        assertFalse(settings.isEnabled(BridgeyFeature.CALL_QUIET, "another-mac"))
        settings.setForDevice("mac", BridgeyFeature.CALL_QUIET, false)
        assertFalse(settings.isEnabled(BridgeyFeature.CALL_QUIET, "mac"))
        settings.setGlobal(BridgeyFeature.CLIPBOARD, true)
        assertTrue("ordinary missing grants keep their existing defaults", settings.isEnabled(BridgeyFeature.CLIPBOARD, "mac"))
    }

}
