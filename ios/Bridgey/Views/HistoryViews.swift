import SwiftUI

/// A history that is off: what it keeps, and the switch.
private struct HistoryOffCard: View {
    let symbol: String
    let text: LocalizedStringKey
    let turnOn: () -> Void
    @Environment(\.brand) private var c

    var body: some View {
        ScrollView {
            CardShell {
                HStack(alignment: .top, spacing: 12) {
                    IconTile(symbol: symbol, tint: .blue)
                    Text(text).font(.subheadline).foregroundStyle(c.on).fixedSize(horizontal: false, vertical: true)
                }
                Button("Turn on", action: turnOn)
                    .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
                    .accessibilityIdentifier("history.turnOn")
            }
            .padding(16)
            .frame(maxWidth: 720)
            .frame(maxWidth: .infinity)
        }
    }
}

private struct HistoryEmptyRow: View {
    let text: LocalizedStringKey
    @Environment(\.brand) private var c

    var body: some View {
        Text(text).font(.subheadline).foregroundStyle(c.on2).listRowBackground(Color.clear)
    }
}

/// The switch and Clear, behind the menu button.
private struct HistoryMenu: View {
    let title: LocalizedStringKey
    @Binding var on: Bool
    let empty: Bool
    let clear: () -> Void

    var body: some View {
        Menu {
            Toggle(title, isOn: $on)
            Button("Clear", systemImage: "trash", role: .destructive, action: clear).disabled(empty)
        } label: { Image(systemName: "ellipsis.circle") }
            .accessibilityLabel("More")
            .accessibilityIdentifier("history.menu")
    }
}

/// Text that went through Bridgey, pinned first. A tap copies it again.
struct ClipboardHistoryView: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var settings: AppSettings
    @EnvironmentObject private var history: ClipboardHistoryModel
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce
    @State private var query = ""
    @State private var clearing = false
    @State private var notice: String?

    var body: some View {
        Group {
            if !settings.clipboardHistory, history.clips.isEmpty {
                HistoryOffCard(symbol: "doc.on.clipboard", text: "Keep text you send and receive for 7 days, on this device only.") { settings.clipboardHistory = true }
            } else {
                list
            }
        }
        .background(c.bg.ignoresSafeArea())
        .navigationTitle("Clipboard")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.visible, for: .navigationBar)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                HistoryMenu(title: "Keep new clips", on: $settings.clipboardHistory, empty: history.clips.isEmpty) { clearing = true }
            }
        }
        .confirmationDialog("Delete every clip?", isPresented: $clearing, titleVisibility: .visible) {
            Button("Delete all", role: .destructive) { history.clear() }
        }
        .overlay(alignment: .top) { FeatureNotice(text: $notice) }
        .onAppear { history.prune() }
    }

    private var list: some View {
        let clips = history.matching(query)
        return List {
            if clips.isEmpty { HistoryEmptyRow(text: query.isEmpty ? "No clips yet." : "Nothing found.") }
            ForEach(clips) { clip in
                Button { copy(clip) } label: {
                    HStack(alignment: .top, spacing: 12) {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(clip.text).font(.body).foregroundStyle(c.on).lineLimit(4).multilineTextAlignment(.leading)
                            HStack(spacing: 4) {
                                Text(clip.received ? "From \(clip.deviceName)" : "To \(clip.deviceName)")
                                Text("·")
                                Text(clip.date, format: .relative(presentation: .named))
                            }
                            .font(.caption)
                            .foregroundStyle(c.on2)
                        }
                        Spacer(minLength: 0)
                        if clip.pinned { Image(systemName: "pin.fill").font(.caption).foregroundStyle(c.tbi).accessibilityLabel("Pinned") }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .listRowBackground(c.s1)
                .swipeActions(edge: .trailing) {
                    Button(role: .destructive) { history.remove(clip) } label: { Label("Delete", systemImage: "trash") }
                }
                .swipeActions(edge: .leading) {
                    Button { history.togglePin(clip) } label: { Label(clip.pinned ? "Unpin" : "Pin", systemImage: clip.pinned ? "pin.slash" : "pin") }.tint(.blue)
                }
                .contextMenu {
                    ForEach(model.devices.filter(\.clipboardReady)) { device in
                        Button { model.sendText(clip.text, to: device) } label: { Label("Send to \(device.name)", systemImage: "arrow.up.circle") }
                    }
                    if AppModel.isLink(clip.text), let url = URL(string: clip.text) {
                        Button { UIApplication.shared.open(url) } label: { Label("Open", systemImage: "safari") }
                    }
                    ShareLink(item: clip.text) { Label("Share", systemImage: "square.and.arrow.up") }
                    Button { history.togglePin(clip) } label: { Label(clip.pinned ? "Unpin" : "Pin", systemImage: clip.pinned ? "pin.slash" : "pin") }
                    Button(role: .destructive) { history.remove(clip) } label: { Label("Delete", systemImage: "trash") }
                }
                .accessibilityHint("Copies the text.")
                .accessibilityIdentifier("history.clip")
            }
        }
        .listStyle(.insetGrouped)
        .scrollContentBackground(.hidden)
        .searchable(text: $query)
        .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: history.clips)
    }

    private func copy(_ clip: ClipboardHistoryModel.Clip) {
        model.copyText(clip.text)
        notice = String(localized: "Copied")
    }
}

/// The phone's alerts that reached this device, by day.
struct AlertHistoryView: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var settings: AppSettings
    @EnvironmentObject private var history: AlertHistoryModel
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce
    @State private var query = ""
    @State private var clearing = false

    var body: some View {
        Group {
            if !settings.alertHistory, history.entries.isEmpty {
                HistoryOffCard(symbol: "bell", text: "Keep your phone’s notifications for 7 days, on this device only.") { settings.alertHistory = true }
            } else {
                list
            }
        }
        .background(c.bg.ignoresSafeArea())
        .navigationTitle("Notifications")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.visible, for: .navigationBar)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                HistoryMenu(title: "Keep notifications", on: $settings.alertHistory, empty: history.entries.isEmpty) { clearing = true }
            }
        }
        .confirmationDialog("Delete every notification?", isPresented: $clearing, titleVisibility: .visible) {
            Button("Delete all", role: .destructive) { history.clear() }
        }
        .onAppear { history.prune() }
    }

    private var list: some View {
        let days = history.days(matching: query)
        return List {
            if days.isEmpty { HistoryEmptyRow(text: query.isEmpty ? "No notifications yet." : "Nothing found.") }
            ForEach(days) { day in
                Section {
                    ForEach(day.entries) { entry in
                        VStack(alignment: .leading, spacing: 3) {
                            Text(entry.title.isEmpty ? entry.appName : entry.title).font(.body.weight(.semibold)).foregroundStyle(c.on)
                            if !entry.text.isEmpty { Text(entry.text).font(.subheadline).foregroundStyle(c.on) }
                            HStack(spacing: 4) {
                                Text(entry.appName)
                                Text("·")
                                Text(entry.date, style: .time)
                            }
                            .font(.caption)
                            .foregroundStyle(c.on2)
                        }
                        .accessibilityElement(children: .combine)
                        .listRowBackground(c.s1)
                        .swipeActions { Button(role: .destructive) { history.remove(entry) } label: { Label("Delete", systemImage: "trash") } }
                        .contextMenu {
                            Button { model.copyText([entry.title, entry.text].filter { !$0.isEmpty }.joined(separator: "\n")) } label: {
                                Label("Copy", systemImage: "doc.on.doc")
                            }
                            Button(role: .destructive) { history.remove(entry) } label: { Label("Delete", systemImage: "trash") }
                        }
                        .accessibilityIdentifier("history.alert")
                    }
                } header: {
                    Text(day.date, format: .dateTime.weekday(.wide).day().month(.wide)).textCase(nil)
                }
            }
        }
        .listStyle(.insetGrouped)
        .scrollContentBackground(.hidden)
        .searchable(text: $query)
        .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: history.entries)
    }
}
