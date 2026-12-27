import AppKit
import Combine
import Foundation

// Files 2.0: the Phone files window's state. Sections like Telegram's attach sheet (Media, Files, Folders,
// Recent from phone); every listing opens from the last copy on this Mac first, then refreshes from the phone,
// so reopening is instant. Names live only in memory and in the owner-only caches; nothing here is logged.

enum PhoneFilesSection: String, CaseIterable, Identifiable {
    case media, files, folders, recent
    var id: String { rawValue }
}

enum PhoneFileSelectionMove { case previous, next, first, last }

/// One listing (a section, or the open folder) with paging.
struct PhoneListing: Equatable {
    var entries: [PhoneFileEntry] = []
    var nextCursor: String?
    var loading = false
    var loaded = false
    var error: PhoneFilesError?
    /// Media only.
    var access: PhoneMediaAccess = .full
    var indexing = false
    /// Folders only.
    var writable = false
    var folderCount = 0
    var fileCount = 0

    var canLoadMore: Bool { nextCursor != nil && !loading }
}

/// The open preview: what shows now, and what is still coming.
struct PhonePreviewState: Equatable {
    enum Quality: Int { case none, thumbnail, preview, original }

    let entry: PhoneFileEntry
    var quality: Quality = .none
    var originalProgress: PhoneTransferProgress?
    var originalURL: URL?
    var error: PhoneFilesError?
    /// When the preview was opened, for the hover-to-open measurement.
    let openedAt: Date
    var previewShownAt: Date?

    static func == (lhs: PhonePreviewState, rhs: PhonePreviewState) -> Bool {
        lhs.entry == rhs.entry && lhs.quality == rhs.quality && lhs.originalProgress == rhs.originalProgress
            && lhs.originalURL == rhs.originalURL && lhs.error == rhs.error
    }
}

/// A download or upload running from this window, shown in the status strip.
struct PhoneFilesActivity: Identifiable, Equatable {
    enum Kind { case download, upload, quickLook, copy }
    let id: String
    let kind: Kind
    let title: String
    var progress: PhoneTransferProgress
    var cancellable: PhoneFilesCancellable?
    /// Shown instead of the transfer progress once the bytes are in ("Optimising 1 of 3").
    var stage: String?

    static func == (lhs: PhoneFilesActivity, rhs: PhoneFilesActivity) -> Bool {
        lhs.id == rhs.id && lhs.title == rhs.title && lhs.progress == rhs.progress && lhs.stage == rhs.stage
    }
}

@MainActor
final class PhoneFilesModel: ObservableObject {
    static let pageSize = 120

    @Published private(set) var phones: [BrowsablePhone] = []
    @Published private(set) var phoneID: String?
    @Published var section: PhoneFilesSection = .media {
        didSet { if section != oldValue { sectionChanged() } }
    }
    @Published private(set) var info: PhoneBrowseInfo?
    @Published private(set) var infoError: PhoneFilesError?
    @Published private(set) var listings: [PhoneFilesSection: PhoneListing] = [:] {
        didSet {
            if oldValue[.media]?.entries != listings[.media]?.entries { mediaRevision &+= 1 }
            if oldValue[section]?.entries != listings[section]?.entries {
                updateMatches()
                pruneSelection()
            }
        }
    }
    /// The toolbar's search. It filters what is loaded in the open section or folder.
    @Published var query = "" {
        didSet { if query != oldValue { queryChanged() } }
    }
    /// The loaded entries that match `query`; nil while nothing is typed.
    private var matches: [PhoneFileEntry]?
    /// The chosen phone dropped: the window stays on it, with what was loaded, until it is back.
    @Published private(set) var away = false
    /// This phone's listings were asked for since it was chosen (or its browsing was turned on).
    private var opened = false
    /// Bumps whenever the Photos and Videos entries change: the grid rebuilds its day sections only then.
    private(set) var mediaRevision = 0
    @Published private(set) var placeID: String?
    @Published private(set) var path: [String] = []
    @Published private(set) var sort: PhoneFileSort = .name
    @Published private(set) var descending = false
    @Published var selection: Set<String> = []
    @Published private(set) var selectionFocus: String?
    @Published private(set) var keyboardSelection = false
    @Published private(set) var saved: [String: URL] = [:]
    @Published private(set) var activities: [PhoneFilesActivity] = []
    @Published var preview: PhonePreviewState?
    @Published private(set) var previewImage: PhoneDecodedImage?
    @Published private(set) var notice: String?
    /// Retry for the notice, when it reports a download that stopped (the phone dropped or was busy).
    @Published private(set) var noticeRetry: (() -> Void)?
    @Published var dropTargeted = false
    /// The name being typed for a new folder; nil while its field is closed.
    @Published var newFolderName: String?
    @Published private(set) var creatingFolder = false
    /// Screenshots pin "now" so day headers and dates do not depend on when they render.
    var displayNow: Date?

    let service: PhoneFilesService
    let cache: PhoneThumbnailCache
    let thumbnails: PhoneThumbnailScheduler
    let prefetch: PhoneHoverPrefetcher
    private let defaults: UserDefaults
    private let listingCache: PhoneListingCache
    private let receivedFolder: () -> URL
    private let previewFolder: URL
    private let pasteboard: NSPasteboard
    private let sendOptimization: @MainActor () -> SendOptimization
    private let optimizedCache: URL
    /// Entries whose `saved` URL is a smaller copy, never an original for Quick Look or Copy Original.
    private var optimizedSaves: Set<String> = []
    /// Only the latest Copy writes the pasteboard.
    private var copyGeneration = 0
    private var generation = 0
    private var noticeClear: DispatchWorkItem?
    private var lastAnchor: String?
    private var additiveRangeBase: Set<String>?
    /// The viewer's preview on the wire: replaced when the viewer moves on, so arrows never queue work.
    private var previewRequest: PhoneFilesCancellable?
    private var previewDelay: DispatchWorkItem?
    private var lastPreviewOpen: Date?
    /// Callers waiting for an original that is already downloading (a second Space or Play joins it).
    private var originalWaiters: [String: [(Result<URL, PhoneFilesError>) -> Void]] = [:]

    init(service: PhoneFilesService, cache: PhoneThumbnailCache = .shared, defaults: UserDefaults = .standard,
         listingCache: PhoneListingCache = .shared, receivedFolder: @escaping () -> URL = PhoneFilesPaths.receivedFolder,
         previewFolder: URL = PhoneFilesPaths.previewFolder(), pasteboard: NSPasteboard = .general,
         sendOptimization: (@MainActor () -> SendOptimization)? = nil, optimizedCache: URL = SendOptimizer.cacheDirectory()) {
        self.service = service
        self.cache = cache
        self.defaults = defaults
        self.listingCache = listingCache
        self.receivedFolder = receivedFolder
        self.previewFolder = previewFolder
        self.pasteboard = pasteboard
        self.sendOptimization = sendOptimization ?? { SendPreferences.shared.optimization }
        self.optimizedCache = optimizedCache
        thumbnails = PhoneThumbnailScheduler(service: service, cache: cache)
        prefetch = PhoneHoverPrefetcher(service: service, cache: cache)
        sort = PhoneFileSort(rawValue: defaults.string(forKey: Keys.sort) ?? "") ?? .name
        descending = defaults.bool(forKey: Keys.descending)
        section = PhoneFilesSection(rawValue: defaults.string(forKey: Keys.section) ?? "") ?? .media
        service.onPhonesChanged = { [weak self] in self?.phonesChanged() }
        phones = service.phones
    }

    // MARK: Phones

    var phone: BrowsablePhone? { phones.first { $0.id == phoneID } }
    /// The phone can be asked for something now.
    var online: Bool { !away && phone?.browsable == true }
    /// There is something loaded to show while the phone is away.
    var hasContent: Bool {
        section == .folders && placeID == nil ? info != nil : !currentListing.entries.isEmpty
    }
    /// The phone's name, also for a moment after it disconnected ("OnePlus 11 is not connected").
    var phoneName: String { phone?.name ?? lastPhoneName ?? L10n.text("phonefiles.phone", fallback: "Phone") }
    private var lastPhoneName: String?

    /// Opens on `preferred`, else the last phone, else the first browsable one.
    func start(preferred: String?) {
        phones = service.phones
        let last = defaults.string(forKey: Keys.phone)
        let chosen = [preferred, last].compactMap { $0 }.first { id in phones.contains { $0.id == id } }
        // A stand-in for a phone that is not here now does not become the last one used.
        select(phone: chosen ?? phones.first(where: \.browsable)?.id ?? phones.first?.id, force: true, remember: chosen != nil)
    }

    func select(phone id: String?, force: Bool = false, remember: Bool = true) {
        guard force || id != phoneID else { return }
        if id != phoneID { lastPhoneName = nil }
        generation += 1
        phoneID = id
        opened = false
        away = id != nil && phone == nil
        leaveListing()
        if remember { defaults.set(id, forKey: Keys.phone) }
        thumbnails.setPhone(id)
        prefetch.cancelAll()
        prefetch.phoneID = id
        prefetch.route = phone?.route ?? .unknown
        info = nil
        infoError = nil
        listings = [:]
        clearSelection()
        saved = [:]
        optimizedSaves = []
        preview = nil
        guard let id, phone?.browsable == true else { return }
        opened = true
        placeID = defaults.string(forKey: Keys.place(id))
        path = (defaults.string(forKey: Keys.path(id)) ?? "").split(separator: "/").map(String.init)
        loadInfo()
        loadSection(section, reset: true)
    }

    /// The window stays on its phone: a drop marks it away, and it carries on when that phone is back.
    private func phonesChanged() {
        if let name = phone?.name { lastPhoneName = name }
        phones = service.phones
        if let id = phoneID {
            if let now = phone {
                if now.browsable {
                    prefetch.route = now.route
                    if !opened { select(phone: id, force: true, remember: false) } else if away { cameBack() }
                } else if opened, !now.featuresKnown {
                    // Connected again, but its features have not arrived: still away for a moment.
                    wentAway()
                } else if opened {
                    // Browsing was turned off on the phone: nothing of it stays in the window.
                    select(phone: id, force: true, remember: false)
                } else {
                    away = false
                }
            } else {
                wentAway()
            }
        } else if !phones.isEmpty {
            start(preferred: nil)
        }
        // Back after a drop: thumbnails that were on the wire are asked again.
        if phone?.browsable == true { thumbnails.resume() }
    }

    private func wentAway() {
        guard !away else { return }
        away = true
        dropTargeted = false
        prefetch.cancelAll()
        prefetch.route = .unknown
    }

    private func cameBack() {
        away = false
        // The other sections load again when they are opened.
        listings = listings.filter { $0.key == section }
        loadInfo()
        loadSection(section, reset: true, inPlace: true)
    }

    // MARK: Search

    var searching: Bool { matches != nil }

    private func updateMatches() { matches = PhoneFilesSearch.filter(currentListing.entries, query: query) }

    private func queryChanged() {
        updateMatches()
        if section == .media { mediaRevision &+= 1 }
        pruneSelection()
        thumbnails.setOrder(currentEntries)
    }

    /// Another section, folder or phone: the search and the new folder's name belonged to the last one.
    private func leaveListing() {
        query = ""
        newFolderName = nil
    }

    // MARK: Loading

    func loadInfo() {
        guard let phoneID else { return }
        let generation = self.generation
        service.places(phoneID: phoneID) { [weak self] result in
            guard let self, self.generation == generation else { return }
            switch result {
            case let .success(info):
                self.info = info
                self.infoError = nil
                if self.placeID != nil, !info.places.contains(where: { $0.id == self.placeID }) {
                    self.placeID = nil
                    self.path = []
                    self.clearSelection()
                    self.listings[.folders] = nil
                }
            case let .failure(error):
                self.infoError = error
            }
        }
    }

    func listing(_ section: PhoneFilesSection) -> PhoneListing { listings[section] ?? PhoneListing() }

    var currentListing: PhoneListing { listing(section) }

    /// What the window shows: the loaded entries, or those that match the search.
    var currentEntries: [PhoneFileEntry] { matches ?? currentListing.entries }

    /// The Photos and Videos grid's entries.
    var mediaEntries: [PhoneFileEntry] { section == .media ? currentEntries : listing(.media).entries }

    var writable: Bool {
        if section == .folders, placeID != nil, listing(.folders).loaded { return listing(.folders).writable }
        return info?.writable ?? false
    }

    private func sectionChanged() {
        defaults.set(section.rawValue, forKey: Keys.section)
        leaveListing()
        clearSelection()
        thumbnails.stop()
        if listings[section]?.loaded != true { loadSection(section, reset: true) }
        thumbnails.setOrder(currentEntries)
    }

    func refresh() {
        loadInfo()
        loadSection(section, reset: true)
        thumbnails.retryFailed()
    }

    /// The next page as the end comes into view. Not while searching: a search shows few items, so its end is always
    /// in view and the whole library would load; `loadMoreToSearch` asks for a page.
    func loadMore() {
        guard !searching, currentListing.canLoadMore else { return }
        loadSection(section, reset: false)
    }

    func loadMoreToSearch() {
        guard currentListing.canLoadMore else { return }
        loadSection(section, reset: false)
    }

    /// Loads the first page (from the local copy at once when there is one) or the next. `inPlace`, after a
    /// reconnect: what is shown stays while the first page is asked again.
    func loadSection(_ section: PhoneFilesSection, reset: Bool, inPlace: Bool = false) {
        guard let phoneID else { return }
        if section == .folders, placeID == nil { return }
        guard phone?.browsable == true else {
            // Another folder or section while the phone is away: the last copy on this Mac, if there is one.
            if reset, away {
                listings[section] = listingCache.load(listingKey(section)).map {
                    PhoneListing(entries: $0.entries, loaded: true, writable: $0.writable)
                }
            }
            return
        }
        let keep = inPlace && listings[section]?.loaded == true
        if reset, !keep, section == self.section { resetSelectionNavigation() }
        var listing = reset && !keep ? PhoneListing() : (listings[section] ?? PhoneListing())
        let cacheKey = listingKey(section)
        if reset, !keep, let cached = listingCache.load(cacheKey) {
            listing.entries = cached.entries
            listing.writable = cached.writable
            listing.loaded = true
        }
        listing.loading = true
        listing.error = nil
        let cursor = reset ? nil : listing.nextCursor
        listings[section] = listing
        if section == self.section { thumbnails.setOrder(currentEntries) }
        let generation = self.generation
        let apply: (Result<PhoneListing, PhoneFilesError>) -> Void = { [weak self] result in
            guard let self, self.generation == generation, self.listingKey(section) == cacheKey else { return }
            var next = self.listings[section] ?? PhoneListing()
            next.loading = false
            switch result {
            case let .success(page):
                // Back after a drop with an unchanged first page: the pages loaded after it stay too.
                let unchanged = keep && !page.entries.isEmpty && next.entries.count > page.entries.count && next.entries.starts(with: page.entries)
                if !unchanged {
                    next.entries = reset ? page.entries : next.entries + page.entries.filter { entry in !next.entries.contains { $0.id == entry.id } }
                    next.nextCursor = page.nextCursor
                }
                next.access = page.access
                next.indexing = page.indexing
                next.writable = page.writable
                next.folderCount = page.folderCount
                next.fileCount = page.fileCount
                next.loaded = true
                next.error = nil
                if reset { self.listingCache.save(cacheKey, entries: Array(page.entries.prefix(Self.pageSize * 2)), writable: page.writable) }
            case let .failure(error):
                next.error = error
            }
            self.listings[section] = next
            if section == self.section { self.thumbnails.setOrder(self.currentEntries) }
        }
        switch section {
        case .media, .files, .recent:
            let kind: PhoneMediaKind = section == .media ? .media : section == .files ? .files : .recent
            service.listMedia(phoneID: phoneID, kind: kind, cursor: cursor, limit: Self.pageSize) { result in
                apply(result.map { PhoneListing(entries: $0.items, nextCursor: $0.nextCursor, access: $0.access, indexing: $0.indexing) })
            }
        case .folders:
            guard let placeID else { return }
            service.listFiles(phoneID: phoneID, placeId: placeID, path: path.joined(separator: "/"), sort: sort, descending: descending,
                              cursor: cursor) { result in
                apply(result.map { PhoneListing(entries: $0.entries, nextCursor: $0.nextCursor, writable: $0.writable,
                                                folderCount: $0.folderCount, fileCount: $0.fileCount) })
            }
        }
    }

    private func listingKey(_ section: PhoneFilesSection) -> String {
        var parts = [phoneID ?? "", section.rawValue]
        if section == .folders { parts += [placeID ?? "", path.joined(separator: "/"), sort.rawValue, descending ? "d" : "a"] }
        return PhoneFilesDigest.hex(parts.joined(separator: "\u{1F}"))
    }

    // MARK: Folders

    var place: PhonePlace? { info?.places.first { $0.id == placeID } }

    func open(place id: String?) {
        leaveListing()
        placeID = id
        path = []
        section = .folders
        rememberLocation()
        clearSelection()
        if id == nil {
            listings[.folders] = nil
        } else {
            loadSection(.folders, reset: true)
        }
    }

    /// Breadcrumb: -1 is the place itself.
    func goTo(depth: Int) {
        guard depth < path.count - 1 || depth == -1 else { return }
        leaveListing()
        path = depth < 0 ? [] : Array(path.prefix(depth + 1))
        rememberLocation()
        clearSelection()
        loadSection(.folders, reset: true)
    }

    func enter(_ entry: PhoneFileEntry) {
        guard entry.isDirectory, case let .place(placeId, folder, name) = entry.ref else { return }
        leaveListing()
        placeID = placeId
        path = (folder.isEmpty ? [] : folder.split(separator: "/").map(String.init)) + [name]
        section = .folders
        rememberLocation()
        clearSelection()
        loadSection(.folders, reset: true)
    }

    func setSort(_ next: PhoneFileSort) {
        clearSelection()
        if next == sort { descending.toggle() } else {
            sort = next
            descending = next == .modified || next == .size
        }
        defaults.set(sort.rawValue, forKey: Keys.sort)
        defaults.set(descending, forKey: Keys.descending)
        loadSection(.folders, reset: true)
    }

    private func rememberLocation() {
        guard let phoneID else { return }
        defaults.set(placeID, forKey: Keys.place(phoneID))
        defaults.set(path.joined(separator: "/"), forKey: Keys.path(phoneID))
    }

    // MARK: Selection

    var selectedEntries: [PhoneFileEntry] { currentEntries.filter { selection.contains($0.id) } }

    func click(_ entry: PhoneFileEntry, command: Bool, shift: Bool) {
        guard currentEntries.contains(where: { $0.id == entry.id }) else { return }
        keyboardSelection = false
        select(entry.id, command: command, shift: shift)
    }

    private func select(_ id: String, command: Bool, shift: Bool) {
        let entries = currentEntries
        if shift, let anchor = lastAnchor, let from = entries.firstIndex(where: { $0.id == anchor }),
           let to = entries.firstIndex(where: { $0.id == id }) {
            let range = Set(entries[min(from, to)...max(from, to)].map(\.id))
            if command {
                if additiveRangeBase == nil { additiveRangeBase = selection }
                selection = (additiveRangeBase ?? []).union(range)
            } else {
                additiveRangeBase = nil
                selection = range
            }
        } else if command && !shift {
            additiveRangeBase = nil
            if selection.contains(id) { selection.remove(id) } else { selection.insert(id) }
            lastAnchor = id
        } else {
            additiveRangeBase = nil
            selection = [id]
            lastAnchor = id
        }
        selectionFocus = id
    }

    @discardableResult
    func selectAll() -> Bool {
        let entries = currentEntries
        guard !entries.isEmpty else { return false }
        selection = Set(entries.map(\.id))
        lastAnchor = entries.first?.id
        // Select All must not scroll to the last row and accidentally request the next page.
        if selectionFocus.map({ id in !entries.contains { $0.id == id } }) ?? true {
            selectionFocus = entries.first?.id
        }
        additiveRangeBase = nil
        keyboardSelection = true
        return true
    }

    @discardableResult
    func clearSelection() -> Bool {
        let changed = !selection.isEmpty
        selection = []
        resetSelectionNavigation()
        return changed
    }

    func moveSelection(_ move: PhoneFileSelectionMove, extend: Bool) {
        let entries = currentEntries
        guard !entries.isEmpty else { return }
        let current = selectionFocus.flatMap { id in entries.firstIndex { $0.id == id } }
            ?? entries.firstIndex { selection.contains($0.id) }
        let index: Int
        switch move {
        case .first: index = 0
        case .last: index = entries.count - 1
        case .previous: index = current.map { max(0, $0 - 1) } ?? entries.count - 1
        case .next: index = current.map { min(entries.count - 1, $0 + 1) } ?? 0
        }
        if extend, lastAnchor == nil, let current { lastAnchor = entries[current].id }
        select(entries[index].id, command: false, shift: extend)
        keyboardSelection = true
    }

    func activateSelection() {
        if let focused = currentEntries.first(where: { $0.id == selectionFocus }) ?? selectedEntries.first { activate(focused) }
    }

    /// Called only while the file list owns the first responder; text fields keep their normal keys.
    func selectionKey(_ event: NSEvent) -> Bool {
        guard event.type == .keyDown else { return false }
        let flags = event.modifierFlags.intersection([.command, .shift, .option, .control])
        if flags == .command, event.charactersIgnoringModifiers?.lowercased() == "a" { return selectAll() }
        guard flags.isEmpty || flags == .shift else { return false }
        switch event.keyCode {
        case 53 where flags.isEmpty: return clearSelection()
        case 36, 76:
            guard flags.isEmpty else { return false }
            activateSelection()
        case 125: moveSelection(.next, extend: flags.contains(.shift))
        case 126: moveSelection(.previous, extend: flags.contains(.shift))
        case 115: moveSelection(.first, extend: flags.contains(.shift))
        case 119: moveSelection(.last, extend: flags.contains(.shift))
        default: return false
        }
        return true
    }

    private func resetSelectionNavigation() {
        lastAnchor = nil
        selectionFocus = nil
        additiveRangeBase = nil
        keyboardSelection = false
    }

    private func pruneSelection() {
        let ids = Set(currentEntries.map(\.id))
        selection.formIntersection(ids)
        if let lastAnchor, !ids.contains(lastAnchor) { self.lastAnchor = nil; additiveRangeBase = nil }
        if let selectionFocus, !ids.contains(selectionFocus) { self.selectionFocus = nil }
        additiveRangeBase?.formIntersection(ids)
    }

    /// Double click or Return: a folder opens, a file previews.
    func activate(_ entry: PhoneFileEntry) {
        if entry.isDirectory { enter(entry) } else { openPreview(entry) }
    }

    /// What a drag or a menu acts on: the selection when the item is in it, else the item alone.
    func targets(for entry: PhoneFileEntry) -> [PhoneFileEntry] {
        selection.contains(entry.id) ? selectedEntries : [entry]
    }

    // MARK: Preview

    /// Space and the eye button: the selected item in the viewer, or back to the grid.
    func togglePreview() {
        if preview != nil {
            closePreview()
            return
        }
        guard let entry = selectedEntries.first(where: { !$0.isDirectory }) else { return }
        openPreview(entry)
    }

    /// Left and right arrows in the viewer: the item before or after, as in the grid.
    func showAdjacent(_ step: Int) {
        let entries = currentEntries
        guard step != 0, let current = preview?.entry, let index = entries.firstIndex(where: { $0.id == current.id }) else { return }
        var next = index + step
        while entries.indices.contains(next), entries[next].isDirectory { next += step }
        guard entries.indices.contains(next) else { return }
        let entry = entries[next]
        selection = [entry.id]
        lastAnchor = entry.id
        selectionFocus = entry.id
        additiveRangeBase = nil
        openPreview(entry)
        if next >= entries.count - 10 { loadMore() }
    }

    func openPreview(_ entry: PhoneFileEntry) {
        guard let phoneID else { return }
        previewRequest?.cancel()
        previewRequest = nil
        previewDelay?.cancel()
        previewDelay = nil
        // Stepping fast (arrows held down): show thumbnails while moving and ask the phone only for the item
        // the viewer stops on, so a held key does not spend the phone's 60 requests in 10 seconds.
        let now = Date()
        let stepping = lastPreviewOpen.map { now.timeIntervalSince($0) < Self.previewSettle } ?? false
        lastPreviewOpen = now
        let key = thumbnails.cacheKey(entry)
        var state = PhonePreviewState(entry: entry, openedAt: Date())
        previewImage = nil
        if let large = cache.memoryImage(key, kind: .preview) {
            previewImage = large
            state.quality = .preview
            state.previewShownAt = Date()
        } else if let small = cache.memoryImage(key) {
            previewImage = small
            state.quality = .thumbnail
        }
        preview = state
        if state.quality != .preview, entry.hasThumbnail {
            if stepping {
                if previewImage == nil, cache.contains(key, kind: .thumbnail) {
                    cache.load(key, maxPixel: PhoneThumbnailScheduler.maxSize) { [weak self] decoded in
                        guard let self, let decoded, self.preview?.entry.id == entry.id, self.previewImage == nil else { return }
                        self.previewImage = decoded
                        self.preview?.quality = .thumbnail
                    }
                }
                let work = DispatchWorkItem { [weak self] in
                    MainActor.assumeIsolated {
                        guard let self, self.preview?.entry.id == entry.id else { return }
                        self.previewDelay = nil
                        self.loadPreviewImage(entry, key: key, phoneID: phoneID)
                    }
                }
                previewDelay = work
                DispatchQueue.main.asyncAfter(deadline: .now() + Self.previewSettle, execute: work)
            } else {
                loadPreviewImage(entry, key: key, phoneID: phoneID)
            }
        }
        if let url = savedOriginal(entry) { preview?.originalURL = url }
    }

    /// Two viewer steps closer than this count as moving through, not stopping.
    static let previewSettle: TimeInterval = 0.15

    private func loadPreviewImage(_ entry: PhoneFileEntry, key: String, phoneID: String) {
        let show: (PhoneDecodedImage?) -> Void = { [weak self] decoded in
            guard let self, let decoded, self.preview?.entry.id == entry.id else { return }
            if (self.preview?.quality.rawValue ?? 0) < PhonePreviewState.Quality.preview.rawValue {
                self.previewImage = decoded
                self.preview?.quality = .preview
                self.preview?.previewShownAt = Date()
            }
        }
        if cache.contains(key, kind: .preview) {
            cache.load(key, kind: .preview, maxPixel: PhoneHoverPrefetcher.previewSize) { decoded in show(decoded) }
            return
        }
        if previewImage == nil, cache.contains(key, kind: .thumbnail) {
            cache.load(key, maxPixel: PhoneThumbnailScheduler.maxSize) { [weak self] decoded in
                guard let self, let decoded, self.preview?.entry.id == entry.id, self.previewImage == nil else { return }
                self.previewImage = decoded
                self.preview?.quality = .thumbnail
            }
        }
        // A hover prefetch already on the wire: wait for it rather than asking twice.
        if prefetch.whenPreviewReady(entry, { [weak self] decoded in
            if decoded != nil { show(decoded) } else { self?.requestPreview(entry, key: key, phoneID: phoneID, show: show) }
        }) { return }
        requestPreview(entry, key: key, phoneID: phoneID, show: show)
    }

    private func requestPreview(_ entry: PhoneFileEntry, key: String, phoneID: String, show: @escaping (PhoneDecodedImage?) -> Void) {
        guard preview?.entry.id == entry.id else { return }
        previewRequest?.cancel()
        previewRequest = service.preview(phoneID: phoneID, entry: entry, size: PhoneHoverPrefetcher.previewSize, urgent: true) { [weak self] result in
            guard let self else { return }
            switch result {
            case let .success(image):
                self.cache.store(key, kind: .preview, image: image, maxPixel: PhoneHoverPrefetcher.previewSize) { decoded in show(decoded) }
            case .failure(.cancelled):
                break
            case let .failure(error):
                if self.preview?.entry.id == entry.id, self.previewImage == nil { self.preview?.error = error }
                if error == .code(FolderCode.notFound) { self.forget(entry) }
            }
        }
    }

    /// The viewer's Try again after an error.
    func retryPreview() {
        guard let entry = preview?.entry else { return }
        openPreview(entry)
    }

    func closePreview() {
        previewRequest?.cancel()
        previewRequest = nil
        previewDelay?.cancel()
        previewDelay = nil
        preview = nil
        previewImage = nil
    }

    /// An item the phone no longer has leaves the listing (a refresh would drop it too).
    private func forget(_ entry: PhoneFileEntry) {
        for (section, listing) in listings where listing.entries.contains(where: { $0.id == entry.id }) {
            var next = listing
            next.entries.removeAll { $0.id == entry.id }
            listings[section] = next
            if section == self.section { thumbnails.setOrder(currentEntries) }
        }
        selection.remove(entry.id)
    }

    /// The original in the private preview folder (Quick Look, video playback), downloaded once per cache key.
    func fetchOriginal(_ entry: PhoneFileEntry, then: @escaping (URL) -> Void) {
        loadOriginal(entry) { (result: Result<URL, PhoneFilesError>) in
            if case let .success(url) = result { then(url) }
        }
    }

    /// The same, with failures: a second caller while it downloads joins the running download (it used to be
    /// dropped silently, so a second Space did nothing), and a failed or cut-off download leaves nothing behind.
    func loadOriginal(_ entry: PhoneFileEntry, completion: @escaping (Result<URL, PhoneFilesError>) -> Void) {
        if let url = savedOriginal(entry) {
            completion(.success(url))
            return
        }
        guard let phoneID else {
            completion(.failure(.notConnected))
            return
        }
        let id = "ql-" + entry.id
        if originalWaiters[id] != nil {
            originalWaiters[id]?.append(completion)
            return
        }
        originalWaiters[id] = [completion]
        let folder = previewFolder.appendingPathComponent(thumbnails.cacheKey(entry), isDirectory: true)
        // Part files of an attempt that was cut off: start clean.
        try? FileManager.default.removeItem(at: folder)
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let handle = service.download(phoneID: phoneID, refs: [entry.ref], into: folder, purpose: .preview, progress: { [weak self] progress in
            self?.updateActivity(id, progress)
            if self?.preview?.entry.id == entry.id { self?.preview?.originalProgress = progress }
        }, completion: { [weak self] result in
            guard let self else { return }
            self.finishActivity(id)
            let waiters = self.originalWaiters.removeValue(forKey: id) ?? []
            if self.preview?.entry.id == entry.id { self.preview?.originalProgress = nil }
            switch result {
            case let .success(urls):
                guard let url = urls.first else {
                    waiters.forEach { $0(.failure(.code(FolderCode.notFound))) }
                    return
                }
                if self.preview?.entry.id == entry.id { self.preview?.originalURL = url }
                waiters.forEach { $0(.success(url)) }
            case let .failure(error):
                try? FileManager.default.removeItem(at: folder)
                if error != .cancelled { self.show(error) }
                if error == .code(FolderCode.notFound) { self.forget(entry) }
                waiters.forEach { $0(.failure(error)) }
            }
        })
        // A download that could not start has already finished.
        guard originalWaiters[id] != nil else { return }
        activities.append(PhoneFilesActivity(id: id, kind: .quickLook, title: entry.name, progress: PhoneTransferProgress(), cancellable: handle))
    }

    /// Downloads in progress for the viewer or Quick Look, by entry.
    func isFetchingOriginal(_ entry: PhoneFileEntry) -> Bool { originalWaiters["ql-" + entry.id] != nil }

    func savedOriginal(_ entry: PhoneFileEntry) -> URL? {
        if !optimizedSaves.contains(entry.id), let url = saved[entry.id], FileManager.default.fileExists(atPath: url.path) { return url }
        guard phoneID != nil, !isFetchingOriginal(entry) else { return nil }
        let folder = previewFolder.appendingPathComponent(thumbnails.cacheKey(entry), isDirectory: true)
        let items = (try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)) ?? []
        return items.first { !$0.lastPathComponent.hasPrefix(".") && !$0.lastPathComponent.hasSuffix(".bridgey-part") }
    }

    // MARK: Downloads and uploads

    /// Settings > Files > Copy and download from the phone.
    var preferredQuality: PhoneFetchQuality { PhoneFetchQuality.preferred(defaults) }

    /// The item in the viewer while it is open, else the selection.
    private var actionEntries: [PhoneFileEntry] {
        preview.map { [$0.entry] } ?? selectedEntries
    }

    /// Download button: Received files. nil is the preferred quality.
    func downloadSelection(_ quality: PhoneFetchQuality? = nil) {
        download(actionEntries, quality: quality ?? preferredQuality)
    }

    /// Command-C, Option-Command-C and the menus. nil is the preferred quality.
    func copySelection(_ quality: PhoneFetchQuality? = nil) {
        copy(actionEntries, quality: quality ?? preferredQuality)
    }

    /// Original, or nothing worth optimising, goes the usual way (transfer row, history, resume); Optimized
    /// fetches into the private cache, optimises, then places the copies in Received files.
    func download(_ entries: [PhoneFileEntry], quality: PhoneFetchQuality) {
        guard !entries.isEmpty else { return }
        guard quality == .optimized, entries.contains(where: PhoneFilesOptimization.applies) else {
            download(entries, into: receivedFolder(), purpose: .save) { _ in }
            return
        }
        let folder = receivedFolder()
        let phoneID = self.phoneID
        fetch(entries, kind: .download, optimize: true, place: folder) { [weak self] pairs in
            guard let self else { return }
            for (entry, url, optimized) in pairs {
                self.saved[entry.id] = url
                if optimized { self.optimizedSaves.insert(entry.id) } else { self.optimizedSaves.remove(entry.id) }
            }
            guard !pairs.isEmpty else { return }
            if let phoneID { self.service.savedCopies(pairs.map(\.url), phoneID: phoneID) }
            // A partial download keeps the error notice (with Retry) in view.
            guard pairs.count == entries.count else { return }
            self.show(String(format: L10n.text("phonefiles.saved", fallback: "Saved %@ to Received files"), Self.title(pairs.map(\.entry))))
        }
    }

    /// Puts the files on the pasteboard as Finder's Copy does, once every one has arrived.
    func copy(_ entries: [PhoneFileEntry], quality: PhoneFetchQuality) {
        guard !entries.isEmpty else { return }
        copyGeneration += 1
        let generation = copyGeneration
        let phoneID = self.phoneID
        fetch(entries, kind: .copy, optimize: quality == .optimized, place: nil) { [weak self] pairs in
            guard let self, generation == self.copyGeneration, pairs.count == entries.count else { return }
            let changeCount = PhoneFilesPasteboard.write(pairs.map(\.url), to: self.pasteboard)
            if let phoneID { self.service.copiedToPasteboard(phoneID: phoneID, changeCount: changeCount) }
            self.show(String(format: L10n.text("phonefiles.copied", fallback: "Copied %@ to the clipboard"), Self.title(entries)))
        }
    }

    private static func title(_ entries: [PhoneFileEntry]) -> String {
        entries.count == 1 ? entries[0].name : String(format: L10n.text("phonefiles.items", fallback: "%d items"), entries.count)
    }

    /// Originals into the private cache (one transfer, one status row), then the smaller copies off the main
    /// thread, then (for a download) copies in `place`. `finish` runs only for a fetch that was not cancelled.
    private func fetch(_ entries: [PhoneFileEntry], kind: PhoneFilesActivity.Kind, optimize: Bool, place: URL?,
                       finish: @escaping ([(entry: PhoneFileEntry, url: URL, optimized: Bool)]) -> Void) {
        let id = UUID().uuidString
        let job = PhoneFetchJob()
        activities.append(PhoneFilesActivity(id: id, kind: kind, title: Self.title(entries), progress: PhoneTransferProgress(),
                                             cancellable: PhoneFilesCancellable { job.cancel() }))
        loadOriginals(entries, job: job, activity: id) { [weak self] originals, failure in
            guard let self, !job.cancelled else { return }
            if let failure, failure != .cancelled {
                if PhoneFilesText.isTransient(failure) {
                    self.show(failure, retry: { [weak self] in
                        guard let self else { return }
                        if kind == .copy { self.copy(entries, quality: optimize ? .optimized : .original) } else { self.download(entries, quality: .optimized) }
                    })
                } else {
                    self.show(failure)
                }
                if entries.count == 1, failure == .code(FolderCode.notFound) { self.forget(entries[0]) }
            }
            let arrived = zip(entries, originals).compactMap { entry, url in url.map { (entry, $0) } }
            guard !arrived.isEmpty, failure == nil || kind == .download else {
                self.finishActivity(id)
                return
            }
            let sources = arrived.map(\.1)
            let options = PhoneFilesOptimization.options(from: self.sendOptimization())
            let cache = self.optimizedCache
            let cancel = job.optimizer
            Task.detached(priority: .userInitiated) { [self] in
                let outputs = optimize
                    ? await PhoneFilesOptimization.lighter(sources, options: options, cache: cache, cancel: cancel) { done, total in
                        await MainActor.run {
                            self.setStage(id, String(format: L10n.text("optimize.row.progress", fallback: "Optimising %d of %d"), min(done + 1, total), total))
                        }
                    }
                    : sources
                let placed: [URL?] = place.map { cancel.isCancelled ? [] : PhoneFilesOptimization.place(outputs, into: $0) } ?? outputs.map { $0 }
                await MainActor.run {
                    self.finishActivity(id)
                    guard !job.cancelled else { return }
                    finish(zip(arrived, zip(outputs, placed)).compactMap { pair, result in
                        result.1.map { (entry: pair.0, url: $0, optimized: result.0 != pair.1) }
                    })
                }
            }
        }
    }

    /// The originals of `entries`, in order (nil for those that did not arrive): what the cache has at once, a
    /// running Quick Look download joined, the rest in one transfer whose files then move to their cache-key
    /// folders, so Quick Look and the next Copy reuse them.
    private func loadOriginals(_ entries: [PhoneFileEntry], job: PhoneFetchJob, activity: String,
                               completion: @escaping ([URL?], PhoneFilesError?) -> Void) {
        var results = [URL?](repeating: nil, count: entries.count)
        var failure: PhoneFilesError?
        var pending = 0
        var missing: [PhoneFileEntry] = []
        let resolve: (Int) -> (Result<URL, PhoneFilesError>) -> Void = { index in
            { result in
                switch result {
                case let .success(url): results[index] = url
                case let .failure(error): if failure == nil || failure == .cancelled { failure = error }
                }
                pending -= 1
                if pending == 0 { completion(results, failure) }
            }
        }
        for (index, entry) in entries.enumerated() {
            if let url = savedOriginal(entry) {
                results[index] = url
            } else if originalWaiters["ql-" + entry.id] != nil {
                pending += 1
                originalWaiters["ql-" + entry.id]?.append(resolve(index))
            } else {
                pending += 1
                missing.append(entry)
                originalWaiters["ql-" + entry.id] = [resolve(index)]
            }
        }
        guard pending > 0 else {
            completion(results, nil)
            return
        }
        guard !missing.isEmpty else { return }
        let settle: (PhoneFileEntry, Result<URL, PhoneFilesError>) -> Void = { [weak self] entry, result in
            let waiters = self?.originalWaiters.removeValue(forKey: "ql-" + entry.id) ?? []
            if case let .success(url) = result, self?.preview?.entry.id == entry.id { self?.preview?.originalURL = url }
            waiters.forEach { $0(result) }
        }
        guard let phoneID else {
            missing.forEach { settle($0, .failure(.notConnected)) }
            return
        }
        let staging = previewFolder.appendingPathComponent(".fetch-" + UUID().uuidString, isDirectory: true)
        try? FileManager.default.createDirectory(at: staging, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        job.transfer = service.download(phoneID: phoneID, refs: missing.map(\.ref), into: staging, purpose: .preview, progress: { [weak self] progress in
            self?.updateActivity(activity, progress)
        }, completion: { [weak self] result in
            guard let self else { return }
            switch result {
            case let .success(urls):
                for (offset, entry) in missing.enumerated() {
                    guard offset < urls.count, let url = self.adopt(urls[offset], for: entry) else {
                        settle(entry, .failure(.code(FolderCode.notFound)))
                        continue
                    }
                    settle(entry, .success(url))
                }
            case let .failure(error):
                missing.forEach { settle($0, .failure(error)) }
            }
            try? FileManager.default.removeItem(at: staging)
        })
    }

    /// Moves a fetched original into its cache-key folder, where savedOriginal finds it.
    private func adopt(_ url: URL, for entry: PhoneFileEntry) -> URL? {
        let folder = previewFolder.appendingPathComponent(thumbnails.cacheKey(entry), isDirectory: true)
        let manager = FileManager.default
        try? manager.removeItem(at: folder)
        guard (try? manager.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])) != nil else { return nil }
        let target = folder.appendingPathComponent(url.lastPathComponent)
        return (try? manager.moveItem(at: url, to: target)) != nil ? target : nil
    }

    private func setStage(_ id: String, _ stage: String) {
        guard let index = activities.firstIndex(where: { $0.id == id }) else { return }
        activities[index].stage = stage
    }

    /// Downloads into `directory`; the saved URLs come back in order.
    @discardableResult
    func download(_ entries: [PhoneFileEntry], into directory: URL, purpose: PhoneDownloadPurpose,
                  completion: @escaping (Result<[URL], PhoneFilesError>) -> Void) -> PhoneFilesCancellable {
        guard let phoneID, !entries.isEmpty else {
            completion(.failure(.notConnected))
            return .none
        }
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let id = UUID().uuidString
        let title = entries.count == 1 ? entries[0].name
            : String(format: L10n.text("phonefiles.items", fallback: "%d items"), entries.count)
        var ended = false
        let handle = service.download(phoneID: phoneID, refs: entries.map(\.ref), into: directory, purpose: purpose, progress: { [weak self] progress in
            self?.updateActivity(id, progress)
        }, completion: { [weak self] result in
            ended = true
            guard let self else { return }
            self.finishActivity(id)
            switch result {
            case let .success(urls):
                for (entry, url) in zip(entries, urls) {
                    self.saved[entry.id] = url
                    self.optimizedSaves.remove(entry.id)
                }
                if purpose == .save {
                    self.show(String(format: L10n.text("phonefiles.saved", fallback: "Saved %@ to Received files"), title))
                }
            case let .failure(error):
                if error != .cancelled {
                    // A save or drag that stopped for a passing reason gets Retry next to the message.
                    if purpose != .preview, PhoneFilesText.isTransient(error) {
                        self.show(error, retry: { [weak self] in
                            self?.download(entries, into: directory, purpose: purpose, completion: completion)
                        })
                    } else {
                        self.show(error)
                    }
                }
            }
            completion(result)
        })
        // A download that could not start (the phone is away) has already finished: no row for it.
        if !ended {
            activities.append(PhoneFilesActivity(id: id, kind: .download, title: title, progress: PhoneTransferProgress(), cancellable: handle))
        }
        return handle
    }

    /// A folder is open: what is added goes into it. Everywhere else it goes to the phone's default folder.
    var addsToFolder: Bool { section == .folders && placeID != nil }

    var canAdd: Bool { online && (!addsToFolder || writable) }

    /// Files dropped on the window or picked with Add.
    @discardableResult
    func add(_ urls: [URL]) -> Bool {
        guard !urls.isEmpty else { return false }
        guard online, let phoneID else {
            show(PhoneFilesError.notConnected)
            return false
        }
        if addsToFolder { return upload(urls) }
        guard service.sendToDefaultFolder(phoneID: phoneID, urls: urls) else {
            show(String(format: L10n.text("phonefiles.send.failed", fallback: "%@ can't receive files right now."), phoneName))
            return false
        }
        show(String(format: L10n.text("phonefiles.sending", fallback: "Sending %1$@ to %2$@"), Self.title(urls), phoneName))
        return true
    }

    private static func title(_ urls: [URL]) -> String {
        urls.count == 1 ? urls[0].lastPathComponent : String(format: L10n.text("phonefiles.items", fallback: "%d items"), urls.count)
    }

    // MARK: New folder

    var canCreateFolder: Bool {
        guard online, addsToFolder, writable, listing(.folders).loaded, let phoneID else { return false }
        return service.canCreateFolders(phoneID: phoneID)
    }

    /// Makes the folder named in the open field, in the open folder.
    func createFolder() {
        guard !creatingFolder, canCreateFolder, let phoneID, let placeID,
              let name = newFolderName?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty else { return }
        creatingFolder = true
        let folder = path
        service.createFolder(phoneID: phoneID, placeId: placeID, path: folder.joined(separator: "/"), name: name) { [weak self] result in
            guard let self else { return }
            self.creatingFolder = false
            // The window moved on meanwhile: the folder shows when this one is opened again.
            guard self.phoneID == phoneID, self.placeID == placeID, self.path == folder, self.section == .folders else { return }
            switch result {
            case .success:
                self.newFolderName = nil
                self.loadSection(.folders, reset: true)
            case let .failure(error):
                self.show(PhoneFilesText.newFolderError(error, phone: self.phoneName))
            }
        }
    }

    /// Files dropped from Finder on the open folder.
    @discardableResult
    func upload(_ urls: [URL]) -> Bool {
        guard let phoneID, let placeID, !urls.isEmpty else { return false }
        guard writable else {
            show(String(format: L10n.text("phonefiles.readOnly", fallback: "Turn on Allow other devices to change files here on %@ to add files."), phoneName))
            return false
        }
        let id = UUID().uuidString
        let title = Self.title(urls)
        let folderPath = path.joined(separator: "/")
        var ended = false
        let handle = service.upload(phoneID: phoneID, urls: urls, placeId: placeID, path: folderPath, progress: { [weak self] progress in
            self?.updateActivity(id, progress)
        }, completion: { [weak self] result in
            ended = true
            guard let self else { return }
            self.finishActivity(id)
            switch result {
            case .success:
                if self.placeID == placeID, self.path.joined(separator: "/") == folderPath { self.loadSection(.folders, reset: true) }
            case let .failure(error):
                if error != .cancelled { self.show(error) }
            }
        })
        if !ended {
            activities.append(PhoneFilesActivity(id: id, kind: .upload, title: title, progress: PhoneTransferProgress(), cancellable: handle))
        }
        return true
    }

    func cancel(activity id: String) {
        activities.first { $0.id == id }?.cancellable?.cancel()
        finishActivity(id)
    }

    func savedURL(_ entry: PhoneFileEntry) -> URL? {
        guard let url = saved[entry.id], FileManager.default.fileExists(atPath: url.path) else { return nil }
        return url
    }

    private func updateActivity(_ id: String, _ progress: PhoneTransferProgress) {
        guard let index = activities.firstIndex(where: { $0.id == id }) else { return }
        activities[index].progress = progress
    }

    private func finishActivity(_ id: String) {
        activities.removeAll { $0.id == id }
    }

    // MARK: Notices

    func show(_ error: PhoneFilesError) { show(PhoneFilesText.error(error, phone: phoneName)) }

    /// A notice with Retry stays until Retry, another notice or 60 seconds.
    func show(_ error: PhoneFilesError, retry: @escaping () -> Void) {
        show(PhoneFilesText.error(error, phone: phoneName), seconds: 60)
        noticeRetry = retry
    }

    func show(_ text: String, seconds: TimeInterval = 5) {
        notice = text
        noticeRetry = nil
        noticeClear?.cancel()
        let clear = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated {
                self?.notice = nil
                self?.noticeRetry = nil
            }
        }
        noticeClear = clear
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: clear)
    }

    /// The notice's Retry.
    func retryNotice() {
        guard let retry = noticeRetry else { return }
        noticeClear?.cancel()
        notice = nil
        noticeRetry = nil
        retry()
    }

    /// Window closed: requests stop, caches stay.
    func stop() {
        thumbnails.stop()
        prefetch.cancelAll()
    }

    // MARK: Screenshots and tests

    func setForTesting(phones: [BrowsablePhone], phoneID: String?, info: PhoneBrowseInfo?, section: PhoneFilesSection,
                       listings: [PhoneFilesSection: PhoneListing], placeID: String? = nil, path: [String] = []) {
        self.phones = phones
        self.phoneID = phoneID
        thumbnails.setPhone(phoneID)
        self.info = info
        self.listings = listings
        self.placeID = placeID
        self.path = path
        self.section = section
    }

    func setPreviewForTesting(_ state: PhonePreviewState?, image: PhoneDecodedImage?) {
        preview = state
        previewImage = image
    }

    func setActivitiesForTesting(_ list: [PhoneFilesActivity]) { activities = list }

    private enum Keys {
        static let phone = "phoneFiles.last.phone"
        static let section = "phoneFiles.last.section"
        static let sort = "phoneFiles.sort"
        static let descending = "phoneFiles.sort.descending"
        static func place(_ id: String) -> String { "phoneFiles.last.place.\(id)" }
        static func path(_ id: String) -> String { "phoneFiles.last.path.\(id)" }
    }
}

enum PhoneFilesPaths {
    /// Settings > Files > Received files (the same default as BridgeySettings).
    static func receivedFolder() -> URL {
        if let path = UserDefaults.standard.string(forKey: "settings.receiveFolderPath") { return URL(fileURLWithPath: path, isDirectory: true) }
        return (FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask).first
            ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Downloads", isDirectory: true))
            .appendingPathComponent("Bridgey", isDirectory: true)
    }

    /// Originals opened for Quick Look: a private cache, one 0700 folder per cache key.
    static func previewFolder() -> URL {
        PhoneThumbnailCache.defaultDirectory().appendingPathComponent("originals", isDirectory: true)
    }
}

/// The first pages of each listing, so the window opens on what was there last time. Owner-only JSON in Caches.
final class PhoneListingCache {
    static let shared = PhoneListingCache(directory: PhoneThumbnailCache.defaultDirectory().appendingPathComponent("listings", isDirectory: true))

    struct Stored: Codable {
        struct Entry: Codable {
            let ref: PhoneRef
            let name: String
            let isDirectory: Bool
            let size: Int64?
            let modified: Date?
            let mimeType: String?
            let hasThumbnail: Bool
            let width: Int?
            let height: Int?
            let durationMs: Int64?
            let location: String?
            var taken: Date? = nil
        }

        let entries: [Entry]
        let writable: Bool
    }

    private let directory: URL?
    private var memory: [String: (entries: [PhoneFileEntry], writable: Bool)] = [:]

    init(directory: URL?) {
        self.directory = directory
        if let directory {
            try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        }
    }

    func load(_ key: String) -> (entries: [PhoneFileEntry], writable: Bool)? {
        if let hit = memory[key] { return hit }
        guard let directory, let data = try? Data(contentsOf: directory.appendingPathComponent(key)),
              let stored = try? JSONDecoder().decode(Stored.self, from: data) else { return nil }
        let entries = stored.entries.map {
            PhoneFileEntry(ref: $0.ref, name: $0.name, isDirectory: $0.isDirectory, size: $0.size, modified: $0.modified, mimeType: $0.mimeType,
                           hasThumbnail: $0.hasThumbnail, width: $0.width, height: $0.height, durationMs: $0.durationMs, location: $0.location,
                           taken: $0.taken)
        }
        memory[key] = (entries, stored.writable)
        return (entries, stored.writable)
    }

    func save(_ key: String, entries: [PhoneFileEntry], writable: Bool) {
        memory[key] = (entries, writable)
        guard let directory else { return }
        let stored = Stored(entries: entries.map {
            Stored.Entry(ref: $0.ref, name: $0.name, isDirectory: $0.isDirectory, size: $0.size, modified: $0.modified, mimeType: $0.mimeType,
                         hasThumbnail: $0.hasThumbnail, width: $0.width, height: $0.height, durationMs: $0.durationMs, location: $0.location,
                         taken: $0.taken)
        }, writable: writable)
        guard let data = try? JSONEncoder().encode(stored) else { return }
        let target = directory.appendingPathComponent(key)
        let temporary = directory.appendingPathComponent(".\(key).\(UUID().uuidString).tmp")
        guard FileManager.default.createFile(atPath: temporary.path, contents: data, attributes: [.posixPermissions: 0o600]) else { return }
        if rename(temporary.path, target.path) != 0 { try? FileManager.default.removeItem(at: temporary) }
    }

    func removeAll() {
        memory.removeAll()
        guard let directory else { return }
        for file in (try? FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)) ?? [] {
            try? FileManager.default.removeItem(at: file)
        }
    }
}
