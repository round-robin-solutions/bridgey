import Combine
import Foundation

/*
 * What this Mac's list carries besides devices (docs/protocol.md "Accounts"). Settings that follow the person go through
 * Settings sync, which decides what changes here and what goes on the list (`ListSettings`). This hands it the list, and keeps
 * this Mac's own data there: its name, its switches for each device, the apps muted here and the settings it keeps different.
 */
@MainActor
final class AccountSettings {
    /// The shared code takes this much own data for one device.
    static let ownBytes = 4_096

    private let account: AccountController
    private let settings: BridgeySettings
    private let sync: SettingsSyncController
    private var cancellables: Set<AnyCancellable> = []
    /// Settings sync's part of the own data; nil until it has said so.
    private var keeps: [String: Any]?
    /// This Mac has just joined: its own choices from before come back first.
    private var takesOwn = false

    init(account: AccountController, settings: BridgeySettings, sync: SettingsSyncController) {
        self.account = account
        self.settings = settings
        self.sync = sync
    }

    func start() {
        account.onList = { [weak self] in self?.listChanged() }
        account.onJoined = { [weak self] in
            self?.takesOwn = true
            self?.listChanged()
        }
        let changes: [AnyPublisher<Void, Never>] = [
            settings.$deviceName.map { _ in () }.eraseToAnyPublisher(),
            settings.$deviceFeatures.map { _ in () }.eraseToAnyPublisher(),
            settings.$mutedAlertApps.map { _ in () }.eraseToAnyPublisher(),
        ]
        Publishers.MergeMany(changes)
            .debounce(for: .seconds(1), scheduler: DispatchQueue.main)
            .sink { [weak self] _ in self?.putOwn() }
            .store(in: &cancellables)
    }

    private func listChanged() {
        takeOwn()
        // Only now, with the stored list read: before that, nothing is known about it.
        if sync.list == nil { sync.list = link } else { sync.listChanged() }
        putOwn()
    }

    private var link: ListSettings {
        let account = self.account
        return ListSettings(
            on: { account.listed }, others: { account.trust.others.map(\.id) },
            name: { id in account.trust.members.first { $0.id == id }?.name },
            // Until the others' settings have come, an empty list would look as if nobody had chosen any.
            data: { account.settingsPending ? nil : account.listData },
            put: { account.put(settings: $0) },
            keep: { [weak self] in
                self?.keeps = $0
                self?.putOwn()
            },
            joining: { account.status.state == .joining })
    }

    // MARK: This Mac's own data

    /// Only choices made by hand, and never one that lets a device control this Mac.
    static func own(name: String, features: [String: [BridgeyFeature: Bool]], muted: [String], listed: Set<String>, keeps: [String: Any] = [:]) -> [String: Any] {
        var switches: [String: [String: Bool]] = [:]
        for (id, choices) in features where listed.contains(id.lowercased()) {
            let kept = choices.filter { !$0.key.needsDeviceGrant }
            if !kept.isEmpty { switches[id.lowercased()] = Dictionary(uniqueKeysWithValues: kept.map { ($0.key.rawValue, $0.value) }) }
        }
        var short = sanitizedPeerName(name, fallback: "Mac")
        while short.utf8.count > 64 { short.removeLast() }
        var out: [String: Any] = ["name": short, "switches": switches]
        if !keeps.isEmpty { out["keeps"] = keeps }
        let package = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._-")
        out["apps"] = Dictionary(muted.filter { $0.utf8.count <= 255 && $0.unicodeScalars.allSatisfy(package.contains) }.map { ($0, false) },
                                 uniquingKeysWith: { first, _ in first })
        // Too much for one device: the app choices go first, then the switches.
        for key in ["apps", "switches"] where (try? JSONSerialization.data(withJSONObject: out))?.count ?? .max > ownBytes { out[key] = nil }
        return out
    }

    private var me: String? { account.trust.members.first(where: \.isSelf)?.id }

    private func putOwn() {
        // What this Mac kept before must not be written over before it is back.
        guard account.listed, !takesOwn, let me else { return }
        let there = account.own(me)
        let data = Self.own(name: settings.deviceName, features: settings.deviceFeatures, muted: settings.mutedAlertApps.apps.keys.sorted(),
                            listed: Set(account.trust.members.map(\.id)), keeps: keeps ?? there?["keeps"] as? [String: Any] ?? [:])
        // A name the shared code would write differently is left out: the list has one already.
        for own in [data, data.filter { $0.key != "name" }] {
            if let there, NSDictionary(dictionary: there).isEqual(to: own) { return }
            if account.put(own: own) { return }
        }
    }

    /// This Mac's own choices from before come back, where none has been made since. Under a new identity it is a new device on
    /// the list, so a Mac that was set up again takes those of the person's newest other Mac.
    private func takeOwn() {
        guard takesOwn, account.listed, !account.settingsPending else { return }
        takesOwn = false
        let macs = account.trust.others.filter { $0.platform == "macos" }.sorted { ($0.addedAt ?? .distantPast) > ($1.addedAt ?? .distantPast) }
        guard let own = me.flatMap({ account.own($0) }) ?? (account.restored ? macs.lazy.compactMap { self.account.own($0.id) }.first : nil) else { return }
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
