import Darwin
import Foundation
import Network

/*
 * Guests (docs/protocol.md "Guests", guest_draft1): a device paired for a while, for sending things and nothing else.
 * The rules, apart from the coordinator that applies them; rust/client/src/guest.rs and Guests.kt hold the same ones, and
 * protocol/test-vectors/guest-v1.json checks all three. Times are milliseconds.
 */

let guestFeatureKey = "guest_draft1"

enum GuestKind {
    static let state = "guest.state"
    static let text = "guest.text"
    static let textAck = "guest.text.ack"
    static let wait = "guest.wait"
}

/// Where a guest link is: open, past its end time with a file still finishing, or over.
enum GuestPhase { case open, ending, over }

enum GuestRules {
    static let hour: Int64 = 3_600_000
    /// The longest a guest link lasts from now, also after Extend.
    static let maximum: Int64 = 24 * hour
    /// A file already moving at the end time may finish within this. Nothing new starts, and it is never extended.
    static let grace: Int64 = 120_000
    /// How far a clock may be behind the last time this Mac saw before a start counts as "the clock moved back".
    static let clockSlack: Int64 = 120_000
    static let maximumFile: Int64 = 2 << 30
    static let maximumFiles = 200
    static let maximumTotal: Int64 = 10 << 30
    /// Files waiting for the person's answer at once, and how long the person has.
    static let maximumAsks = 4
    static let askWindow: TimeInterval = 120
    /// Links and texts together.
    static let maximumNotesPerMinute = 20
    static let maximumText = 32_768
    /// Codes in the encrypted detail of `files.cancel` on a guest link.
    static let declined = "declined"
    static let limit = "guest_limit"

    /// Every kind a guest link carries, in either direction. Anything else is dropped where it arrives, and never sent.
    static let openKinds: Set<String> = [
        "heartbeat.ping", "heartbeat.pong", "features.update", "files.offer", "files.accept", "files.chunk", "files.chunk.ack",
        "files.complete", "files.complete.ack", "files.rejected", "files.cancel", "files.cancel.ack", "quick.request",
        "quick.result", GuestKind.state, GuestKind.text, GuestKind.textAck, GuestKind.wait, "pairing.cancel",
    ]
    /// What is left in the grace period: a file already moving finishes, or is cancelled.
    static let endingKinds: Set<String> = [
        "heartbeat.ping", "heartbeat.pong", "files.chunk", "files.chunk.ack", "files.complete", "files.complete.ack",
        "files.rejected", "files.cancel", "files.cancel.ack", GuestKind.state, "pairing.cancel",
    ]
    /// The features a guest link shows, whatever the switches say. Everything else reads off.
    static let shown: Set<String> = ["files", "links", guestFeatureKey, filesFastFeatureKey, ParallelFiles.featureKey]

    static func phase(now: Int64, expiresAt: Int64) -> GuestPhase {
        if now < expiresAt { return .open }
        return now < expiresAt + grace ? .ending : .over
    }

    static func allowed(_ kind: String, _ phase: GuestPhase) -> Bool {
        switch phase {
        case .open: openKinds.contains(kind)
        case .ending: endingKinds.contains(kind)
        case .over: false
        }
    }

    /// A stored guest that must not come back after a start: its time is over, the clock is behind the last time this Mac
    /// saw, or its end is further away than any guest link lasts (the clock moved back, or the record is damaged).
    static func overAtStart(wall: Int64, expiresAt: Int64, seenAt: Int64) -> Bool {
        wall >= expiresAt || wall + clockSlack < seenAt || expiresAt > wall + maximum + clockSlack
    }

    /// The end of a guest link chosen for `length` from `now`: at least a minute, at most 24 hours.
    static func endsAt(now: Int64, length: Int64) -> Int64 { now + min(max(length, 60_000), maximum) }

    /// Extend: an hour more, never past 24 hours from now.
    static func extended(now: Int64, endsAt: Int64) -> Int64 { min(max(endsAt, now) + hour, now + maximum) }

    /// The end both choices give: the earlier one.
    static func earliest(own: Int64?, peer: Int64?) -> Int64? { [own, peer].compactMap { $0 }.min() }

    private struct StatePayload: Codable { let version: Int; let secondsLeft: Int64 }
    private struct TextPayload: Codable { let version: Int; let text: String }

    static func statePayload(secondsLeft: Int64) -> Data {
        (try? JSONEncoder().encode(StatePayload(version: 1, secondsLeft: secondsLeft))) ?? Data()
    }

    /// Whole seconds left, 0 when it ended; nil for a payload this version does not take.
    static func decodeState(_ plaintext: Data) -> Int64? {
        guard let payload = try? JSONDecoder().decode(StatePayload.self, from: plaintext), payload.version == 1,
              (0...maximum / 1_000).contains(payload.secondsLeft) else { return nil }
        return payload.secondsLeft
    }

    static func textPayload(_ text: String) -> Data { (try? JSONEncoder().encode(TextPayload(version: 1, text: text))) ?? Data() }

    static func decodeText(_ plaintext: Data) -> String? {
        guard let payload = try? JSONDecoder().decode(TextPayload.self, from: plaintext), payload.version == 1,
              !payload.text.isEmpty, payload.text.utf8.count <= maximumText else { return nil }
        return payload.text
    }

    /// The other device's features.update as a guest link reads it: every key outside `shown` is off, so nothing that looks
    /// at the map starts anything. A payload that does not parse goes on as it is and is refused by the decoder.
    static func maskFeatures(_ plaintext: Data) -> Data {
        guard var payload = (try? JSONSerialization.jsonObject(with: plaintext)) as? [String: Any],
              var features = payload["features"] as? [String: Any] else { return plaintext }
        for (key, value) in features where !shown.contains(key) && jsonBool(value) == true { features[key] = false }
        payload["features"] = features
        return (try? JSONSerialization.data(withJSONObject: payload)) ?? plaintext
    }

    /// Guests connect on the same network only: a private or link-local address, or one in this Mac's own subnet. Never the
    /// tailnet, a public address or a relay (tunnels are refused before this).
    static func sameNetwork(peer: NWEndpoint.Host?, local: NWEndpoint.Host?) -> Bool {
        guard let peer = peer.flatMap(addressBytes) else { return false }
        let local = local.flatMap(addressBytes)
        func shares(_ count: Int) -> Bool { local.map { $0.count == peer.count && $0.prefix(count) == peer.prefix(count) } ?? false }
        if peer.count == 4 {
            if peer[0] == 100, peer[1] & 0xc0 == 64 { return false }
            return peer[0] == 127 || peer[0] == 10 || peer[0] == 172 && peer[1] & 0xf0 == 16 || peer[0] == 192 && peer[1] == 168
                || peer[0] == 169 && peer[1] == 254 || shares(3)
        }
        if peer.starts(with: [0xfd, 0x7a, 0x11, 0x5c, 0xa1, 0xe0]) { return false }
        let loopback = peer.dropLast().allSatisfy { $0 == 0 } && peer.last == 1
        return loopback || peer[0] == 0xfe && peer[1] & 0xc0 == 0x80 || shares(8)
    }

    /// The address without its form: an IPv4-mapped IPv6 address is its IPv4 address. Nil for a name.
    private static func addressBytes(_ host: NWEndpoint.Host) -> [UInt8]? {
        switch host {
        case let .ipv4(address): return [UInt8](address.rawValue)
        case let .ipv6(address):
            let bytes = [UInt8](address.rawValue)
            return bytes.prefix(10).allSatisfy { $0 == 0 } && bytes[10] == 0xff && bytes[11] == 0xff ? Array(bytes.suffix(4)) : bytes
        default: return nil
        }
    }
}

/// How long a guest stays, as the code card offers it.
enum GuestTime: CaseIterable {
    case hour, fourHours, midnight

    func milliseconds(from now: Date = Date(), calendar: Calendar = .current) -> Int64 {
        switch self {
        case .hour: return GuestRules.hour
        case .fourHours: return 4 * GuestRules.hour
        case .midnight:
            let midnight = calendar.date(byAdding: .day, value: 1, to: calendar.startOfDay(for: now)) ?? now.addingTimeInterval(3_600)
            return Int64(midnight.timeIntervalSince(now) * 1_000)
        }
    }

    var title: String {
        switch self {
        case .hour: L10n.text("guest.hour", fallback: "1 hour")
        case .fourHours: L10n.text("guest.fourHours", fallback: "4 hours")
        case .midnight: L10n.text("guest.midnight", fallback: "Until midnight")
        }
    }
}

/// Guest time: the wall clock, except that it never runs backwards. A clock moved back is made up for by a counter that also
/// counts sleep; a clock moved forward ends guests early, never late. Any thread.
final class GuestClock: @unchecked Sendable {
    private let lock = NSLock()
    private let wall: () -> Int64
    private let counter: () -> Int64
    private var at: Int64
    private var counted: Int64

    init(seenAt: Int64 = 0, wall: @escaping () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1_000) },
         // CLOCK_MONOTONIC keeps counting while a Mac sleeps.
         counter: @escaping () -> Int64 = { Int64(clock_gettime_nsec_np(CLOCK_MONOTONIC) / 1_000_000) }) {
        self.wall = wall
        self.counter = counter
        at = max(wall(), seenAt)
        counted = counter()
    }

    func now() -> Int64 {
        lock.withLock {
            let count = counter()
            at = max(wall(), at + max(0, count - counted))
            counted = count
            return at
        }
    }
}

/// The guest link a session is, if it is one. File senders ask it from their own threads, so it holds its own copy of the end
/// time. Once a guest link, always one: with its record gone it is over, and the device never falls back to what a device
/// without a record may do before the socket closes.
final class GuestLink: @unchecked Sendable {
    private let lock = NSLock()
    private var clock: GuestClock?
    private var expiresAt: Int64 = 0

    func open(until end: Int64, clock: GuestClock) { lock.withLock { expiresAt = end; self.clock = clock } }
    func end() { lock.withLock { expiresAt = 0 } }

    var phase: GuestPhase? { lock.withLock { clock.map { GuestRules.phase(now: $0.now(), expiresAt: expiresAt) } } }
    var isGuest: Bool { lock.withLock { clock != nil } }

    /// Only the listed kinds leave; after the end only the word that it ended.
    func mayLeave(_ kind: String) -> Bool {
        guard let phase else { return true }
        return phase == .over ? kind == GuestKind.state || kind == "pairing.cancel" : GuestRules.allowed(kind, phase)
    }
}

/// What one guest has used of its limits, for as long as the link lasts: a reconnect does not start it again.
struct GuestUsage {
    private var files = 0
    private var bytes: Int64 = 0
    private var notes: [TimeInterval] = []
    /// "Accept all from this guest".
    var acceptAll = false
    private(set) var limitTold = false

    func fits(_ size: Int64) -> Bool {
        size >= 0 && size <= GuestRules.maximumFile && files < GuestRules.maximumFiles && bytes + size <= GuestRules.maximumTotal
    }

    /// Counts an accepted file by its offered size, whether or not it arrives.
    mutating func take(_ size: Int64) -> Bool {
        guard fits(size) else { return false }
        files += 1
        bytes += size
        return true
    }

    /// A link or a text at `now` (monotonic seconds): false past the rate.
    mutating func note(_ now: TimeInterval) -> Bool {
        notes.removeAll { now - $0 >= 60 }
        guard notes.count < GuestRules.maximumNotesPerMinute else { return false }
        notes.append(now)
        return true
    }

    /// True once per guest link: the limit is said once.
    mutating func tellLimit() -> Bool {
        defer { limitTold = true }
        return !limitTold
    }
}

/// What a guest's label says: the whole minutes left, or that it is ending.
struct GuestLeft: Equatable {
    let minutes: Int
    let ending: Bool

    init(endsAt: Int64, now: Int64) {
        let left = endsAt - now
        minutes = Int(max(0, left + 59_999) / 60_000)
        ending = left <= 0
    }

    /// "Guest, 48 min left".
    var text: String {
        if ending { return L10n.text("guest.ending", fallback: "Guest, ending") }
        let (hours, rest) = (minutes / 60, minutes % 60)
        if hours == 0 { return String(format: L10n.text("guest.left.minutes", fallback: "Guest, %d min left"), rest) }
        if rest == 0 { return String(format: L10n.text("guest.left.hours", fallback: "Guest, %d h left"), hours) }
        return String(format: L10n.text("guest.left.hoursMinutes", fallback: "Guest, %1$d h %2$d min left"), hours, rest)
    }
}

/// A guest as the screens show it.
struct GuestView: Equatable {
    let left: GuestLeft
    /// Chosen on this Mac: Extend and Accept all are here.
    let own: Bool
    let acceptAll: Bool
    /// The other device takes text over the guest link.
    let takesText: Bool
}

/// A guest's file waiting for Accept or Decline.
struct GuestAsk: Identifiable, Equatable {
    let id: String
    let deviceID: String
    let deviceName: String
    let name: String
    let size: Int64

    var title: String { String(format: L10n.text("guest.file.title", fallback: "%@ wants to send a file"), deviceName) }
    var detail: String { "\(name), \(ByteCountFormatter.string(fromByteCount: size, countStyle: .file))" }
}

/// Text from a guest, to read or copy.
struct GuestText: Identifiable, Equatable {
    let id: String
    let deviceID: String
    let deviceName: String
    let text: String
}
