import AVKit
import AppKit
import SwiftUI
import UniformTypeIdentifiers

// Files 2.0: the Phone files window. A sidebar of sections like Telegram's attach sheet (Photos and Videos,
// Files, Folders with the phone's granted places, Recent from phone), a toolbar, the content, and a status
// strip for downloads and uploads. Pure SwiftUI on Stream tokens so it renders in screenshots; the AppKit
// interaction layer (clicks, hover, file promises, menus) sits over each cell only in the live window.

struct PhoneFilesWindowView: View {
    @ObservedObject var model: PhoneFilesModel
    let promises: PhoneFilePromises
    var quickLook: ([PhoneFileEntry]) -> Void = { _ in }
    var showInFinder: (URL) -> Void = { NSWorkspace.shared.activateFileViewerSelecting([$0]) }
    /// Add: asks for the files.
    var addFiles: () -> Void = {}
    @Environment(\.brand) private var c

    static let size = CGSize(width: 1000, height: 660)
    static let minSize = CGSize(width: 840, height: 480)

    var body: some View {
        HStack(spacing: 0) {
            PhoneFilesSidebar(model: model)
                .frame(width: 220)
            Rectangle().fill(c.ol).frame(width: 1)
            VStack(spacing: 0) {
                PhoneFilesToolbar(model: model, quickLook: quickLook, showInFinder: showInFinder, addFiles: addFiles)
                Rectangle().fill(c.olv).frame(height: 1)
                PhoneFilesContent(model: model, promises: promises, quickLook: quickLook, showInFinder: showInFinder)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                PhoneFilesStatusStrip(model: model)
            }
            .background(c.bg)
        }
        .overlay {
            if model.preview != nil {
                PhonePreviewOverlay(model: model, quickLook: quickLook, showInFinder: showInFinder)
                    .transition(.opacity)
            }
        }
        .frame(minWidth: Self.minSize.width, minHeight: Self.minSize.height)
    }
}

// MARK: - Sidebar

private struct PhoneFilesSidebar: View {
    @ObservedObject var model: PhoneFilesModel
    @Environment(\.brand) private var c

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            PopUpMenuButton(items: phoneItems) {
                HStack(spacing: 10) {
                    DeviceRingView(state: model.phone == nil || model.away ? .offline : .connected, platform: "android", size: 32)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(model.phoneID == nil ? L10n.text("phonefiles.noPhone", fallback: "No phone connected") : model.phoneName)
                            .font(BrandFont.body(13, .semibold))
                            .foregroundStyle(c.on)
                            .lineLimit(1)
                        Text(phoneDetail)
                            .font(BrandFont.body(11))
                            .foregroundStyle(c.on2)
                            .lineLimit(1)
                    }
                    Spacer(minLength: 0)
                    if model.phones.contains(where: { $0.id != model.phoneID }) {
                        Image(systemName: "chevron.up.chevron.down")
                            .font(.system(size: 9, weight: .bold))
                            .foregroundStyle(c.on2)
                    }
                }
                .padding(.horizontal, 10)
                .frame(height: 52)
                .contentShape(Rectangle())
            }
            .padding(.top, 34)
            .padding(.bottom, 8)
            ForEach(PhoneFilesSection.allCases) { section in
                SidebarRow(symbol: PhoneFilesText.sectionSymbol(section), title: PhoneFilesText.sectionTitle(section),
                           selected: model.section == section && (section != .folders || model.placeID == nil)) {
                    if section == .folders { model.open(place: nil) } else { model.section = section }
                }
                .disabled(model.phone?.browsable != true && !model.away)
                if section == .folders, let places = model.info?.places, !places.isEmpty {
                    ForEach(places) { place in
                        SidebarRow(symbol: place.available ? "folder" : "folder.badge.questionmark", title: place.label,
                                   selected: model.section == .folders && model.placeID == place.id, indent: true, dimmed: !place.available) {
                            model.open(place: place.id)
                        }
                    }
                }
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 10)
        .frame(maxHeight: .infinity, alignment: .top)
        .background(c.s1)
    }

    private var phoneDetail: String {
        if model.away { return L10n.text("phonefiles.away.short", fallback: "Away") }
        guard let phone = model.phone else { return L10n.text("phonefiles.connectHint", fallback: "Connect a phone to browse it") }
        if !phone.browsable { return L10n.text("phonefiles.browseOff", fallback: "Browsing is off") }
        switch phone.route {
        case .lan: return L10n.text("phonefiles.route.lan", fallback: "Same network")
        case .relay: return L10n.text("phonefiles.route.relay", fallback: "Through the relay")
        case .unknown: return L10n.text("phonefiles.route.connected", fallback: "Connected")
        }
    }

    private func phoneItems() -> [PopUpMenuItem] {
        let connected = model.phones.map { phone in
            PopUpMenuItem(title: phone.name, checked: phone.id == model.phoneID) { model.select(phone: phone.id) }
        }
        guard model.phoneID != nil, model.phone == nil else { return connected }
        return [PopUpMenuItem(title: model.phoneName, checked: true, enabled: false, action: {})] + connected
    }
}

private struct SidebarRow: View {
    let symbol: String
    let title: String
    let selected: Bool
    var indent = false
    var dimmed = false
    let action: () -> Void
    @Environment(\.brand) private var c
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        Button(action: action) {
            HStack(spacing: 10) {
                Image(systemName: symbol)
                    .font(.system(size: indent ? 12 : 14, weight: .medium))
                    .foregroundStyle(selected ? c.tbi : c.on2)
                    .frame(width: 20)
                Text(title)
                    .font(BrandFont.body(indent ? 12 : 13, selected ? .semibold : .medium))
                    .foregroundStyle(selected ? c.on : (dimmed ? c.on2 : c.on))
                    .lineLimit(1)
                Spacer(minLength: 0)
            }
            .padding(.leading, indent ? 28 : 10)
            .padding(.trailing, 10)
            .frame(height: indent ? 28 : 34)
            .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(selected ? c.tb : Color.clear))
            .contentShape(Rectangle())
            .opacity(enabled ? 1 : 0.45)
        }
        .buttonStyle(.plain)
    }
}

// MARK: - Toolbar

private struct PhoneFilesToolbar: View {
    @ObservedObject var model: PhoneFilesModel
    let quickLook: ([PhoneFileEntry]) -> Void
    let showInFinder: (URL) -> Void
    let addFiles: () -> Void
    @Environment(\.brand) private var c
    @State private var addMenu = BridgeyMenuAnchor()

    var body: some View {
        HStack(spacing: 8) {
            title
            Spacer(minLength: 8)
            PhoneFilesSearchField(query: $model.query)
                .disabled(model.phoneID == nil || model.section == .folders && model.placeID == nil)
            if model.section == .folders, model.placeID != nil {
                PopUpMenuButton(items: sortItems) {
                    HStack(spacing: 5) {
                        Image(systemName: model.descending ? "arrow.down" : "arrow.up")
                            .font(.system(size: 10, weight: .bold))
                        Text(PhoneFilesText.sortTitle(model.sort))
                            .font(BrandFont.body(12, .medium))
                    }
                    .foregroundStyle(c.on)
                    .padding(.horizontal, 10)
                    .frame(height: 28)
                    .background(Capsule().fill(c.s3))
                }
                .help(L10n.text("phonefiles.sort.help", fallback: "Sort"))
            }
            Button {
                model.togglePreview()
            } label: { Image(systemName: "eye") }
                .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
                .disabled(!model.selectedEntries.contains(where: { !$0.isDirectory }))
                .help(L10n.text("phonefiles.preview.help", fallback: "Preview (Space)"))
                .accessibilityLabel(L10n.text("phonefiles.preview", fallback: "Preview"))
            if let url = model.selectedEntries.count == 1 ? model.savedURL(model.selectedEntries[0]) : nil {
                Button(L10n.text("phonefiles.showInFinder", fallback: "Show in Finder")) { showInFinder(url) }
                    .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
            }
            PhoneDownloadButton(model: model) { model.downloadSelection($0) }
                .disabled(model.selection.isEmpty || !model.online)
            Button {
                if model.canCreateFolder { PopUpMenuPresenter.show(addItems(), from: addMenu) } else { addFiles() }
            } label: { Image(systemName: "plus") }
                .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
                .menuAnchor(addMenu)
                .disabled(!model.canAdd)
                .accessibilityLabel(L10n.text("phonefiles.add", fallback: "Add files or folders"))
                .help(model.online && !model.canAdd
                      ? String(format: L10n.text("phonefiles.readOnly", fallback: "Turn on \u{201C}Allow other devices to change files here\u{201D} on %@ to add files."), model.phoneName)
                      : L10n.text("phonefiles.add", fallback: "Add files or folders"))
            Button { model.refresh() } label: { Image(systemName: "arrow.clockwise") }
                .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
                .disabled(!model.online)
                .help(L10n.text("phonefiles.refresh", fallback: "Refresh"))
                .accessibilityLabel(L10n.text("phonefiles.refresh", fallback: "Refresh"))
        }
        .padding(.horizontal, 16)
        .padding(.top, 10)
        .frame(height: 62)
    }

    @ViewBuilder private var title: some View {
        if model.section == .folders, let place = model.place {
            HStack(spacing: 4) {
                crumb(place.label, depth: -1, last: model.path.isEmpty)
                ForEach(Array(model.path.enumerated()), id: \.offset) { index, name in
                    Image(systemName: "chevron.right")
                        .font(.system(size: 9, weight: .bold))
                        .foregroundStyle(c.on2)
                    crumb(name, depth: index, last: index == model.path.count - 1)
                }
            }
            .lineLimit(1)
        } else {
            Text(PhoneFilesText.sectionTitle(model.section))
                .font(BrandFont.heading(18))
                .foregroundStyle(c.on)
        }
    }

    private func crumb(_ title: String, depth: Int, last: Bool) -> some View {
        Button { model.goTo(depth: depth) } label: {
            Text(title)
                .font(last ? BrandFont.heading(18) : BrandFont.body(14, .medium))
                .foregroundStyle(last ? c.on : c.on2)
                .truncationMode(.middle)
        }
        .buttonStyle(.plain)
        .disabled(last)
    }

    private func addItems() -> [PopUpMenuItem] {
        [
            PopUpMenuItem(title: L10n.text("phonefiles.add.choose", fallback: "Files or Folders\u{2026}"), symbol: "doc.badge.plus", action: addFiles),
            PopUpMenuItem(title: L10n.text("folders.sheet.newFolder", fallback: "New Folder"), symbol: "folder.badge.plus") { model.newFolderName = model.newFolderName ?? "" },
        ]
    }

    private func sortItems() -> [PopUpMenuItem] {
        PhoneFileSort.allCases.map { sort in
            PopUpMenuItem(title: PhoneFilesText.sortTitle(sort), checked: sort == model.sort) { model.setSort(sort) }
        }
    }
}

/// Filters what is loaded; Command-F goes to it and Escape clears it.
private struct PhoneFilesSearchField: View {
    @Binding var query: String
    @FocusState private var searching: Bool
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce
    @Environment(\.snapshotRendering) private var snapshot

    var body: some View {
        HStack(spacing: 7) {
            Image(systemName: "magnifyingglass").font(.system(size: 12, weight: .medium)).foregroundStyle(c.on2)
            if snapshot {
                // ImageRenderer cannot draw AppKit text fields.
                Text(query.isEmpty ? L10n.text("transfers.window.search", fallback: "Search") : query)
                    .foregroundStyle(query.isEmpty ? c.on2 : c.on)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                TextField(L10n.text("transfers.window.search", fallback: "Search"), text: $query)
                    .textFieldStyle(.plain)
                    .focused($searching)
                    .onExitCommand { query = ""; searching = false }
                if !query.isEmpty {
                    Button { query = "" } label: {
                        Image(systemName: "xmark.circle.fill").font(.system(size: 12)).foregroundStyle(c.on2)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(L10n.text("action.clear", fallback: "Clear"))
                }
            }
        }
        .font(BrandFont.body(12))
        .lineLimit(1)
        .padding(.horizontal, 10)
        .frame(minWidth: 96, idealWidth: 160, maxWidth: 160)
        .frame(height: 28)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(c.s2))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(searching ? c.pri : c.ol, lineWidth: searching ? 1.5 : 1))
        .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: searching)
        .background {
            Button("") { searching = true }
                .keyboardShortcut("f", modifiers: .command)
                .opacity(0)
                .accessibilityHidden(true)
        }
    }
}

// MARK: - Content

private struct PhoneFilesContent: View {
    @ObservedObject var model: PhoneFilesModel
    let promises: PhoneFilePromises
    let quickLook: ([PhoneFileEntry]) -> Void
    let showInFinder: (URL) -> Void
    @Environment(\.brand) private var c
    @Environment(\.snapshotRendering) private var snapshot

    var body: some View {
        if model.phoneID == nil {
            PhoneFilesMessage(symbol: BrandSymbol.phone, title: L10n.text("phonefiles.noPhone", fallback: "No phone connected"),
                              detail: L10n.text("phonefiles.noPhone.detail", fallback: "Connect your phone to see its photos, documents and folders here."))
        } else if model.away, !model.hasContent {
            PhoneFilesMessage(symbol: BrandSymbol.phone, title: String(format: L10n.text("phonefiles.away", fallback: "%@ is away"), model.phoneName),
                              detail: L10n.text("phonefiles.away.detail", fallback: "Its files come back when it reconnects."))
        } else if !model.away, model.phone?.browsable != true {
            PhoneFilesMessage(symbol: "lock", title: String(format: L10n.text("phonefiles.browseOff.title", fallback: "Browsing is off on %@"), model.phoneName),
                              detail: PhoneFilesText.notBrowsable(model.phoneName))
        } else {
            // The same views while the phone is away, so the list keeps its place.
            VStack(spacing: 0) {
                banners
                main
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .contentShape(Rectangle())
                    .modifier(PhoneFilesDrop(model: model))
            }
        }
    }

    @ViewBuilder private var banners: some View {
        let listing = model.currentListing
        if model.away {
            PhoneFilesBanner(symbol: "wifi.slash", text: String(format: L10n.text("phonefiles.away.banner", fallback: "%@ is away. This is what was loaded, and it updates when the phone reconnects."), model.phoneName))
        }
        if model.newFolderName != nil { NewFolderRow(model: model) }
        if model.section == .folders, model.placeID != nil, listing.loaded, !listing.writable, !model.away {
            PhoneFilesBanner(symbol: "lock", text: String(format: L10n.text("phonefiles.readOnly", fallback: "Turn on \u{201C}Allow other devices to change files here\u{201D} on %@ to add files."), model.phoneName))
        }
        if model.section == .media || model.section == .recent, listing.loaded, listing.access == .partial {
            PhoneFilesBanner(symbol: BrandSymbol.newer("photo.badge.checkmark", before14: "photo.on.rectangle"), text: String(format: L10n.text("phonefiles.media.partial", fallback: "Showing the photos you chose on %@. Allow all photos there to see everything."), model.phoneName))
        }
        if model.section == .files || model.section == .recent, listing.indexing {
            PhoneFilesBanner(symbol: "arrow.triangle.2.circlepath", text: String(format: L10n.text("phonefiles.indexing", fallback: "%@ is updating its list of documents."), model.phoneName))
        }
    }

    @ViewBuilder private var main: some View {
        let listing = model.currentListing
        if model.section == .folders, model.placeID == nil {
            PlacesGrid(model: model)
        } else if let error = listing.error, listing.entries.isEmpty {
            PhoneFilesMessage(symbol: "exclamationmark.triangle", title: L10n.text("phonefiles.error.title", fallback: "Couldn't load this"),
                              detail: PhoneFilesText.error(error, phone: model.phoneName),
                              button: L10n.text("action.retry", fallback: "Retry"), action: model.refresh)
        } else if listing.entries.isEmpty, !listing.loaded {
            ProgressView().controlSize(.small).frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if listing.entries.isEmpty {
            emptyState
        } else if model.currentEntries.isEmpty {
            PhoneFilesMessage(symbol: "magnifyingglass", title: L10n.text("phonefiles.search.none", fallback: "No matches"),
                              detail: listing.nextCursor == nil ? nil : L10n.text("phonefiles.search.none.detail", fallback: "Only what is loaded so far was searched."),
                              button: model.online && listing.canLoadMore ? L10n.text("phonefiles.search.more", fallback: "Load more") : nil,
                              action: model.loadMoreToSearch)
        } else {
            switch model.section {
            case .media:
                if snapshot {
                    PhoneMediaGrid(model: model, promises: promises, quickLook: quickLook, showInFinder: showInFinder, now: model.displayNow ?? Date())
                } else {
                    PhoneMediaCollection(model: model, promises: promises, quickLook: quickLook, showInFinder: showInFinder)
                }
            case .files, .recent, .folders:
                PhoneFileList(model: model, promises: promises, quickLook: quickLook, showInFinder: showInFinder, now: model.displayNow ?? Date())
            }
        }
    }

    @ViewBuilder private var emptyState: some View {
        switch model.section {
        case .media:
            if model.currentListing.access == .none {
                PhoneFilesMessage(symbol: "photo.on.rectangle", title: L10n.text("phonefiles.media.none.title", fallback: "Photos are not shared yet"),
                                  detail: String(format: L10n.text("phonefiles.media.none", fallback: "Open Bridgey on %@ and allow Photos and videos to see them here."), model.phoneName))
            } else {
                PhoneFilesMessage(symbol: "photo.on.rectangle", title: L10n.text("phonefiles.media.empty", fallback: "No photos or videos"), detail: nil)
            }
        case .files:
            if model.info?.documents == false {
                PhoneFilesMessage(symbol: "doc.text", title: L10n.text("phonefiles.files.none.title", fallback: "No document folders yet"),
                                  detail: String(format: L10n.text("phonefiles.files.none", fallback: "On %@, open Bridgey and let it see your documents (Settings, Sharing, Files, Places)."), model.phoneName))
            } else {
                PhoneFilesMessage(symbol: "doc.text", title: L10n.text("phonefiles.files.empty", fallback: "No recent documents"), detail: nil)
            }
        case .folders:
            PhoneFilesMessage(symbol: "folder", title: L10n.text("phonefiles.folder.empty", fallback: "This folder is empty"),
                              detail: model.writable ? L10n.text("phonefiles.folder.empty.drop", fallback: "Drop files here to add them.") : nil)
        case .recent:
            PhoneFilesMessage(symbol: "clock", title: L10n.text("phonefiles.recent.empty", fallback: "Nothing recent"), detail: nil)
        }
    }
}

/// The new folder's name, above the open folder.
private struct NewFolderRow: View {
    @ObservedObject var model: PhoneFilesModel
    @FocusState private var typing: Bool
    @Environment(\.brand) private var c
    @Environment(\.snapshotRendering) private var snapshot

    var body: some View {
        let name = Binding(get: { model.newFolderName ?? "" }, set: { model.newFolderName = $0 })
        HStack(spacing: 8) {
            Group {
                if snapshot {
                    Text(name.wrappedValue.isEmpty ? L10n.text("folders.sheet.newFolderName", fallback: "Folder name") : name.wrappedValue)
                        .foregroundStyle(name.wrappedValue.isEmpty ? c.on2 : c.on)
                        .frame(maxWidth: .infinity, alignment: .leading)
                } else {
                    TextField(L10n.text("folders.sheet.newFolderName", fallback: "Folder name"), text: name)
                        .textFieldStyle(.plain)
                        .focused($typing)
                        .onSubmit { model.createFolder() }
                        .onExitCommand { model.newFolderName = nil }
                }
            }
            .font(BrandFont.body(13))
            .padding(.horizontal, 10)
            .frame(height: 28)
            .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(c.s2))
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(c.pri, lineWidth: 1.5))
            Button(L10n.text("folders.sheet.create", fallback: "Create")) { model.createFolder() }
                .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                .disabled(model.creatingFolder || !model.canCreateFolder || name.wrappedValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            Button(L10n.text("action.cancel", fallback: "Cancel")) { model.newFolderName = nil }
                .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
        }
        .padding(.horizontal, 16)
        .padding(.top, 10)
        .onAppear { DispatchQueue.main.async { typing = true } }
    }
}

private struct PhoneFilesBanner: View {
    let symbol: String
    let text: String
    @Environment(\.brand) private var c

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: symbol)
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(c.tbi)
            Text(text)
                .font(BrandFont.body(12))
                .foregroundStyle(c.on)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(c.tb))
        .padding(.horizontal, 16)
        .padding(.top, 10)
    }
}

struct PhoneFilesMessage: View {
    let symbol: String
    let title: String
    let detail: String?
    var button: String?
    var action: () -> Void = {}
    @Environment(\.brand) private var c

    var body: some View {
        VStack(spacing: 10) {
            IconTile(symbol: symbol, tint: .blue, size: 44, corner: 12)
            Text(title)
                .font(BrandFont.heading(16))
                .foregroundStyle(c.on)
            if let detail {
                Text(detail)
                    .font(BrandFont.body(13))
                    .foregroundStyle(c.on2)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 380)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let button {
                Button(button, action: action).buttonStyle(PillButtonStyle(kind: .tonal, height: 30))
            }
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// A vertical scroller that becomes a clipped stack in screenshots (ImageRenderer cannot draw scroll views).
private struct PhoneScroll<Content: View>: View {
    @ViewBuilder let content: Content
    @Environment(\.snapshotRendering) private var snapshot

    var body: some View {
        if snapshot {
            VStack(spacing: 0) { content }
                .fixedSize(horizontal: false, vertical: true)
                .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: .top)
                .clipped()
        } else {
            ScrollView(.vertical) { content }
        }
    }
}

// MARK: - Places

private struct PlacesGrid: View {
    @ObservedObject var model: PhoneFilesModel
    @Environment(\.brand) private var c

    var body: some View {
        if let places = model.info?.places, !places.isEmpty {
            PhoneScroll {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 200, maximum: 260), spacing: 12)], spacing: 12) {
                    ForEach(places) { place in
                        Button { model.open(place: place.id) } label: { PlaceCard(place: place) }
                            .buttonStyle(.plain)
                            .disabled(!place.available)
                    }
                }
                .padding(16)
            }
        } else if model.infoError != nil {
            PhoneFilesMessage(symbol: "exclamationmark.triangle", title: L10n.text("phonefiles.error.title", fallback: "Couldn't load this"),
                              detail: model.infoError.map { PhoneFilesText.error($0, phone: model.phoneName) },
                              button: L10n.text("action.retry", fallback: "Retry"), action: model.refresh)
        } else {
            ProgressView().controlSize(.small).frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}

private struct PlaceCard: View {
    let place: PhonePlace
    @Environment(\.brand) private var c

    var body: some View {
        HStack(spacing: 12) {
            IconTile(symbol: place.available ? "folder.fill" : "folder.badge.questionmark", tint: place.available ? .blue : .neutral, size: 40, corner: 11)
            VStack(alignment: .leading, spacing: 2) {
                Text(place.label)
                    .font(BrandFont.body(13, .semibold))
                    .foregroundStyle(c.on)
                    .lineLimit(1)
                Text(detail)
                    .font(BrandFont.body(11))
                    .foregroundStyle(place.available ? c.on2 : c.warn)
                    .lineLimit(1)
            }
            Spacer(minLength: 0)
        }
        .padding(12)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(c.s2))
        .opacity(place.available ? 1 : 0.6)
    }

    private var detail: String {
        guard place.available else { return L10n.text("phonefiles.place.unavailable", fallback: "Not available") }
        guard let free = place.freeBytes else { return L10n.text("phonefiles.place.available", fallback: "On the phone") }
        return String(format: L10n.text("phonefiles.place.free", fallback: "%@ free"), PhoneFilesText.size(free))
    }
}

// MARK: - Media grid

struct PhoneMediaGrid: View {
    @ObservedObject var model: PhoneFilesModel
    let promises: PhoneFilePromises
    let quickLook: ([PhoneFileEntry]) -> Void
    let showInFinder: (URL) -> Void
    var now = Date()
    static let cell: CGFloat = 118

    var body: some View {
        let entries = model.currentEntries
        let groups = Self.groups(entries, now: now)
        PhoneScroll {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: Self.cell, maximum: Self.cell + 24), spacing: 4)], spacing: 4, pinnedViews: []) {
                ForEach(groups, id: \.title) { group in
                    Section {
                        ForEach(group.entries) { entry in
                            MediaCell(entry: entry, model: model, promises: promises, quickLook: quickLook, showInFinder: showInFinder,
                                      isLast: entry.id == entries.last?.id)
                        }
                    } header: {
                        DayHeader(title: group.title)
                    }
                }
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 16)
        }
    }

    struct Group {
        let title: String
        let entries: [PhoneFileEntry]
    }

    /// Consecutive entries of the same day share a header (entries arrive newest first).
    static func groups(_ entries: [PhoneFileEntry], now: Date) -> [Group] {
        var groups: [Group] = []
        var current: [PhoneFileEntry] = []
        var title: String?
        var seen = Set<String>()
        for entry in entries {
            let day = entry.dayDate.map { PhoneFilesText.day($0, now: now) } ?? L10n.text("phonefiles.day.unknown", fallback: "Earlier")
            if day != title, let title, !current.isEmpty {
                groups.append(Group(title: seen.contains(title) ? title + " " : title, entries: current))
                seen.insert(title)
                current = []
            }
            title = day
            current.append(entry)
        }
        if let title, !current.isEmpty { groups.append(Group(title: seen.contains(title) ? title + " " : title, entries: current)) }
        return groups
    }
}

private struct DayHeader: View {
    let title: String
    @Environment(\.brand) private var c

    var body: some View {
        Text(title.trimmingCharacters(in: .whitespaces))
            .font(BrandFont.body(13, .semibold))
            .foregroundStyle(c.on)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.top, 14)
            .padding(.bottom, 6)
    }
}

private struct MediaCell: View {
    let entry: PhoneFileEntry
    @ObservedObject var model: PhoneFilesModel
    let promises: PhoneFilePromises
    let quickLook: ([PhoneFileEntry]) -> Void
    let showInFinder: (URL) -> Void
    let isLast: Bool
    @State private var hovering = false
    @Environment(\.brand) private var c
    @Environment(\.snapshotRendering) private var snapshot

    var body: some View {
        let selected = model.selection.contains(entry.id)
        // A square as wide as the column; the thumbnail is cropped into it whatever its shape.
        PhoneThumbnailView(box: model.thumbnails.box(for: entry), symbol: PhoneFilesText.symbol(entry), corner: 6)
            .aspectRatio(1, contentMode: .fit)
            .overlay(alignment: .bottomTrailing) {
                if let duration = PhoneFilesText.duration(entry.durationMs) {
                    HStack(spacing: 3) {
                        Image(systemName: "play.fill").font(.system(size: 8, weight: .bold))
                        Text(duration).font(BrandFont.body(11, .semibold).monospacedDigit())
                    }
                    .foregroundStyle(Color.white)
                    .padding(.horizontal, 6)
                    .frame(height: 18)
                    .background(Capsule().fill(Color.black.opacity(0.55)))
                    .padding(5)
                }
            }
            .overlay(alignment: .topTrailing) {
                if selected {
                    Image(systemName: "checkmark.circle.fill")
                        .font(.system(size: 18, weight: .semibold))
                        .foregroundStyle(c.onpri, c.pri)
                        .padding(5)
                }
            }
            .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(selected ? c.pri : (hovering ? c.ol : Color.clear), lineWidth: selected ? 3 : 1))
            .overlay { if !snapshot { interaction } }
            .onAppear {
                model.thumbnails.appeared(entry)
                if isLast { model.loadMore() }
            }
            .onDisappear { model.thumbnails.disappeared(entry) }
            .accessibilityElement()
            .accessibilityLabel(entry.name)
            .accessibilityAddTraits(selected ? [.isSelected, .isImage] : .isImage)
    }

    private var interaction: some View {
        PhoneItemInteraction(actions: PhoneItemActions(
            click: { command, shift in model.click(entry, command: command, shift: shift) },
            activate: { model.activate(entry) },
            hover: { inside in
                hovering = inside
                if inside { model.prefetch.hoverBegan(entry) } else { model.prefetch.hoverEnded(entry) }
            },
            dragEntries: { model.targets(for: entry) },
            menu: { PhoneItemMenus.menu(for: entry, model: model, quickLook: quickLook, showInFinder: showInFinder) },
            isSelected: { model.selection.contains(entry.id) }
        ), promises: promises)
    }
}

/// A thumbnail: the tint (or a neutral surface) first, then the image fading in by opacity. It takes the size
/// it is offered: the image fills that frame and is cropped to it, so a tall screenshot or a wide video never
/// sizes or overflows its cell.
struct PhoneThumbnailView: View {
    @ObservedObject var box: ThumbnailBox
    let symbol: String
    var corner: CGFloat = 6
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        placeholder
            .overlay {
                if let image = box.image {
                    Image(decorative: image.image, scale: 1)
                        .resizable()
                        .interpolation(.medium)
                        .scaledToFill()
                        .transition(.opacity)
                }
            }
            .animation(box.arrived && !reduce ? BrandMotion.effects : nil, value: box.image != nil)
            .clipShape(RoundedRectangle(cornerRadius: corner, style: .continuous))
            .contentShape(Rectangle())
    }

    @ViewBuilder private var placeholder: some View {
        switch box.image == nil ? box.state : .loaded {
        case .unavailable:
            fallback(symbol: symbol, color: c.on2, text: L10n.text("phonefiles.thumb.none", fallback: "No preview"))
        case .failed:
            fallback(symbol: "exclamationmark.triangle", color: c.warn, text: L10n.text("phonefiles.thumb.failed", fallback: "Couldn't load"))
        case .waiting, .loaded:
            if let tint = box.tint {
                Color(hex: tint)
            } else {
                ZStack {
                    c.s3
                    Image(systemName: symbol)
                        .font(.system(size: 18, weight: .regular))
                        .foregroundStyle(c.on2.opacity(0.6))
                }
            }
        }
    }

    /// The phone has no picture, or it never came: a clear mark instead of a placeholder that never fills.
    /// Small cells (file list rows) show the mark alone.
    private func fallback(symbol: String, color: Color, text: String) -> some View {
        GeometryReader { proxy in
            ZStack {
                c.s2
                VStack(spacing: 6) {
                    Image(systemName: symbol)
                        .font(.system(size: proxy.size.width < 60 ? 14 : 20, weight: .regular))
                        .foregroundStyle(color)
                    if proxy.size.width >= 60 {
                        Text(text)
                            .font(BrandFont.body(10, .medium))
                            .foregroundStyle(c.on2)
                            .lineLimit(1)
                    }
                }
            }
            .accessibilityLabel(text)
        }
    }
}

// MARK: - File list

struct PhoneFileList: View {
    @ObservedObject var model: PhoneFilesModel
    let promises: PhoneFilePromises
    let quickLook: ([PhoneFileEntry]) -> Void
    let showInFinder: (URL) -> Void
    var now = Date()
    @Environment(\.brand) private var c

    var body: some View {
        let entries = model.currentEntries
        VStack(spacing: 0) {
            ListHeader(model: model)
            ScrollViewReader { scroll in
                PhoneScroll {
                    LazyVStack(spacing: 0) {
                        ForEach(entries) { entry in
                            FileRow(entry: entry, model: model, promises: promises, quickLook: quickLook, showInFinder: showInFinder,
                                    showsLocation: model.section != .folders, now: now, isLast: entry.id == entries.last?.id)
                                .id(entry.id)
                        }
                        if model.currentListing.loading, model.currentListing.loaded {
                            ProgressView().controlSize(.small).padding(10)
                        }
                    }
                    .padding(.horizontal, 8)
                    .padding(.bottom, 12)
                }
                .onChange(of: model.selectionFocus) { id in
                    if model.keyboardSelection, let id { scroll.scrollTo(id) }
                }
            }
        }
        .background(PhoneFileListKeyboardScope())
    }
}

private struct ListHeader: View {
    @ObservedObject var model: PhoneFilesModel
    @Environment(\.brand) private var c

    var body: some View {
        HStack(spacing: 12) {
            column(.name, title: PhoneFilesText.sortTitle(.name)).frame(maxWidth: .infinity, alignment: .leading)
            column(.modified, title: PhoneFilesText.sortTitle(.modified)).frame(width: 150, alignment: .leading)
            column(.size, title: PhoneFilesText.sortTitle(.size)).frame(width: 80, alignment: .trailing)
            column(.kind, title: PhoneFilesText.sortTitle(.kind)).frame(width: 120, alignment: .leading)
        }
        .padding(.leading, 60)
        .padding(.trailing, 20)
        .frame(height: 30)
        .overlay(alignment: .bottom) { Rectangle().fill(c.olv).frame(height: 1) }
    }

    @ViewBuilder private func column(_ sort: PhoneFileSort, title: String) -> some View {
        let sortable = model.section == .folders
        Button { if sortable { model.setSort(sort) } } label: {
            HStack(spacing: 4) {
                Text(title)
                if sortable, model.sort == sort {
                    Image(systemName: model.descending ? "chevron.down" : "chevron.up").font(.system(size: 8, weight: .bold))
                }
            }
            .font(BrandFont.body(11, .semibold))
            .foregroundStyle(sortable && model.sort == sort ? c.on : c.on2)
        }
        .buttonStyle(.plain)
        .disabled(!sortable)
    }
}

private struct FileRow: View {
    let entry: PhoneFileEntry
    @ObservedObject var model: PhoneFilesModel
    let promises: PhoneFilePromises
    let quickLook: ([PhoneFileEntry]) -> Void
    let showInFinder: (URL) -> Void
    let showsLocation: Bool
    let now: Date
    let isLast: Bool
    @State private var hovering = false
    @Environment(\.brand) private var c
    @Environment(\.snapshotRendering) private var snapshot

    var body: some View {
        let selected = model.selection.contains(entry.id)
        HStack(spacing: 12) {
            Group {
                if entry.hasThumbnail {
                    PhoneThumbnailView(box: model.thumbnails.box(for: entry), symbol: PhoneFilesText.symbol(entry), corner: 6)
                } else {
                    IconTile(symbol: PhoneFilesText.symbol(entry), tint: entry.isDirectory ? .blue : .neutral, size: 36, corner: 8)
                }
            }
            .frame(width: 36, height: 36)
            VStack(alignment: .leading, spacing: 1) {
                Text(entry.name)
                    .font(BrandFont.body(13, .medium))
                    .foregroundStyle(c.on)
                    .lineLimit(1)
                    .truncationMode(.middle)
                if showsLocation, let location = entry.location, !location.isEmpty {
                    Text(location)
                        .font(BrandFont.body(11))
                        .foregroundStyle(c.on2)
                        .lineLimit(1)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Text(PhoneFilesText.date(entry.modified, now: now))
                .frame(width: 150, alignment: .leading)
            Text(entry.isDirectory ? "" : PhoneFilesText.size(entry.size))
                .monospacedDigit()
                .frame(width: 80, alignment: .trailing)
            Text(PhoneFilesText.kind(entry))
                .frame(width: 120, alignment: .leading)
        }
        .font(BrandFont.body(12))
        .foregroundStyle(c.on2)
        .lineLimit(1)
        .padding(.horizontal, 12)
        .frame(height: 48)
        .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(selected ? c.tb : (hovering ? c.s2 : Color.clear)))
        .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous)
            .strokeBorder(model.keyboardSelection && model.selectionFocus == entry.id ? c.pri : Color.clear, lineWidth: 2))
        .overlay { if !snapshot { interaction } }
        .onAppear {
            model.thumbnails.appeared(entry)
            if isLast { model.loadMore() }
        }
        .onDisappear { model.thumbnails.disappeared(entry) }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private var interaction: some View {
        PhoneItemInteraction(actions: PhoneItemActions(
            click: { command, shift in model.click(entry, command: command, shift: shift) },
            activate: { model.activate(entry) },
            hover: { inside in
                hovering = inside
                if inside { model.prefetch.hoverBegan(entry) } else { model.prefetch.hoverEnded(entry) }
            },
            dragEntries: { model.targets(for: entry) },
            menu: { PhoneItemMenus.menu(for: entry, model: model, quickLook: quickLook, showInFinder: showInFinder) },
            isSelected: { model.selection.contains(entry.id) }
        ), promises: promises)
    }
}

/// Files dropped from Finder: into the open folder (while the phone allows changes), else to its default folder.
private struct PhoneFilesDrop: ViewModifier {
    @ObservedObject var model: PhoneFilesModel

    func body(content: Content) -> some View {
        content
            .overlay {
                if model.dropTargeted {
                    PhoneDropHighlight(model: model)
                        .allowsHitTesting(false)
                }
            }
            .modifier(FileURLDrop(enabled: model.online, targeted: $model.dropTargeted) { urls in model.add(urls) })
    }
}

struct PhoneDropHighlight: View {
    @ObservedObject var model: PhoneFilesModel
    @Environment(\.brand) private var c

    var body: some View {
        let allowed = !model.addsToFolder || model.writable
        ZStack {
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .fill(c.tb.opacity(0.6))
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(allowed ? c.pri : c.warn, style: StrokeStyle(lineWidth: 2, dash: [6, 4]))
            VStack(spacing: 8) {
                Image(systemName: allowed ? "square.and.arrow.down.on.square" : "lock")
                    .font(.system(size: 28, weight: .medium))
                    .foregroundStyle(allowed ? c.tbi : c.warn)
                Text(text)
                    .font(BrandFont.body(14, .semibold))
                    .foregroundStyle(c.on)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 360)
            }
        }
        .padding(10)
    }

    private var text: String {
        guard model.addsToFolder else {
            return String(format: L10n.text("phonefiles.drop.send", fallback: "Drop to send to %@"), model.phoneName)
        }
        guard model.writable else {
            return String(format: L10n.text("phonefiles.readOnly", fallback: "Turn on \u{201C}Allow other devices to change files here\u{201D} on %@ to add files."), model.phoneName)
        }
        return String(format: L10n.text("phonefiles.drop.add", fallback: "Drop to add to %1$@ on %2$@"), model.path.last ?? model.place?.label ?? "", model.phoneName)
    }
}

/// Files dropped from Finder. Turned off it takes nothing, and the content stays the same view, so a list under it
/// keeps its place. Screenshots leave it out.
struct FileURLDrop: ViewModifier {
    let enabled: Bool
    @Binding var targeted: Bool
    let perform: ([URL]) -> Bool
    @Environment(\.snapshotRendering) private var snapshot

    func body(content: Content) -> some View {
        if snapshot {
            content
        } else {
            content.onDrop(of: enabled ? [UTType.fileURL] : [], isTargeted: $targeted) { providers in
                let group = DispatchGroup()
                var urls: [URL] = []
                let lock = NSLock()
                for provider in providers {
                    group.enter()
                    _ = provider.loadObject(ofClass: URL.self) { url, _ in
                        if let url, url.isFileURL {
                            lock.lock(); urls.append(url); lock.unlock()
                        }
                        group.leave()
                    }
                }
                group.notify(queue: .main) { _ = perform(urls) }
                return true
            }
        }
    }
}

// MARK: - Menus

@MainActor
enum PhoneItemMenus {
    static func menu(for entry: PhoneFileEntry, model: PhoneFilesModel, quickLook: @escaping ([PhoneFileEntry]) -> Void,
                     showInFinder: @escaping (URL) -> Void) -> [PopUpMenuItem] {
        let targets = model.targets(for: entry)
        var items: [PopUpMenuItem] = []
        if entry.isDirectory {
            items.append(PopUpMenuItem(title: L10n.text("phonefiles.open", fallback: "Open"), symbol: "folder") { model.enter(entry) })
        } else {
            items.append(PopUpMenuItem(title: L10n.text("phonefiles.preview", fallback: "Preview"), symbol: "photo") { model.openPreview(entry) })
            items.append(PopUpMenuItem(title: L10n.text("phonefiles.quickLook.short", fallback: "Quick Look"), symbol: "eye",
                                       enabled: targets.contains(where: PhoneFilesText.quickLookable)) {
                quickLook(targets.filter(PhoneFilesText.quickLookable))
            })
        }
        items.append(.separator)
        items += transfers(targets, model: model)
        if let url = model.savedURL(entry) {
            items.append(.separator)
            items.append(PopUpMenuItem(title: L10n.text("phonefiles.showInFinder", fallback: "Show in Finder"), symbol: "magnifyingglass") { showInFinder(url) })
        }
        return items
    }

    /// Copy and Download, the preferred quality first with Command-C on it. Holding Option swaps each pair, as
    /// Option-Command-C picks the other quality. Nothing to optimise (documents, folders): plain Copy and Download.
    static func transfers(_ targets: [PhoneFileEntry], model: PhoneFilesModel) -> [PopUpMenuItem] {
        func select() { model.selection = Set(targets.map(\.id)) }
        let copySymbol = "doc.on.doc", downloadSymbol = "square.and.arrow.down"
        guard targets.contains(where: PhoneFilesOptimization.applies) else {
            return [
                PopUpMenuItem(title: L10n.text("phonefiles.copy", fallback: "Copy"), symbol: copySymbol, shortcut: PopUpMenuShortcut(key: "c")) {
                    select(); model.copy(targets, quality: .original)
                },
                PopUpMenuItem(title: L10n.text("phonefiles.download", fallback: "Download"), symbol: downloadSymbol) {
                    select(); model.download(targets, quality: .original)
                },
            ]
        }
        let first = model.preferredQuality
        let second = first.other
        func copy(_ quality: PhoneFetchQuality) -> () -> Void { { select(); model.copy(targets, quality: quality) } }
        func download(_ quality: PhoneFetchQuality) -> () -> Void { { select(); model.download(targets, quality: quality) } }
        return [
            PopUpMenuItem(title: first.copyTitle, symbol: copySymbol, shortcut: PopUpMenuShortcut(key: "c"),
                          alternate: PopUpMenuAlternate(title: second.copyTitle, shortcut: PopUpMenuShortcut(key: "c", modifiers: [.command, .option]),
                                                        action: copy(second)),
                          action: copy(first)),
            PopUpMenuItem(title: second.copyTitle, symbol: copySymbol, alternate: PopUpMenuAlternate(title: first.copyTitle, action: copy(first)),
                          action: copy(second)),
            .separator,
            PopUpMenuItem(title: first.downloadTitle, symbol: downloadSymbol,
                          alternate: PopUpMenuAlternate(title: second.downloadTitle, action: download(second)), action: download(first)),
            PopUpMenuItem(title: second.downloadTitle, symbol: downloadSymbol,
                          alternate: PopUpMenuAlternate(title: first.downloadTitle, action: download(first)), action: download(second)),
        ]
    }
}

// MARK: - Status strip

private struct PhoneFilesStatusStrip: View {
    @ObservedObject var model: PhoneFilesModel
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    /// What the strip shows, for the cross-fade: an activity, a notice or the summary.
    private var shown: String {
        model.activities.last.map { "a" + $0.id } ?? model.notice.map { "n" + $0 } ?? "s"
    }

    var body: some View {
        ZStack(alignment: .leading) {
            content
                .id(shown)
                .transition(.opacity)
        }
        .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: shown)
        .padding(.horizontal, 16)
        .frame(height: 44)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(c.s1)
        .overlay(alignment: .top) { Rectangle().fill(c.olv).frame(height: 1) }
    }

    private var content: some View {
        HStack(spacing: 12) {
            if let activity = model.activities.last {
                Image(systemName: PhoneFilesText.activitySymbol(activity))
                    .foregroundStyle(c.tbi)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(PhoneFilesText.activityTitle(activity))
                            .font(BrandFont.body(12, .medium))
                            .foregroundStyle(c.on)
                            .lineLimit(1)
                            .truncationMode(.middle)
                        Text(activity.stage ?? PhoneFilesText.progress(activity.progress, phone: model.phoneName))
                            .font(BrandFont.body(11).monospacedDigit())
                            .foregroundStyle(c.on2)
                            .lineLimit(1)
                        if model.activities.count > 1 {
                            Text(String(format: L10n.text("phonefiles.activity.more", fallback: "+%d more"), model.activities.count - 1))
                                .font(BrandFont.body(11))
                                .foregroundStyle(c.on2)
                        }
                    }
                    UpdateProgressBar(progress: activity.stage == nil && activity.progress.phase == .transferring ? activity.progress.fraction : nil)
                        .frame(maxWidth: 320)
                }
                Spacer(minLength: 0)
                Button(L10n.text("action.cancel", fallback: "Cancel")) { model.cancel(activity: activity.id) }
                    .buttonStyle(PillButtonStyle(kind: .neutral, height: 24))
            } else if let notice = model.notice {
                Text(notice)
                    .font(BrandFont.body(12))
                    .foregroundStyle(c.on)
                    .lineLimit(2)
                Spacer(minLength: 0)
                if model.noticeRetry != nil {
                    Button(L10n.text("action.retry", fallback: "Retry")) { model.retryNotice() }
                        .buttonStyle(PillButtonStyle(kind: .neutral, height: 24))
                }
            } else {
                Text(summary)
                    .font(BrandFont.body(12))
                    .foregroundStyle(c.on2)
                Spacer(minLength: 0)
                if model.searching, model.online, model.currentListing.canLoadMore {
                    Button(L10n.text("phonefiles.search.more", fallback: "Load more")) { model.loadMoreToSearch() }
                        .buttonStyle(PillButtonStyle(kind: .neutral, height: 24))
                }
            }
        }
    }

    private var summary: String {
        let listing = model.currentListing
        if !model.selection.isEmpty {
            let bytes = model.selectedEntries.reduce(Int64(0)) { $0 + ($1.size ?? 0) }
            return String(format: L10n.text("phonefiles.selected", fallback: "%1$d selected, %2$@"), model.selection.count, PhoneFilesText.size(bytes))
        }
        if model.searching {
            return String(format: L10n.text("phonefiles.search.count", fallback: "Showing %1$d of %2$d loaded"), model.currentEntries.count, listing.entries.count)
        }
        if model.section == .folders, model.placeID != nil, listing.loaded {
            return L10n.plural("phonefiles.counts", fallback: "%1$d folders, %2$d files", listing.folderCount, listing.fileCount)
        }
        if listing.loaded, !listing.entries.isEmpty {
            return L10n.plural("phonefiles.shown", fallback: "%d items", listing.entries.count)
        }
        return ""
    }
}

// MARK: - Preview

/// The viewer: Space or a double click on a photo or video shows it over the grid at once (the thumbnail, then
/// the 1600 px preview), arrows move through the listing, Space or Escape go back. Videos play after their
/// original downloads (with progress and Cancel); Quick Look opens the original too.
struct PhonePreviewOverlay: View {
    @ObservedObject var model: PhoneFilesModel
    let quickLook: ([PhoneFileEntry]) -> Void
    let showInFinder: (URL) -> Void
    @State private var player: AVPlayer?
    @State private var playerEntry: String?
    @Environment(\.brand) private var c
    @Environment(\.snapshotRendering) private var snapshot

    var body: some View {
        if let state = model.preview {
            VStack(spacing: 0) {
                header(state)
                ZStack {
                    content(state)
                    sideButtons(state)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                if let progress = state.originalProgress {
                    HStack(spacing: 10) {
                        Text(PhoneFilesText.progress(progress, phone: model.phoneName))
                            .font(BrandFont.body(11).monospacedDigit())
                            .foregroundStyle(c.on2)
                        UpdateProgressBar(progress: progress.phase == .transferring ? progress.fraction : nil)
                            .frame(width: 220)
                        Button(L10n.text("action.cancel", fallback: "Cancel")) { model.cancel(activity: "ql-" + state.entry.id) }
                            .buttonStyle(PillButtonStyle(kind: .neutral, height: 24))
                    }
                    .padding(.bottom, 14)
                }
            }
            .background(c.bg.opacity(0.97))
            .onChange(of: state.entry.id) { _ in stopPlayer() }
            .onDisappear { stopPlayer() }
        }
    }

    @ViewBuilder private func content(_ state: PhonePreviewState) -> some View {
        if let player, playerEntry == state.entry.id, !snapshot {
            PhoneVideoPlayer(player: player)
                .padding(24)
        } else {
            ZStack {
                if let image = model.previewImage {
                    Image(decorative: image.image, scale: 1)
                        .resizable()
                        .interpolation(.high)
                        .scaledToFit()
                        .padding(24)
                        .accessibilityLabel(state.entry.name)
                } else if let error = state.error {
                    PhoneFilesMessage(symbol: "photo", title: L10n.text("phonefiles.preview.none", fallback: "No preview"),
                                      detail: PhoneFilesText.error(error, phone: model.phoneName),
                                      button: PhoneFilesText.isTransient(error) ? L10n.text("phonefiles.retry", fallback: "Try again") : nil,
                                      action: model.retryPreview)
                } else if !state.entry.hasThumbnail {
                    PhoneFilesMessage(symbol: PhoneFilesText.symbol(state.entry), title: state.entry.name,
                                      detail: PhoneFilesText.kind(state.entry) + ", " + PhoneFilesText.size(state.entry.size))
                } else {
                    ProgressView().controlSize(.small)
                }
                if state.entry.isVideo, model.previewImage != nil, !model.isFetchingOriginal(state.entry) {
                    Button { play(state.entry) } label: {
                        Image(systemName: "play.fill")
                            .font(.system(size: 26, weight: .bold))
                            .foregroundStyle(BrandPalette.midnight)
                            .frame(width: 64, height: 64)
                            .background(Circle().fill(BrandPalette.aurora))
                    }
                    .buttonStyle(PressScaleStyle())
                    .help(L10n.text("phonefiles.play", fallback: "Play"))
                    .accessibilityLabel(L10n.text("phonefiles.play", fallback: "Play"))
                }
            }
        }
    }

    /// Previous and next, like the arrow keys.
    @ViewBuilder private func sideButtons(_ state: PhonePreviewState) -> some View {
        let entries = model.currentEntries
        let index = entries.firstIndex { $0.id == state.entry.id }
        HStack {
            if let index, entries[..<index].contains(where: { !$0.isDirectory }) {
                sideButton("chevron.left", help: L10n.text("phonefiles.previous", fallback: "Previous")) { model.showAdjacent(-1) }
            }
            Spacer(minLength: 0)
            if let index, entries[(index + 1)...].contains(where: { !$0.isDirectory }) {
                sideButton("chevron.right", help: L10n.text("phonefiles.next", fallback: "Next")) { model.showAdjacent(1) }
            }
        }
        .padding(.horizontal, 12)
    }

    private func sideButton(_ symbol: String, help: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 15, weight: .bold))
                .foregroundStyle(c.on)
                .frame(width: 36, height: 36)
                .background(Circle().fill(c.s2.opacity(0.9)))
        }
        .buttonStyle(PressScaleStyle())
        .help(help)
        .accessibilityLabel(help)
    }

    private func header(_ state: PhonePreviewState) -> some View {
        HStack(spacing: 10) {
            Button { model.closePreview() } label: {
                Image(systemName: "xmark").font(.system(size: 12, weight: .bold)).frame(width: 28, height: 28)
            }
            .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
            .help(L10n.text("action.close", fallback: "Close"))
            .accessibilityLabel(L10n.text("action.close", fallback: "Close"))
            VStack(alignment: .leading, spacing: 1) {
                Text(state.entry.name)
                    .font(BrandFont.body(14, .semibold))
                    .foregroundStyle(c.on)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text([PhoneFilesText.size(state.entry.size), PhoneFilesText.date(state.entry.modified, now: model.displayNow ?? Date()), dimensions(state.entry)]
                    .filter { !$0.isEmpty }.joined(separator: " · "))
                    .font(BrandFont.body(11))
                    .foregroundStyle(c.on2)
                    .lineLimit(1)
            }
            Spacer(minLength: 8)
            if PhoneFilesText.quickLookable(state.entry) {
                Button(L10n.text("phonefiles.quickLook.short", fallback: "Quick Look")) { quickLook([state.entry]) }
                    .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
                    .help(L10n.text("phonefiles.quickLook.help", fallback: "Open the original in Quick Look (Command Y)"))
            }
            if let url = model.savedURL(state.entry) {
                Button(L10n.text("phonefiles.showInFinder", fallback: "Show in Finder")) { showInFinder(url) }
                    .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
            }
            PhoneDownloadButton(model: model) { quality in
                model.selection = [state.entry.id]
                model.downloadSelection(quality)
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 34)
        .padding(.bottom, 10)
    }

    private func dimensions(_ entry: PhoneFileEntry) -> String {
        var parts: [String] = []
        if let width = entry.width, let height = entry.height { parts.append("\(width) × \(height)") }
        if let duration = PhoneFilesText.duration(entry.durationMs) { parts.append(duration) }
        return parts.joined(separator: " · ")
    }

    private func play(_ entry: PhoneFileEntry) {
        model.loadOriginal(entry) { (result: Result<URL, PhoneFilesError>) in
            guard case let .success(url) = result, model.preview?.entry.id == entry.id else { return }
            stopPlayer()
            let next = AVPlayer(url: url)
            player = next
            playerEntry = entry.id
            next.play()
        }
    }

    private func stopPlayer() {
        player?.pause()
        player = nil
        playerEntry = nil
    }
}

/// Video playback with AppKit's AVPlayerView. SwiftUI's VideoPlayer lives in _AVKit_SwiftUI, which needs AVKit
/// loaded; nothing else in the app links AVKit, so pressing Play aborted the app on macOS 27 ("failed to demangle
/// superclass of VideoPlayerView", 2026-10-28). Using AVPlayerView here links AVKit itself.
struct PhoneVideoPlayer: NSViewRepresentable {
    let player: AVPlayer

    func makeNSView(context: Context) -> AVPlayerView {
        let view = AVPlayerView()
        view.controlsStyle = .inline
        view.showsFullScreenToggleButton = true
        view.videoGravity = .resizeAspect
        view.player = player
        return view
    }

    func updateNSView(_ view: AVPlayerView, context: Context) {
        if view.player !== player { view.player = player }
    }

    static func dismantleNSView(_ view: AVPlayerView, coordinator: ()) {
        view.player?.pause()
        view.player = nil
    }
}
