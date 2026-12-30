import CoreMedia
import Foundation
import ImageIO

/// One share of this device's screen, inside the broadcast extension: its own connection to the chosen device, which offers
/// that device the screen and nothing else, the encoder, and what the app and the person hear about it.
///
/// Nothing resumes by itself: a lost connection, the viewer's Stop and Stop here each end the broadcast, and iOS asks the
/// person again for the next one. Everything runs on one queue; the encoder hands frames straight to the session.
final class BroadcastSession: @unchecked Sendable {
    /// How long finding and reaching the device may take.
    static let connectLimit: TimeInterval = 25
    /// How long an Android phone has to open this screen.
    static let askLimit: TimeInterval = 120
    /// A broadcast iOS paused this long is over.
    static let pauseLimit: TimeInterval = 10

    /// Called once, on the main queue, when the share ended by itself: what the person reads.
    var onEnd: (String) -> Void = { _ in }

    private let link: BroadcastLink
    private let store: SecretStore
    private let port: UInt16?
    private let queue = DispatchQueue(label: "in.roundrobin.bridgey.broadcast", qos: .userInteractive)

    private var ticket: ShareTicket?
    private var client: BridgeyCore?
    private var encoder: ScreenEncoder?
    private var discovery: BonjourDiscovery?
    private var timer: DispatchSourceTimer?

    private var phase = ShareStatus.Phase.connecting
    /// The device is connected and shows screens.
    private var ready = false
    private var begun = false
    private var stream: UInt64?
    private var since = Date()
    private var pausedAt: Date?
    private var lastStatus = Date.distantPast
    private var lastDial = Date.distantPast
    private var finished = false

    /// `store` and `reach` are for tests: pairing data in memory, and the viewer's address without Bonjour.
    init(link: BroadcastLink = BroadcastLink(), store: SecretStore = ReadOnlyStore(KeychainStore()), reach port: UInt16? = nil) {
        self.link = link
        self.store = store
        self.port = port
    }

    // MARK: ReplayKit

    func start() {
        link.onStop { [weak self] in self?.stop(.stopped, tellPerson: true) }
        queue.async { self.begin() }
    }

    /// One picture, on ReplayKit's thread. It is used before this returns, so ReplayKit gets its buffer back at once.
    func video(_ sample: CMSampleBuffer, orientation: CGImagePropertyOrientation) {
        guard let picture = CMSampleBufferGetImageBuffer(sample) else { return }
        let time = CMSampleBufferGetPresentationTimeStamp(sample)
        video(picture, orientation: orientation, time: time.isNumeric ? time : CMClockGetTime(CMClockGetHostTimeClock()))
    }

    func video(_ picture: CVPixelBuffer, orientation: CGImagePropertyOrientation, time: CMTime) {
        queue.sync {
            guard !finished, let encoder else { return }
            autoreleasepool {
                if encoder.take(picture, orientation: orientation, time: time) {
                    if begun { turned() } else { offer() }
                }
                if stream != nil, pausedAt == nil { encoder.encodeIfDue() }
            }
        }
    }

    func pause() {
        queue.async {
            guard !self.finished else { return }
            self.pausedAt = Date()
            self.say(.paused)
        }
    }

    func resume() {
        queue.async {
            guard !self.finished, self.pausedAt != nil else { return }
            self.pausedAt = nil
            self.encoder?.requestKeyFrame()
            self.say(self.stream != nil ? .sharing : self.begun ? .waiting : .connecting)
        }
    }

    /// iOS ended the broadcast. The process may go as soon as this returns, so the viewer hears it first.
    func ended() { stop(.system, tellPerson: false) }

    private func stop(_ reason: ShareEnding, tellPerson: Bool) {
        queue.sync { finish(reason, tellPerson: tellPerson) }
    }

    // MARK: Connecting

    private func begin() {
        guard let ticket = link.ticket, ticket.fresh() else { return finish(.noDevice, tellPerson: true) }
        // One choice, one broadcast.
        link.removeTicket()
        self.ticket = ticket
        since = Date()
        say(.connecting)
        guard (try? store.load("identity")) != nil else { return finish(.notSetUp, tellPerson: true) }

        let encoder = ScreenEncoder(longSide: ticket.lane.longSide)
        encoder.onFrame = { [weak self] frame in self?.send(frame) }
        encoder.onFailure = { [weak self] in self?.queue.async { self?.finish(.failed, tellPerson: true) } }
        self.encoder = encoder

        var options = CoreOptions(deviceName: ticket.ownName)
        options.listen = false
        options.manualConnect = true
        do {
            let client = try BridgeyCore.start(options, store: store) { [weak self] event in
                self?.queue.async { self?.handle(event) }
            }
            self.client = client
            // The screen and nothing else: this session takes no clipboard, files or anything the app would have.
            try client.setFeaturesOnly([ticket.lane.feature])
            try client.setFeature(deviceID: ticket.deviceID, key: ticket.lane.feature, on: true)
            _ = client.phone(.share, deviceID: ticket.deviceID, command: ["op": "role", "lane": ticket.lane.rawValue])
            if let port {
                try client.addDiscovered(deviceID: ticket.deviceID, name: ticket.deviceName, platform: nil, host: "127.0.0.1", port: port)
            } else {
                browse(as: client.deviceID)
            }
            try client.connect(ticket.deviceID)
        } catch let error as CoreError where error.code == CoreError.unknownDevice {
            return finish(.noDevice, tellPerson: true)
        } catch {
            return finish(.failed, tellPerson: true)
        }

        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + 0.1, repeating: 0.1, leeway: .milliseconds(10))
        timer.setEventHandler { [weak self] in self?.tick() }
        timer.resume()
        self.timer = timer
    }

    private func browse(as deviceID: String) {
        Task { @MainActor [weak self] in
            guard let self else { return }
            let discovery = BonjourDiscovery(ownDeviceID: deviceID)
            discovery.onFound = { [weak self] d in
                self?.queue.async { try? self?.client?.addDiscovered(deviceID: d.deviceID, name: d.name, platform: d.platform, host: d.host, port: d.port) }
            }
            discovery.start()
            self.queue.async {
                if self.finished { Task { @MainActor in discovery.stop() } } else { self.discovery = discovery }
            }
        }
    }

    private func tick() {
        let now = Date()
        if let pausedAt, now.timeIntervalSince(pausedAt) > Self.pauseLimit { return finish(.system, tellPerson: true) }
        switch phase {
        case .connecting:
            if now.timeIntervalSince(since) > Self.connectLimit { return finish(.unreachable, tellPerson: true) }
            // The app lets go of the device when it hears of this broadcast. Until then the other end may keep the app's
            // session and refuse this one, so this end tries every second.
            if !ready, now.timeIntervalSince(lastDial) > 1 {
                lastDial = now
                try? client?.networkChanged()
            }
        case .waiting:
            if now.timeIntervalSince(since) > Self.askLimit { return finish(.notAsked, tellPerson: true) }
        case .sharing, .paused, .ended:
            break
        }
        if stream != nil, pausedAt == nil { encoder?.refresh() }
        if now.timeIntervalSince(lastStatus) > 2 { say(phase) }
    }

    private func handle(_ e: CoreEvent) {
        guard !finished, let ticket, e.deviceID == ticket.deviceID else { return }
        switch e.kind {
        case .features:
            guard let data = e.extra?.data(using: .utf8), let remote = try? JSONDecoder().decode([String: Bool].self, from: data) else { return }
            guard remote[ticket.lane.feature] == true else { return finish(.viewerOff, tellPerson: true) }
            ready = true
            offer()
        case .disconnected:
            ready = false
            if begun { finish(.lost, tellPerson: true) }
        case .share:
            shared(e, ticket)
        default:
            break
        }
    }

    // MARK: The stream

    private func size() -> [String: Any]? { encoder?.size.map { ["width": $0.width, "height": $0.height] } }

    /// Starts the stream once the device is there and the first picture says how big it is.
    private func offer() {
        guard ready, !begun, let client, let ticket, var command = size() else { return }
        command["op"] = "start"
        let answer = client.phone(.share, deviceID: ticket.deviceID, command: command)
        guard answer["ok"] as? Bool == true else {
            // Not connected after all: the next tick tries again.
            if answer["error"] as? String == "feature_off" { finish(.viewerOff, tellPerson: true) }
            return
        }
        begun = true
        since = Date()
        if answer["waiting"] as? Bool == true { say(.waiting) }
    }

    private func turned() {
        guard let client, let ticket, var command = size() else { return }
        command["op"] = "geometry"
        _ = client.phone(.share, deviceID: ticket.deviceID, command: command)
    }

    private func shared(_ e: CoreEvent, _ ticket: ShareTicket) {
        let json = e.json
        switch e.name {
        case "started":
            stream = e.id
            if let bitrate = json["bitrate"] as? Int { encoder?.setBitrate(bitrate) }
            encoder?.requestKeyFrame()
            say(pausedAt == nil ? .sharing : .paused)
        case "keyframe" where e.id == stream:
            encoder?.requestKeyFrame()
        case "bitrate" where e.id == stream:
            if let bitrate = json["bitrate"] as? Int { encoder?.setBitrate(bitrate) }
        case "stopped":
            stream = nil
            let reason = json["reason"] as? String ?? ""
            // An Android phone asked again: a new stream follows.
            if reason == "replaced" { return }
            if reason == "disabled" { return finish(.viewerOff, tellPerson: true) }
            finish(json["by"] as? String == "viewer" ? (reason == "failed" || reason == "invalid" ? .failed : .viewerStopped) : .lost, tellPerson: true)
        default:
            break
        }
    }

    /// On VideoToolbox's thread. What the pacing leaves out is asked for again as a key frame.
    private func send(_ frame: ScreenEncoder.Frame) {
        queue.async {
            guard !self.finished, let client = self.client, let stream = self.stream else { return }
            _ = client.shareFrame(stream, data: frame.data, key: frame.key, captureMicros: frame.captureMicros, ageMs: frame.ageMs)
        }
    }

    // MARK: Telling

    private func say(_ phase: ShareStatus.Phase, reason: ShareEnding? = nil) {
        self.phase = phase
        lastStatus = Date()
        link.setStatus(ShareStatus(phase: phase, deviceID: ticket?.deviceID ?? "", deviceName: ticket?.deviceName ?? "", lane: ticket?.lane ?? .phone, reason: reason))
    }

    private func finish(_ reason: ShareEnding, tellPerson: Bool) {
        guard !finished else { return }
        finished = true
        timer?.cancel()
        timer = nil
        encoder?.invalidate()
        encoder = nil
        if let client, let ticket {
            let why = reason == .stopped ? "user" : reason == .system ? "ended" : "failed"
            _ = client.phone(.share, deviceID: ticket.deviceID, command: ["op": "stop", "reason": why])
            // Time for the stop to leave before the connection closes.
            Thread.sleep(forTimeInterval: 0.15)
            client.stop()
        }
        client = nil
        if let discovery { Task { @MainActor in discovery.stop() } }
        discovery = nil
        say(.ended, reason: reason)
        if tellPerson {
            let text = reason.text(ticket?.deviceName ?? "")
            DispatchQueue.main.async { self.onEnd(text) }
        }
    }
}
