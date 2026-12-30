import Foundation
import UIKit

/// This device's own screen on another device, as the app sees it. The broadcast extension does the sharing with a
/// connection of its own, because iOS suspends the app once another one is on the screen (docs/ios.md, "This device's
/// screen"). The app takes a device's request while it is open, says who the person chose, shows how the share is going and
/// can stop it. While one runs, the app stays off that device (`busyDevice`): a device keeps one session per device.
@MainActor
final class ShareScreenModel: ObservableObject, SessionFeature {
    /// A device asks to see this screen.
    struct Ask: Identifiable, Equatable {
        let requestID: String
        let deviceID: String
        var deviceName: String
        var id: String { requestID }
    }

    private(set) weak var app: AppModel?
    private var client: CoreClient?
    private let link: BroadcastLink
    private var watch: Timer?

    @Published private(set) var asks: [Ask] = []
    /// The share that runs now, or nil.
    @Published private(set) var current: ShareStatus?
    /// Why the last share ended, until the sheet is opened again.
    @Published private(set) var ending: String?
    /// The device whose Share screen sheet is open.
    @Published var choosing: String?

    init(link: BroadcastLink = BroadcastLink()) {
        self.link = link
    }

    var busyDevice: String? { current?.deviceID }

    func attach(_ app: AppModel) {
        self.app = app
        link.onChange { [weak self] in
            MainActor.assumeIsolated { self?.refresh() }
        }
    }

    func clientChanged(_ client: CoreClient?) {
        self.client = client
        if client == nil {
            asks = []
            watch?.invalidate()
            watch = nil
        } else {
            refresh()
        }
    }

    func handle(_ e: CoreEvent) {
        guard e.kind == .share, let id = e.deviceID, let request = e.json["requestId"] as? String else { return }
        switch e.name {
        case "request":
            if current != nil {
                answer(request, id, "busy")
            } else {
                asks.removeAll { $0.deviceID == id }
                asks.append(Ask(requestID: request, deviceID: id, deviceName: app?.deviceName(id) ?? ""))
                UIAccessibility.post(notification: .announcement, argument: String(localized: "\(app?.deviceName(id) ?? "") wants to see this screen"))
            }
        case "request_ended":
            asks.removeAll { $0.requestID == request }
        default:
            break
        }
    }

    // MARK: Choosing

    func open(_ deviceID: String) {
        ending = nil
        choosing = deviceID
    }

    func decline(_ ask: Ask) {
        asks.removeAll { $0.id == ask.id }
        answer(ask.requestID, ask.deviceID, "declined")
    }

    private func answer(_ request: String, _ deviceID: String, _ status: String) {
        _ = client?.phone(.share, deviceID: deviceID, command: ["op": "answer", "requestId": request, "status": status])
    }

    /// Just before iOS's own picker opens: the extension reads who the person chose. False when it can't be told.
    @discardableResult
    func prepare(_ device: DeviceItem) -> Bool {
        guard let app, let lane = ShareLane.of(platform: device.platform) else { return false }
        ending = nil
        do {
            try link.setTicket(ShareTicket(deviceID: device.id, deviceName: device.name, lane: lane, ownName: app.settings.deviceName))
            return true
        } catch {
            ending = ShareEnding.failed.text(device.name)
            return false
        }
    }

    // MARK: The share

    /// Reads what the extension last said, and lets go of its device or comes back to it.
    func refresh() {
        let status = link.status
        let running = status.flatMap { $0.active() ? $0 : nil }
        if let was = current, running == nil {
            // iOS ends an extension without a word when it takes too much memory: then there is no reason to read.
            let reason = status?.phase == .ended && status?.deviceID == was.deviceID ? status?.reason : nil
            ending = (reason ?? .failed).text(was.deviceName)
        }
        if running != nil {
            ending = nil
            asks.removeAll { $0.deviceID == running?.deviceID }
        }
        if current != running { current = running }
        if running == nil {
            watch?.invalidate()
            watch = nil
        } else if watch == nil {
            watch = Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { [weak self] _ in
                MainActor.assumeIsolated { self?.refresh() }
            }
        }
        app?.applyHolds()
    }

    func stop() { link.requestStop() }

    /// One line about the share that runs.
    var line: String? {
        guard let current else { return nil }
        switch current.phase {
        case .connecting: return String(localized: "Connecting to \(current.deviceName)…")
        case .waiting: return String(localized: "Open See screen for this \(UIDevice.current.localizedModel) on \(current.deviceName)")
        case .sharing: return String(localized: "\(current.deviceName) sees this screen")
        case .paused: return String(localized: "Paused")
        case .ended: return nil
        }
    }

    #if DEBUG
    func showDemo(asks: [Ask] = [], current: ShareStatus? = nil) {
        self.asks = asks
        self.current = current
    }
    #endif
}
