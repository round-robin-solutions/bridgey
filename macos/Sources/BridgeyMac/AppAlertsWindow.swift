import AppKit
import SwiftUI

/*
 * Show Alerts on an alert row in the panel's stream (and a click on the row): that app's recent alerts from this
 * Mac's notification history. The panel opens it only when the history is on and has something to show; otherwise
 * it says so in its status line.
 */

/// Which history items an alert row stands for: its app (by package, or by name on older rows) from its phone.
struct AppAlertsFilter: Equatable {
    let packageName: String?
    let appName: String?
    let deviceID: String?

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

    var title: String { appName ?? L10n.text("alerts.window", fallback: "Alerts") }
}

@MainActor
final class AppAlertsSelection: ObservableObject {
    @Published var filter = AppAlertsFilter(packageName: nil, appName: nil, deviceID: nil)
}

@MainActor
enum AppAlertsWindowController {
    private static var window: NSWindow?
    private static let selection = AppAlertsSelection()

    static func show(pairing: PairingCoordinator, filter: AppAlertsFilter) {
        selection.filter = filter
        if window == nil {
            let root = AppAlertsLiveView(pairing: pairing, settings: pairing.observedSettings, selection: selection)
            let created = NSWindow(contentViewController: NSHostingController(rootView: root))
            created.styleMask = [.titled, .closable, .miniaturizable, .resizable]
            created.isReleasedWhenClosed = false
            created.setContentSize(NSSize(width: 420, height: 480))
            created.minSize = NSSize(width: 340, height: 260)
            created.setFrameAutosaveName("BridgeyAppAlertsWindow")
            created.center()
            window = created
        }
        guard let window else { return }
        window.title = filter.title
        NSApp.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
    }
}

private struct AppAlertsLiveView: View {
    @ObservedObject var pairing: PairingCoordinator
    @ObservedObject var settings: BridgeySettings
    @ObservedObject var selection: AppAlertsSelection

    var body: some View {
        BrandRoot(reduceMotion: settings.reduceMotion) {
            AppAlertsView(items: settings.notificationHistoryEnabled ? pairing.notificationHistory.filter(selection.filter.matches) : [],
                          title: selection.filter.title)
        }
    }
}

struct AppAlertsView: View {
    let items: [NotificationHistoryItem]
    let title: String
    @Environment(\.brand) private var c

    var body: some View {
        Group {
            if items.isEmpty {
                Text(String(format: L10n.text("stream.alerts.noneApp", fallback: "No saved alerts from %@"), title))
                    .font(BrandFont.body(13))
                    .foregroundStyle(c.on2)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(items) { item in row(item) }
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
                }
            }
        }
        .frame(minWidth: 340, minHeight: 260)
        .background(c.panel)
    }

    private func row(_ item: NotificationHistoryItem) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .firstTextBaseline) {
                Text(item.title.isEmpty ? item.applicationName : item.title)
                    .font(BrandFont.body(13, .semibold))
                    .foregroundStyle(c.on)
                    .lineLimit(2)
                Spacer(minLength: 8)
                Text(item.receivedAt, format: .dateTime.day().month().hour().minute())
                    .font(BrandFont.body(12))
                    .foregroundStyle(c.on2)
            }
            if !item.text.isEmpty {
                Text(item.text)
                    .font(BrandFont.body(12))
                    .foregroundStyle(c.on2)
                    .lineLimit(4)
            }
        }
        .textSelection(.enabled)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay(alignment: .top) { Rectangle().fill(c.olv).frame(height: 1) }
    }
}
