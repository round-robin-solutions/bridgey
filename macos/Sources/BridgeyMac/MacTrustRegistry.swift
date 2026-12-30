import Foundation
import os

struct MacTrustedDevice: Codable, Equatable {
    let id: String
    let name: String
    let identityKey: String
    /// Paired for a while only (Guests.swift). A record without `guest` is a permanent device. Times are Unix ms:
    /// `expiresAt` is the earlier of the end chosen here and the one the other device chose, and `guestSeenAt` the latest
    /// time this Mac saw, so a clock moved back while Bridgey is off ends the guest.
    var guest: Bool? = nil
    var expiresAt: Int64? = nil
    var ownEndsAt: Int64? = nil
    var peerEndsAt: Int64? = nil
    var guestSeenAt: Int64? = nil
    /// On the person's signed list (AccountController.swift): `account` while it is, `listed` when the list made this record
    /// and nobody compared a code with the device here.
    var account: Bool? = nil
    var listed: Bool? = nil

    var isGuest: Bool { guest == true }
}

/// The phones this Mac trusts, kept in the private pairing file (`MacPairingStore`).
final class MacTrustRegistry {
    private let store: MacPairingStore
    /// Phones forgotten in this run. They stay untrusted even if the pairing file could not be written.
    private var revoked = Set<String>()
    static let defaultsMigratedKey = "trust.defaultsMigrated"
    private(set) var guestClock: GuestClock
    /// Devices waiting for a check, or the computers that can give it: their key is known, so that `account.*` can go between
    /// them, and nothing else about them is trusted or written down (docs/protocol.md "Accounts").
    private var accountOnly: [String: String] = [:]

    init(store: MacPairingStore = .shared, migrating defaultsStores: [UserDefaults] = [.standard]) {
        self.store = store
        guestClock = GuestClock()
        dropEndedGuests()
        defaultsStores.forEach(migrateDefaults)
    }

    /// As the pairing file loads: guests whose time ran out while Bridgey was off, or whose clock moved back, are deleted
    /// before anything can connect. The clock then goes on from the latest time any guest was seen.
    @discardableResult
    func dropEndedGuests(wall: Int64 = Int64(Date().timeIntervalSince1970 * 1_000)) -> [String] {
        let guests = devices.filter(\.isGuest)
        let ended = guests.filter { GuestRules.overAtStart(wall: wall, expiresAt: $0.expiresAt ?? 0, seenAt: $0.guestSeenAt ?? 0) }.map(\.id)
        ended.forEach { remove(deviceID: $0) }
        guestClock = GuestClock(seenAt: guests.filter { !ended.contains($0.id) }.compactMap(\.guestSeenAt).max() ?? 0)
        return ended
    }

    /// The guest record of a device; nil for a permanent one.
    func guest(_ deviceID: String) -> MacTrustedDevice? {
        guard !revoked.contains(deviceID) else { return nil }
        return store.contents?.devices[deviceID].flatMap { $0.isGuest ? $0 : nil }
    }

    func guestPhase(_ deviceID: String) -> GuestPhase? {
        guest(deviceID).map { GuestRules.phase(now: guestClock.now(), expiresAt: $0.expiresAt ?? 0) }
    }

    var guests: [MacTrustedDevice] { devices.filter(\.isGuest) }

    /// Makes a device a guest, or moves its end.
    func setGuest(_ deviceID: String, own: Int64?, peer: Int64?) {
        guard let end = GuestRules.earliest(own: own, peer: peer) else { return }
        let now = guestClock.now()
        _ = store.updateDevices { devices in
            devices[deviceID]?.guest = true
            devices[deviceID]?.expiresAt = end
            devices[deviceID]?.ownEndsAt = own
            devices[deviceID]?.peerEndsAt = peer
            devices[deviceID]?.guestSeenAt = now
        }
    }

    /// The time this Mac has seen, at most once a minute.
    func guestsSeen(_ now: Int64) {
        let stale = guests.filter { now - ($0.guestSeenAt ?? 0) >= 60_000 }.map(\.id)
        guard !stale.isEmpty else { return }
        _ = store.updateDevices { devices in stale.forEach { devices[$0]?.guestSeenAt = now } }
    }

    var deviceIDs: Set<String> { Set(store.contents.map { Array($0.devices.keys) } ?? []).subtracting(revoked) }

    var devices: [MacTrustedDevice] { (store.contents.map { Array($0.devices.values) } ?? []).filter { !revoked.contains($0.id) } }

    /// The pinned key. A guest past its end time is a stranger, also before the ticker deletes it.
    func identityKey(for deviceID: String) -> String? {
        if isAccountOnly(deviceID) { return accountOnly[deviceID.lowercased()] }
        guard !revoked.contains(deviceID), guestPhase(deviceID).map({ $0 == .open }) ?? true else { return nil }
        return store.contents?.devices[deviceID]?.identityKey
    }

    /// Known for `account.*` alone. A device with a record of its own never is.
    func isAccountOnly(_ deviceID: String) -> Bool { accountOnly[deviceID.lowercased()] != nil && !deviceIDs.contains(deviceID) }

    func setAccountOnly(_ peers: [AccountPeer]) { accountOnly = Dictionary(peers.map { ($0.id, $0.key) }, uniquingKeysWith: { first, _ in first }) }

    /// A device the list vouches for and this Mac has no record of: pinned to the key the signed list names. False when there
    /// is a record already, whatever its key: a list never replaces a key a person confirmed.
    func rememberListed(_ peer: AccountPeer, name: String) -> Bool {
        guard UUID(uuidString: peer.id) != nil, !name.isEmpty, Data(base64Encoded: peer.key) != nil,
              store.contents?.devices[peer.id] == nil else { return false }
        let device = MacTrustedDevice(id: peer.id, name: name, identityKey: peer.key, account: true, listed: true)
        guard store.updateDevices({ $0[peer.id] = device }) else { return false }
        revoked.remove(peer.id)
        return true
    }

    func setAccount(_ deviceID: String, _ on: Bool) {
        guard let device = store.contents?.devices[deviceID], (device.account == true) != on else { return }
        _ = store.updateDevices { $0[deviceID]?.account = on ? true : nil }
    }

    /// `guestUntil`: a guest from here on, saved in the same write as the key, so a crash never leaves a permanent device
    /// behind. Without it and with `keepsGuest` (a reconnect), a guest stays the guest it is.
    @discardableResult
    func remember(deviceID: String, name: String, identityKey: String, guestUntil: Int64? = nil, keepsGuest: Bool = true) -> Bool {
        guard UUID(uuidString: deviceID) != nil,
              !name.isEmpty,
              Data(base64Encoded: identityKey) != nil else { return false }
        var device = MacTrustedDevice(id: deviceID, name: name, identityKey: identityKey)
        if let guestUntil {
            device.guest = true
            device.expiresAt = guestUntil
            device.ownEndsAt = guestUntil
            device.guestSeenAt = guestClock.now()
        } else if keepsGuest, let known = guest(deviceID) {
            device.guest = true
            device.expiresAt = known.expiresAt
            device.ownEndsAt = known.ownEndsAt
            device.peerEndsAt = known.peerEndsAt
            device.guestSeenAt = known.guestSeenAt
        }
        // A reconnect saves the record again: what the list said about the same key stays. With a code compared here the
        // record is the person's own, and outlives the list.
        if let known = store.contents?.devices[deviceID], known.identityKey == identityKey, !device.isGuest {
            device.account = known.account
            device.listed = keepsGuest ? known.listed : nil
        }
        guard store.updateDevices({ $0[deviceID] = device }) else { return false }
        revoked.remove(deviceID)
        return true
    }

    func remove(deviceID: String) {
        revoked.insert(deviceID)
        if !store.updateDevices({ $0.removeValue(forKey: deviceID) }) {
            Logger(subsystem: BridgeyLog.subsystem, category: "pairing").error("forgetting a phone could not be saved; it stays untrusted until Bridgey quits")
        }
    }

    /// Pre-Keychain versions kept trust in UserDefaults. Read once; a key already pinned in the
    /// pairing file is never replaced from there.
    private func migrateDefaults(_ defaults: UserDefaults) {
        guard !defaults.bool(forKey: Self.defaultsMigratedKey) else { return }
        let ids = defaults.stringArray(forKey: "trustedDeviceIDs") ?? []
        var imported: [String: MacTrustedDevice] = [:]
        var importedKeys: [String] = []
        for id in ids where UUID(uuidString: id) != nil {
            let identityKeyName = "trusted.\(id).identityKey"
            let nameKey = "trusted.\(id).name"
            guard let identityKey = defaults.string(forKey: identityKeyName),
                  Data(base64Encoded: identityKey) != nil else { continue }
            let name = defaults.string(forKey: nameKey)?.trimmingCharacters(in: .whitespacesAndNewlines)
            imported[id] = MacTrustedDevice(
                id: id,
                name: name?.isEmpty == false ? name! : "Unknown device",
                identityKey: identityKey
            )
            importedKeys.append(contentsOf: [identityKeyName, nameKey])
        }
        guard imported.isEmpty || store.updateDevices({ $0.merge(imported) { existing, _ in existing } }) else { return }
        importedKeys.forEach(defaults.removeObject(forKey:))
        defaults.removeObject(forKey: "trustedDeviceIDs")
        defaults.set(true, forKey: Self.defaultsMigratedKey)
    }
}
