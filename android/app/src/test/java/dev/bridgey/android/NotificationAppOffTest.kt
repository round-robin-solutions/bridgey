package dev.bridgey.android

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class NotificationAppOffTest {
    @Test
    fun appOffTurnsTheAppOffInTheForwardingListAndAnswers() {
        val request = decodeNotificationAppOff("""{"version":1,"requestId":"r1","packageName":"com.instagram.android"}""".toByteArray())!!
        val known = mapOf("com.instagram.android" to "Instagram", "com.whatsapp" to "WhatsApp")
        val turnedOff = mutableListOf<String>()

        assertNull(applyNotificationAppOff(request, notificationsOn = true, known = known, disabled = emptySet()) { turnedOff += it })
        assertEquals(listOf("com.instagram.android"), turnedOff)
        // Already off counts as done; an unknown app and Notifications off for that Mac change nothing.
        assertNull(applyNotificationAppOff(request, true, known, setOf("com.instagram.android")) { turnedOff += it })
        val unknown = request.copy(packageName = "com.example.other")
        assertEquals(NotificationAppOffCode.UNKNOWN_APP, applyNotificationAppOff(unknown, true, known, emptySet()) { turnedOff += it })
        assertEquals(NotificationAppOffCode.NOTIFICATIONS_OFF, applyNotificationAppOff(request, false, known, emptySet()) { turnedOff += it })
        assertEquals(1, turnedOff.size)

        val ok = JSONObject(notificationAppOffResult("r1", null).toString(Charsets.UTF_8))
        assertEquals(listOf(1, "r1", true, false), listOf(ok.getInt("version"), ok.getString("requestId"), ok.getBoolean("ok"), ok.has("code")))
        assertEquals("unknown_app", JSONObject(notificationAppOffResult("r2", NotificationAppOffCode.UNKNOWN_APP).toString(Charsets.UTF_8)).getString("code"))
        assertNull(decodeNotificationAppOff("""{"version":2,"requestId":"r1","packageName":"a"}""".toByteArray()))
        assertNull(decodeNotificationAppOff("""{"version":1,"requestId":"","packageName":"a"}""".toByteArray()))
    }
}
