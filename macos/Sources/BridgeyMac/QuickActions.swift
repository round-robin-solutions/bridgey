import AppKit
import Foundation

struct QuickRequestSequence {
    private var last: [String: Int] = [:]
    mutating func accept(feature: String, sequence: Int) -> Bool {
        guard ["links", "media"].contains(feature), (1...9_007_199_254_740_991).contains(sequence),
              sequence > last[feature, default: 0] else { return false }
        last[feature] = sequence
        return true
    }
}

func validatedWebLink(_ value: String) -> String? {
    let text = value.trimmingCharacters(in: .whitespacesAndNewlines)
    guard text.utf8.count <= 4096,
          !text.unicodeScalars.contains(where: { CharacterSet.whitespacesAndNewlines.contains($0) || $0.value < 32 || $0 == "\\" }),
          let parts = URLComponents(string: text),
          ["http", "https"].contains(parts.scheme?.lowercased() ?? ""),
          let host = parts.host, !host.isEmpty, parts.user == nil, parts.password == nil,
          parts.port == nil || (1...65535).contains(parts.port!) else { return nil }
    return text
}

/// What a send from the browser extension did (BrowserSupport.swift). `failed` carries the code the extension shows.
enum BrowserSendOutcome: Equatable {
    case opened, waiting, calling, asking, copied
    case failed(String)
}

@MainActor
final class QuickActions: ObservableObject {
    @Published private(set) var receivedLink: String?
    @Published private(set) var status: String?
    var available: (BridgeyFeature) -> Bool = { _ in false }
    /// The feature is on for this device here and on the device itself: links from a phone are
    /// checked against that phone, not the selected one.
    var availableFor: (BridgeyFeature, String) -> Bool = { _, _ in false }
    var send: (String, [String: Any]) -> Bool = { _, _ in false }
    /// Tells the activity stream that a link was delivered or received (never the address).
    var onActivity: (ActivityKind, String) -> Void = { _, _ in }
    /// Who sent `receivedLink`: the card names it, whichever device is selected.
    private(set) var receivedLinkDeviceID: String?
    private var pending: String?
    /// Links from the browser extension, by request ID: one waiting per device, each answered by that device.
    private var browserPending: [String: (deviceID: String, done: (BrowserSendOutcome) -> Void, timeout: Task<Void, Never>)] = [:]
    private var timeout: Task<Void, Never>?
    private var sequence = 0

    func sendClipboardLink() {
        guard !ClipboardOwnWrite.isLazy(AppPasteboard.current.changeCount),
              let link = AppPasteboard.current.string(forType: .string).flatMap(validatedWebLink) else {
            status = "Copy a valid http or https link first"; return
        }
        sendLink(link)
    }

    /// Sends a validated link to the selected phone as an `offer` (the phone shows Open/Dismiss).
    func sendLink(_ link: String) {
        guard let link = validatedWebLink(link) else { status = "Copy a valid http or https link first"; return }
        guard available(.links) else { status = "Web links are unavailable on one of your devices"; return }
        guard pending == nil else { return }
        let id = UUID().uuidString.lowercased()
        pending = id
        sequence += 1
        status = "Sending link…"
        if !send("quick.request", ["version": 1, "requestId": id, "feature": "links", "action": "offer", "value": link, "sequence": sequence]) {
            pending = nil; status = "Not connected, so the link was not sent"; return
        }
        timeout?.cancel()
        timeout = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 8_000_000_000)
            guard !Task.isCancelled, self?.pending == id else { return }
            self?.pending = nil
            self?.status = "The other device did not confirm delivery"
        }
    }

    /// A link from the browser extension to one device: `open` when it understands links_open_draft1 (it opens the
    /// link at once if its own setting allows), else `offer`. `send` delivers the quick.request to that device; the
    /// answer is that device's quick.result, or no_answer after 8 seconds.
    func sendBrowserLink(_ link: String, to deviceID: String, open: Bool, send: ([String: Any]) -> Bool,
                         completion: @escaping (BrowserSendOutcome) -> Void) {
        guard let link = validatedWebLink(link) else { completion(.failed("bad_url")); return }
        guard !browserPending.values.contains(where: { $0.deviceID == deviceID }) else { completion(.failed("busy")); return }
        let id = UUID().uuidString.lowercased()
        sequence += 1
        guard send(["version": 1, "requestId": id, "feature": "links", "action": open ? "open" : "offer", "value": link, "sequence": sequence]) else {
            completion(.failed("not_connected")); return
        }
        let timeout = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 8_000_000_000)
            guard !Task.isCancelled else { return }
            self?.finishBrowserLink(id, .failed("no_answer"))
        }
        browserPending[id] = (deviceID, completion, timeout)
    }

    private func finishBrowserLink(_ id: String, _ outcome: BrowserSendOutcome) {
        guard let entry = browserPending.removeValue(forKey: id) else { return }
        entry.timeout.cancel()
        entry.done(outcome)
    }

    /// Settings > Media and actions > Open links from phones right away (links_open_draft1).
    var openRightAway: () -> Bool = { true }
    /// Opens a link in the default browser; tests replace it.
    var openURL: (URL) -> Bool = { NSWorkspace.shared.open($0) }
    var clock: () -> Date = Date.init
    private var lastOpened: [String: Date] = [:]

    func receive(_ kind: String, payload: [String: Any], from deviceID: String = "") {
        guard payload["version"] as? Int == 1,
              let id = payload["requestId"] as? String, UUID(uuidString: id) != nil else { return }
        if kind == "quick.result", let entry = browserPending[id] {
            // Only the device the browser's link went to answers it.
            guard entry.deviceID == deviceID, payload["feature"] as? String == "links" else { return }
            let accepted = payload["accepted"] as? Bool == true
            if accepted { onActivity(.linkSent, deviceID) }
            let reason = payload["reason"] as? String
            finishBrowserLink(id, accepted ? (payload["opened"] as? Bool == true ? .opened : .waiting)
                : .failed(reason == "rate_limited" ? "rate_limited" : reason == "links_disabled" ? "links_off" : "declined"))
            return
        }
        if kind == "quick.result" {
            guard id == pending, payload["feature"] as? String == "links" else { return }
            pending = nil; timeout?.cancel()
            status = payload["accepted"] as? Bool == true
                ? "Link delivered; it opens when tapped on the other device"
                : "Link declined; check settings or dismiss the previous link"
            if payload["accepted"] as? Bool == true { onActivity(.linkSent, deviceID) }
        } else if kind == "quick.request" {
            let link = (payload["value"] as? String).flatMap(validatedWebLink)
            let action = payload["action"] as? String
            let usable = availableFor(.links, deviceID) && payload["feature"] as? String == "links" && link != nil
            // "Open on Mac" from the phone: opened at once only when this Mac allows it, at most
            // one link per phone every 3 seconds; otherwise it waits like an offer.
            if usable, action == "open" {
                let now = clock()
                if let last = lastOpened[deviceID], now.timeIntervalSince(last) < 3 {
                    _ = send("quick.result", ["version": 1, "requestId": id, "feature": "links", "accepted": false, "reason": "rate_limited"])
                    return
                }
                lastOpened[deviceID] = now
            }
            if usable, action == "open", openRightAway(), let link, let url = URL(string: link) {
                let opened = openURL(url)
                if opened { receivedLink = nil; status = "Link opened"; onActivity(.linkReceived, deviceID) }
                _ = send("quick.result", ["version": 1, "requestId": id, "feature": "links", "accepted": opened, "opened": opened, "reason": opened ? "" : "browser_failed"])
                return
            }
            let accepted = usable && (action == "offer" || action == "open")
            if accepted {
                receivedLink = link
                receivedLinkDeviceID = deviceID
                status = "Link received"
                NSSound(named: NSSound.Name("Glass"))?.play()
                onActivity(.linkReceived, deviceID)
            }
            _ = send("quick.result", ["version": 1, "requestId": id, "feature": "links", "accepted": accepted, "opened": false, "reason": accepted ? "" : "links_disabled"])
        }
    }

    func openLink() {
        // The link is here already: it opens even when its sender has left since.
        guard let link = receivedLink.flatMap(validatedWebLink), let url = URL(string: link) else { return }
        if NSWorkspace.shared.open(url) { receivedLink = nil } else { status = "Could not open your browser" }
    }
    func dismissLink() { receivedLink = nil; receivedLinkDeviceID = nil }
    /// A line for the panel from another quick action (the browser tab).
    func showStatus(_ text: String) { status = text }
    /// Another device was selected, or the selected one left. A received link stays (its card names the sender), and a link
    /// on its way still gets its answer or its timeout; browser links end only for a device that is gone.
    func targetChanged(connected: Set<String>) {
        for (id, entry) in browserPending where !connected.contains(entry.deviceID) { finishBrowserLink(id, .failed("not_connected")) }
    }
    func reset() {
        timeout?.cancel(); pending = nil; receivedLink = nil; receivedLinkDeviceID = nil; status = nil
        for id in Array(browserPending.keys) { finishBrowserLink(id, .failed("not_connected")) }
    }
}
