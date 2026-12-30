import Foundation

/// A list kept on this device only: 7 days, in a file protected until the first unlock and left out of backups.
struct HistoryFile<Item: Codable> {
    let url: URL?

    static func named(_ name: String) -> HistoryFile {
        HistoryFile(url: FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent(name))
    }

    func load() -> [Item] {
        guard let url, let data = try? Data(contentsOf: url) else { return [] }
        return (try? JSONDecoder().decode([Item].self, from: data)) ?? []
    }

    func save(_ items: [Item]) {
        guard var url else { return }
        guard !items.isEmpty else {
            try? FileManager.default.removeItem(at: url)
            return
        }
        guard let data = try? JSONEncoder().encode(items) else { return }
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? data.write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? url.setResourceValues(values)
    }
}

enum HistoryRules {
    static let lifetime: TimeInterval = 7 * 86_400
    static let limit = 500

    /// A one-time code by itself is never kept.
    static func looksLikeCode(_ text: String) -> Bool {
        text.trimmingCharacters(in: .whitespacesAndNewlines).range(of: #"^\d{4,8}$"#, options: .regularExpression) != nil
    }
}

/// Text that went through Bridgey in the last 7 days, with search and pins, as on the phone and the Mac. Off until turned on.
@MainActor
final class ClipboardHistoryModel: ObservableObject {
    struct Clip: Identifiable, Equatable, Codable {
        var id = UUID()
        var text: String
        var date: Date
        var deviceName: String
        var received: Bool
        var pinned = false
    }

    @Published private(set) var clips: [Clip] = []
    private let settings: AppSettings
    private let file: HistoryFile<Clip>

    init(settings: AppSettings, file: HistoryFile<Clip>) {
        self.settings = settings
        self.file = file
        clips = file.load()
        prune()
    }

    /// The same text again moves to the top and keeps its pin.
    func record(_ text: String, deviceName: String, received: Bool, at now: Date = Date()) {
        guard settings.clipboardHistory, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, !HistoryRules.looksLikeCode(text) else { return }
        let pinned = clips.contains { $0.text == text && $0.pinned }
        clips.removeAll { $0.text == text }
        clips.insert(Clip(text: text, date: now, deviceName: deviceName, received: received, pinned: pinned), at: 0)
        prune(at: now)
        file.save(clips)
    }

    func prune(at now: Date = Date()) {
        var kept = clips.filter { $0.pinned || now.timeIntervalSince($0.date) < HistoryRules.lifetime }
        while kept.count > HistoryRules.limit, let last = kept.lastIndex(where: { !$0.pinned }) { kept.remove(at: last) }
        if kept != clips { clips = kept }
    }

    /// Pinned first, each newest first.
    func matching(_ query: String) -> [Clip] {
        let query = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let found = query.isEmpty ? clips : clips.filter { $0.text.localizedCaseInsensitiveContains(query) }
        return found.filter(\.pinned) + found.filter { !$0.pinned }
    }

    func togglePin(_ clip: Clip) {
        guard let i = clips.firstIndex(where: { $0.id == clip.id }) else { return }
        clips[i].pinned.toggle()
        file.save(clips)
    }

    func remove(_ clip: Clip) {
        clips.removeAll { $0.id == clip.id }
        file.save(clips)
    }

    /// Everything goes, pins too.
    func clear() {
        clips = []
        file.save(clips)
    }

    #if DEBUG
    func showDemo(_ clips: [Clip]) { self.clips = clips }
    #endif
}

/// The phone's alerts that reached this device in the last 7 days. Off until turned on. One-time codes and calls are not kept.
@MainActor
final class AlertHistoryModel: ObservableObject {
    struct Entry: Identifiable, Equatable, Codable {
        /// The phone's own ID for it: an alert that changes replaces itself.
        var id: String
        var date: Date
        var appName: String
        var title: String
        var text: String
        var deviceName: String
    }

    struct Day: Identifiable, Equatable {
        var date: Date
        var entries: [Entry]
        var id: Date { date }
    }

    @Published private(set) var entries: [Entry] = []
    private let settings: AppSettings
    private let file: HistoryFile<Entry>

    init(settings: AppSettings, file: HistoryFile<Entry>) {
        self.settings = settings
        self.file = file
        entries = file.load()
        prune()
    }

    func record(_ alert: PhoneAlert, at now: Date = Date()) {
        guard settings.alertHistory, alert.callType == nil, alert.code == nil, !HistoryRules.looksLikeCode(alert.text),
              !(alert.title.isEmpty && alert.text.isEmpty) else { return }
        // The same notification on the same day is the same row; Android uses an ID again later for another one.
        let day = Int(alert.date.timeIntervalSince1970 / 86_400)
        let id = "\(alert.id)\u{0}\(day)"
        entries.removeAll { $0.id == id }
        entries.append(Entry(id: id, date: alert.date, appName: alert.source, title: alert.title, text: alert.text, deviceName: alert.deviceName))
        entries.sort { $0.date > $1.date }
        prune(at: now)
        file.save(entries)
    }

    func prune(at now: Date = Date()) {
        let kept = Array(entries.filter { now.timeIntervalSince($0.date) < HistoryRules.lifetime }.prefix(HistoryRules.limit))
        if kept != entries { entries = kept }
    }

    /// By day, newest first.
    func days(matching query: String, calendar: Calendar = .current) -> [Day] {
        let query = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let found = query.isEmpty ? entries : entries.filter { e in [e.appName, e.title, e.text].contains { $0.localizedCaseInsensitiveContains(query) } }
        return Dictionary(grouping: found) { calendar.startOfDay(for: $0.date) }.map { Day(date: $0.key, entries: $0.value) }.sorted { $0.date > $1.date }
    }

    func remove(_ entry: Entry) {
        entries.removeAll { $0.id == entry.id }
        file.save(entries)
    }

    func clear() {
        entries = []
        file.save(entries)
    }

    #if DEBUG
    func showDemo(_ entries: [Entry]) { self.entries = entries }
    #endif
}
