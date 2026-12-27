package dev.bridgey.android

import android.app.Application
import android.content.Context
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config

/**
 * Settings that became fixed (27 Dec 2026): everyone gets the default, except where the person had chosen to share less.
 * That choice holds through updates and settings sync, until they turn the feature's own switch on again here.
 */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = Application::class)
class FixedSettingsTest {
    private val context get() = ApplicationProvider.getApplicationContext<Application>()
    private val preferences get() = context.getSharedPreferences("bridgey.settings", Context.MODE_PRIVATE)

    @Test
    fun aLargerClipboardLimitComesDownToTheDefault() {
        preferences.edit().putLong("clipboard.files.eager_limit", 100_000_000L).commit()
        assertEquals(ClipLimits.DEFAULT_EAGER_LIMIT, BridgeySettings(context, "Phone").state.value.clipboardEagerLimit)
    }

    @Test
    fun sharingLessHoldsUntilTheFeatureIsTurnedOnAgainHere() {
        preferences.edit().putLong("clipboard.files.eager_limit", 0L).putBoolean("clipboard.files.enabled", false).putBoolean("files.auto_resume", false).commit()
        val settings = BridgeySettings(context, "Phone")
        fun less() = settings.state.value.let { it.clipboardEagerLimit == 0L && !it.clipboardFilesEnabled && !it.autoResumeFiles }
        assertTrue(less())
        listOf(BridgeyFeature.CLIPBOARD, BridgeyFeature.FILES).forEach { feature ->
            // Already on, off, and on again from another device: none of these is the person's choice to share more.
            settings.setGlobal(feature, true)
            settings.setGlobal(feature, false)
            settings.setGlobalFromSync(feature, true)
        }
        assertTrue(less())
        listOf(BridgeyFeature.CLIPBOARD, BridgeyFeature.FILES).forEach { feature ->
            settings.setGlobal(feature, false)
            settings.setGlobal(feature, true)
        }
        listOf(settings, BridgeySettings(context, "Phone")).map { it.state.value }.forEach {
            assertEquals(ClipLimits.DEFAULT_EAGER_LIMIT, it.clipboardEagerLimit)
            assertTrue(it.clipboardFilesEnabled && it.autoResumeFiles)
        }
    }

    @Test
    fun aDeviceLeftOutOfAutomaticClipboardStaysOutUntilAskedBackIn() {
        preferences.edit().putBoolean("clipboard.auto.device.work", false).putBoolean("clipboard.auto.device.home", false).commit()
        val settings = BridgeySettings(context, "Phone")
        settings.setAutoClipboardGlobalFromSync(false)
        settings.setAutoClipboardGlobalFromSync(true)
        assertFalse(settings.isAutoClipboardEnabled("work"))
        // Clipboard turned off and on for one device brings that one back.
        settings.setForDevice("work", BridgeyFeature.CLIPBOARD, false)
        settings.setForDevice("work", BridgeyFeature.CLIPBOARD, true)
        assertTrue(settings.isAutoClipboardEnabled("work"))
        assertFalse(settings.isAutoClipboardEnabled("home"))
        settings.setAutoClipboardGlobal(false)
        settings.setAutoClipboardGlobal(true)
        assertTrue(BridgeySettings(context, "Phone").isAutoClipboardEnabled("home"))
    }

    @Test
    fun findAndPingAreOneSwitch() {
        assertEquals(listOf(BridgeyFeature.FIND_DEVICE, BridgeyFeature.PING), featuresBehind(BridgeyFeature.FIND_DEVICE))
        val state = dev.bridgey.android.ui.sampleSettingsState(0L)
        fun shown(find: Boolean, ping: Boolean) =
            state.copy(globalFeatures = state.globalFeatures + mapOf(BridgeyFeature.FIND_DEVICE to find, BridgeyFeature.PING to ping)).switchOn(BridgeyFeature.FIND_DEVICE)
        assertTrue(shown(find = true, ping = false) && shown(find = false, ping = true))
        assertFalse(shown(find = false, ping = false))
    }
}
