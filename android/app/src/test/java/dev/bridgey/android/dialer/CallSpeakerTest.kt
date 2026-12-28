package dev.bridgey.android.dialer

import android.media.AudioDeviceInfo
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CallSpeakerTest {
    private val phone = listOf(AudioDeviceInfo.TYPE_BUILTIN_EARPIECE, AudioDeviceInfo.TYPE_BUILTIN_SPEAKER)

    @Test
    fun theSpeakerIsUsedOnlyWhenChosenAndNoHeadsetIsConnected() {
        assertTrue(CallSpeaker.wanted(true, phone))
        assertFalse(CallSpeaker.wanted(false, phone))
        assertFalse(CallSpeaker.wanted(true, phone + AudioDeviceInfo.TYPE_BLUETOOTH_SCO))
        assertFalse(CallSpeaker.wanted(true, phone + AudioDeviceInfo.TYPE_WIRED_HEADSET))
    }
}
