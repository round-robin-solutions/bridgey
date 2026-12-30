import Foundation
import UIKit

/// What plays on paired computers, with its controls (rust/client/src/media.rs). iOS lets no app see what other apps play, so
/// this device never offers a player of its own. In memory only.
@MainActor
final class MediaModel: ObservableObject, SessionFeature {
    struct Player: Equatable {
        var name = ""
        var title = ""
        var artist = ""
        var playing = false
        /// Seconds, as of `at`.
        var position: Double = 0
        var at = Date()
        var duration: Double = 0
        var volume: Double = 0
        var controls: Set<String> = []
        var artwork: UIImage?
        var detail = ""

        /// Worth a card: a named player with something in it.
        var shown: Bool { !name.isEmpty && name != "Off" && detail.isEmpty && (playing || !title.isEmpty) }

        func position(at now: Date) -> Double {
            let moved = playing ? position + max(0, now.timeIntervalSince(at)) : position
            return duration > 0 ? min(moved, duration) : moved
        }

        init(json: [String: Any], at now: Date = Date()) {
            func number(_ key: String) -> Double { (json[key] as? NSNumber)?.doubleValue ?? 0 }
            name = json["player"] as? String ?? ""
            title = json["title"] as? String ?? ""
            artist = json["artist"] as? String ?? ""
            detail = json["detail"] as? String ?? ""
            playing = json["playing"] as? Bool ?? false
            position = number("position")
            duration = number("duration")
            volume = number("volume")
            controls = Set(json["controls"] as? [String] ?? [])
            // The protocol allows 128 by 128 pixels; anything bigger is not drawn.
            artwork = (json["artwork"] as? String).flatMap { Data(base64Encoded: $0) }.flatMap(UIImage.init(data:))
                .flatMap { $0.size.width * $0.scale <= 128 && $0.size.height * $0.scale <= 128 ? $0 : nil }
            at = now
        }
    }

    private(set) weak var app: AppModel?
    private var client: CoreClient?
    @Published private(set) var players: [String: Player] = [:]
    /// The device the person picked on the card.
    @Published var chosen: String?

    func attach(_ app: AppModel) { self.app = app }

    func clientChanged(_ client: CoreClient?) {
        self.client = client
        if client == nil { players = [:] }
    }

    func handle(_ e: CoreEvent) {
        guard e.kind == .media, let id = e.deviceID else { return }
        switch e.name {
        case "state": players[id] = Player(json: e.json)
        case "cleared": players[id] = nil
        case "result":
            guard e.json["accepted"] as? Bool != true else { return }
            // What the computer last said stands again.
            let status = client?.phone(.media, deviceID: id, command: ["op": "status"]) ?? [:]
            if let state = status["state"] as? [String: Any] { players[id] = Player(json: state) }
            app?.notice = String(localized: "\(app?.deviceName(id) ?? "") didn’t do that.")
        default: break
        }
    }

    /// Devices with something to show, by name.
    var sources: [String] { players.filter { $0.value.shown }.keys.sorted { (app?.deviceName($0) ?? "") < (app?.deviceName($1) ?? "") } }

    /// The one on the card: the person's choice, else one that plays, else the first.
    var source: String? {
        let sources = sources
        if let chosen, sources.contains(chosen) { return chosen }
        return sources.first { players[$0]?.playing == true } ?? sources.first
    }

    /// Sends a command and shows its effect at once; the computer's next state is the truth.
    func send(_ action: String, value: Double? = nil, to id: String) {
        var command: [String: Any] = ["op": "command", "action": action]
        if let value { command["value"] = Int(value.rounded()) }
        guard client?.phone(.media, deviceID: id, command: command)["ok"] as? Bool == true, var player = players[id] else { return }
        let now = Date()
        player.position = player.position(at: now)
        player.at = now
        switch action {
        case "toggle": player.playing.toggle()
        case "next", "previous": player.position = 0
        case "seek": player.position = value ?? 0
        case "volume": player.volume = value ?? 0
        default: break
        }
        players[id] = player
    }
}
