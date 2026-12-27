import AppKit
import SwiftUI

/*
 * The alerts window: the phone alerts this Mac kept, for one app or all of them, with search. It opens whether or not
 * they are kept: off (the default), it offers to keep them for 7 days. A click on a phone app's banner opens it with
 * that alert's full text, and a reply that did not go waits at the top with Copy.
 */

/// Which history items an alert row stands for: its app (by package, or by name on older rows) from its phone.
struct AppAlertsFilter: Equatable {
    let packageName: String?
    let appName: String?
    let deviceID: String?

    static let all = AppAlertsFilter(packageName: nil, appName: nil, deviceID: nil)

    init(packageName: String?, appName: String?, deviceID: String?) {
        self.packageName = packageName
        self.appName = appName
        self.deviceID = deviceID
    }

    init(_ item: ActivityItem) {
        self.init(packageName: item.packageName, appName: item.appName, deviceID: item.deviceID)
    }

    func matches(_ entry: NotificationHistoryItem) -> Bool {
        if let deviceID, let other = entry.deviceID, other != deviceID { return false }
        if let packageName { return entry.packageName == packageName }
        if let appName { return entry.applicationName == appName }
        return true
    }

    var oneApp: Bool { packageName != nil || appName != nil }
    var title: String { appName ?? L10n.text("alerts.window", fallback: "Alerts") }
}

/// What the window lists. Pure, so tests check it.
enum AppAlertsList {
    /// The kept alerts and the one just clicked (kept or not), newest first, for the app and the search.
    static func items(_ kept: [NotificationHistoryItem], opened: NotificationHistoryItem?, filter: AppAlertsFilter, query: String) -> [NotificationHistoryItem] {
        var all = kept
        if let opened, !kept.contains(where: { $0.id == opened.id }) {
            all.insert(opened, at: kept.firstIndex { $0.receivedAt < opened.receivedAt } ?? kept.endIndex)
        }
        let words = query.split(whereSeparator: \.isWhitespace)
        return all.filter { item in
            filter.matches(item) && words.allSatisfy { word in
                [item.applicationName, item.title, item.text].contains { $0.localizedStandardContains(word) }
            }
        }
    }

    /// The apps to choose from, by name.
    static func apps(_ kept: [NotificationHistoryItem]) -> [AppAlertsFilter] {
        var seen = Set<String>()
        return kept.filter { seen.insert($0.packageName).inserted }
            .map { AppAlertsFilter(packageName: $0.packageName, appName: $0.applicationName, deviceID: nil) }
            .sorted { $0.title.localizedCaseInsensitiveCompare($1.title) == .orderedAscending }
    }
}

@MainActor
final class AppAlertsSelection: ObservableObject {
    @Published var filter = AppAlertsFilter.all
    @Published var query = ""
    /// The alert whose banner was clicked, in memory only.
    @Published var opened: NotificationHistoryItem?
    /// A reply that did not go, in memory only.
    @Published var unsent: UnsentReply?
}

extension PairingCoordinator {
    /// Opens the alerts window for one app, or for every app when nil, whether or not alerts are kept.
    func openAlerts(for filter: AppAlertsFilter?) {
        AppAlertsWindowController.show(pairing: self, filter: filter ?? .all)
    }

    /// A click on a phone app's banner: that app's alerts, with this one's full text.
    func openAlert(_ item: NotificationHistoryItem) {
        AppAlertsWindowController.show(
            pairing: self,
            filter: AppAlertsFilter(packageName: item.packageName, appName: item.applicationName, deviceID: item.deviceID),
            opened: item
        )
    }
}

@MainActor
enum AppAlertsWindowController {
    private static var window: NSWindow?
    private static let selection = AppAlertsSelection()
    private static var closeObserver: NSObjectProtocol?

    static func show(pairing: PairingCoordinator, filter: AppAlertsFilter, opened: NotificationHistoryItem? = nil, unsent: UnsentReply? = nil) {
        selection.query = ""
        selection.opened = opened
        // A reply still waiting here stays until it is dismissed or the window closes.
        if let unsent { selection.unsent = unsent }
        if window == nil {
            let root = AppAlertsLiveView(pairing: pairing, settings: pairing.observedSettings, selection: selection, choose: { choose($0) })
            let created = NSWindow(contentViewController: NSHostingController(rootView: root))
            created.styleMask = [.titled, .closable, .miniaturizable, .resizable]
            created.isReleasedWhenClosed = false
            created.setContentSize(NSSize(width: 460, height: 520))
            created.minSize = NSSize(width: 380, height: 300)
            created.setFrameAutosaveName("BridgeyAppAlertsWindow")
            created.center()
            window = created
            closeObserver = NotificationCenter.default.addObserver(forName: NSWindow.willCloseNotification, object: created, queue: .main) { _ in
                MainActor.assumeIsolated {
                    selection.opened = nil
                    selection.unsent = nil
                }
            }
        }
        choose(filter)
        NSApp.activate(ignoringOtherApps: true)
        window?.makeKeyAndOrderFront(nil)
    }

    private static func choose(_ filter: AppAlertsFilter) {
        selection.filter = filter
        window?.title = filter.title
    }
}

struct AppAlertsModel {
    var items: [NotificationHistoryItem] = []
    var apps: [AppAlertsFilter] = []
    var filter = AppAlertsFilter.all
    var opened: String?
    var unsent: UnsentReply?
    /// Alerts are kept on this Mac (off by default).
    var keeps = false
    var hasKept = false
    var smsEnabled = false
}

struct AppAlertsActions {
    var choose: (AppAlertsFilter) -> Void = { _ in }
    var setKeeps: (Bool) -> Void = { _ in }
    var clear: () -> Void = {}
    var reply: (NotificationHistoryItem) -> Void = { _ in }
    var copyUnsent: () -> Void = {}
    var dismissUnsent: () -> Void = {}
}

private struct AppAlertsLiveView: View {
    @ObservedObject var pairing: PairingCoordinator
    @ObservedObject var settings: BridgeySettings
    @ObservedObject var selection: AppAlertsSelection
    let choose: (AppAlertsFilter) -> Void

    var body: some View {
        BrandRoot(reduceMotion: settings.reduceMotion) {
            AppAlertsView(model: model, actions: actions, query: $selection.query)
        }
    }

    private var model: AppAlertsModel {
        let kept = settings.notificationHistoryEnabled ? pairing.notificationHistory : []
        return AppAlertsModel(
            items: AppAlertsList.items(kept, opened: selection.opened, filter: selection.filter, query: selection.query),
            apps: AppAlertsList.apps(kept), filter: selection.filter, opened: selection.opened?.id, unsent: selection.unsent,
            keeps: settings.notificationHistoryEnabled, hasKept: !kept.isEmpty, smsEnabled: settings.smsEnabled
        )
    }

    private var actions: AppAlertsActions {
        AppAlertsActions(
            choose: choose,
            setKeeps: { settings.setNotificationHistoryEnabled($0) },
            clear: {
                pairing.clearNotificationHistory()
                selection.opened = nil
            },
            reply: { MessagesWindowController.show(pairing: pairing, phoneID: $0.deviceID, threadID: $0.smsThreadID) },
            copyUnsent: { if let reply = selection.unsent { UnsentReplyText.copy(reply.text) } },
            dismissUnsent: { selection.unsent = nil }
        )
    }
}

struct AppAlertsView: View {
    let model: AppAlertsModel
    let actions: AppAlertsActions
    @Binding var query: String
    @State private var confirmClear = false
    @State private var confirmStop = false
    @FocusState private var searching: Bool
    @Environment(\.brand) private var c

    var body: some View {
        VStack(spacing: 0) {
            if model.keeps { searchBar }
            if let reply = model.unsent { unsentCard(reply) }
            if !model.keeps { offer }
            list
            if model.keeps { footer }
        }
        .frame(minWidth: 380, maxWidth: .infinity, minHeight: 300, maxHeight: .infinity)
        .background(c.panel)
        .background {
            Button("") { searching = true }
                .keyboardShortcut("f", modifiers: .command)
                .opacity(0)
                .accessibilityHidden(true)
        }
    }

    private var searchBar: some View {
        HStack(spacing: 10) {
            TextField(L10n.text("alerts.search", fallback: "Search alerts"), text: $query)
                .textFieldStyle(.roundedBorder)
                .focused($searching)
            ChoiceButton(value: model.filter.oneApp ? model.filter.title : allApps) {
                [PopUpMenuItem(title: allApps, checked: !model.filter.oneApp) { actions.choose(.all) }]
                    + model.apps.map { app in
                        PopUpMenuItem(title: app.title, checked: isChosen(app)) { actions.choose(app) }
                    }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
    }

    private var allApps: String { L10n.text("alerts.allApps", fallback: "All apps") }

    private func isChosen(_ app: AppAlertsFilter) -> Bool {
        guard model.filter.oneApp else { return false }
        return model.filter.packageName.map { $0 == app.packageName } ?? (model.filter.appName == app.appName)
    }

    /// Off until chosen: one line and the button.
    private var offer: some View {
        HStack(spacing: 12) {
            Text(L10n.text("alerts.off", fallback: "Past alerts are not kept on this Mac."))
                .font(BrandFont.body(13))
                .foregroundStyle(c.on)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button(L10n.text("settings.history.toggle", fallback: "Keep alerts for 7 days")) { actions.setKeeps(true) }
                .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
        }
        .padding(12)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(c.s2))
        .padding(.horizontal, 16)
        .padding(.top, 12)
    }

    private func unsentCard(_ reply: UnsentReply) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(reply.title)
                .font(BrandFont.body(13, .semibold))
                .foregroundStyle(c.warn)
            Text(reply.reasonText)
                .font(BrandFont.body(12))
                .foregroundStyle(c.on2)
            Text(reply.text)
                .font(BrandFont.body(13))
                .foregroundStyle(c.on)
                .textSelection(.enabled)
                .lineLimit(8)
            HStack(spacing: 8) {
                Spacer(minLength: 0)
                Button(L10n.text("action.dismiss", fallback: "Dismiss"), action: actions.dismissUnsent)
                    .buttonStyle(PillButtonStyle(kind: .outline, height: 28))
                Button(L10n.text("phonefiles.copy", fallback: "Copy"), action: actions.copyUnsent)
                    .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(12)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(c.s2))
        .padding(.horizontal, 16)
        .padding(.top, 12)
    }

    @ViewBuilder private var list: some View {
        if model.items.isEmpty {
            Text(emptyText)
                .font(BrandFont.body(13))
                .foregroundStyle(c.on2)
                .multilineTextAlignment(.center)
                .padding(24)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(model.items) { item in row(item) }
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
                }
                .onAppear { reveal(proxy) }
                .onChange(of: model.opened) { _ in reveal(proxy) }
            }
        }
    }

    private func reveal(_ proxy: ScrollViewProxy) {
        guard let opened = model.opened else { return }
        DispatchQueue.main.async { proxy.scrollTo(opened, anchor: .top) }
    }

    private var emptyText: String {
        guard model.keeps else { return "" }
        if !query.trimmingCharacters(in: .whitespaces).isEmpty { return L10n.text("alerts.noMatch", fallback: "No alerts match your search") }
        if model.filter.oneApp { return String(format: L10n.text("stream.alerts.noneApp", fallback: "No saved alerts from %@"), model.filter.title) }
        return L10n.text("alerts.empty", fallback: "New alerts from your phone will be kept here")
    }

    private var footer: some View {
        HStack(spacing: 8) {
            Text(L10n.text("alerts.kept", fallback: "Kept for 7 days, on this Mac only"))
                .font(BrandFont.body(12))
                .foregroundStyle(c.on2)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button(L10n.text("alerts.stop", fallback: "Stop Keeping")) { confirmStop = true }
                .buttonStyle(PillButtonStyle(kind: .outline, height: 28))
                .confirmationDialog(L10n.text("alerts.stop.title", fallback: "Stop keeping alerts?"), isPresented: $confirmStop) {
                    Button(L10n.text("alerts.stop", fallback: "Stop Keeping"), role: .destructive) { actions.setKeeps(false) }
                } message: {
                    Text(L10n.text("alerts.stop.body", fallback: "The alerts kept on this Mac are deleted."))
                }
            Button(L10n.text("action.clear", fallback: "Clear")) { confirmClear = true }
                .buttonStyle(PillButtonStyle(kind: .danger, height: 28))
                .disabled(!model.hasKept)
                .confirmationDialog(L10n.text("alerts.clear.title", fallback: "Clear kept alerts?"), isPresented: $confirmClear) {
                    Button(L10n.text("action.clear", fallback: "Clear"), role: .destructive, action: actions.clear)
                }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .overlay(alignment: .top) { Rectangle().fill(c.olv).frame(height: 1) }
    }

    private func row(_ item: NotificationHistoryItem) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .firstTextBaseline) {
                Text(heading(item))
                    .font(BrandFont.body(13, .semibold))
                    .foregroundStyle(c.on)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                if let age = item.codeAge(now: Date()) {
                    Text(age).font(BrandFont.body(12)).foregroundStyle(c.on2)
                } else {
                    Text(item.receivedAt, format: .dateTime.day().month().hour().minute())
                        .font(BrandFont.body(12))
                        .foregroundStyle(c.on2)
                }
            }
            if !model.filter.oneApp, !item.title.isEmpty {
                Text(item.title)
                    .font(BrandFont.body(13, .medium))
                    .foregroundStyle(c.on)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !item.text.isEmpty {
                Text(item.text)
                    .font(BrandFont.body(12))
                    .foregroundStyle(c.on2)
                    .fixedSize(horizontal: false, vertical: true)
            }
            // Text messages: Reply opens the conversation in the Messages window.
            if model.smsEnabled, item.opensConversation {
                Button(L10n.text("sms.reply", fallback: "Reply")) { actions.reply(item) }
                    .buttonStyle(PillButtonStyle(kind: .tonal, height: 24))
                    .padding(.top, 4)
            }
        }
        .textSelection(.enabled)
        .padding(.vertical, 8)
        .padding(.horizontal, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(item.id == model.opened ? c.tb : Color.clear))
        .overlay(alignment: .top) { Rectangle().fill(c.olv).frame(height: 1) }
        .id(item.id)
    }

    /// One app's alerts lead with who or what they are about; with every app listed, the app comes first.
    private func heading(_ item: NotificationHistoryItem) -> String {
        model.filter.oneApp && !item.title.isEmpty ? item.title : item.applicationName
    }
}
