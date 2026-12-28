import AppKit
import Carbon
import SwiftUI

/*
 * While a phone controls this Mac: a small pill at the top of the screen ("OnePlus 11 is
 * controlling this Mac", Stop), always on top, non-activating, above full-screen slideshows; the
 * Control-Option-Escape stop shortcut, which stops everything that has a pill; and the laser dot.
 * The remote cannot send Control or Option, so it can never press the shortcut itself.
 */

/// Control-Option-Escape. macOS registers a shortcut once in an app and refuses it a second time, so the pills on screen
/// (remote control, screen sharing, Find my Mac) share one, and a press stops all of them.
@MainActor
final class StopShortcut {
    /// Takes the shortcut until what it returns is let go.
    typealias Register = @MainActor (@escaping () -> Void) -> AnyObject

    static let shared = StopShortcut { action in
        GlobalHotKey(keyCode: UInt32(kVK_Escape), modifiers: UInt32(controlKey | optionKey), identifier: 90, action: action)
    }

    private let register: Register
    private var registration: AnyObject?
    private var stops: [ObjectIdentifier: () -> Void] = [:]

    /// Tests register nothing and press it themselves.
    init(register: @escaping Register) { self.register = register }

    func add(_ owner: AnyObject, stop: @escaping () -> Void) {
        stops[ObjectIdentifier(owner)] = stop
        guard registration == nil else { return }
        registration = register { [weak self] in
            guard let self else { return }
            // Each one takes its own pill off this list.
            for stop in Array(self.stops.values) { stop() }
        }
    }

    func remove(_ owner: AnyObject) {
        stops.removeValue(forKey: ObjectIdentifier(owner))
        if stops.isEmpty { registration = nil }
    }
}

@MainActor
final class RemoteControlIndicator: RemoteControlIndicating {
    private var pill: NSPanel?
    /// The middle of the pill's top edge where the person dragged it. Kept until the session ends, so going from
    /// viewing to controlling leaves it there.
    private var placed: NSPoint?
    private var pillObservers: [NSObjectProtocol] = []
    /// This class is moving the pill, not the person.
    private var placing = false
    private var settling = false
    private var laser: NSPanel?
    private var laserDisplay: CGRect?

    func show(deviceName: String, mode: RemoteInputMode, onStop: @escaping () -> Void) {
        show(title: String(format: L10n.text("remote.pill.title", fallback: "%@ is controlling this Mac"), deviceName),
             symbol: mode == .presentation ? "play.rectangle" : "cursorarrow.rays", screen: nil, onStop: onStop)
    }

    /// The pill with any title ("Pixel 9 is viewing this screen"), on `screen` (the shared display) or the screen
    /// with the pointer. `topInset`: its distance from the top of that screen.
    func show(title: String, symbol: String, screen preferred: NSScreen?, topInset: CGFloat = 10, onStop: @escaping () -> Void) {
        close()
        let content = RemoteControlPillWindowContent(title: title, symbol: symbol, onStop: onStop)
        let host = FirstClickHostingView(rootView: content)
        let size = host.fittingSize
        let panel = Self.overlayPanel(size: size)
        panel.contentView = host
        panel.ignoresMouseEvents = false
        // Dragged by anything but Stop, it stays where it is put.
        panel.isMovable = true
        panel.isMovableByWindowBackground = true
        let screen = preferred ?? NSScreen.screens.first { NSMouseInRect(NSEvent.mouseLocation, $0.frame, false) } ?? NSScreen.main
        if let visible = screen?.visibleFrame {
            panel.setFrameOrigin(NSPoint(x: visible.midX - size.width / 2, y: visible.maxY - size.height - topInset))
        }
        if let placed { panel.setFrameOrigin(NSPoint(x: placed.x - size.width / 2, y: placed.y - size.height)) }
        panel.orderFrontRegardless()
        pill = panel
        keepOnScreen()
        observe(panel)
        StopShortcut.shared.add(self, stop: onStop)
    }

    func hide() {
        close()
        placed = nil
    }

    private func close() {
        pillObservers.forEach(NotificationCenter.default.removeObserver)
        pillObservers = []
        settling = false
        BridgeyWindows.orderOut(pill)
        pill = nil
        StopShortcut.shared.remove(self)
        hideLaser()
    }

    // MARK: Moving the pill

    private func observe(_ panel: NSPanel) {
        // Both are posted on the main thread and handled there at once, while `placing` still says who moved it.
        let center = NotificationCenter.default
        pillObservers = [
            center.addObserver(forName: NSWindow.didMoveNotification, object: panel, queue: nil) { [weak self] _ in
                MainActor.assumeIsolated { self?.pillMoved() }
            },
            // A display was unplugged or changed size: the pill must never be where nobody sees it.
            center.addObserver(forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: nil) { [weak self] _ in
                MainActor.assumeIsolated { self?.keepOnScreen() }
            },
        ]
    }

    private func pillMoved() {
        guard !placing, !settling, let pill else { return }
        settling = true
        settle(pill)
    }

    /// Waits for the drag to end, then brings the pill fully back on the screen it is on.
    private func settle(_ panel: NSPanel) {
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { [weak self, weak panel] in
            MainActor.assumeIsolated {
                guard let self, let panel, panel === self.pill else { return }
                guard NSEvent.pressedMouseButtons & 1 == 0 else { return self.settle(panel) }
                self.settling = false
                self.keepOnScreen()
                self.placed = NSPoint(x: panel.frame.midX, y: panel.frame.maxY)
            }
        }
    }

    private func keepOnScreen() {
        guard let pill, let visible = (pill.screen ?? NSScreen.main)?.visibleFrame else { return }
        let origin = Self.origin(pill.frame.origin, size: pill.frame.size, inside: visible)
        guard origin != pill.frame.origin else { return }
        placing = true
        pill.setFrameOrigin(origin)
        placing = false
    }

    /// The nearest origin to `origin` that keeps a window of `size` fully inside `visible`.
    static func origin(_ origin: NSPoint, size: CGSize, inside visible: NSRect) -> NSPoint {
        NSPoint(x: max(visible.minX, min(origin.x, visible.maxX - size.width)),
                y: max(visible.minY, min(origin.y, visible.maxY - size.height)))
    }

    func showLaser(x: Int, y: Int, anchor: Bool) {
        let displays = CGEventInjector.displayBounds()
        if anchor || laserDisplay == nil {
            let pointer = CGEvent(source: nil)?.location ?? .zero
            laserDisplay = display(containing: pointer, displays: displays) ?? displays.first
        }
        guard let target = laserDisplay else { return }
        let size = RemoteLaserDot.size
        let panel = laser ?? {
            let created = Self.overlayPanel(size: CGSize(width: size, height: size))
            created.contentView = NSHostingView(rootView: RemoteLaserDot())
            created.ignoresMouseEvents = true
            laser = created
            return created
        }()
        let quartz = laserPoint(x: x, y: y, on: target)
        let point = cocoaPoint(fromQuartz: quartz, mainDisplayHeight: CGDisplayBounds(CGMainDisplayID()).height)
        // Moving the window is the only change per update: nothing is redrawn.
        panel.setFrameOrigin(NSPoint(x: point.x - size / 2, y: point.y - size / 2))
        if !panel.isVisible { panel.orderFrontRegardless() }
    }

    func hideLaser() {
        BridgeyWindows.orderOut(laser)
        laserDisplay = nil
    }

    private static func overlayPanel(size: CGSize) -> NSPanel {
        let panel = NSPanel(contentRect: NSRect(origin: .zero, size: size), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = false
        panel.hidesOnDeactivate = false
        panel.isReleasedWhenClosed = false
        panel.isMovable = false
        // Above a captured full-screen slideshow, so the pill and the laser stay visible.
        panel.level = NSWindow.Level(rawValue: Int(CGShieldingWindowLevel()))
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]
        panel.animationBehavior = .none
        return panel
    }
}

/// Stop works on the first click, without activating Bridgey or taking focus from the slideshow.
private final class FirstClickHostingView<Content: View>: NSHostingView<Content> {
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
}

/// The pill in its window: the palette follows the system appearance.
private struct RemoteControlPillWindowContent: View {
    let title: String
    let symbol: String
    let onStop: () -> Void

    var body: some View {
        BrandRoot(reduceMotion: UserDefaults.standard.bool(forKey: "settings.reduceMotion")) {
            RemoteControlPill(title: title, symbol: symbol, onStop: onStop)
                .padding(10)
        }
    }
}

/// "OnePlus 11 is controlling this Mac" (or "Pixel 9 is viewing this screen"), the stop shortcut, and Stop.
struct RemoteControlPill: View {
    let title: String
    let symbol: String
    let onStop: () -> Void

    init(title: String, symbol: String, onStop: @escaping () -> Void) {
        self.title = title
        self.symbol = symbol
        self.onStop = onStop
    }

    /// Remote control's own pill: "OnePlus 11 is controlling this Mac".
    init(deviceName: String, mode: RemoteInputMode, onStop: @escaping () -> Void) {
        self.init(title: String(format: L10n.text("remote.pill.title", fallback: "%@ is controlling this Mac"), deviceName),
                  symbol: mode == .presentation ? "play.rectangle" : "cursorarrow.rays", onStop: onStop)
    }
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce
    @Environment(\.snapshotRendering) private var snapshot
    @State private var pulse = false

    var body: some View {
        HStack(spacing: 10) {
            ZStack {
                // A soft ring that grows and fades: scale and opacity only, and none with Reduce motion.
                Circle()
                    .fill(c.good.opacity(0.35))
                    .frame(width: 18, height: 18)
                    .scaleEffect(pulse ? 1 : 0.45)
                    .opacity(pulse ? 0 : 1)
                Circle()
                    .fill(c.good)
                    .frame(width: 8, height: 8)
            }
            .frame(width: 18, height: 18)
            .accessibilityHidden(true)
            Image(systemName: symbol)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(c.on2)
                .accessibilityHidden(true)
            Text(title)
                .font(BrandFont.body(13, .semibold))
                .foregroundStyle(c.on)
                .lineLimit(1)
            Text("\u{2303}\u{2325}\u{238B}")
                .font(BrandFont.body(12, .medium))
                .foregroundStyle(c.on2)
                .padding(.horizontal, 6)
                .frame(height: 20)
                .background(RoundedRectangle(cornerRadius: 5, style: .continuous).fill(c.s3))
                .help(L10n.text("remote.pill.shortcut.stops", fallback: "Control-Option-Escape also stops"))
                .accessibilityLabel(L10n.text("remote.pill.shortcut.stops", fallback: "Control-Option-Escape also stops"))
            Button(L10n.text("action.stop", fallback: "Stop"), action: onStop)
                .buttonStyle(PillButtonStyle(kind: .danger, height: 28))
        }
        .padding(.leading, 12)
        .padding(.trailing, 6)
        .frame(height: 40)
        .background(Capsule().fill(c.panel))
        .overlay(Capsule().strokeBorder(BrandPalette.aurora, lineWidth: 1.5))
        .compositingGroup()
        .shadow(color: .black.opacity(c.isDark ? 0.45 : 0.18), radius: 10, y: 4)
        .accessibilityElement(children: .contain)
        .onAppear {
            guard !reduce, !snapshot else { return }
            withAnimation(.easeOut(duration: 1.6).repeatForever(autoreverses: false)) { pulse = true }
        }
    }
}

/// The laser: a red dot with a soft glow, drawn once; only its window moves.
struct RemoteLaserDot: View {
    static let size: CGFloat = 40

    var body: some View {
        ZStack {
            Circle().fill(RadialGradient(colors: [Color(hex: 0xFF3B30).opacity(0.55), .clear], center: .center, startRadius: 4, endRadius: Self.size / 2))
            Circle().fill(Color(hex: 0xFF453A)).frame(width: 12, height: 12)
            Circle().fill(Color.white.opacity(0.85)).frame(width: 4, height: 4)
        }
        .frame(width: Self.size, height: Self.size)
        .accessibilityHidden(true)
    }
}
