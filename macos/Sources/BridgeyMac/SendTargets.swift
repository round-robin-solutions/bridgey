import Foundation
import SwiftUI

// Which devices the send surfaces list (the send sheet, the Tray, the drop tiles and the Share
// chooser): the connected ones, then the paired ones that are away, whose sends wait for them (WaitingSends.swift).

/// The connected devices that take files.
@MainActor
func sendTargets(_ pairing: PairingCoordinator) -> [SendTarget] {
    let platforms = devicePlatforms(pairing)
    return pairing.connectedPhones
        .filter { pairing.isFeatureAvailable(.files, for: $0.id) }
        .map { SendTarget(id: $0.id, name: $0.name, battery: $0.state.battery, platform: platforms[$0.id]) }
}

/// Paired devices that are not connected, with Files on here. Servers are never listed.
@MainActor
func awaySendTargets(_ pairing: PairingCoordinator) -> [SendTarget] {
    let connected = Set(pairing.connectedPhones.map(\.id))
    let platforms = devicePlatforms(pairing)
    return pairing.browserDevices()
        .filter { !connected.contains($0.id) && pairing.observedSettings.isEnabled(.files, for: $0.id) }
        .map { SendTarget(id: $0.id, name: $0.name, platform: platforms[$0.id], away: true, held: pairing.disconnectHold.holds($0.id)) }
}

@MainActor
func allSendTargets(_ pairing: PairingCoordinator) -> [SendTarget] { sendTargets(pairing) + awaySendTargets(pairing) }

/// What kind of device each paired one is ("android", "macos", "windows", "linux", "ios"), when known.
@MainActor
func devicePlatforms(_ pairing: PairingCoordinator) -> [String: String] {
    DevicePlatforms.shared.resolve(pairing.browserDevices().map { ($0.id, $0.platform) })
}

/// Remembers what kind of device each paired one is, so a Mac or a PC that is away is not drawn as a phone.
@MainActor
final class DevicePlatforms {
    static let shared = DevicePlatforms(defaults: .standard)
    static let key = "send.devicePlatforms"

    private let defaults: UserDefaults
    private var known: [String: String]

    init(defaults: UserDefaults) {
        self.defaults = defaults
        known = defaults.dictionary(forKey: Self.key) as? [String: String] ?? [:]
    }

    /// `devices`: every paired device and what it shows now, empty when unknown. Devices no longer paired are dropped.
    func resolve(_ devices: [(id: String, platform: String)]) -> [String: String] {
        var next: [String: String] = [:]
        for device in devices { next[device.id] = device.platform.isEmpty ? known[device.id] : device.platform }
        if next != known {
            known = next
            defaults.set(next, forKey: Self.key)
        }
        return next
    }
}

enum SendTargetChoice {
    /// The device a send surface aims at. What is chosen stays while the surface is open, connected or away, so a brief
    /// drop never moves a send to another device. Opening again prefers a connected device to one that is away.
    /// `asked`: the device the surface was opened for, which wins.
    static func pick(_ targets: [SendTarget], current: String?, asked: String? = nil, opening: Bool = false, preferred: ([String]) -> String?) -> String? {
        if let asked, targets.contains(where: { $0.id == asked }) { return asked }
        let connected = targets.filter { !$0.away }.map(\.id)
        if let current, let target = targets.first(where: { $0.id == current }), !(opening && target.away && !connected.isEmpty) {
            return current
        }
        return preferred(connected.isEmpty ? targets.map(\.id) : connected)
    }
}

/// The device chips, wrapping onto more lines.
struct SendTargetChips: View {
    let targets: [SendTarget]
    let selected: String?
    let select: (String) -> Void

    var body: some View {
        SetupWrap(spacing: 8, lineSpacing: 8) {
            ForEach(targets) { target in
                SendTargetChip(target: target, selected: target.id == selected) { select(target.id) }
            }
        }
    }
}
