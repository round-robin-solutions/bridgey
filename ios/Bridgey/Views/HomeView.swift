import PhotosUI
import QuickLook
import SwiftUI
import UniformTypeIdentifiers

/// The device home in the Stream style: paired devices on top, live cards (requests, links, files on the way),
/// the activity stream, and the send bar. On iPad and other wide windows the devices move into a sidebar.
struct HomeView: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var screen: ScreenModel
    @EnvironmentObject private var share: ShareScreenModel
    @Environment(\.horizontalSizeClass) private var sizeClass
    @Environment(\.brand) private var c
    @State private var sheet: HomeSheet?
    @State private var preview: URL?
    /// The device the attachment is for, as it was when the menu was tapped.
    @State private var attachTo: String?
    @State private var picking = false
    /// The Files picker is for a folder.
    @State private var folder = false
    @State private var pickingPhotos = false
    @State private var photos: [PhotosPickerItem] = []
    @State private var camera = false
    /// iPad: the device list stays beside the stream in both orientations.
    @State private var columns = NavigationSplitViewVisibility.all

    var body: some View {
        Group {
            if sizeClass == .regular {
                NavigationSplitView(columnVisibility: $columns) {
                    DeviceSidebar(sheet: $sheet)
                        .navigationSplitViewColumnWidth(min: 280, ideal: 320)
                } detail: {
                    NavigationStack(path: $model.path) { stream(showDevices: false) }
                }
                .navigationSplitViewStyle(.balanced)
            } else {
                NavigationStack(path: $model.path) { stream(showDevices: true) }
            }
        }
        .fullScreenCover(isPresented: Binding(get: { screen.viewing != nil }, set: { if !$0 { screen.close() } })) {
            if let id = screen.viewing { ScreenView(deviceID: id) }
        }
        .sheet(item: $sheet) { which in
            switch which {
            case .pair: PairSheet()
            case .settings: SettingsView()
            case let .device(id): NavigationStack { DeviceSettingsView(deviceID: id, closes: true) }
            }
        }
        .sheet(isPresented: Binding(get: { share.choosing != nil }, set: { if !$0 { share.choosing = nil } })) {
            if let id = share.choosing { ShareScreenView(deviceID: id) }
        }
        .accountQuestions(when: sheet == nil && share.choosing == nil && screen.viewing == nil && !picking && !pickingPhotos && !camera)
        .fileImporter(isPresented: $picking, allowedContentTypes: folder ? [.folder] : [.item], allowsMultipleSelection: !folder) { result in
            guard case let .success(urls) = result, let device = model.device(attachTo), let first = urls.first else { return }
            if folder { model.sendFolder(first, to: device) } else { model.sendFiles(urls, to: device) }
        }
        .photosPicker(isPresented: $pickingPhotos, selection: $photos, matching: .any(of: [.images, .videos]), preferredItemEncoding: .current)
        .onChange(of: photos) {
            guard !photos.isEmpty, let device = model.device(attachTo) else { return }
            model.sendMedia(photos, to: device)
            photos = []
        }
        .fullScreenCover(isPresented: $camera) {
            CameraView { image in if let device = model.device(attachTo) { model.sendPhoto(image, to: device) } }
                .ignoresSafeArea()
        }
        .quickLookPreview($preview)
    }

    private func stream(showDevices: Bool) -> some View {
        VStack(spacing: 0) {
            HomeHeader(showPair: showDevices, sheet: $sheet)
            StreamPane(showDevices: showDevices, sheet: $sheet, preview: $preview)
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if !model.devices.isEmpty {
                SendBar { choice in
                    attachTo = model.target?.id
                    switch choice {
                    case .files, .folder:
                        folder = choice == .folder
                        picking = true
                    case .photos: pickingPhotos = true
                    case .camera: camera = true
                    }
                }
            }
        }
        .background(c.bg.ignoresSafeArea())
        .toolbar(.hidden, for: .navigationBar)
        .navigationDestination(for: Route.self) { route in
            switch route {
            case let .messages(id): MessagesView(deviceID: id)
            case let .phoneFiles(id): PhoneFilesView(deviceID: id)
            case let .calls(id): CallsView(deviceID: id)
            case .clipboardHistory: ClipboardHistoryView()
            case .notificationHistory: AlertHistoryView()
            }
        }
    }
}

/// The brand row, as on the Mac's panel: the mark, the name, Pair and Settings. It stays put while the stream
/// scrolls.
private struct HomeHeader: View {
    let showPair: Bool
    @Binding var sheet: HomeSheet?
    @EnvironmentObject private var model: AppModel
    @Environment(\.brand) private var c

    var body: some View {
        HStack(spacing: 10) {
            AuroraMark(size: 30)
            Text("Bridgey")
                .font(BrandFont.heading(24, relativeTo: .title2))
                .foregroundStyle(c.on)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 8)
            Menu {
                Button { model.path = [.clipboardHistory] } label: { Label("Clipboard", systemImage: "doc.on.clipboard") }
                Button { model.path = [.notificationHistory] } label: { Label("Notifications", systemImage: "bell") }
            } label: { icon("clock.arrow.circlepath") }
                .accessibilityLabel("History")
                .accessibilityIdentifier("toolbar.history")
            if showPair {
                button("plus", label: "Pair a device", id: "toolbar.pair") { sheet = .pair }
            }
            button("gearshape", label: "Settings", id: "toolbar.settings") { sheet = .settings }
        }
        .padding(.horizontal, 16)
        .padding(.top, 4)
        .padding(.bottom, 8)
        .frame(maxWidth: 720)
        .frame(maxWidth: .infinity)
        .background(c.bg)
    }

    private func button(_ symbol: String, label: LocalizedStringKey, id: String, action: @escaping () -> Void) -> some View {
        Button(action: action) { icon(symbol) }
            .buttonStyle(PressScaleStyle())
            .accessibilityLabel(label)
            .accessibilityIdentifier(id)
    }

    private func icon(_ symbol: String) -> some View {
        Image(systemName: symbol)
            .font(.body.weight(.semibold))
            .foregroundStyle(c.on2)
            .frame(width: 44, height: 44)
            .background(Circle().fill(c.s2))
            .contentShape(Circle())
    }
}

enum HomeSheet: Identifiable, Equatable {
    case pair, settings
    case device(String)

    var id: String {
        switch self {
        case .pair: "pair"
        case .settings: "settings"
        case let .device(id): "device-\(id)"
        }
    }
}

/// Everything under the toolbar: devices (on iPhone), banners and cards, then the stream.
private struct StreamPane: View {
    let showDevices: Bool
    @Binding var sheet: HomeSheet?
    @Binding var preview: URL?
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var settings: AppSettings
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 12) {
                if showDevices, !model.devices.isEmpty {
                    DeviceStrip(sheet: $sheet)
                        .padding(.horizontal, -16)
                }
                if let target = model.target {
                    DeviceActions(device: target)
                        .padding(.horizontal, -16)
                }
                ShareCards()
                AccountCards()
                AlertCards()
                MediaCard()
                if model.devices.isEmpty {
                    EmptyDevicesCard { sheet = .pair }
                }
                if model.localNetwork == .denied {
                    LocalNetworkBanner()
                }
                if let request = model.pairingRequest {
                    PairingRequestCard(request: request)
                        .transition(BrandMotion.arrival(reduce: reduce))
                }
                if model.pairing != .idle, sheet != .pair {
                    CardShell { PairingStatusView() }
                        .transition(BrandMotion.arrival(reduce: reduce))
                }
                ForEach(model.links) { card in
                    LinkCardView(card: card)
                        .transition(BrandMotion.arrival(reduce: reduce))
                }
                ForEach(model.waiting) { group in
                    WaitingCard(group: group)
                        .transition(BrandMotion.arrival(reduce: reduce))
                }
                ForEach(model.folders) { folder in
                    FolderCard(folder: folder)
                        .transition(BrandMotion.arrival(reduce: reduce))
                }
                ForEach(batches, id: \.self) { batch in
                    BatchCard(batch: batch)
                        .transition(BrandMotion.arrival(reduce: reduce))
                }
                ForEach(model.transfers.filter { !batched($0) }) { transfer in
                    TransferCard(transfer: transfer)
                        .transition(BrandMotion.arrival(reduce: reduce))
                }
                if model.activity.isEmpty, !model.devices.isEmpty {
                    Text(model.target?.connected == true
                         ? "Things you send and receive appear here."
                         : "Open Bridgey on your other devices to connect.")
                        .font(.subheadline)
                        .foregroundStyle(c.on2)
                        .frame(maxWidth: .infinity)
                        .padding(.top, 32)
                }
                ForEach(model.activity) { item in
                    ActivityRow(item: item, preview: $preview)
                        .transition(BrandMotion.arrival(reduce: reduce))
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .frame(maxWidth: 720)
            .frame(maxWidth: .infinity)
            .animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce), value: model.activity.map(\.id))
            .animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce), value: model.links.map(\.id))
            .animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce), value: model.transfers.map(\.id))
            .animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce), value: model.waiting)
            .animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce), value: model.folders.map(\.id))
            .animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce), value: model.pairingRequest)
        }
        .scrollDismissesKeyboard(.interactively)
        .overlay(alignment: .top) { NoticeBanner() }
    }

    /// More than one file was sent at once, so they share a card.
    private func batched(_ transfer: TransferItem) -> Bool { transfer.batch.flatMap { model.batches[$0] }.map { $0.total > 1 } ?? false }

    private var batches: [UUID] {
        var seen = Set<UUID>()
        return model.transfers.filter(batched).compactMap(\.batch).filter { seen.insert($0).inserted }
    }
}

// MARK: - Devices

/// iPhone: the paired devices as chips that scroll sideways. Tapping a connected one sends to it.
private struct DeviceStrip: View {
    @Binding var sheet: HomeSheet?
    @EnvironmentObject private var model: AppModel

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(model.devices) { device in
                    DeviceChip(device: device, selected: device.id == model.target?.id, sheet: $sheet)
                }
            }
            .padding(.horizontal, 16)
        }
    }
}

private struct DeviceChip: View {
    let device: DeviceItem
    let selected: Bool
    @Binding var sheet: HomeSheet?
    @EnvironmentObject private var model: AppModel
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        Button {
            model.targetID = device.id
        } label: {
            HStack(spacing: 10) {
                DeviceRingView(state: device.ring, platform: device.platform, size: 40)
                VStack(alignment: .leading, spacing: 2) {
                    Text(device.name).font(.subheadline.weight(.semibold)).foregroundStyle(c.on).lineLimit(1)
                    DeviceStatusText(device: device)
                        .font(.caption.weight(.medium))
                        .lineLimit(1)
                }
            }
            .padding(.leading, 6)
            .padding(.trailing, 16)
            .padding(.vertical, 6)
            .background(Capsule().fill(selected && device.connected ? c.tb : c.s2))
            .overlay(Capsule().strokeBorder(selected && device.connected ? c.pri.opacity(0.5) : .clear, lineWidth: 1.5))
            .contentShape(Capsule())
        }
        .buttonStyle(PressScaleStyle())
        .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: device.connected)
        .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: selected)
        .contextMenu { DeviceMenu(device: device, sheet: $sheet) }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(device.name)
        .accessibilityValue(device.statusLabel(selected: selected))
        .accessibilityHint("Sends go to \(device.name). Touch and hold for more.")
        .accessibilityIdentifier("device.chip")
    }
}

/// "Connected", with the device's battery when it shares it: "Connected · 82%".
struct DeviceStatusText: View {
    let device: DeviceItem
    @Environment(\.brand) private var c

    var body: some View {
        Group {
            if !device.connected {
                Text("Not connected")
            } else if let battery = device.battery {
                HStack(spacing: 2) {
                    Text("Connected · \(battery.level)%")
                    if battery.charging { Image(systemName: "bolt.fill").imageScale(.small).accessibilityHidden(true) }
                }
            } else {
                Text("Connected")
            }
        }
        .foregroundStyle(device.connected ? c.tgi : c.on2)
    }
}

extension DeviceItem {
    /// VoiceOver's value for a device's chip or row.
    func statusLabel(selected: Bool) -> String {
        guard connected else { return String(localized: "Not connected") }
        var parts = [selected ? String(localized: "Connected, sending here") : String(localized: "Connected")]
        if let battery {
            parts.append(battery.charging ? String(localized: "battery \(battery.level)%, charging") : String(localized: "battery \(battery.level)%"))
        }
        return parts.joined(separator: ", ")
    }
}

/// The same actions from a chip's context menu and the iPad sidebar.
struct DeviceMenu: View {
    let device: DeviceItem
    @Binding var sheet: HomeSheet?
    @EnvironmentObject private var model: AppModel

    var body: some View {
        if device.connected {
            Button { model.targetID = device.id } label: { Label("Send here", systemImage: "arrow.up.circle") }
        }
        if device.pingReady {
            Button { model.ping(device) } label: { Label("Ping", systemImage: "bell") }
        }
        if device.findReady {
            Button { model.alerts.ring(device) } label: { Label("Ring", systemImage: "bell.and.waves.left.and.right") }
        }
        ConnectButton(device: device)
        Button { sheet = .device(device.id) } label: { Label("Device settings", systemImage: "slider.horizontal.3") }
    }
}

/// Disconnect keeps a device off until Connect.
struct ConnectButton: View {
    let device: DeviceItem
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var settings: AppSettings

    var body: some View {
        if settings.disconnected.contains(device.id) {
            Button { model.setConnected(device, true) } label: { Label("Connect", systemImage: "link") }
        } else {
            Button { model.setConnected(device, false) } label: { Label("Disconnect", systemImage: "xmark.circle") }
        }
    }
}

/// iPad: devices in a sidebar. The chosen one is marked in the chips' tonal style, so its status stays readable.
private struct DeviceSidebar: View {
    @Binding var sheet: HomeSheet?
    @EnvironmentObject private var model: AppModel
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        List {
            ForEach(model.devices) { device in
                let selected = device.id == model.target?.id
                Button { model.targetID = device.id } label: {
                    HStack(spacing: 12) {
                        DeviceRingView(state: device.ring, platform: device.platform, size: 40)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(device.name).font(.body.weight(.semibold)).foregroundStyle(c.on)
                            DeviceStatusText(device: device)
                                .font(.caption.weight(.medium))
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(.vertical, 6)
                    .padding(.horizontal, 10)
                    .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(selected ? c.tb : .clear))
                    .contentShape(Rectangle())
                }
                .buttonStyle(PressScaleStyle())
                .listRowBackground(Color.clear)
                .listRowSeparator(.hidden)
                .listRowInsets(EdgeInsets(top: 2, leading: 8, bottom: 2, trailing: 8))
                .contextMenu { DeviceMenu(device: device, sheet: $sheet) }
                .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: selected)
                .accessibilityElement(children: .combine)
                .accessibilityAddTraits(selected ? .isSelected : [])
                .accessibilityIdentifier("device.chip")
            }
            Button { sheet = .pair } label: { Label("Pair a device", systemImage: "plus.circle") }
                .listRowBackground(Color.clear)
                .listRowSeparator(.hidden)
                .accessibilityIdentifier("toolbar.pair")
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(c.s1)
        .navigationTitle("Devices")
    }
}

private struct EmptyDevicesCard: View {
    let pair: () -> Void
    @Environment(\.brand) private var c

    var body: some View {
        CardShell {
            HStack(spacing: 12) {
                IconTile(symbol: "dot.radiowaves.left.and.right", tint: .blue, size: 44)
                VStack(alignment: .leading, spacing: 4) {
                    Text("No devices yet").font(BrandFont.heading(19, relativeTo: .headline)).foregroundStyle(c.on)
                    Text("Open Bridgey on the other device, on the same Wi-Fi.")
                        .font(.subheadline).foregroundStyle(c.on2)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Button("Pair a device", action: pair)
                .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                .accessibilityIdentifier("home.pair")
        }
    }
}

// MARK: - Banners and cards

private struct LocalNetworkBanner: View {
    @Environment(\.brand) private var c

    var body: some View {
        CardShell {
            HStack(alignment: .top, spacing: 12) {
                IconTile(symbol: "wifi.exclamationmark", tint: .purple)
                Text("Local Network is off for Bridgey, so it can’t find or reach your devices.")
                    .font(.subheadline).foregroundStyle(c.on)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Button("Open Settings") {
                if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
            }
            .buttonStyle(PillButtonStyle(kind: .tonal))
        }
    }
}

private struct PairingRequestCard: View {
    let request: PairingRequest
    @EnvironmentObject private var model: AppModel
    @Environment(\.brand) private var c

    var body: some View {
        CardShell {
            HStack(spacing: 12) {
                IconTile(symbol: "link.badge.plus", tint: .purple)
                Text("\(request.name) wants to pair").font(.body.weight(.semibold)).foregroundStyle(c.on)
            }
            HStack(spacing: 8) {
                Button("Allow") { model.allowPairingRequest() }.buttonStyle(PillButtonStyle(kind: .gradient))
                Button("Not now") { model.dismissPairingRequest() }.buttonStyle(PillButtonStyle(kind: .outline))
            }
        }
    }
}

private struct LinkCardView: View {
    let card: LinkCard
    @EnvironmentObject private var model: AppModel
    @Environment(\.brand) private var c

    var body: some View {
        CardShell {
            HStack(alignment: .top, spacing: 12) {
                IconTile(symbol: "link", tint: .blue)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Link from \(card.deviceName)").font(.subheadline.weight(.semibold)).foregroundStyle(c.on)
                    Text(card.url.absoluteString).font(.footnote).foregroundStyle(c.on2).lineLimit(2).truncationMode(.middle)
                }
                Spacer(minLength: 0)
                Button { model.dismiss(card) } label: {
                    Image(systemName: "xmark").font(.footnote.weight(.semibold)).foregroundStyle(c.on2).frame(width: 32, height: 32)
                }
                .accessibilityLabel("Dismiss")
            }
            HStack(spacing: 8) {
                Button("Open") { model.open(card) }.buttonStyle(PillButtonStyle(kind: .gradient))
                Button("Copy") { model.copy(card) }.buttonStyle(PillButtonStyle(kind: .tonal))
            }
        }
        .accessibilityIdentifier("card.link")
    }
}

private struct TransferCard: View {
    let transfer: TransferItem
    @EnvironmentObject private var model: AppModel
    @Environment(\.brand) private var c

    var body: some View {
        CardShell {
            HStack(spacing: 12) {
                IconTile(symbol: transfer.incoming ? "arrow.down.doc" : "arrow.up.doc", tint: transfer.incoming ? .green : .blue)
                VStack(alignment: .leading, spacing: 2) {
                    Text(transfer.name).font(.subheadline.weight(.semibold)).foregroundStyle(c.on).lineLimit(1).truncationMode(.middle)
                    Text(detail).font(.caption).foregroundStyle(c.on2).monospacedDigit()
                }
                Spacer(minLength: 0)
                Button { model.cancel(transfer) } label: {
                    Image(systemName: "xmark.circle.fill").font(.title3).foregroundStyle(c.on2)
                }
                .accessibilityLabel("Cancel")
            }
            ProgressView(value: transfer.fraction)
                .tint(c.pri)
                .accessibilityLabel(transfer.incoming ? "Receiving \(transfer.name)" : "Sending \(transfer.name)")
        }
    }

    private var detail: String {
        let direction = transfer.incoming ? String(localized: "From \(transfer.deviceName)") : String(localized: "To \(transfer.deviceName)")
        guard transfer.total > 0 else { return direction }
        return "\(direction) · " + String(localized: "\(ByteCountFormatter.file(transfer.bytes)) of \(ByteCountFormatter.file(transfer.total))")
    }
}

/// Files sent together: how many have arrived, one bar and one Cancel.
private struct BatchCard: View {
    let batch: UUID
    @EnvironmentObject private var model: AppModel

    var body: some View {
        if let sent = model.batches[batch] {
            let files = model.transfers.filter { $0.batch == batch }
            let part = files.reduce(Double(sent.finished)) { $0 + $1.fraction } / Double(max(sent.total, 1))
            ProgressCard(symbol: "arrow.up.doc", title: String(localized: "Sending \(sent.total) files to \(sent.deviceName)"),
                         detail: String(localized: "\(sent.finished) of \(sent.total) sent"), fraction: part) { model.cancelBatch(batch) }
        }
    }
}

private struct FolderCard: View {
    let folder: FolderSend
    @EnvironmentObject private var model: AppModel

    var body: some View {
        ProgressCard(symbol: "folder", title: folder.name,
                     detail: folder.paused ? String(localized: "Waiting to continue")
                         : folder.files > 0 ? String(localized: "\(folder.done) of \(folder.files) sent") : String(localized: "To \(folder.deviceName)"),
                     fraction: folder.fraction) { model.cancel(folder) }
    }
}

private struct WaitingCard: View {
    let group: WaitingGroup
    @EnvironmentObject private var model: AppModel

    var body: some View {
        ProgressCard(symbol: "clock", title: String(localized: "Waiting for \(group.deviceName)"),
                     detail: group.items.count == 1 ? group.items[0].value : String(localized: "\(group.items.count) items"), fraction: nil) { model.cancelWaiting(group) }
            .accessibilityIdentifier("card.waiting")
    }
}

/// Something under way with a Cancel.
private struct ProgressCard: View {
    let symbol: String
    let title: String
    let detail: String
    let fraction: Double?
    let cancel: () -> Void
    @Environment(\.brand) private var c

    var body: some View {
        CardShell {
            HStack(spacing: 12) {
                IconTile(symbol: symbol, tint: .blue)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.subheadline.weight(.semibold)).foregroundStyle(c.on).lineLimit(1).truncationMode(.middle)
                    Text(detail).font(.caption).foregroundStyle(c.on2).monospacedDigit().lineLimit(1).truncationMode(.middle)
                }
                Spacer(minLength: 0)
                Button(action: cancel) {
                    Image(systemName: "xmark.circle.fill").font(.title3).foregroundStyle(c.on2).frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .accessibilityLabel("Cancel")
            }
            if let fraction { ProgressView(value: min(1, max(0, fraction))).tint(c.pri).accessibilityLabel(title) }
        }
        .accessibilityElement(children: .contain)
    }
}

/// A short message about what just went wrong, at the top, gone after a few seconds.
private struct NoticeBanner: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        ZStack {
            if let notice = model.notice {
                HStack(spacing: 12) {
                    Text(notice)
                    if let undo = model.undo {
                        Button("Undo") {
                            undo()
                            model.notice = nil
                        }
                        .fontWeight(.semibold)
                        .accessibilityIdentifier("notice.undo")
                    }
                }
                .font(.subheadline.weight(.medium))
                .foregroundStyle(c.on)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
                .background(Capsule().fill(c.s3).shadow(color: .black.opacity(c.isDark ? 0.4 : 0.12), radius: 12, y: 4))
                .padding(.horizontal, 24)
                .padding(.top, 8)
                .onTapGesture { model.notice = nil }
                .transition(reduce ? .opacity : .move(edge: .top).combined(with: .opacity))
                .task(id: notice) {
                    try? await Task.sleep(for: .seconds(4))
                    model.notice = nil
                }
                .onAppear { UIAccessibility.post(notification: .announcement, argument: notice) }
            }
        }
        .animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce), value: model.notice)
    }
}

// MARK: - Stream

private struct ActivityRow: View {
    let item: ActivityItem
    @Binding var preview: URL?
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var settings: AppSettings
    @Environment(\.brand) private var c

    var body: some View {
        Button(action: primary) {
            HStack(alignment: .top, spacing: 12) {
                IconTile(symbol: symbol, tint: item.direction == .received ? .green : .blue)
                VStack(alignment: .leading, spacing: 3) {
                    Text(title)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(c.on)
                        .lineLimit(item.kind == .text ? 3 : 2)
                        .multilineTextAlignment(.leading)
                    HStack(spacing: 4) {
                        Text(subtitle)
                        Text(item.date, style: .time)
                        if item.outcome == .delivered, let status {
                            Text("· \(status)")
                        }
                    }
                    .font(.caption)
                    .foregroundStyle(c.on2)
                    if item.outcome != .delivered, let status {
                        Text(status).font(.caption.weight(.medium)).foregroundStyle(item.outcome == .failed ? c.warn : c.on2)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(12)
            .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(c.s1))
            .contentShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        }
        .buttonStyle(PressScaleStyle())
        .contextMenu { menu }
        .accessibilityElement(children: .combine)
        .accessibilityValue(status ?? "")
        .accessibilityHint(hint)
        .accessibilityIdentifier("activity.row")
    }

    private var symbol: String {
        switch item.kind {
        case .text: "text.alignleft"
        case .link: "link"
        case .file: "doc"
        }
    }

    private var title: String {
        switch item.kind {
        case .text where !settings.showPreviews:
            return item.direction == .received ? String(localized: "Text") : String(localized: "Text sent")
        case .text:
            return item.value.trimmingCharacters(in: .whitespacesAndNewlines)
        case .link, .file:
            return item.value
        }
    }

    private var subtitle: String {
        item.direction == .received ? String(localized: "From \(item.deviceName) ·") : String(localized: "To \(item.deviceName) ·")
    }

    private var status: String? {
        switch item.outcome {
        case .sending: String(localized: "Sending…")
        case .failed: item.detail ?? String(localized: "Not delivered")
        case .delivered: item.direction == .sent ? String(localized: "Delivered") : nil
        }
    }

    private var hint: String {
        switch item.kind {
        case .text: String(localized: "Copies the text.")
        case .link: String(localized: "Opens the link.")
        case .file: item.direction == .received ? String(localized: "Shows the file.") : ""
        }
    }

    private func primary() {
        switch item.kind {
        case .text:
            model.copy(item)
            model.notice = String(localized: "Copied")
        case .link:
            if let url = URL(string: item.value) { UIApplication.shared.open(url) }
        case .file:
            if let url = model.fileURL(item) { preview = url }
        }
    }

    @ViewBuilder private var menu: some View {
        if model.canRetry(item) {
            Button { model.retry(item) } label: { Label("Try again", systemImage: "arrow.clockwise") }
        }
        if item.kind != .file {
            Button { model.copy(item) } label: { Label("Copy", systemImage: "doc.on.doc") }
        }
        if item.kind == .link, let url = URL(string: item.value) {
            Button { UIApplication.shared.open(url) } label: { Label("Open", systemImage: "safari") }
        }
        if let url = model.fileURL(item) {
            ShareLink(item: url) { Label("Share", systemImage: "square.and.arrow.up") }
            Button {
                if let files = URL(string: "shareddocuments://\(SharedStorage.receivedFiles.path)") { UIApplication.shared.open(files) }
            } label: { Label("Show in Files", systemImage: "folder") }
        }
        if item.kind == .text {
            ShareLink(item: item.value) { Label("Share", systemImage: "square.and.arrow.up") }
        }
        if item.outcome != .sending {
            Button(role: .destructive) { model.remove(item) } label: { Label("Delete", systemImage: "trash") }
        }
    }
}

// MARK: - Send bar

/// Text or a link to the chosen device, the clipboard with one tap on Paste (iOS asks no question for a paste the
/// person taps), and files, photos, a folder or a new photo. Files for a device that is away wait for it.
private struct SendBar: View {
    enum Attachment { case files, photos, folder, camera }

    let attach: (Attachment) -> Void
    @EnvironmentObject private var model: AppModel
    @Environment(\.brand) private var c
    @FocusState private var focused: Bool

    var body: some View {
        let target = model.target
        VStack(alignment: .leading, spacing: 8) {
            if model.devices.count > 1, let target {
                Menu {
                    ForEach(model.devices) { device in
                        Button(device.name) { model.targetID = device.id }
                    }
                } label: {
                    HStack(spacing: 4) {
                        Text("To \(target.name)")
                        Image(systemName: "chevron.up.chevron.down").font(.caption2)
                    }
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(c.on2)
                }
                .accessibilityLabel("Send to \(target.name)")
            }
            HStack(alignment: .bottom, spacing: 8) {
                Menu {
                    Button { attach(.photos) } label: { Label("Photos", systemImage: "photo.on.rectangle") }
                    Button { attach(.files) } label: { Label("Files", systemImage: "doc") }
                    if target?.foldersReady == true {
                        Button { attach(.folder) } label: { Label("Folder", systemImage: "folder") }
                    }
                    if CameraView.available {
                        Button { attach(.camera) } label: { Label("Take photo", systemImage: "camera") }
                    }
                } label: {
                    Image(systemName: "paperclip").font(.body.weight(.semibold)).frame(width: 44, height: 44)
                        .foregroundStyle(c.tbi)
                        .background(Circle().fill(c.tb))
                }
                // A device that is away takes files when it is back.
                .disabled(target.map { $0.connected && !$0.filesReady } ?? true)
                .accessibilityLabel("Send files")
                .accessibilityIdentifier("send.attach")
                PasteButton(payloadType: String.self) { strings in
                    let text = strings.joined(separator: "\n")
                    guard let device = model.target else { return }
                    Task { @MainActor in model.sendText(text, to: device) }
                }
                .labelStyle(.iconOnly)
                .buttonBorderShape(.circle)
                .tint(c.tbi)
                .disabled(target?.clipboardReady != true)
                .accessibilityIdentifier("send.paste")
                TextField("Text or a link", text: $model.draft, axis: .vertical)
                    .lineLimit(1...5)
                    .focused($focused)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 11)
                    .background(RoundedRectangle(cornerRadius: 22, style: .continuous).fill(c.s2))
                    .foregroundStyle(c.on)
                    .submitLabel(.send)
                    .onSubmit(model.sendDraft)
                    .accessibilityIdentifier("send.field")
                Button(action: model.sendDraft) {
                    Image(systemName: "arrow.up").font(.body.weight(.bold)).foregroundStyle(BrandPalette.midnight).frame(width: 44, height: 44)
                        .background(Circle().fill(BrandPalette.aurora))
                }
                .buttonStyle(PressScaleStyle())
                .disabled(model.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || target?.clipboardReady != true)
                .opacity(model.draft.isEmpty ? 0.5 : 1)
                .accessibilityLabel("Send")
                .accessibilityIdentifier("send.button")
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 10)
        .padding(.bottom, 8)
        .frame(maxWidth: 720)
        .frame(maxWidth: .infinity)
        .background(c.bg.ignoresSafeArea(edges: .bottom))
        .overlay(alignment: .top) { Rectangle().fill(c.olv).frame(height: 1) }
    }
}
