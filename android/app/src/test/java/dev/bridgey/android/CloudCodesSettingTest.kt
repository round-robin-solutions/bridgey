package dev.bridgey.android

import android.app.Application
import android.content.Context
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config

/** Use Cloudflare for codes: on with codes on this phone, never before, and kept off for whoever had codes on without it. */
@RunWith(AndroidJUnit4::class)
@Config(sdk = [35], application = Application::class)
class CloudCodesSettingTest {
    private val context get() = ApplicationProvider.getApplicationContext<Application>()
    private val preferences get() = context.getSharedPreferences("bridgey.settings", Context.MODE_PRIVATE)
    private fun settings() = BridgeySettings(context, "Phone")

    @Before fun clean() {
        preferences.edit().clear().commit()
    }

    @Test fun itComesOnWithCodesOnThisPhoneAndGoesWithThem() {
        val settings = settings().apply { settleCloudCodes(codesAlreadyOn = false) }
        assertFalse(settings.state.value.cloudCodes)
        settings.setPhoneCodes(true)
        assertTrue(settings.state.value.cloudCodes)
        assertTrue(settings().state.value.cloudCodes)
        settings.setPhoneCodes(false)
        assertFalse(settings.state.value.cloudCodes)
    }

    @Test fun turnedOffItStaysOff() {
        val settings = settings()
        settings.setPhoneCodes(true)
        settings.setCloudCodes(false)
        settings.setPhoneCodes(false)
        settings.setPhoneCodes(true)
        assertFalse(settings.state.value.cloudCodes)
        assertFalse(settings().state.value.cloudCodes)
    }

    @Test fun anInstallWithCodesOnAndTheCloudOffKeepsItOff() {
        // Before 1.2 the switch stored nothing until it was used.
        settings().settleCloudCodes(codesAlreadyOn = true)
        val upgraded = settings()
        assertEquals(false, upgraded.state.value.cloudCodesChoice)
        upgraded.setPhoneCodes(true)
        assertFalse(upgraded.state.value.cloudCodes)
    }

    @Test fun anInstallThatHadTheCloudOnKeepsItAndTheRuleRunsOnce() {
        preferences.edit().putBoolean("codes.cloud_when_no_mac", true).commit()
        settings().settleCloudCodes(codesAlreadyOn = true)
        assertTrue(settings().state.value.cloudCodes)

        clean()
        settings().apply { settleCloudCodes(codesAlreadyOn = false); setPhoneCodes(true) }
        // The next start finds codes on: that is not the upgrade any more.
        val next = settings().apply { settleCloudCodes(codesAlreadyOn = true) }
        assertNull(next.state.value.cloudCodesChoice)
        assertTrue(next.state.value.cloudCodes)
    }

    @Test fun setupsSwitchSendsNothingBeforeCodesAreOn() {
        val settings = settings()
        settings.setCloudCodesInSetup(false)
        settings.setCloudCodesInSetup(true)
        assertFalse(settings.state.value.cloudCodes)
        settings.setCloudCodesInSetup(false)
        settings.setPhoneCodes(true)
        assertFalse(settings.state.value.cloudCodes)
    }
}
