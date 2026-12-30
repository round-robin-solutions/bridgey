import Foundation

/*
 * Between the app and its broadcast extension, which share this device's screen (docs/ios.md, "This device's screen").
 * The extension holds its own connection, because iOS suspends the app as soon as another one is on the screen. What the
 * two need to tell each other goes through small files in the App Group and a Darwin notification that carries nothing:
 * the app says who may see the screen (the ticket), the extension says how it is going (the status), and Stop goes back.
 */

/// Which viewer the other device has, and the key it reads as "this device shares its screen".
enum ShareLane: String, Codable, Sendable {
    /// A Mac, a Windows PC or a Linux computer shows it as a phone's screen (`screen_draft1`).
    case phone
    /// An Android phone shows it with See screen (`screen_control_draft1`), and only when it asks.
    case display

    var feature: String { self == .phone ? "screen_draft1" : "screen_control_draft1" }
    /// The stream's longest side, as the protocol has it for each viewer.
    var longSide: Int { self == .phone ? 1_600 : 1_920 }

    static func of(platform: String?) -> ShareLane? {
        switch platform {
        case "macos", "windows", "linux": .phone
        case "android": .display
        default: nil
        }
    }
}

/// The device the person chose, written just before iOS's own picker opens.
struct ShareTicket: Codable, Equatable, Sendable {
    /// A broadcast started later than this (from Control Centre, say) is not for this choice any more.
    static let lifetime: TimeInterval = 600

    var deviceID: String
    var deviceName: String
    var lane: ShareLane
    /// The name the other device sees.
    var ownName: String
    var created = Date()

    func fresh(at now: Date = Date()) -> Bool {
        let age = now.timeIntervalSince(created)
        return age > -60 && age < Self.lifetime
    }
}

/// How a broadcast is going, as the extension last said.
struct ShareStatus: Codable, Equatable, Sendable {
    enum Phase: String, Codable, Sendable {
        case connecting
        /// An Android phone has to ask first.
        case waiting
        case sharing
        case paused
        case ended
    }

    /// The extension writes at least every 2 s. iOS ends one that uses too much memory without a word.
    static let silence: TimeInterval = 8

    var phase: Phase
    var deviceID: String
    var deviceName: String
    var lane: ShareLane
    /// Why it ended.
    var reason: ShareEnding?
    var updated = Date()

    func active(at now: Date = Date()) -> Bool {
        phase != .ended && now.timeIntervalSince(updated) < Self.silence
    }
}

/// Why a share ended, and what the person reads about it, in iOS's own alert and in the app.
enum ShareEnding: String, Codable, Sendable {
    /// Stop in Bridgey.
    case stopped
    /// iOS ended the broadcast: its own Stop, or the lock screen.
    case system
    case viewerStopped
    case unreachable
    case lost
    /// The other device doesn't show screens: Show phone screens (See Mac screens on Android) is off there.
    case viewerOff
    case notAsked
    case noDevice
    case notSetUp
    case failed

    func text(_ device: String) -> String {
        switch self {
        case .stopped, .system: String(localized: "You stopped sharing your screen.")
        case .viewerStopped: String(localized: "\(device) stopped showing your screen.")
        case .unreachable: String(localized: "Bridgey couldn’t reach \(device).")
        case .lost: String(localized: "The connection to \(device) was lost.")
        case .viewerOff: String(localized: "Turn on phone screens in Bridgey on \(device).")
        case .notAsked: String(localized: "\(device) didn’t open your screen.")
        case .noDevice: String(localized: "Start sharing from Bridgey.")
        case .notSetUp: String(localized: "Pair a device in Bridgey first.")
        case .failed: String(localized: "Your screen couldn’t be shared.")
        }
    }
}

/// The files and the notifications. Each file has one writer: the app the ticket, the extension the status.
final class BroadcastLink: @unchecked Sendable {
    private static let changed = "in.roundrobin.bridgey.screenshare.changed"
    private static let stop = "in.roundrobin.bridgey.screenshare.stop"

    private let folder: URL
    private let lock = NSLock()
    private var observers: [String: () -> Void] = [:]

    init(folder: URL = SharedStorage.root.appendingPathComponent("ScreenShare", isDirectory: true)) {
        self.folder = folder
    }

    deinit {
        CFNotificationCenterRemoveEveryObserver(CFNotificationCenterGetDarwinNotifyCenter(), Unmanaged.passUnretained(self).toOpaque())
    }

    private func read<T: Decodable>(_ name: String) -> T? {
        guard let data = try? Data(contentsOf: folder.appendingPathComponent(name)) else { return nil }
        return try? JSONDecoder().decode(T.self, from: data)
    }

    private func write<T: Encodable>(_ value: T, _ name: String) throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try JSONEncoder().encode(value).write(to: folder.appendingPathComponent(name), options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    }

    var ticket: ShareTicket? { read("ticket.json") }
    func setTicket(_ ticket: ShareTicket) throws { try write(ticket, "ticket.json") }
    /// Used once: the next broadcast needs a new choice.
    func removeTicket() { try? FileManager.default.removeItem(at: folder.appendingPathComponent("ticket.json")) }

    var status: ShareStatus? { read("status.json") }
    func setStatus(_ status: ShareStatus) {
        try? write(status, "status.json")
        Self.post(Self.changed)
    }

    func requestStop() { Self.post(Self.stop) }

    /// Called on the main queue when the extension wrote a status.
    func onChange(_ body: @escaping () -> Void) { observe(Self.changed, body) }
    /// Called on the main queue when the app asks to stop.
    func onStop(_ body: @escaping () -> Void) { observe(Self.stop, body) }

    private static func post(_ name: String) {
        CFNotificationCenterPostNotification(CFNotificationCenterGetDarwinNotifyCenter(), CFNotificationName(name as CFString), nil, nil, true)
    }

    private func observe(_ name: String, _ body: @escaping () -> Void) {
        let first = lock.withLock { observers.updateValue(body, forKey: name) == nil }
        guard first else { return }
        CFNotificationCenterAddObserver(CFNotificationCenterGetDarwinNotifyCenter(), Unmanaged.passUnretained(self).toOpaque(), { _, observer, name, _, _ in
            guard let observer, let name = name?.rawValue as String? else { return }
            let link = Unmanaged<BroadcastLink>.fromOpaque(observer).takeUnretainedValue()
            guard let body = link.lock.withLock({ link.observers[name] }) else { return }
            DispatchQueue.main.async(execute: body)
        }, name as CFString, nil, .deliverImmediately)
    }
}
