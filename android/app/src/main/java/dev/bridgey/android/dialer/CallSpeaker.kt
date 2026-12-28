package dev.bridgey.android.dialer

import android.content.Context
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.os.Bundle
import android.telecom.TelecomManager
import dev.bridgey.android.BridgeyApplication

/**
 * Settings > Calls > Start calls on speaker: a call started from a computer opens on this phone's loudspeaker, because
 * the phone may be out of hand. Telecom does it for phone calls; WhatsApp decides its own sound.
 */
internal object CallSpeaker {
    private val headsets: Set<Int> = buildSet {
        add(AudioDeviceInfo.TYPE_WIRED_HEADSET)
        add(AudioDeviceInfo.TYPE_WIRED_HEADPHONES)
        add(AudioDeviceInfo.TYPE_USB_HEADSET)
        add(AudioDeviceInfo.TYPE_BLUETOOTH_SCO)
        if (Build.VERSION.SDK_INT >= 28) add(AudioDeviceInfo.TYPE_HEARING_AID)
        if (Build.VERSION.SDK_INT >= 31) add(AudioDeviceInfo.TYPE_BLE_HEADSET)
    }

    /** Never over a headset: [outputs] are the types of the connected audio outputs. */
    fun wanted(enabled: Boolean, outputs: Collection<Int>): Boolean = enabled && outputs.none { it in headsets }

    /** Adds the speaker to a call's [extras] when it is wanted now. */
    fun extras(context: Context, extras: Bundle = Bundle()): Bundle {
        val enabled = (context.applicationContext as? BridgeyApplication)?.settings?.state?.value?.callsOnSpeaker == true
        if (!enabled) return extras
        val outputs = context.getSystemService(AudioManager::class.java)
            ?.getDevices(AudioManager.GET_DEVICES_OUTPUTS).orEmpty().map(AudioDeviceInfo::getType)
        if (wanted(enabled, outputs)) extras.putBoolean(TelecomManager.EXTRA_START_CALL_WITH_SPEAKERPHONE, true)
        return extras
    }
}
