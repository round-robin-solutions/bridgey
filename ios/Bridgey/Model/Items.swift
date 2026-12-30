import Foundation

/// A paired device and what works with it right now.
struct DeviceItem: Identifiable, Equatable {
    let id: String
    var name: String
    var platform: String?
    var connected = false
    /// A server, a guest, or a device paired by a link that has not been given the usual features. It never joins the person's
    /// list of devices.
    var limited = false
    var restricted: Bool { limited || !["android", "ios", "macos", "windows", "linux"].contains(platform) }
    /// This device's switches for it, and its own (nil until it has sent them).
    var local: [String: Bool] = [:]
    var remote: [String: Bool]?

    private func both(_ key: String) -> Bool { connected && local[key] == true && remote?[key] == true }

    var clipboardReady: Bool { both("clipboard") }
    var filesReady: Bool { both("files") }
    var linksReady: Bool { both("links") }
    var pingReady: Bool { both("ping") }
    var findReady: Bool { both("find_device") }
    var notificationsReady: Bool { both("notifications") }

    /// The largest single file it takes, in GB: 256 while it shows files_large_draft1 (the session client offers that
    /// much only on a protocol 2 session), else 10, as every device takes.
    var fileLimitGB: Int { remote?["files_large_draft1"] == true ? 256 : 10 }
    var fileLimitBytes: Int64 { Int64(fileLimitGB) << 30 }

    /// The device's battery while connected (Battery on at both ends).
    var battery: BatteryLevel?

    var isPhone: Bool { platform == "android" }
    var isMac: Bool { platform == "macos" }
    /// Its player can be shown here (iOS has none of its own to offer).
    var isComputer: Bool { ["macos", "windows", "linux"].contains(platform) }

    /// Where its screen comes from: an Android phone's (screen_draft1) or a Mac's (screen_control_draft1). Nil for
    /// anything else: iOS views screens, and only phones and Macs share theirs with it.
    var screenArea: PhoneArea? { ScreenRoles.area(platform: platform) }
    /// It shows this device's screen when asked to: its viewer is on, and sharing is on here.
    var shareReady: Bool { ShareLane.of(platform: platform).map { both($0.feature) } ?? false }
    /// It takes whole folders.
    var foldersReady: Bool { filesReady && (remote?["folders_draft1"] == true || remote?["folders_receive_draft1"] == true) }
    /// The phone lets this device place calls and look up its contacts and recent calls.
    var callsReady: Bool { isPhone && both("dialer_draft1") }
    /// Its screen can be asked for now: the key on at both ends. The phone or Mac still decides at the request.
    var screenReady: Bool {
        switch screenArea {
        case .screen: both(ScreenRoles.phoneScreen)
        case .display: both(ScreenRoles.macScreen)
        default: false
        }
    }

    /// The phone lets this device see its conversations (Text messages on there); `messagesOn` is this end.
    var messagesOffered: Bool { connected && isPhone && remote?["sms_draft1"] == true }
    var messagesOn: Bool { local["sms_draft1"] == true }
    /// The phone's files can be browsed: Files at both ends and the phone allows browsing.
    var phoneFilesReady: Bool { filesReady && remote?["files_browse_draft1"] == true }

    var ring: RingState { connected ? .connected : .offline }
}

struct BatteryLevel: Equatable {
    var level: Int
    var charging: Bool
}

/// The screen keys this device sends a paired device. The same key means different things to different apps, so they depend
/// on its platform. `screen_draft1` is "I want to see your screen" to an Android phone and "I share my screen" to a computer;
/// `screen_control_draft1` is "I want to see your screen" to a Mac and "I share my screen" to an Android phone. So viewing
/// and sharing each have their own key for each platform, and one never offers the other. `phone_control_draft1` goes only
/// to an Android phone, as its controller: to a computer it would say that this device can be controlled, which iOS doesn't
/// allow.
enum ScreenRoles {
    static let phoneScreen = "screen_draft1"
    static let phoneControl = "phone_control_draft1"
    static let macScreen = "screen_control_draft1"
    static let keys = [phoneScreen, phoneControl, macScreen]

    /// Where the device's own screen comes from.
    static func area(platform: String?) -> PhoneArea? {
        switch platform {
        case "android": .screen
        case "macos": .display
        default: nil
        }
    }

    /// `view`: this device wants to see that one's screen. `share`: it lets that one ask for its own.
    static func keys(platform: String?, view: Bool, share: Bool) -> [String: Bool] {
        let area = area(platform: platform), lane = ShareLane.of(platform: platform)
        return [
            phoneScreen: (view && area == .screen) || (share && lane == .phone),
            phoneControl: view && area == .screen,
            macScreen: (view && area == .display) || (share && lane == .display),
        ]
    }
}

/// A device on this network that is not paired.
struct NearbyItem: Identifiable, Equatable {
    var deviceID: String?
    var name: String
    var platform: String?
    var host: String
    var port: UInt16

    var id: String { deviceID ?? "\(host):\(port)" }
}

/// Where a pairing is. The code is compared by the person on both devices.
enum PairingState: Equatable {
    case idle
    /// Dialling the other device.
    case dialling(pairing: UInt64, name: String)
    /// The other device hasn't allowed pairing yet; Bridgey keeps trying for two minutes.
    case waiting(pairing: UInt64, name: String)
    case code(pairing: UInt64, name: String, code: String)
    /// This person said the codes match; waiting for the other.
    case confirming(pairing: UInt64, name: String, code: String)
    case paired(name: String)
    case failed(name: String, reason: String)

    var pairing: UInt64? {
        switch self {
        case let .dialling(p, _), let .waiting(p, _), let .code(p, _, _), let .confirming(p, _, _): p
        default: nil
        }
    }

    var isActive: Bool { pairing != nil }

    /// What failed pairings say, from the library's reasons.
    static func failureText(_ reason: String, name: String) -> String {
        switch reason {
        case "not_allowed": String(localized: "\(name) didn’t allow pairing in time.")
        case "unreachable": String(localized: "Bridgey couldn’t reach \(name). Check you’re on the same Wi-Fi.")
        case "cancelled": String(localized: "Pairing cancelled.")
        case let r where r.contains("mismatch") || r == "code_rejected": String(localized: "The codes didn’t match, so nothing was paired.")
        case let r where r.contains("timeout"): String(localized: "Pairing timed out.")
        case let r where r.contains("needs_protocol_2"): String(localized: "Update Bridgey on \(name) to pair.")
        default: String(localized: "Pairing with \(name) didn’t finish.")
        }
    }
}

struct PairingRequest: Equatable {
    var deviceID: String
    var name: String
}

/// A link waiting for the person to open it.
struct LinkCard: Identifiable, Equatable {
    let id = UUID()
    var deviceName: String
    var url: URL
}

/// A file on its way in or out.
struct TransferItem: Identifiable, Equatable {
    var id: UInt64
    var deviceID: String
    var deviceName: String
    var name: String
    var incoming: Bool
    var bytes: UInt64 = 0
    var total: UInt64 = 0
    /// Files sent together share one card.
    var batch: UUID?

    var fraction: Double { total == 0 ? 0 : min(1, Double(bytes) / Double(total)) }
}

/// Files sent together, for as long as one of them is on its way.
struct SendBatch: Equatable {
    var deviceName: String
    var total: Int
    var finished = 0
}

/// Things that go to a device when it is back.
struct WaitingGroup: Identifiable, Equatable {
    var deviceID: String
    var deviceName: String
    var items: [OutboxItem]
    var id: String { deviceID }
}

/// A whole folder on its way to a device.
struct FolderSend: Identifiable, Equatable {
    let id: String
    var deviceID: String
    var deviceName: String
    var name: String
    var files = 0
    var done = 0
    var bytes: Int64 = 0
    var total: Int64 = 0
    /// Cut off: it goes on by itself when the device is back.
    var paused = false

    var fraction: Double { total > 0 ? min(1, Double(bytes) / Double(total)) : 0 }
}

/// One row of the activity stream, newest first.
struct ActivityItem: Identifiable, Equatable, Codable {
    enum Direction: String, Codable { case received, sent }
    enum Kind: String, Codable { case text, link, file }
    enum Outcome: String, Codable { case sending, delivered, failed }

    var id = UUID()
    var date = Date()
    var direction: Direction
    var kind: Kind
    var deviceName: String
    /// Missing in rows kept by older versions.
    var deviceID: String?
    /// The text, the link, or the file's name.
    var value: String
    /// A received file's name in the Files folder.
    var savedName: String?
    var outcome: Outcome = .delivered
    /// Why it failed, shown under the row.
    var detail: String?
    /// The library's request or transfer ID while it is under way.
    var request: UInt64?

    enum CodingKeys: String, CodingKey { case id, date, direction, kind, deviceName, deviceID, value, savedName, outcome, detail }
}

extension ByteCountFormatter {
    static func file(_ bytes: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: bytes), countStyle: .file)
    }
}
