import Foundation

/*
 * Disconnect holds until Connect. Both ends of a pair redial on their own, so ending one session is not enough: while
 * a device is held, this Mac does not dial it, closes the reconnects it starts and leaves it out of Connect anywhere.
 * Connect on the device's chip (or pairing with it again) lets it back. Kept in preferences, so an update that restarts
 * Bridgey does not connect it; Forget and Reset > Everything remove it with the other `reconnect.` keys.
 */
struct DisconnectHold: Equatable {
    static let defaultsKey = "reconnect.heldDevices"

    private(set) var ids: Set<String>

    init(_ ids: Set<String> = []) { self.ids = Set(ids.map { $0.lowercased() }) }

    func holds(_ deviceID: String) -> Bool { ids.contains(deviceID.lowercased()) }

    /// Both return whether anything changed.
    mutating func hold(_ deviceID: String) -> Bool { ids.insert(deviceID.lowercased()).inserted }
    mutating func release(_ deviceID: String) -> Bool { ids.remove(deviceID.lowercased()) != nil }

    /// A held device's own reconnect (it sends its key at once) closes unanswered. A pairing it starts with a code goes
    /// on: a person confirms that one on both ends.
    func refusesOffer(from deviceID: String, committed: Bool) -> Bool { !committed && holds(deviceID) }

    static func load(from defaults: UserDefaults = .standard) -> DisconnectHold {
        DisconnectHold(Set(defaults.stringArray(forKey: defaultsKey) ?? []))
    }

    func save(to defaults: UserDefaults = .standard) {
        if ids.isEmpty { defaults.removeObject(forKey: Self.defaultsKey) } else { defaults.set(ids.sorted(), forKey: Self.defaultsKey) }
    }
}
