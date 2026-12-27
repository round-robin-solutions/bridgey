import AppKit
import Combine
import QuickLookThumbnailing
import SwiftUI
import UniformTypeIdentifiers

// Files 2.0: the Send to phone sheet. Recent files (Downloads, Desktop, Documents, recently opened) and recent
// screenshots as a Telegram-style grid with numbered selection, drag and drop anywhere on the sheet, and
// Browse... (the system panel) only as a fallback. Opened from the panel's File menu and the send bar.

// MARK: - Targets

/// A device a send can go to (SendTargets.swift).
struct SendTarget: Identifiable, Equatable {
    let id: String
    let name: String
    var battery: RemoteBatteryStatus?
    /// "android", "macos", "windows" and so on, for its picture; nil when unknown.
    var platform: String?
    /// Paired but not connected: a send waits until it is back.
    var away = false
    /// Away because it was disconnected on this Mac, so it stays away until Connect.
    var held = false
}

// MARK: - Candidates

/// A file or folder the sheet offers.
struct SendCandidate: Identifiable, Equatable, Hashable {
    let url: URL
    let name: String
    let size: Int64
    let date: Date
    let isDirectory: Bool
    var isScreenshot = false

    var id: String { url.path }
}

/// Which Spotlight results the sheet shows. Pure, so it is unit tested.
enum RecentFileFilter {
    /// Matches the folder names Spotlight indexes but people never mean to send.
    private static let skippedComponents: Set<String> = [".Trash", "Library", "node_modules", ".git", "DerivedData"]

    static func include(path: String, name: String, size: Int64, isDirectory: Bool, home: String) -> Bool {
        guard !name.isEmpty, !name.hasPrefix("."), !name.hasPrefix("~$") else { return false }
        let lower = name.lowercased()
        if lower.hasSuffix(".bridgey-part") || lower.hasSuffix(".download") || lower.hasSuffix(".crdownload") || lower.hasSuffix(".part") {
            return false
        }
        if isDirectory { return false }
        // Up to the largest any device takes (FileLimits): a film over 10 GiB shows, and a device without large files
        // says it is too large when it is sent.
        guard size > 0, size <= FileLimits.large else { return false }
        guard path.hasPrefix(home + "/") else { return false }
        let components = path.dropFirst(home.count + 1).split(separator: "/").map(String.init)
        // Inside a package (an app, a photo library) or a hidden or skipped folder.
        for component in components.dropLast() {
            if component.hasPrefix(".") || skippedComponents.contains(component) { return false }
            let ext = (component as NSString).pathExtension.lowercased()
            if ["app", "photoslibrary", "bundle", "framework", "xcodeproj", "xcworkspace", "rtfd", "pages", "key", "numbers"].contains(ext) {
                return false
            }
        }
        return true
    }

    /// Newest first, one row per path, at most `limit`.
    static func ordered(_ items: [SendCandidate], limit: Int) -> [SendCandidate] {
        var seen = Set<String>()
        return Array(items.sorted { $0.date == $1.date ? $0.name < $1.name : $0.date > $1.date }
            .filter { seen.insert($0.id).inserted }
            .prefix(limit))
    }
}

/// Spotlight queries behind the sheet: recent files in Downloads, Desktop and Documents (opened or added in
/// the last 30 days), and screen captures anywhere in the home folder. Results arrive in a few hundred
/// milliseconds; nothing is read until the sheet opens, and the queries stop when it closes.
@MainActor
final class RecentFilesQuery: ObservableObject {
    @Published private(set) var recent: [SendCandidate] = []
    @Published private(set) var screenshots: [SendCandidate] = []
    @Published private(set) var gathered = false
    /// Spotlight gave nothing and none of the three folders could be listed: Files and Folders access is off.
    @Published private(set) var accessDenied = false
    /// How long the first results took, for the report and diagnostics (no names).
    private(set) var firstResultsMilliseconds: Int?

    static let recentLimit = 40
    static let screenshotLimit = 20

    private var recentQuery: NSMetadataQuery?
    private var screenshotQuery: NSMetadataQuery?
    private var observers: [NSObjectProtocol] = []
    private var startedAt = Date()
    private var gatherTimeout: DispatchWorkItem?
    private var fallback: [SendCandidate] = []
    private let home = FileManager.default.homeDirectoryForCurrentUser.standardizedFileURL.path

    /// Spotlight that has not answered by then (it can stall without Files and Folders access) gives way to a
    /// plain listing of the three folders.
    static let gatherTimeout: TimeInterval = 1.5

    func start() {
        guard recentQuery == nil else { return }
        startedAt = Date()
        let timeout = DispatchWorkItem { [weak self] in self?.gatherTimedOut() }
        gatherTimeout = timeout
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.gatherTimeout, execute: timeout)
        let manager = FileManager.default
        let scopes = [FileManager.SearchPathDirectory.downloadsDirectory, .desktopDirectory, .documentDirectory]
            .compactMap { manager.urls(for: $0, in: .userDomainMask).first }
        let since = Date().addingTimeInterval(-30 * 24 * 60 * 60) as NSDate
        let recent = NSMetadataQuery()
        recent.searchScopes = scopes
        recent.predicate = NSPredicate(format: "(kMDItemLastUsedDate >= %@ || kMDItemDateAdded >= %@) && kMDItemContentTypeTree != 'public.folder'", since, since)
        recent.sortDescriptors = [NSSortDescriptor(key: "kMDItemLastUsedDate", ascending: false)]
        let shots = NSMetadataQuery()
        shots.searchScopes = [NSMetadataQueryUserHomeScope]
        shots.predicate = NSPredicate(format: "kMDItemIsScreenCapture == 1")
        shots.sortDescriptors = [NSSortDescriptor(key: "kMDItemContentCreationDate", ascending: false)]
        recentQuery = recent
        screenshotQuery = shots
        let center = NotificationCenter.default
        for query in [recent, shots] {
            for name in [Notification.Name.NSMetadataQueryDidFinishGathering, .NSMetadataQueryDidUpdate] {
                observers.append(center.addObserver(forName: name, object: query, queue: .main) { [weak self] _ in
                    Task { @MainActor [weak self] in self?.refresh() }
                })
            }
            query.start()
        }
    }

    func stop() {
        gatherTimeout?.cancel()
        gatherTimeout = nil
        observers.forEach(NotificationCenter.default.removeObserver)
        observers = []
        recentQuery?.stop()
        screenshotQuery?.stop()
        recentQuery = nil
        screenshotQuery = nil
    }

    private func refresh() {
        if let recentQuery {
            recentQuery.disableUpdates()
            recent = RecentFileFilter.ordered(candidates(recentQuery, screenshot: false), limit: Self.recentLimit)
            recentQuery.enableUpdates()
        }
        if let screenshotQuery {
            screenshotQuery.disableUpdates()
            screenshots = RecentFileFilter.ordered(candidates(screenshotQuery, screenshot: true), limit: Self.screenshotLimit)
            screenshotQuery.enableUpdates()
        }
        if !fallback.isEmpty { recent = RecentFileFilter.ordered(recent + fallback, limit: Self.recentLimit) }
        let finished = !(recentQuery?.isGathering ?? false) && !(screenshotQuery?.isGathering ?? false)
        if finished && !gathered { finishGathering() }
    }

    private func gatherTimedOut() {
        guard !gathered else { return }
        finishGathering()
    }

    private func finishGathering() {
        gathered = true
        gatherTimeout?.cancel()
        if firstResultsMilliseconds == nil { firstResultsMilliseconds = Int(Date().timeIntervalSince(startedAt) * 1000) }
        guard recent.isEmpty else { return }
        let home = home
        Task.detached(priority: .userInitiated) { [weak self] in
            let (items, denied) = Self.listFolders(home: home)
            await MainActor.run { [weak self] in
                guard let self else { return }
                self.fallback = items
                self.accessDenied = denied && items.isEmpty && self.screenshots.isEmpty
                self.recent = RecentFileFilter.ordered(self.recent + items, limit: Self.recentLimit)
            }
        }
    }

    /// The top level of Downloads, Desktop and Documents, changed in the last 30 days. The first listing may
    /// ask once for each folder (macOS Files and Folders privacy).
    nonisolated static func listFolders(home: String, now: Date = Date(), folders: [URL]? = nil) -> ([SendCandidate], Bool) {
        let manager = FileManager.default
        let since = now.addingTimeInterval(-30 * 24 * 60 * 60)
        let keys: [URLResourceKey] = [.isDirectoryKey, .fileSizeKey, .contentModificationDateKey, .addedToDirectoryDateKey]
        var items: [SendCandidate] = []
        var denied = 0
        let sources: [URL]
        if let folders {
            sources = folders
        } else {
            sources = [FileManager.SearchPathDirectory.downloadsDirectory, .desktopDirectory, .documentDirectory]
                .compactMap { manager.urls(for: $0, in: .userDomainMask).first }
        }
        for folder in sources {
            guard let entries = try? manager.contentsOfDirectory(at: folder, includingPropertiesForKeys: keys, options: [.skipsHiddenFiles]) else {
                denied += 1
                continue
            }
            for url in entries {
                guard let values = try? url.resourceValues(forKeys: Set(keys)) else { continue }
                let date = [values.contentModificationDate, values.addedToDirectoryDate].compactMap { $0 }.max() ?? .distantPast
                let size = Int64(values.fileSize ?? 0)
                guard date >= since,
                      RecentFileFilter.include(path: url.standardizedFileURL.path, name: url.lastPathComponent, size: size,
                                               isDirectory: values.isDirectory ?? false, home: home) else { continue }
                items.append(SendCandidate(url: url, name: url.lastPathComponent, size: size, date: date, isDirectory: false))
            }
        }
        return (items, denied == sources.count)
    }

    private func candidates(_ query: NSMetadataQuery, screenshot: Bool) -> [SendCandidate] {
        // Only the newest few hundred: the query is sorted, so the rest would be cut anyway.
        let count = min(query.resultCount, 400)
        var result: [SendCandidate] = []
        result.reserveCapacity(count)
        for index in 0..<count {
            guard let item = query.result(at: index) as? NSMetadataItem,
                  let path = item.value(forAttribute: NSMetadataItemPathKey) as? String else { continue }
            let name = (item.value(forAttribute: NSMetadataItemFSNameKey) as? String) ?? (path as NSString).lastPathComponent
            let size = (item.value(forAttribute: NSMetadataItemFSSizeKey) as? NSNumber)?.int64Value ?? 0
            guard RecentFileFilter.include(path: path, name: name, size: size, isDirectory: false, home: home) else { continue }
            let used = item.value(forAttribute: "kMDItemLastUsedDate") as? Date
            let added = item.value(forAttribute: "kMDItemDateAdded") as? Date
            let created = item.value(forAttribute: NSMetadataItemContentCreationDateKey) as? Date
            let date = [used, added, created].compactMap { $0 }.max() ?? .distantPast
            result.append(SendCandidate(url: URL(fileURLWithPath: path), name: name, size: size, date: date, isDirectory: false,
                                        isScreenshot: screenshot))
        }
        return result
    }
}

/// Quick Look thumbnails for the sheet and the Tray, cached in memory.
@MainActor
final class SendThumbnails {
    static let shared = SendThumbnails()
    private let cache = NSCache<NSString, NSImage>()

    init() { cache.countLimit = 400 }

    func cached(_ url: URL, size: CGFloat) -> NSImage? { cache.object(forKey: key(url, size)) }

    func image(for url: URL, size: CGFloat) async -> NSImage? {
        if let hit = cached(url, size: size) { return hit }
        let request = QLThumbnailGenerator.Request(fileAt: url, size: CGSize(width: size, height: size),
                                                   scale: NSScreen.main?.backingScaleFactor ?? 2, representationTypes: .all)
        let image: NSImage? = await withCheckedContinuation { continuation in
            QLThumbnailGenerator.shared.generateBestRepresentation(for: request) { representation, _ in
                continuation.resume(returning: representation?.nsImage)
            }
        }
        if let image { cache.setObject(image, forKey: key(url, size)) }
        return image ?? NSWorkspace.shared.icon(forFile: url.path)
    }

    private func key(_ url: URL, _ size: CGFloat) -> NSString { "\(Int(size))|\(url.path)" as NSString }
}

// MARK: - State and actions (pure, for the view and screenshots)

struct SendSheetState {
    init() {}
    var targets: [SendTarget] = []
    var targetID: String?
    var recent: [SendCandidate] = []
    var screenshots: [SendCandidate] = []
    /// Dropped on the sheet or picked with Browse, newest first.
    var added: [SendCandidate] = []
    /// Selected items in the order they were picked (the badge shows the position).
    var selection: [URL] = []
    private(set) var selectionAnchor: URL?
    private(set) var focusedURL: URL?
    private var additiveRangeBase: [URL]?
    var gathered = true
    var accessDenied = false
    /// The target phone's free space against this send (FreeSpace.swift); `.send` when unknown.
    var freeSpace: FreeSpaceGate = .send
    var dropTargeted = false
    var status: String?
    /// This send's optimisation (the Settings default until the chip changes it) and its measured saving.
    var optimization: SendOptimization?
    var defaults = SendOptimization.default
    var saving: Double?

    var selectedItems: [SendCandidate] {
        let all = added + recent + screenshots
        return selection.compactMap { url in all.first { $0.url == url } }
    }

    var selectedBytes: Int64 { selectedItems.reduce(0) { $0 + $1.size } }

    func position(of url: URL) -> Int? { selection.firstIndex(of: url).map { $0 + 1 } }

    var canSend: Bool { targetID != nil && !selection.isEmpty && !freeSpace.refuses }

    /// Bytes the phone receives: the measured optimised size when known, else the originals.
    var neededBytes: Int64 { SendSizing.needed(original: selectedBytes, saving: optimization?.isOriginal == true ? nil : saving) }

    /// The reading order of the displayed groups; one file is sent only once even if shown twice.
    var displayedGroups: [[SendCandidate]] {
        var seen = Set<URL>()
        return [added, recent, screenshots].map { $0.filter { seen.insert($0.url).inserted } }
    }

    var orderedURLs: [URL] { displayedGroups.flatMap { $0.map(\.url) } }

    mutating func select(_ url: URL, command: Bool = false, shift: Bool = false) {
        let order = orderedURLs
        guard let target = order.firstIndex(of: url) else { return }
        focusedURL = url
        if shift {
            let anchor = selectionAnchor.flatMap { order.firstIndex(of: $0) } ?? target
            if selectionAnchor.flatMap({ order.firstIndex(of: $0) }) == nil { selectionAnchor = url }
            let range = Array(order[min(anchor, target)...max(anchor, target)])
            if command {
                if additiveRangeBase == nil { additiveRangeBase = selection }
                let base = additiveRangeBase ?? []
                let existing = Set(base)
                selection = base + range.filter { !existing.contains($0) }
            } else {
                additiveRangeBase = nil
                selection = range
            }
        } else {
            // The send picker's ordinary click remains a toggle, matching its numbered badges.
            if selection.contains(url) { selection.removeAll { $0 == url } } else { selection.append(url) }
            selectionAnchor = url
            additiveRangeBase = nil
        }
    }

    mutating func selectAll() {
        selection = orderedURLs
        if focusedURL.map({ !selection.contains($0) }) ?? true { focusedURL = selection.first }
        selectionAnchor = focusedURL
        additiveRangeBase = nil
    }

    mutating func addSelection(_ urls: [URL]) {
        let known = Set(orderedURLs)
        var selected = Set(selection)
        for url in urls where known.contains(url) {
            if selected.insert(url).inserted { selection.append(url) }
            if var base = additiveRangeBase, !base.contains(url) {
                base.append(url)
                additiveRangeBase = base
            }
        }
    }

    @discardableResult
    mutating func clearSelection() -> Bool {
        guard !selection.isEmpty else { return false }
        selection = []
        selectionAnchor = nil
        additiveRangeBase = nil
        return true
    }

    mutating func reconcileSelection() {
        let known = Set(orderedURLs)
        selection.removeAll { !known.contains($0) }
        if let selectionAnchor, !known.contains(selectionAnchor) { self.selectionAnchor = nil; additiveRangeBase = nil }
        if let focusedURL, !known.contains(focusedURL) { self.focusedURL = nil }
        additiveRangeBase = additiveRangeBase?.filter { known.contains($0) }
    }

    /// Rows are built per section: its final short row does not leak into the next section.
    private var selectionRows: [[URL]] {
        displayedGroups.flatMap { group -> [[URL]] in
            let urls = group.map(\.url)
            return stride(from: 0, to: urls.count, by: 5).map { Array(urls[$0..<min($0 + 5, urls.count)]) }
        }
    }

    mutating func moveSelection(_ direction: SendSelectionDirection, extending: Bool) {
        let order = orderedURLs
        guard !order.isEmpty else { return }
        let origin = focusedURL.flatMap { order.contains($0) ? $0 : nil }
        let destination: URL
        if direction == .first { destination = order[0] }
        else if direction == .last { destination = order[order.count - 1] }
        else if let origin, let index = order.firstIndex(of: origin) {
            if direction == .left || direction == .right {
                destination = order[min(max(index + (direction == .left ? -1 : 1), 0), order.count - 1)]
            } else {
                let rows = selectionRows
                guard let row = rows.firstIndex(where: { $0.contains(origin) }), let column = rows[row].firstIndex(of: origin) else { return }
                let next = min(max(row + (direction == .up ? -1 : 1), 0), rows.count - 1)
                destination = rows[next][min(column, rows[next].count - 1)]
            }
        } else { destination = direction == .left || direction == .up ? order[order.count - 1] : order[0] }
        if extending {
            if selectionAnchor == nil { selectionAnchor = origin ?? destination }
            select(destination, shift: true)
        } else {
            focusedURL = destination
            selectionAnchor = destination
            additiveRangeBase = nil
            selection = [destination]
        }
    }

    @discardableResult
    mutating func handleSelectionKey(_ event: NSEvent) -> Bool {
        guard event.type == .keyDown else { return false }
        let flags = event.modifierFlags.intersection([.command, .control, .option, .shift])
        if flags == .command, event.types("a") {
            selectAll()
            return true
        }
        guard flags.isEmpty || flags == .shift else { return false }
        if event.keyCode == 53, flags.isEmpty { return clearSelection() }
        if event.keyCode == 49, flags.isEmpty, let target = focusedURL ?? orderedURLs.first {
            if !event.isARepeat { select(target) }
            return true
        }
        let directions: [UInt16: SendSelectionDirection] = [123: .left, 124: .right, 125: .down, 126: .up, 115: .first, 119: .last]
        guard let direction = directions[event.keyCode], !orderedURLs.isEmpty else { return false }
        moveSelection(direction, extending: flags == .shift)
        return true
    }
}

enum SendSelectionDirection { case left, right, up, down, first, last }

struct SendSheetActions {
    var selectTarget: (String) -> Void = { _ in }
    var toggle: (SendCandidate) -> Void = { _ in }
    var select: ((SendCandidate, Bool, Bool) -> Void)?
    var selectionKey: (NSEvent) -> Bool = { _ in false }
    var browse: () -> Void = {}
    var send: () -> Void = {}
    var close: () -> Void = {}
    var drop: ([URL]) -> Bool = { _ in false }
    var targeted: (Bool) -> Void = { _ in }
    var changeOptimization: (SendOptimization) -> Void = { _ in }
    var openPrivacySettings: () -> Void = {}
}

// MARK: - View

struct SendSheetView: View {
    let state: SendSheetState
    let actions: SendSheetActions
    /// Thumbnails come from Quick Look in the app and from fixtures in screenshots.
    var thumbnail: ((SendCandidate) -> NSImage?)?
    @StateObject private var selectionFocus = SendSelectionFocus()
    @Environment(\.brand) private var c
    @Environment(\.snapshotRendering) private var snapshot

    static let width: CGFloat = 600

    var body: some View {
        let groups = state.displayedGroups
        VStack(spacing: 0) {
            header
            ScrollViewReader { scroll in
                BoundedScroll {
                    VStack(alignment: .leading, spacing: 18) {
                        if !groups[0].isEmpty {
                            section(L10n.text("sendsheet.added", fallback: "Added"), items: groups[0])
                        }
                        if !groups[1].isEmpty {
                            section(L10n.text("sendsheet.recent", fallback: "Recent"), items: groups[1])
                        }
                        if !groups[2].isEmpty {
                            section(L10n.text("sendsheet.screenshots", fallback: "Screenshots"), items: groups[2])
                        }
                        if groups.allSatisfy(\.isEmpty) { emptyCard }
                    }
                    .padding(.horizontal, 20)
                    .padding(.vertical, 16)
                    .background { if !snapshot { SendSelectionKeyboard(focus: selectionFocus, handle: actions.selectionKey) } }
                }
                .onChange(of: state.focusedURL) { url in
                    if let url, selectionFocus.active { scroll.scrollTo(url) }
                }
            }
            if let line = state.freeSpace.message, !state.selection.isEmpty {
                HStack(spacing: 8) {
                    Image(systemName: state.freeSpace.refuses ? "externaldrive.badge.xmark" : "exclamationmark.triangle.fill")
                        .font(.system(size: 13, weight: .semibold))
                    Text(line)
                        .font(BrandFont.body(12, .medium))
                        .lineLimit(2)
                    Spacer(minLength: 0)
                }
                .foregroundStyle(c.warn)
                .padding(.horizontal, 20)
                .frame(height: 36)
                .background(c.warn.opacity(c.isDark ? 0.12 : 0.08))
            }
            footer
        }
        .frame(width: Self.width)
        .frame(minHeight: 420)
        .background(c.panel)
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(c.pri, lineWidth: 2)
                .opacity(state.dropTargeted ? 1 : 0)
                .padding(4)
                .allowsHitTesting(false)
        )
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(L10n.text("sendsheet.title", fallback: "Send to"))
                .font(BrandFont.heading(17))
                .foregroundStyle(c.on)
            if state.targets.isEmpty {
                Text(L10n.text("sendsheet.noDevice", fallback: "Connect a device to send. You can still pick files now."))
                    .font(BrandFont.body(12))
                    .foregroundStyle(c.on2)
            } else {
                SendTargetChips(targets: state.targets, selected: state.targetID, select: actions.selectTarget)
            }
        }
        .padding(.horizontal, 20)
        .padding(.top, 36)
        .padding(.bottom, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay(alignment: .bottom) { Rectangle().fill(c.olv).frame(height: 1) }
    }

    private func section(_ title: String, items: [SendCandidate]) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title)
                .font(BrandFont.body(12, .semibold))
                .foregroundStyle(c.on2)
            LazyVGrid(columns: Array(repeating: GridItem(.fixed(100), spacing: 12), count: 5), alignment: .leading, spacing: 12) {
                ForEach(items) { item in
                    SendCandidateTile(item: item, position: state.position(of: item.url),
                                      keyboardFocused: (selectionFocus.active || snapshot) && state.focusedURL == item.url, thumbnail: thumbnail) {
                        selectionFocus.request()
                        let flags = NSApp.currentEvent?.modifierFlags ?? []
                        if let select = actions.select { select(item, flags.contains(.command), flags.contains(.shift)) }
                        else { actions.toggle(item) }
                    }
                    .id(item.url)
                }
            }
        }
    }

    private var emptyCard: some View {
        VStack(spacing: 10) {
            IconTile(symbol: "tray.and.arrow.down", tint: .blue, size: 40, corner: 12)
            Text(emptyText)
                .font(BrandFont.body(13))
                .foregroundStyle(c.on2)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 24)
            if state.accessDenied {
                Button(L10n.text("sendsheet.access.open", fallback: "Open Privacy Settings"), action: actions.openPrivacySettings)
                    .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 48)
        .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(c.s2))
    }

    private var emptyText: String {
        if state.accessDenied {
            return L10n.text("sendsheet.access", fallback: "Bridgey can\u{2019}t see Downloads, Desktop or Documents yet. Allow it in Privacy and Security, Files and Folders, or drop files here.")
        }
        return state.gathered
            ? L10n.text("sendsheet.empty", fallback: "Nothing recent yet. Drop files or folders anywhere on this window, or Browse.")
            : L10n.text("sendsheet.loading", fallback: "Looking for recent files\u{2026}")
    }

    private var footer: some View {
        HStack(spacing: 10) {
            Button(L10n.text("sendsheet.browse", fallback: "Browse\u{2026}"), action: actions.browse)
                .buttonStyle(PillButtonStyle(kind: .outline, height: 32))
            if let options = state.optimization {
                OptimizationChipButton(options: options, defaults: state.defaults, saving: state.saving, change: actions.changeOptimization)
            }
            Spacer(minLength: 8)
            Text(summary)
                .font(BrandFont.body(12))
                .foregroundStyle(c.on2)
                .lineLimit(1)
            Button(action: actions.send) {
                Text(L10n.text("sendsheet.send", fallback: "Send"))
            }
            .buttonStyle(PillButtonStyle(kind: .gradient, height: 32))
            .keyboardShortcut(.defaultAction)
            .disabled(!state.canSend)
        }
        .padding(.horizontal, 20)
        .frame(height: 60)
        .overlay(alignment: .top) { Rectangle().fill(c.olv).frame(height: 1) }
    }

    private var summary: String {
        if let status = state.status { return status }
        guard !state.selection.isEmpty else { return L10n.text("sendsheet.pick", fallback: "Pick files, or drop them here") }
        let size = ByteCountFormatter.string(fromByteCount: state.selectedBytes, countStyle: .file)
        let count = state.selection.count
        return count == 1
            ? String(format: L10n.text("sendsheet.summary.one", fallback: "1 item, %@"), size)
            : String(format: L10n.text("sendsheet.summary", fallback: "%d items, %@"), count, size)
    }
}

struct SendTargetChip: View {
    let target: SendTarget
    let selected: Bool
    let action: () -> Void
    @Environment(\.brand) private var c

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                DeviceRingView(state: target.away ? .offline : .connected, platform: target.platform, size: 24)
                Text(target.name)
                    .font(BrandFont.body(12, .semibold))
                    .foregroundStyle(c.on)
                    .lineLimit(1)
                if target.away {
                    Text(WaitingText.short(held: target.held))
                        .font(BrandFont.body(11, .medium))
                        .foregroundStyle(c.on2)
                        .lineLimit(1)
                } else if let battery = target.battery {
                    Text("\(battery.level)%")
                        .font(BrandFont.body(11, .medium))
                        .foregroundStyle(c.on2)
                }
            }
            .padding(.leading, 4)
            .padding(.trailing, 10)
            .frame(height: 32)
            .background(Capsule().fill(selected ? c.tb : c.s2))
            .overlay(Capsule().strokeBorder(selected ? c.pri : Color.clear, lineWidth: 1.5))
            .contentShape(Capsule())
        }
        .buttonStyle(PressScaleStyle())
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// A tile: thumbnail, name and size; selected tiles carry their position, like Telegram's picker.
struct SendCandidateTile: View {
    let item: SendCandidate
    let position: Int?
    var keyboardFocused = false
    var thumbnail: ((SendCandidate) -> NSImage?)?
    let toggle: () -> Void
    @State private var loaded: NSImage?
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce
    @Environment(\.snapshotRendering) private var snapshot

    var body: some View {
        Button(action: toggle) {
            VStack(alignment: .leading, spacing: 4) {
                ZStack(alignment: .topTrailing) {
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .fill(c.s2)
                        .frame(width: 100, height: 80)
                        .overlay(image)
                        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 10, style: .continuous)
                                .strokeBorder(c.pri, lineWidth: 2)
                                .opacity(position == nil ? 0 : 1)
                        )
                    badge
                        .padding(5)
                }
                Text(item.name)
                    .font(BrandFont.body(11, .medium))
                    .foregroundStyle(c.on)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(ByteCountFormatter.string(fromByteCount: item.size, countStyle: .file))
                    .font(BrandFont.body(10))
                    .foregroundStyle(c.on2)
                    .lineLimit(1)
            }
            .frame(width: 100, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(PressScaleStyle())
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous)
            .strokeBorder(c.pri, lineWidth: 2).padding(-3).opacity(keyboardFocused ? 1 : 0).allowsHitTesting(false))
        .help(item.name + "\n" + L10n.text("files.selection.help", fallback: "Shift-click: select a range. ⌘-click: toggle a file. ⌘A: select all. Esc: clear."))
        .accessibilityLabel(item.name)
        .accessibilityAddTraits(position == nil ? [] : .isSelected)
        .task(id: item.url) {
            guard !snapshot, thumbnail == nil else { return }
            loaded = await SendThumbnails.shared.image(for: item.url, size: 160)
        }
    }

    @ViewBuilder private var image: some View {
        if let picture = thumbnail?(item) ?? loaded ?? (snapshot ? nil : SendThumbnails.shared.cached(item.url, size: 160)) {
            Image(nsImage: picture)
                .resizable()
                .aspectRatio(contentMode: .fill)
                .frame(width: 100, height: 80)
                .transition(.opacity)
        } else {
            Image(systemName: item.isDirectory ? "folder.fill" : "doc")
                .font(.system(size: 24, weight: .regular))
                .foregroundStyle(c.on2)
        }
    }

    private var badge: some View {
        ZStack {
            Circle().fill(position == nil ? Color.black.opacity(0.25) : c.pri)
            Circle().strokeBorder(Color.white.opacity(0.9), lineWidth: 1.5)
            if let position {
                Text("\(position)")
                    .font(BrandFont.body(11, .semibold))
                    .foregroundStyle(c.onpri)
            }
        }
        .frame(width: 20, height: 20)
        .scaleEffect(position == nil || reduce ? 1 : 1.05)
        .animation(reduce ? nil : BrandMotion.pop, value: position)
    }
}

/// A responder inside the file grid, so shortcuts never intercept a text field or footer control.
@MainActor
private final class SendSelectionFocus: ObservableObject {
    weak var view: SendSelectionKeyView?
    @Published var active = false
    func request() { if let view { view.window?.makeFirstResponder(view) } }
}

private struct SendSelectionKeyboard: NSViewRepresentable {
    let focus: SendSelectionFocus
    let handle: (NSEvent) -> Bool

    func makeNSView(context: Context) -> SendSelectionKeyView {
        let view = SendSelectionKeyView()
        view.setAccessibilityRole(.list)
        view.setAccessibilityLabel(L10n.text("sendsheet.selection", fallback: "Files to send"))
        updateNSView(view, context: context)
        return view
    }

    func updateNSView(_ view: SendSelectionKeyView, context: Context) {
        focus.view = view
        view.handle = handle
        view.focusChanged = { [weak focus] in focus?.active = $0 }
    }
}

final class SendSelectionKeyView: NSView {
    var handle: (NSEvent) -> Bool = { _ in false }
    var focusChanged: (Bool) -> Void = { _ in }
    override var acceptsFirstResponder: Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        if accepted { focusChanged(true) }
        return accepted
    }
    override func resignFirstResponder() -> Bool {
        let accepted = super.resignFirstResponder()
        if accepted { focusChanged(false) }
        return accepted
    }
    override func keyDown(with event: NSEvent) {
        if !handle(event) { super.keyDown(with: event) }
    }
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if window?.firstResponder === self, handle(event) { return true }
        return super.performKeyEquivalent(with: event)
    }
}

/// "Original" or "Optimised · −68%"; opens the per-send popover.
struct OptimizationChip: View {
    let label: String
    let action: () -> Void
    @Environment(\.brand) private var c

    var body: some View {
        Button(action: action) {
            HStack(spacing: 5) {
                Image(systemName: "wand.and.stars")
                    .font(.system(size: 11, weight: .semibold))
                Text(label)
                    .font(BrandFont.body(12, .semibold))
                    .lineLimit(1)
                Image(systemName: "chevron.down")
                    .font(.system(size: 8, weight: .bold))
            }
            .foregroundStyle(c.tpi)
            .padding(.horizontal, 10)
            .frame(height: 28)
            .background(Capsule().fill(c.tp))
            .contentShape(Capsule())
        }
        .buttonStyle(PressScaleStyle())
        .accessibilityLabel(String(format: L10n.text("chip.accessibility", fallback: "Before sending: %@"), label))
    }
}

// MARK: - Live model and window

@MainActor
final class SendSheetModel: ObservableObject {
    @Published var state = SendSheetState()
    let query = RecentFilesQuery()
    let estimator = SendEstimator()
    private let pairing: PairingCoordinator
    /// Set by the chip for this send only; nil follows Settings.
    private var override: SendOptimization?
    private let preferences: SendPreferences
    private var observations: [AnyCancellable] = []
    var onClose: () -> Void = {}

    init(pairing: PairingCoordinator, preferences: SendPreferences? = nil) {
        self.pairing = pairing
        self.preferences = preferences ?? .shared
        observations.append(query.objectWillChange.sink { [weak self] _ in
            DispatchQueue.main.async { self?.refresh() }
        })
        observations.append(pairing.objectWillChange.sink { [weak self] _ in
            DispatchQueue.main.async { self?.refreshTargets() }
        })
        observations.append(estimator.$saving.sink { [weak self] value in
            self?.state.saving = value
            DispatchQueue.main.async { self?.refreshFreeSpace() }
        })
        observations.append(self.preferences.$optimization.sink { [weak self] _ in
            DispatchQueue.main.async { self?.refreshOptimization() }
        })
        refreshTargets()
        refreshOptimization()
    }

    private func refreshOptimization() {
        state.defaults = preferences.optimization
        state.optimization = override ?? preferences.optimization
        estimator.update(urls: state.selection, options: state.optimization ?? preferences.optimization)
        refreshFreeSpace()
    }

    private func refreshFreeSpace() {
        guard let target = state.targetID else {
            state.freeSpace = .send
            return
        }
        let gate = pairing.freeSpaceGate(needed: state.neededBytes, deviceID: target)
        if gate != state.freeSpace { state.freeSpace = gate }
    }

    /// `deviceID`: the device picked where the sheet was asked for.
    func open(for deviceID: String? = nil) {
        state.status = nil
        refreshTargets(opening: true, asked: deviceID)
        if let target = state.targetID { pairing.refreshPhoneFreeSpace(target) }
        query.start()
        refresh()
    }

    /// Closed, with Send or without: the next one starts empty.
    func closed() {
        query.stop()
        state.clearSelection()
        state.added = []
        state.status = nil
        override = nil
        refreshOptimization()
    }

    /// Command-V: copied files, or a copied picture. False when there is neither.
    func paste() -> Bool {
        var urls: [URL] = []
        for payload in DropPayload.copied() {
            switch payload {
            case let .files(list): urls += list
            case let .image(data, ext): if let url = DroppedData.write(data, ext: ext) { urls.append(url) }
            case .text, .link: break
            }
        }
        return !urls.isEmpty && add(urls)
    }

    func refresh() {
        state.recent = query.recent
        state.screenshots = query.screenshots
        state.gathered = query.gathered
        state.accessDenied = query.accessDenied
        state.reconcileSelection()
        refreshOptimization()
    }

    private func refreshTargets(opening: Bool = false, asked: String? = nil) {
        let targets = allSendTargets(pairing)
        if targets != state.targets { state.targets = targets }
        let picked = SendTargetChoice.pick(targets, current: state.targetID, asked: asked, opening: opening) {
            preferences.defaultDevice(connected: $0, selected: pairing.selectedDeviceID)
        }
        if picked != state.targetID {
            state.targetID = picked
            if let target = state.targetID { pairing.refreshPhoneFreeSpace(target) }
        }
        refreshFreeSpace()
    }

    var actions: SendSheetActions {
        var actions = SendSheetActions()
        actions.selectTarget = { [weak self] id in
            guard let self else { return }
            state.targetID = id
            pairing.refreshPhoneFreeSpace(id)
            refreshFreeSpace()
        }
        actions.toggle = { [weak self] item in
            self?.select(item, command: false, shift: false)
        }
        actions.select = { [weak self] item, command, shift in
            self?.select(item, command: command, shift: shift)
        }
        actions.selectionKey = { [weak self] event in
            guard let self else { return false }
            let before = state.selection
            guard state.handleSelectionKey(event) else { return false }
            if before != state.selection { state.status = nil; refreshOptimization() }
            return true
        }
        actions.browse = { [weak self] in self?.browse() }
        actions.send = { [weak self] in self?.send() }
        actions.close = { [weak self] in
            guard let self else { return }
            if state.clearSelection() { state.status = nil; refreshOptimization() }
            else { onClose() }
        }
        actions.drop = { [weak self] urls in self?.add(urls) ?? false }
        actions.targeted = { [weak self] value in self?.state.dropTargeted = value }
        actions.openPrivacySettings = {
            if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders") { NSWorkspace.shared.open(url) }
        }
        actions.changeOptimization = { [weak self] options in
            self?.override = options
            self?.refreshOptimization()
        }
        return actions
    }

    private func select(_ item: SendCandidate, command: Bool, shift: Bool) {
        state.select(item.url, command: command, shift: shift)
        state.status = nil
        refreshOptimization()
    }

    /// Dropped or browsed items go to the top and are selected.
    @discardableResult
    func add(_ urls: [URL]) -> Bool {
        let candidates = urls.filter(\.isFileURL).compactMap(Self.candidate)
        guard !candidates.isEmpty else { return false }
        for candidate in candidates.reversed() where !state.added.contains(where: { $0.url == candidate.url }) {
            state.added.insert(candidate, at: 0)
        }
        state.addSelection(candidates.map(\.url))
        state.status = nil
        refreshOptimization()
        return true
    }

    static func candidate(_ url: URL) -> SendCandidate? {
        let values = try? url.resourceValues(forKeys: [.isDirectoryKey, .fileSizeKey, .contentModificationDateKey, .nameKey])
        guard let values else { return nil }
        let directory = values.isDirectory ?? false
        return SendCandidate(url: url, name: values.name ?? url.lastPathComponent,
                             size: directory ? TrayStore.folderSize(url) : Int64(values.fileSize ?? 0),
                             date: values.contentModificationDate ?? Date(), isDirectory: directory)
    }

    private func browse() {
        let panel = NSOpenPanel()
        panel.title = L10n.text("files.panel.title", fallback: "Send Files or Folders")
        panel.prompt = L10n.text("sendsheet.add", fallback: "Add")
        panel.canChooseFiles = true
        panel.canChooseDirectories = true
        panel.treatsFilePackagesAsDirectories = false
        panel.allowsMultipleSelection = true
        guard panel.runModal() == .OK else { return }
        add(panel.urls)
    }

    private func send() {
        guard let target = state.targetID else { return }
        let urls = state.selection
        guard !urls.isEmpty else { return }
        if let handle = SendDispatcher.send(urls: urls, to: target, pairing: pairing, optimization: state.optimization) {
            preferences.rememberDevice(target)
            onClose()
            // The Transfers window comes forward for a send that starts; one that waits is confirmed here, with Undo.
            if handle.isWaiting { MenuBarDropController.shared.showSentToast(handle) }
        } else {
            state.status = SendDispatcher.failure([.files(urls)], to: target, pairing: pairing)
        }
    }
}

@MainActor
enum SendSheetController {
    private static var window: SendSheetWindowController?

    static func show(pairing: PairingCoordinator, deviceID: String? = nil) {
        let controller = window ?? SendSheetWindowController(pairing: pairing)
        window = controller
        controller.show(for: deviceID)
    }
}

@MainActor
final class SendSheetWindowController: NSWindowController, NSWindowDelegate {
    private let model: SendSheetModel

    init(pairing: PairingCoordinator) {
        model = SendSheetModel(pairing: pairing)
        let panel = FilePastePanel(contentRect: NSRect(x: 0, y: 0, width: SendSheetView.width, height: 560),
                                   styleMask: [.titled, .closable, .fullSizeContentView, .resizable], backing: .buffered, defer: false)
        panel.titlebarAppearsTransparent = true
        panel.titleVisibility = .hidden
        panel.title = L10n.text("sendsheet.window", fallback: "Send to device")
        panel.isMovableByWindowBackground = true
        panel.isReleasedWhenClosed = false
        panel.hidesOnDeactivate = false
        panel.level = .floating
        panel.collectionBehavior.insert(.canJoinAllSpaces)
        panel.minSize = NSSize(width: SendSheetView.width, height: 420)
        panel.setFrameAutosaveName("BridgeySendSheet")
        super.init(window: panel)
        panel.contentViewController = NSHostingController(rootView: SendSheetRoot(model: model))
        panel.delegate = self
        model.onClose = { [weak self] in self?.close() }
        panel.onPaste = { [weak model] in model?.paste() ?? false }
        if panel.frame.origin == .zero { panel.center() }
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func show(for deviceID: String?) {
        model.open(for: deviceID)
        NSApp.activate(ignoringOtherApps: true)
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
    }

    func windowWillClose(_ notification: Notification) { model.closed() }
}

private struct SendSheetRoot: View {
    @ObservedObject var model: SendSheetModel

    var body: some View {
        BrandRoot(reduceMotion: UserDefaults.standard.bool(forKey: "settings.reduceMotion")) {
            SendSheetView(state: model.state, actions: model.actions)
                .onDrop(of: [.fileURL], isTargeted: Binding(get: { model.state.dropTargeted }, set: { model.state.dropTargeted = $0 })) { providers in
                    loadFileURLs(providers) { urls in model.add(urls) }
                    return true
                }
                .onExitCommand { model.actions.close() }
        }
    }
}

/// File URLs from drag providers, delivered on the main thread in drop order.
func loadFileURLs(_ providers: [NSItemProvider], completion: @escaping @MainActor ([URL]) -> Void) {
    let group = DispatchGroup()
    var urls = [URL?](repeating: nil, count: providers.count)
    let lock = NSLock()
    for (index, provider) in providers.enumerated() where provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
        group.enter()
        _ = provider.loadObject(ofClass: URL.self) { url, _ in
            lock.lock(); urls[index] = url; lock.unlock()
            group.leave()
        }
    }
    group.notify(queue: .main) {
        let found = urls.compactMap { $0 }
        Task { @MainActor in completion(found) }
    }
}
