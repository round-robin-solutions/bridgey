import Foundation

/*
 * Per-app actions on alert rows in the panel's stream.
 *
 * Mute <App> on this Mac is local: alerts from a muted app get no banner, code card or stream row here. The phone still
 * sends them, and other devices are unaffected. Mutes are keyed by the Android package name.
 *
 * Stop forwarding <App> asks the phone to turn the app off in its own Notification apps list (draft
 * notification_app_off_draft1, docs/protocol.md), so no device gets it. Sent only while the phone's latest map shows
 * the key. Package names are never logged.
 */

let notificationAppOffFeatureKey = "notification_app_off_draft1"

enum NotificationAppOffKinds {
    static let request = "notifications.app_off"
    static let result = "notifications.app_off.result"
}

struct NotificationAppOffRequest: Codable, Equatable {
    var version = 1
    let requestId: String
    let packageName: String
}

struct NotificationAppOffResult: Equatable {
    let requestId: String
    let ok: Bool
    let code: String?

    /// `{version: 1, requestId, ok, code?}` at most 1 KiB, or nil when it does not fit.
    static func decode(_ data: Data) -> NotificationAppOffResult? {
        guard data.count <= 1024, isStrictJSONObject(data),
              let object = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              jsonInteger(object["version"]) == 1,
              let requestId = object["requestId"] as? String, !requestId.isEmpty, requestId.count <= 64,
              let ok = jsonBool(object["ok"]) else { return nil }
        let code = (object["code"] as? String).map { String($0.prefix(32)) }
        return NotificationAppOffResult(requestId: requestId, ok: ok, code: code)
    }
}

/// One app muted on this Mac.
struct MutedAlertApp: Identifiable, Equatable {
    let packageName: String
    let name: String
    var id: String { packageName }
}

/// Mute <App> on this Mac: package name to the app's name, stored in the defaults.
struct MutedAlertApps: Equatable {
    static let defaultsKey = "settings.notifications.mutedApps"
    static let maximumCount = 200

    private(set) var apps: [String: String]

    init(_ apps: [String: String] = [:]) {
        self.apps = apps.filter { !$0.key.isEmpty && $0.key.count <= 256 }.mapValues { String($0.prefix(ActivityHistory.maximumNameLength)) }
    }

    func contains(_ packageName: String?) -> Bool {
        guard let packageName else { return false }
        return apps[packageName] != nil
    }

    /// A forwarded notification shows here (banner, code card, stream row) unless its app is muted. Calls always show.
    func shows(packageName: String, callType: String?) -> Bool {
        callType != nil || !contains(packageName)
    }

    mutating func mute(_ packageName: String, name: String) {
        guard !packageName.isEmpty, packageName.count <= 256, apps[packageName] != nil || apps.count < Self.maximumCount else { return }
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        apps[packageName] = String((trimmed.isEmpty ? packageName : trimmed).prefix(ActivityHistory.maximumNameLength))
    }

    mutating func unmute(_ packageName: String) {
        apps.removeValue(forKey: packageName)
    }

    /// By name, for Settings.
    var sorted: [MutedAlertApp] {
        apps.map { MutedAlertApp(packageName: $0.key, name: $0.value) }
            .sorted { ($0.name.localizedLowercase, $0.packageName) < ($1.name.localizedLowercase, $1.packageName) }
    }
}
