import Foundation

/*
 * Update all without a hub (docs/protocol.md "Update all, one step further"): the device the person used asks its own
 * devices, and each of those may pass the same run on once to its own. Pure, so every rule is unit tested. Android has
 * the same rules in MeshUpdates.kt.
 */

enum MeshStart: Equatable {
    /// This Mac updates itself, and nothing else: as before.
    case updateOnly
    /// It updates itself and passes the run on, once.
    case updateAndForward
    /// This run was here before: answered `accepted`, with nothing started twice and nothing passed on.
    case seen
}

/// The runs this Mac has seen: what stops loops and double installs. Kept for an hour, at most 64.
struct SeenUpdateRuns {
    static let keep: TimeInterval = 3600
    static let maximum = 64

    private struct Seen {
        let id: String
        let at: Date
        /// The device that sent the run itself (`forward`), whose name may then be shown.
        var direct: String?
    }

    /// Oldest first.
    private var runs: [Seen] = []

    /// A run of this Mac's own, so its echo is known.
    mutating func started(_ runID: String, now: Date) { note(runID, direct: nil, now: now) }

    /// Call once for an accepted start, never for a refused one. `mayForward`: "Update my other devices too" is on for the
    /// sender, and it is not a server, a guest or a device paired by link.
    mutating func decide(from deviceID: String, _ request: UpdateStartRequest, mayForward: Bool, now: Date) -> MeshStart {
        // The person's Retry names one device: never a run to pass on or to skip.
        guard let runID = request.runID, !request.retry else { return .updateOnly }
        prune(now)
        if let index = runs.firstIndex(where: { $0.id == runID }) {
            if request.forward, runs[index].direct == nil { runs[index].direct = deviceID }
            return .seen
        }
        note(runID, direct: request.forward ? deviceID : nil, now: now)
        return request.forward && mayForward ? .updateAndForward : .updateOnly
    }

    /// The device that started the run, known only once it has said so itself.
    func starter(_ runID: String) -> String? { runs.first { $0.id == runID }?.direct }

    private mutating func note(_ runID: String, direct: String?, now: Date) {
        prune(now)
        runs.append(Seen(id: runID, at: now, direct: direct))
        if runs.count > Self.maximum { runs.removeFirst(runs.count - Self.maximum) }
    }

    private mutating func prune(_ now: Date) {
        runs.removeAll { now.timeIntervalSince($0.at) >= Self.keep || now < $0.at }
    }
}
