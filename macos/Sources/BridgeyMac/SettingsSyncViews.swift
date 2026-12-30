import AppKit
import SwiftUI

extension SyncKey {
    /// The key that syncs a feature's global switch on this Mac.
    static func key(for feature: BridgeyFeature) -> SyncKey? { allCases.first { $0.feature == feature } }
}

/// App > Sync settings: the one switch that turns settings sync off for every device, and each device's own choice (the
/// Devices row).
struct SettingsSyncCard: View {
    let model: SettingsModel
    let actions: SettingsActions

    var body: some View {
        FeatureCard(card: .sync,
                    detail: L10n.text("settings.sync.detail", fallback: "Keeps settings and features the same on your devices. Permissions, pairing and folders stay on each device."),
                    toggle: CardToggle(title: L10n.text("settings.sync", fallback: "Sync settings with paired devices"),
                                       isOn: model.settingsSyncEnabled, set: actions.setSettingsSync)) {
            DeviceChoicesRow(feature: SettingsCardID.sync.title, chips: DeviceChoices.settingsSync(model, actions))
        }
    }
}

// MARK: - The mark

/// A row's part in settings sync: what each device has, and the two choices.
struct RowSync {
    let status: SyncRowStatus
    let key: SyncKey
    let applyToAll: () -> Void
    let setPinned: (Bool) -> Void

    /// A device has another value: the only time the row shows a mark.
    var differs: Bool { !status.differentOn.isEmpty }

    static var onlyHere: String { L10n.text("sync.onlyHere", fallback: "Only on this Mac") }
    static var applyTitle: String { L10n.text("sync.status.applyToAll", fallback: "Apply to all") }

    /// "On", or a folder choice by its name.
    func label(_ value: SyncValue) -> String {
        guard case let .bool(on) = value else { return SettingsSyncDetail.label(key, value) }
        return on ? L10n.text("action.on", fallback: "On") : L10n.text("action.off", fallback: "Off")
    }

    /// Each device with its value, then Apply to all and Only on this Mac.
    var items: [PopUpMenuItem] {
        var devices = status.there
        if let here = status.here { devices.insert(SyncDeviceValue(name: L10n.text("settings.thisMac", fallback: "This Mac"), value: here), at: 0) }
        var items = devices.map { PopUpMenuItem.header("\($0.name): \(label($0.value))") }
        items.append(.separator)
        items.append(PopUpMenuItem(title: Self.applyTitle, action: applyToAll))
        items.append(PopUpMenuItem(title: Self.onlyHere, checked: status.pinned) { setPinned(!status.pinned) })
        return items
    }
}

/// The small mark on a setting that is not the same everywhere: a click shows what each device has.
struct SyncMark: View {
    static let width: CGFloat = 24
    let sync: RowSync
    @Environment(\.brand) private var c

    var body: some View {
        PopUpMenuButton(items: { sync.items }) {
            Image(systemName: "arrow.triangle.2.circlepath")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(c.on2)
                .frame(width: Self.width, height: Self.width)
                .contentShape(Rectangle())
        }
        .help(L10n.text("sync.mark", fallback: "On your devices"))
        .accessibilityLabel(L10n.text("sync.mark", fallback: "On your devices"))
    }
}

/// A row whose whole surface is its switch: the room the mark takes in the label, and the mark itself over it, because a
/// button inside another button's label gets no clicks.
struct SyncMarkSpace: View {
    let sync: RowSync?

    var body: some View {
        if sync?.differs == true { Color.clear.frame(width: SyncMark.width, height: 1) }
    }
}

struct SyncMarkBesideSwitch: ViewModifier {
    let sync: RowSync?
    /// The switch's width (52 at 0.75) and the space before it.
    private let beside: CGFloat = 39 + 12

    func body(content: Content) -> some View {
        content
            .overlay(alignment: .trailing) { if let sync, sync.differs { SyncMark(sync: sync).padding(.trailing, beside) } }
            .modifier(SyncMenu(sync: sync))
    }
}

/// The same choices on a right click, for keeping a setting here before anything differs.
struct SyncMenu: ViewModifier {
    let sync: RowSync?

    @ViewBuilder func body(content: Content) -> some View {
        if let sync {
            content.contextMenu {
                if sync.differs { Button(RowSync.applyTitle, action: sync.applyToAll) }
                Toggle(RowSync.onlyHere, isOn: Binding(get: { sync.status.pinned }, set: sync.setPinned))
            }
        } else {
            content
        }
    }
}

/// Under a synced row: "On, waiting for permission" with Allow, and "Turned on, needs permission on <phone>". What differs is
/// behind the row's mark.
struct SyncStatusLine: View {
    let key: SyncKey
    let model: SettingsModel
    let actions: SettingsActions
    /// What Allow does, when the row has its own consent step (Codes from messages); else the Permissions pane.
    var allow: (() -> Void)?
    @Environment(\.brand) private var c

    var body: some View {
        let status = model.syncs(key) ? (model.syncStatus[key] ?? SyncRowStatus()) : SyncRowStatus()
        if status.localWaiting {
            line(L10n.text("sync.status.waiting", fallback: "On, waiting for permission"), warning: true,
                 button: L10n.text("sync.status.allow", fallback: "Allow")) { if let allow { allow() } else { actions.allowPermission(key) } }
        }
        if !status.peerWaiting.isEmpty {
            line(String(format: L10n.text("sync.status.peerWaiting", fallback: "Turned on, needs permission on %@"), names(status.peerWaiting)),
                 warning: false, button: nil) {}
        }
    }

    /// "OnePlus 11", or "OnePlus 11 and 2 more".
    private func names(_ list: [String]) -> String {
        guard let first = list.first else { return "" }
        if list.count == 1 { return first }
        return String(format: L10n.text("sync.status.andMore", fallback: "%1$@ and %2$d more"), first, list.count - 1)
    }

    private func line(_ text: String, warning: Bool, button: String?, action: @escaping () -> Void) -> some View {
        HStack(spacing: 8) {
            Image(systemName: warning ? "exclamationmark.circle" : "arrow.triangle.2.circlepath")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(warning ? c.tpi : c.on2)
            Text(text)
                .font(BrandFont.body(12))
                .foregroundStyle(warning ? c.tpi : c.on2)
                .frame(maxWidth: .infinity, alignment: .leading)
            if let button {
                Button(button, action: action)
                    .buttonStyle(PillButtonStyle(kind: .outline, height: 24))
            }
        }
        .padding(.bottom, 8)
    }
}

/// First connect (8.4): "Use the same settings as <phone>?", once per phone; with no phone, all devices on the list this Mac
/// joined.
struct SyncQuestionView: View {
    let phone: String?
    let use: () -> Void
    let keep: () -> Void
    @Environment(\.brand) private var c

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Image(systemName: "arrow.triangle.2.circlepath")
                .font(.system(size: 22, weight: .semibold))
                .foregroundStyle(c.pri)
            Text(phone.map { String(format: L10n.text("sync.question.title", fallback: "Use the same settings as %@?"), $0) }
                ?? L10n.text("sync.question.titleList", fallback: "Use the same settings as your other devices?"))
                .font(BrandFont.heading(18))
                .foregroundStyle(c.on)
                .fixedSize(horizontal: false, vertical: true)
            if let phone {
                Text(String(format: L10n.text("sync.question.body", fallback: "Use these takes %1$@\u{2019}s settings and features on this Mac. Keep mine keeps this Mac\u{2019}s and shows where they differ."), phone))
                    .font(BrandFont.body(13))
                    .foregroundStyle(c.on2)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 8) {
                Spacer()
                Button(L10n.text("sync.question.keep", fallback: "Keep mine"), action: keep)
                    .buttonStyle(PillButtonStyle(kind: .outline, height: 30))
                Button(L10n.text("sync.question.use", fallback: "Use these"), action: use)
                    .buttonStyle(PillButtonStyle(kind: .tonal, height: 30))
                    .keyboardShortcut(.defaultAction)
            }
            .padding(.top, 4)
        }
        .padding(24)
        .frame(width: 400, alignment: .leading)
        .background(c.bg)
    }
}

/// One small window per open first-connect question. It closes only through an answer, or when the session ends.
@MainActor
final class SyncQuestionWindows {
    private var windows: [String: NSWindow] = [:]

    func update(questions: [String], name: (String) -> String?, reduceMotion: Bool, answer: @escaping (String, Bool) -> Void) {
        for (id, window) in windows where !questions.contains(id) {
            window.close()
            windows.removeValue(forKey: id)
        }
        for id in questions where windows[id] == nil {
            let phone = name(id)
            let root = BrandRoot(reduceMotion: reduceMotion) {
                SyncQuestionView(phone: phone, use: { answer(id, true) }, keep: { answer(id, false) })
            }
            let panel = NSPanel(contentViewController: NSHostingController(rootView: root))
            panel.title = L10n.text("sync.question.window", fallback: "Settings sync")
            panel.styleMask = [.titled]
            panel.isFloatingPanel = true
            panel.level = .floating
            panel.hidesOnDeactivate = false
            panel.isReleasedWhenClosed = false
            panel.center()
            windows[id] = panel
            NSApp.activate(ignoringOtherApps: true)
            panel.makeKeyAndOrderFront(nil)
        }
    }
}
