import Combine
import Foundation

/*
 * Settings that follow the person's list (docs/protocol.md "Accounts", settings records): what is changed here is signed by
 * the shared code and goes to every listed device, and what this Mac hears is applied through Settings sync's own switches.
 * A device that joins starts with the values the list has. Also this Mac's own data: its name, its switches for each device,
 * and the apps muted here.
 */
@MainActor
final class AccountSettings {
    /// These let one device see or control another: chosen on each device, never carried by the list.
    static let never: Set<SyncKey> = [.featureRemoteInput, .featureMacActions, .featureScreen]
    static let keys = SyncKey.allCases.filter { !never.contains($0) && !SyncKey.storeOnlyOnMac.contains($0) }
    /// The shared code takes this much own data for one device.
    static let ownBytes = 4_096

    private let account: AccountController
    private let settings: BridgeySettings
    private let sync: SettingsSyncController
    private var cancellables: Set<AnyCancellable> = []
    private var applying = false
    private var lastOwn: Data?

    init(account: AccountController, settings: BridgeySettings, sync: SettingsSyncController) {
        self.account = account
        self.settings = settings
        self.sync = sync
    }

    func start() {
        account.onSettings = { [weak self] in self?.take(all: false) }
        account.onJoined = { [weak self] in
            self?.takeOwn()
            self?.take(all: true)
            self?.changed()
        }
        // Also when a list has just been started here: its first values are this Mac's.
        let changes: [AnyPublisher<Void, Never>] = [
            account.$status.map(\.state).removeDuplicates().map { _ in () }.eraseToAnyPublisher(),
            sync.$revision.map { _ in () }.eraseToAnyPublisher(),
            settings.$deviceName.map { _ in () }.eraseToAnyPublisher(),
            settings.$deviceFeatures.map { _ in () }.eraseToAnyPublisher(),
            settings.$mutedAlertApps.map { _ in () }.eraseToAnyPublisher(),
        ]
        Publishers.MergeMany(changes)
            .debounce(for: .seconds(1), scheduler: DispatchQueue.main)
            .sink { [weak self] _ in self?.changed() }
            .store(in: &cancellables)
    }

    /// The person's values here that the list does not have, or that are newer than the list's.
    private func changed() {
        guard account.listed, !applying else { return }
        let theirs = account.data().settings
        if sync.enabled {
            var values: [String: Any] = [:]
            for key in Self.keys where !sync.excluded.contains(key) {
                let record = sync.engine.record(key)
                // Never chosen here: nothing to pass on.
                guard record.stamp.changedAt > 0 else { continue }
                let listed = theirs[key.rawValue] as? [String: Any]
                if key.value(fromJSON: listed?["value"]) == record.value { continue }
                if let at = jsonInteger(listed?["changedAt"]), Int64(at) >= record.stamp.changedAt { continue }
                values[key.rawValue] = record.value.json
            }
            account.put(settings: values)
        }
        putOwn()
    }

    /// `all`: this Mac has just joined, and starts as the other devices are. Otherwise only what changed later than here.
    private func take(all: Bool) {
        guard sync.enabled, !applying else { return }
        applying = true
        defer { applying = false }
        for (name, raw) in account.data().settings {
            guard let key = SyncKey(rawValue: name), Self.keys.contains(key), !sync.excluded.contains(key), let record = raw as? [String: Any],
                  let value = key.value(fromJSON: record["value"]), let at = jsonInteger(record["changedAt"]),
                  let setting = sync.engine.settings[key], !setting.matches(value) else { continue }
            if all || Int64(at) > sync.engine.record(key).stamp.changedAt { setting.write(value) }
        }
        sync.localChanged()
    }

    // MARK: This Mac's own data

    /// Only choices made by hand, and never one that lets a device control this Mac.
    static func own(name: String, features: [String: [BridgeyFeature: Bool]], muted: [String], listed: Set<String>) -> [String: Any] {
        var switches: [String: [String: Bool]] = [:]
        for (id, choices) in features where listed.contains(id.lowercased()) {
            let kept = choices.filter { !$0.key.needsDeviceGrant }
            if !kept.isEmpty { switches[id.lowercased()] = Dictionary(uniqueKeysWithValues: kept.map { ($0.key.rawValue, $0.value) }) }
        }
        var short = sanitizedPeerName(name, fallback: "Mac")
        while short.utf8.count > 64 { short.removeLast() }
        var out: [String: Any] = ["name": short, "switches": switches]
        let package = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._-")
        out["apps"] = Dictionary(muted.filter { $0.utf8.count <= 255 && $0.unicodeScalars.allSatisfy(package.contains) }.map { ($0, false) },
                                 uniquingKeysWith: { first, _ in first })
        // Too much for one device: the app choices go first, then the switches.
        for key in ["apps", "switches"] where (try? JSONSerialization.data(withJSONObject: out))?.count ?? .max > ownBytes { out[key] = nil }
        return out
    }

    private func putOwn() {
        let data = Self.own(name: settings.deviceName, features: settings.deviceFeatures, muted: settings.mutedAlertApps.apps.keys.sorted(),
                            listed: Set(account.trust.members.map(\.id)))
        guard let encoded = try? JSONSerialization.data(withJSONObject: data, options: .sortedKeys), encoded != lastOwn else { return }
        lastOwn = encoded
        if let me = account.trust.members.first(where: \.isSelf)?.id, let there = account.data().own[me] as? [String: Any],
           let known = try? JSONSerialization.data(withJSONObject: there, options: .sortedKeys), known == encoded { return }
        // A name the shared code would write differently is left out: the list has one already.
        if !account.put(own: data) { account.put(own: data.filter { $0.key != "name" }) }
    }

    /// This Mac was on the list before (restored with the same ID): its own choices come back, where none has been made since.
    private func takeOwn() {
        guard let me = account.trust.members.first(where: \.isSelf)?.id, let own = account.data().own[me] as? [String: Any] else { return }
        for (id, raw) in own["switches"] as? [String: Any] ?? [:] {
            for (name, value) in raw as? [String: Any] ?? [:] {
                guard let feature = BridgeyFeature(rawValue: name), !feature.needsDeviceGrant, let on = jsonBool(value),
                      settings.deviceFeatures[id]?[feature] == nil else { continue }
                settings.setForDevice(id, feature: feature, enabled: on)
            }
        }
        for (package, on) in own["apps"] as? [String: Any] ?? [:] where jsonBool(on) == false && settings.mutedAlertApps.apps[package] == nil {
            settings.muteAlertApp(package, name: package)
        }
    }
}
