import AppKit
import Foundation
import ImageIO

/*
 * Media of every device (draft media_peers_draft1, docs/protocol.md): one state per device that plays something, this
 * Mac included, for the media card in the panel. A device's own `media.state` is the truth; a command shows at once and
 * is taken back when it is refused. This Mac's state is the one MediaController makes for the phones, so nothing here
 * reads a player or polls. Titles, artists, app names and artwork stay in memory: never logged, kept or passed on.
 */

/// This device takes part in media controls in every direction: advertised while Media is on, on protocol 2.
let mediaPeersFeatureKey = "media_peers_draft1"

/// The new directions run only between two ends that show `media` and `media_peers_draft1`, never with a restricted device.
func mediaPeersAllowed(mediaBoth: Bool, peersThere: Bool, protocol2: Bool, restricted: Bool) -> Bool {
    mediaBoth && peersThere && protocol2 && !restricted
}

/// A command from the card, as `quick.request` carries it.
enum MediaAction: Equatable {
    case toggle, next, previous
    /// Seconds from the start.
    case seek(Int)
    /// 0 to 100.
    case volume(Int)

    var name: String {
        switch self {
        case .toggle: "toggle"
        case .next: "next"
        case .previous: "previous"
        case .seek: "seek"
        case .volume: "volume"
        }
    }

    var value: String {
        switch self {
        case .toggle, .next, .previous: ""
        case let .seek(seconds): String(min(max(seconds, 0), MediaDeviceState.maximumSeconds))
        case let .volume(percent): String(min(max(percent, 0), 100))
        }
    }
}

/// Artwork from `media.state`, decoded once per picture.
final class MediaArtwork: Equatable {
    let image: NSImage
    private let encoded: String

    /// Base64 JPEG of at most 16 KiB and 128 pixels a side; the size is read before anything is decoded.
    init?(encoded: String) {
        guard encoded.utf8.count <= 21_848, let data = Data(base64Encoded: encoded), data.count <= 16_384,
              let source = CGImageSourceCreateWithData(data as CFData, nil),
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = properties[kCGImagePropertyPixelWidth] as? Int, let height = properties[kCGImagePropertyPixelHeight] as? Int,
              (1...128).contains(width), (1...128).contains(height),
              let picture = CGImageSourceCreateImageAtIndex(source, 0, nil) else { return nil }
        image = NSImage(cgImage: picture, size: NSSize(width: width, height: height))
        self.encoded = encoded
    }

    func matches(_ other: String) -> Bool { encoded == other }
    static func == (a: MediaArtwork, b: MediaArtwork) -> Bool { a === b || a.encoded == b.encoded }
}

/// What a device reported about its player, and when.
struct MediaDeviceState: Equatable {
    static let maximumSeconds = 604_800

    var player = ""
    var title = ""
    var artist = ""
    var playing = false
    /// Seconds at `at`; it moves on from there while playing.
    var position: Double = 0
    var at = Date(timeIntervalSince1970: 0)
    /// 0: unknown, as for a live stream.
    var duration = 0
    var volume = 0
    var detail = ""
    var controls: Set<String> = []
    var artwork: MediaArtwork?

    /// A `media.state` payload, or nil when it is malformed. Unknown control names and artwork over the limit are left out.
    static func parse(_ payload: [String: Any], at date: Date, reusing artwork: MediaArtwork? = nil) -> MediaDeviceState? {
        guard jsonInteger(payload["version"]) == 1, let playing = jsonBool(payload["playing"]),
              let position = jsonInteger(payload["position"]), (0...maximumSeconds).contains(position),
              let duration = jsonInteger(payload["duration"]), (0...maximumSeconds).contains(duration),
              let volume = jsonInteger(payload["volume"]), (0...100).contains(volume) else { return nil }
        var state = MediaDeviceState()
        if let list = payload["controls"], !(list is NSNull) {
            guard let names = list as? [Any] else { return nil }
            state.controls = Set(names.prefix(16).compactMap { $0 as? String }).intersection(MediaSnapshot.allControls)
        } else {
            state.controls = Set(MediaSnapshot.allControls)
        }
        func text(_ key: String, _ limit: Int) -> String {
            String((payload[key] as? String ?? "").map { $0.isNewline ? " " : $0 }.prefix(limit))
        }
        state.player = text("player", 64)
        state.title = text("title", 256)
        state.artist = text("artist", 256)
        state.detail = text("detail", 256)
        state.playing = playing
        state.position = Double(position)
        state.at = date
        state.duration = duration
        state.volume = volume
        if let encoded = payload["artwork"] as? String {
            state.artwork = artwork?.matches(encoded) == true ? artwork : MediaArtwork(encoded: encoded)
        }
        return state
    }

    /// The device named a player and has nothing to explain.
    var ready: Bool { !player.isEmpty && player != "Off" && detail.isEmpty }
    /// Worth a place on the card.
    var hasSomething: Bool { ready && (playing || !title.isEmpty) }
    func allows(_ control: String) -> Bool { ready && controls.contains(control) }

    func position(at now: Date) -> Double {
        let moved = playing ? position + max(0, now.timeIntervalSince(at)) : position
        return min(moved, Double(duration > 0 ? duration : Self.maximumSeconds))
    }

    func sameTrack(as other: MediaDeviceState) -> Bool {
        player == other.player && title == other.title && artist == other.artist && duration == other.duration
    }

    /// `next` as the following state: a report within two seconds of where the position is by now keeps it moving evenly
    /// (reports carry whole seconds and take a moment to arrive).
    func followed(by next: MediaDeviceState) -> MediaDeviceState {
        guard playing, next.playing, sameTrack(as: next), abs(position(at: next.at) - next.position) <= 2 else { return next }
        var next = next
        next.position = position
        next.at = at
        return next
    }

    /// What the card shows at once, before the device answers.
    func applying(_ action: MediaAction, at now: Date) -> MediaDeviceState {
        var next = self
        next.position = position(at: now)
        next.at = now
        switch action {
        case .toggle: next.playing.toggle()
        // The next title is not known yet; the bar starts again.
        case .next, .previous: next.position = 0
        case let .seek(seconds): next.position = Double(min(max(seconds, 0), duration > 0 ? duration : Self.maximumSeconds))
        case let .volume(percent): next.volume = min(max(percent, 0), 100)
        }
        return next
    }

    /// This report already has what `action` was to do on `guess`.
    func shows(_ action: MediaAction, of guess: MediaDeviceState) -> Bool {
        switch action {
        case .toggle: playing == guess.playing
        case .next, .previous: position(at: at) <= 3
        case .seek: abs(position - guess.position(at: at)) <= 3
        // A phone has about fifteen steps.
        case .volume: abs(volume - guess.volume) <= 7
        }
    }
}

/// One device on the card.
struct MediaCardSource: Identifiable, Equatable {
    let id: String
    let name: String
    /// "macos", "android", "windows", "linux", "ios"; nil when unknown.
    let platform: String?
    let state: MediaDeviceState
    /// The last command was refused or not answered.
    var failed = false
}

/// Why a device cannot show its player, in its own words.
struct MediaCardNote: Identifiable, Equatable {
    let id: String
    let name: String
    let text: String
}

/// Everything the media card draws. PanelModel.mediaCard is nil when there is nothing to show.
struct MediaCardState: Equatable {
    var sources: [MediaCardSource] = []
    var shownID: String?
    /// Shown only while no device has anything to play.
    var notes: [MediaCardNote] = []
    /// This Mac's player (Automatic, Music, Spotify, another app), for its chip's menu.
    var player: MediaPlayer = .off
    var choices: [MediaPlayer] = MediaPlayer.fixed
    /// The panel is open: the position moves on once a second.
    var live = false

    var shown: MediaCardSource? { sources.first { $0.id == shownID } ?? sources.first }
}

struct MediaCardActions {
    var select: (String) -> Void = { _ in }
    var send: (MediaAction, String) -> Void = { _, _ in }
    var setPlayer: (MediaPlayer) -> Void = { _ in }
    var dismissNote: (String) -> Void = { _ in }
}

@MainActor
final class MediaDevices: ObservableObject {
    /// This Mac's place among the devices.
    nonisolated static let thisMac = "this-mac"
    private static let hiddenNotesKey = "media.hiddenNotes"
    private static let answerSeconds: TimeInterval = 8
    /// After an accepted command: how long its effect stays up without a new report from the device.
    private static let settleSeconds: TimeInterval = 4
    private static let maximumWaiting = 4
    /// This Mac's player is read while the panel is open or another device shows it; older than this, it may be long over.
    private static let freshSeconds: TimeInterval = 60

    private struct Entry {
        var confirmed: MediaDeviceState
        /// What the card shows while a command is on its way.
        var guess: MediaDeviceState?
        var pending: (request: String, action: MediaAction)?
        /// Commands made while one is on its way; a newer seek or volume replaces an older one.
        var waiting: [MediaAction] = []
        var failed = false
        /// Counts what timers belong to: a later command makes an earlier timer mean nothing.
        var turn = 0
        var startedAt = Date.distantPast
        /// The last report, whatever it said.
        var heardAt = Date.distantPast
        var shown: MediaDeviceState { guess ?? confirmed }
    }

    @Published private var entries: [String: Entry] = [:]
    @Published private var hiddenNotes: Set<String>
    /// The person's own choice; it holds until that device stops playing by itself.
    private var picked: String?
    private var current: String?
    private var sequence = 0
    private var trackTurn = 0
    private var openedAt = Date.distantPast
    private let defaults: UserDefaults
    private let clock: () -> Date
    private let after: (TimeInterval, @escaping @MainActor () -> Void) -> Void

    /// Sends a command to a device, or to this Mac's own player; the answer comes to `result`.
    var transmit: (_ deviceID: String, _ request: String, _ action: MediaAction, _ sequence: Int) -> Bool = { _, _, _, _ in false }
    /// Reads this Mac's player once.
    var refreshThisMac: () -> Void = {}

    /// The panel is on screen. This Mac's player is read when it opens, not on a timer.
    var panelOpen = false {
        didSet {
            guard panelOpen, !oldValue else { return }
            openedAt = clock()
            refreshThisMac()
        }
    }

    init(defaults: UserDefaults = .standard, clock: @escaping () -> Date = Date.init,
         after: @escaping (TimeInterval, @escaping @MainActor () -> Void) -> Void = { delay, work in
             Task { @MainActor in
                 try? await Task.sleep(nanoseconds: UInt64(delay * 1_000_000_000))
                 work()
             }
         }) {
        self.defaults = defaults
        self.clock = clock
        self.after = after
        hiddenNotes = Set(defaults.stringArray(forKey: Self.hiddenNotesKey) ?? [])
    }

    // MARK: What devices report

    func receive(_ payload: [String: Any], from id: String) {
        guard let state = MediaDeviceState.parse(payload, at: clock(), reusing: entries[id]?.confirmed.artwork) else { return }
        var entry = entries[id] ?? Entry(confirmed: MediaDeviceState())
        let before = entry.shown
        entry.heardAt = clock()
        entry.confirmed = entry.confirmed.followed(by: state)
        if let guess = entry.guess {
            // While a command is on its way, a report from before it must not undo it on screen.
            let keep = entry.pending.map { !state.shows($0.action, of: guess) && state.title == guess.title } ?? false
            if !keep { entry.guess = nil }
        }
        let after = entry.shown
        let started = after.hasSomething && after.playing && !before.playing
        if started { entry.startedAt = state.at }
        entries[id] = entry
        if state.detail.isEmpty { hide(id, false) }
        if picked == id, before.playing, !after.playing { picked = nil }
        // Something else starts while the pick is only paused: that is what plays now.
        if started, let pick = picked, pick != id, entries[pick]?.shown.playing != true { picked = nil }
        choose()
        if id == Self.thisMac { refreshWhenTrackEnds(state) }
    }

    /// A device left, or may not take part any more.
    func remove(_ id: String) {
        guard entries[id] != nil else { return }
        entries[id] = nil
        choose()
    }

    /// Keeps only the devices that may take part; `thisMacOn`: Media is on here.
    func keep(_ allowed: (String) -> Bool, thisMacOn: Bool) {
        for id in Array(entries.keys) where !(id == Self.thisMac ? thisMacOn : allowed(id)) { entries[id] = nil }
        choose()
    }

    /// The panel shows this Mac's next track when the current one is over, without waiting for a heartbeat.
    private func refreshWhenTrackEnds(_ state: MediaDeviceState) {
        // Every report starts the wait again; one that is at the end already waits for the heartbeat, or a stuck player would poll.
        trackTurn += 1
        let turn = trackTurn
        guard panelOpen, state.playing, state.position < Double(state.duration) else { return }
        after(Double(state.duration) - state.position + 1) { [weak self] in
            guard let self, self.trackTurn == turn, self.panelOpen, let now = self.entries[Self.thisMac]?.confirmed, now.playing, now.sameTrack(as: state),
                  now.position(at: self.clock()) >= Double(now.duration) else { return }
            self.refreshThisMac()
        }
    }

    // MARK: Which one shows

    func select(_ id: String) {
        guard entries[id] != nil else { return }
        picked = id
        choose()
    }

    private func choose() {
        if let pick = picked, entries[pick]?.shown.hasSomething != true { picked = nil }
        let sources = entries.filter { $0.value.shown.hasSomething }
            .sorted { ($0.value.startedAt, $1.key) > ($1.value.startedAt, $0.key) }
            .map { (id: $0.key, playing: $0.value.shown.playing) }
        let next = Self.choice(sources, picked: picked, current: current)
        if next != current { objectWillChange.send() }
        current = next
    }

    /// The person's pick, else the one shown while it plays, else one that plays now, else the last one shown.
    /// `sources`: devices with something to show, the one that started last first.
    static func choice(_ sources: [(id: String, playing: Bool)], picked: String?, current: String?) -> String? {
        if let picked, sources.contains(where: { $0.id == picked }) { return picked }
        if let current, sources.contains(where: { $0.id == current && $0.playing }) { return current }
        if let playing = sources.first(where: \.playing) { return playing.id }
        if let current, sources.contains(where: { $0.id == current }) { return current }
        return sources.first?.id
    }

    // MARK: Commands

    func send(_ action: MediaAction, to id: String) {
        guard var entry = entries[id], entry.shown.allows(action.name) else { return }
        if entry.pending != nil {
            if let same = entry.waiting.firstIndex(where: { $0.name == action.name && !$0.value.isEmpty }) {
                entry.waiting.remove(at: same)
            }
            guard entry.waiting.count < Self.maximumWaiting else { return }
            entry.waiting.append(action)
        }
        // Using a device is choosing it: pausing it must not make the card jump to another one.
        picked = id
        entry.failed = false
        entry.guess = entry.shown.applying(action, at: clock())
        let idle = entry.pending == nil
        entries[id] = entry
        choose()
        if idle { start(action, on: id) }
    }

    private func start(_ action: MediaAction, on id: String) {
        let request = UUID().uuidString.lowercased()
        sequence += 1
        entries[id]?.turn += 1
        entries[id]?.pending = (request, action)
        guard transmit(id, request, action, sequence) else { result(request, accepted: false, from: id); return }
        after(Self.answerSeconds) { [weak self] in self?.result(request, accepted: false, from: id) }
    }

    /// The device's answer to `request`; an answer that is not awaited (late, or from another device) does nothing.
    func result(_ request: String, accepted: Bool, from id: String) {
        guard var entry = entries[id], entry.pending?.request == request else { return }
        entry.pending = nil
        if accepted, !entry.waiting.isEmpty {
            let next = entry.waiting.removeFirst()
            entries[id] = entry
            start(next, on: id)
            return
        }
        entry.waiting = []
        entry.turn += 1
        let turn = entry.turn
        if !accepted {
            entry.guess = nil
            entry.failed = true
        }
        entries[id] = entry
        choose()
        // Accepted: the player's own report follows, and without one it did nothing. Refused: the line goes again.
        after(Self.settleSeconds) { [weak self] in
            guard let self, self.entries[id]?.turn == turn else { return }
            self.entries[id]?.guess = nil
            self.entries[id]?.failed = false
            self.choose()
        }
    }

    // MARK: The card

    func dismissNote(_ id: String) { hide(id, true) }

    private func hide(_ id: String, _ hidden: Bool) {
        guard hiddenNotes.contains(id) != hidden else { return }
        if hidden { hiddenNotes.insert(id) } else { hiddenNotes.remove(id) }
        defaults.set(hiddenNotes.sorted(), forKey: Self.hiddenNotesKey)
    }

    /// The card, or nil when no device has anything to show or explain. `devices`: the connected ones, in the panel's
    /// order; this Mac comes last. Only a phone's explanation is shown: a computer with no player open has nothing to fix.
    func card(devices: [(id: String, name: String, platform: String?)], player: MediaPlayer, choices: [MediaPlayer],
              live: Bool) -> MediaCardState? {
        let thisMac = (id: Self.thisMac, name: L10n.text("settings.thisMac", fallback: "This Mac"), platform: Optional("macos"))
        let sources = (devices + [thisMac]).compactMap { device -> MediaCardSource? in
            guard let entry = entries[device.id], entry.shown.hasSomething else { return nil }
            // The panel has just opened and this Mac's player is still being read: not the song from an hour ago.
            if device.id == Self.thisMac, entry.heardAt < openedAt, openedAt.timeIntervalSince(entry.heardAt) > Self.freshSeconds { return nil }
            return MediaCardSource(id: device.id, name: device.name, platform: device.platform, state: entry.shown, failed: entry.failed)
        }
        let notes = devices.compactMap { device -> MediaCardNote? in
            guard device.platform == "android", !hiddenNotes.contains(device.id),
                  let detail = entries[device.id]?.confirmed.detail, !detail.isEmpty else { return nil }
            return MediaCardNote(id: device.id, name: device.name, text: detail)
        }
        guard !sources.isEmpty || !notes.isEmpty else { return nil }
        return MediaCardState(sources: sources, shownID: current, notes: notes, player: player, choices: choices, live: live)
    }
}
