package dev.bridgey.android

import org.json.JSONObject

/**
 * Stop forwarding an app from the Mac (draft notification_app_off_draft1, docs/protocol.md): a Mac asks this phone to
 * turn one app off in its Notification apps list, the same switch as that screen, so no device gets it. The phone
 * advertises the key to a Mac while Notifications is on for it. Package names are never logged.
 */
const val NOTIFICATION_APP_OFF_FEATURE_KEY = "notification_app_off_draft1"

object NotificationAppOffKinds {
    const val REQUEST = "notifications.app_off"
    const val RESULT = "notifications.app_off.result"
}

data class NotificationAppOffRequest(val requestId: String, val packageName: String)

/** Why a request did not turn the app off. */
enum class NotificationAppOffCode(val wire: String) {
    UNKNOWN_APP("unknown_app"),
    NOTIFICATIONS_OFF("notifications_off"),
    INVALID("invalid"),
}

/** `{version: 1, requestId, packageName}`, at most 1 KiB, or null when it does not fit. */
fun decodeNotificationAppOff(bytes: ByteArray): NotificationAppOffRequest? {
    if (bytes.size > 1024) return null
    val payload = strictJsonObject(bytes) ?: return null
    if (jsonInteger(payload.opt("version")) != 1L) return null
    val requestId = payload.opt("requestId") as? String ?: return null
    val packageName = payload.opt("packageName") as? String ?: return null
    if (requestId.isEmpty() || requestId.length > 64 || packageName.isBlank() || packageName.length > 256) return null
    return NotificationAppOffRequest(requestId, packageName)
}

/**
 * Applies a request to the forwarding list. [known] is every app the phone has seen (package to name), [disabled]
 * the apps already off, and [turnOff] the Notification apps switch. Null means the app is off now (already off
 * counts); otherwise why not.
 */
fun applyNotificationAppOff(
    request: NotificationAppOffRequest,
    notificationsOn: Boolean,
    known: Map<String, String>,
    disabled: Set<String>,
    turnOff: (String) -> Unit,
): NotificationAppOffCode? {
    if (!notificationsOn) return NotificationAppOffCode.NOTIFICATIONS_OFF
    if (request.packageName in disabled) return null
    if (!known.containsKey(request.packageName)) return NotificationAppOffCode.UNKNOWN_APP
    turnOff(request.packageName)
    return null
}

/** The answer: `{version: 1, requestId, ok, code?}`. */
fun notificationAppOffResult(requestId: String, code: NotificationAppOffCode?): ByteArray {
    val payload = JSONObject().put("version", 1).put("requestId", requestId.take(64)).put("ok", code == null)
    if (code != null) payload.put("code", code.wire)
    return payload.toString().toByteArray(Charsets.UTF_8)
}
