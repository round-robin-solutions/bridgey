import AppKit
import QuartzCore

/*
 * Bridgey's own menu: every pop-up and right-click menu inside Bridgey's windows and the menu bar panel. The main menu
 * bar, text editing, the menu bar icon's right-click menu and the system's sharing menus stay AppKit's.
 *
 * The menu is a borderless panel over the window it belongs to, and it leaves the keyboard where it is: the window under
 * it stays key, so the menu bar panel stays open, a popover stays up and the text field keeps its cursor. The keys come
 * through a local event monitor, which sees them before that window does. Only when no window of Bridgey has the
 * keyboard, or VoiceOver is on and follows the focus, does the menu take it, and it gives it back.
 *
 * A click outside must not reach what is under it, in Bridgey or in another app, so clear panels under the menu take it,
 * one for each screen. Everything here is there only while a menu is open: one at a time, no timers, nothing per frame.
 */

/// The front door for Bridgey's menus.
@MainActor
enum PopUpMenuPresenter {
    /// Under the view `anchor` marks. `selectsFirst`: opened with the keyboard or VoiceOver.
    static func show(_ items: [PopUpMenuItem], from anchor: BridgeyMenuAnchor, selectsFirst: Bool = false) {
        guard let frame = anchor.frame else { return show(items, owner: nil) }
        BridgeyMenu.shared.open(items, at: .under(frame), owner: anchor.view?.window, selectsFirst: selectsFirst)
    }

    /// Where a right-click or Control-click was.
    static func show(_ items: [PopUpMenuItem], for event: NSEvent) {
        BridgeyMenu.shared.open(items, at: .pointer(BridgeyMenu.location(of: event)), owner: event.window)
    }

    /// At the pointer. `owner` is the window the menu closes with; nil when that window is going away itself.
    static func show(_ items: [PopUpMenuItem], owner: NSWindow?) {
        BridgeyMenu.shared.open(items, at: .pointer(NSEvent.mouseLocation), owner: owner)
    }

    private final class Target: NSObject {
        let action: () -> Void
        init(_ action: @escaping () -> Void) { self.action = action }
        @objc func run() { action() }
    }

    /// The system's own menu, for the menu bar icon only: titles, checkmarks and separators.
    static func menu(_ items: [PopUpMenuItem]) -> NSMenu {
        let menu = NSMenu()
        menu.autoenablesItems = false
        for item in items {
            if item.isSeparator {
                menu.addItem(.separator())
                continue
            }
            let target = Target(item.action)
            let menuItem = NSMenuItem(title: item.title, action: #selector(Target.run), keyEquivalent: "")
            menuItem.target = target
            menuItem.state = item.checked ? .on : .off
            menuItem.isEnabled = item.canChoose
            menuItem.representedObject = target
            menu.addItem(menuItem)
        }
        return menu
    }
}

final class BridgeyMenuPanel: NSPanel {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }
}

/// One menu or submenu on screen. The panel is kept and used again.
@MainActor
final class BridgeyMenuSurface {
    let panel = BridgeyMenuPanel(contentRect: NSRect(x: 0, y: 0, width: 200, height: 100), styleMask: [.borderless, .nonactivatingPanel],
                                 backing: .buffered, defer: true)
    private let box = NSView()
    let scroll = NSScrollView()
    private(set) var list = BridgeyMenuListView(items: [], style: BridgeyMenuStyle())
    private(set) var items: [PopUpMenuItem] = []

    static let corner: CGFloat = 14
    private static let openingDuration: TimeInterval = 0.14
    private static let closingDuration: TimeInterval = 0.1
    private static let hiddenScale: CGFloat = 0.96

    init() {
        panel.isFloatingPanel = true
        panel.hasShadow = true
        panel.backgroundColor = .clear
        panel.isOpaque = false
        panel.hidesOnDeactivate = false
        panel.isReleasedWhenClosed = false
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient, .ignoresCycle]
        panel.animationBehavior = .none
        box.wantsLayer = true
        panel.contentView = box
        scroll.autoresizingMask = [.width, .height]
        scroll.drawsBackground = false
        scroll.scrollerStyle = .overlay
        scroll.autohidesScrollers = true
        scroll.contentView.postsBoundsChangedNotifications = true
        box.addSubview(scroll)
    }

    func show(_ items: [PopUpMenuItem], style: BridgeyMenuStyle, level: NSWindow.Level, appearance: NSAppearance?, animated: Bool,
              place: (NSSize) -> BridgeyMenuPlacement.Place) {
        let list = BridgeyMenuListView(items: items.map(\.forDisplay), style: style)
        let height = list.menuLayout.size.height
        let placed = place(list.menuLayout.size)
        self.items = items
        self.list = list
        BridgeyWindows.cancelFade(panel)
        panel.appearance = appearance
        panel.level = level
        panel.setFrame(placed.frame, display: false)
        // Opaque, so Reduce transparency has nothing to change.
        if let layer = box.layer {
            layer.cornerRadius = Self.corner
            layer.cornerCurve = .continuous
            layer.masksToBounds = true
            layer.backgroundColor = NSColor(style.palette.isDark ? style.palette.s3 : style.palette.s1).cgColor
            layer.borderWidth = 1
            layer.borderColor = NSColor(style.contrast ? style.palette.on : style.palette.ol).cgColor
        }
        let scrolls = height > placed.frame.height + 0.5
        scroll.frame = box.bounds
        scroll.hasVerticalScroller = scrolls
        scroll.verticalScrollElasticity = scrolls ? .allowed : .none
        list.frame = NSRect(x: 0, y: 0, width: placed.frame.width, height: height)
        scroll.documentView = list
        list.scroll(.zero)
        panel.ignoresMouseEvents = false
        panel.alphaValue = animated ? 0 : 1
        panel.orderFrontRegardless()
        guard animated, let layer = box.layer else {
            MenuBarPanelMover.reset(box.layer)
            panel.alphaValue = 1
            panel.invalidateShadow()
            return
        }
        MenuBarPanelMover.move(layer, to: CATransform3DIdentity, from: Self.hidden(layer, about: placed.pivot), duration: Self.openingDuration,
                               curve: MenuBarPanelMover.entrance)
        BridgeyWindows.fadeIn(panel, duration: Self.openingDuration, timing: MenuBarPanelMover.entrance) { [weak panel] in panel?.invalidateShadow() }
    }

    func hide(animated: Bool) {
        items = []
        panel.ignoresMouseEvents = true
        panel.parent?.removeChildWindow(panel)
        if animated {
            BridgeyWindows.fadeOut(panel, duration: Self.closingDuration, timing: MenuBarPanelMover.exit)
        } else {
            BridgeyWindows.orderOut(panel)
        }
    }

    /// A little smaller, about the corner the menu grows from.
    private static func hidden(_ layer: CALayer, about pivot: CGPoint) -> CATransform3D {
        let bounds = layer.bounds
        let y = layer.superlayer?.contentsAreFlipped() == true ? 1 - pivot.y : pivot.y
        let dx = (pivot.x - layer.anchorPoint.x) * bounds.width, dy = (y - layer.anchorPoint.y) * bounds.height
        let scaled = CATransform3DConcat(CATransform3DMakeTranslation(-dx, -dy, 0), CATransform3DMakeScale(hiddenScale, hiddenScale, 1))
        return CATransform3DConcat(scaled, CATransform3DMakeTranslation(dx, dy, 0))
    }

    /// The row at a point on screen, when it can be chosen.
    func row(at point: NSPoint) -> Int? {
        guard panel.frame.contains(point) else { return nil }
        return list.row(at: list.convert(panel.convertPoint(fromScreen: point), from: nil))
    }

    func frame(ofRow index: Int) -> NSRect {
        let row = list.rows[index]
        return panel.convertToScreen(row.convert(row.bounds, to: nil))
    }

    /// A drag held at the top or bottom edge of a menu that scrolls.
    func scrollAtEdge(_ point: NSPoint) {
        guard scroll.hasVerticalScroller, panel.frame.contains(point) else { return }
        let step: CGFloat = point.y > panel.frame.maxY - 18 ? -14 : point.y < panel.frame.minY + 18 ? 14 : 0
        guard step != 0 else { return }
        let clip = scroll.contentView
        let y = max(0, min(clip.bounds.origin.y + step, list.frame.height - clip.bounds.height))
        clip.scroll(to: NSPoint(x: 0, y: y))
        scroll.reflectScrolledClipView(clip)
    }
}

@MainActor
final class BridgeyMenu: NSObject {
    static let shared = BridgeyMenu()

    enum Spot {
        /// A button's frame on screen.
        case under(NSRect)
        case pointer(NSPoint)
    }

    /// The press that opened the menu, until it is let go: dragged onto an item, letting go chooses it.
    private struct Press {
        let start: NSPoint
        var moved = false
    }

    private(set) var isOpen = false
    /// The open menu, then its submenus.
    var levels: ArraySlice<BridgeyMenuSurface> { surfaces.prefix(depth) }
    private var surfaces: [BridgeyMenuSurface] = []
    private var depth = 0
    private var catchers: [NSPanel] = []
    private var style = BridgeyMenuStyle()
    private var appearance: NSAppearance?
    private var level = NSWindow.Level.popUpMenu
    private var spot = Spot.pointer(.zero)

    private weak var owner: NSWindow?
    /// The owner's top left corner: a panel that grows downwards has not moved.
    private var ownerCorner = NSPoint.zero
    /// The window whose loss of the keyboard closes the menu.
    private weak var keyHolder: NSWindow?
    /// The window that gets the keyboard back when the menu took it.
    private weak var keyBefore: NSWindow?
    private var tookKeyboard = false

    private var localMonitor: Any?
    private var globalMonitor: Any?
    private var waiting: Task<Void, Never>?
    private var press: Press?
    private var pointer: NSPoint?
    private var typed = ""
    private var typedAt: TimeInterval = 0
    private(set) var optionHeld = false
    /// The wheel moves the rows under a pointer that stands still; the keyboard does too, but must not move the highlight.
    private var wheeling = false

    private static let submenuDelay: TimeInterval = 0.12
    private static let aimDelay: TimeInterval = 0.25
    private static let typingPause: TimeInterval = 1

    /// Reduce Motion, the system's or Bridgey's own. Tests pin these.
    var reduceMotion: () -> Bool = {
        UserDefaults.standard.bool(forKey: "settings.reduceMotion") || NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
    }
    var voiceOver: () -> Bool = { NSWorkspace.shared.isVoiceOverEnabled }
    /// No window of Bridgey gets the keys, so the menu must take the keyboard to hear them.
    var needsKeyboard: () -> Bool = { NSApplication.shared.keyWindow == nil }
    var keyWindow: () -> NSWindow? = { NSApplication.shared.keyWindow }

    // MARK: Opening and closing

    func open(_ items: [PopUpMenuItem], at spot: Spot, owner: NSWindow?, selectsFirst: Bool = false) {
        close(animated: false)
        guard items.contains(where: { !$0.isSeparator }) else { return }
        isOpen = true
        self.spot = spot
        self.owner = owner
        if let owner { ownerCorner = Self.corner(owner) }
        appearance = owner?.effectiveAppearance ?? NSApplication.shared.effectiveAppearance
        style = BridgeyMenuStyle(palette: appearance?.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? .dark : .light,
                                 contrast: NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast)
        // Over its window, the menu bar panel included; the clear panels go between them.
        let under = max(NSWindow.Level.popUpMenu.rawValue, owner?.level.rawValue ?? 0) + 1
        level = NSWindow.Level(rawValue: under + 1)
        optionHeld = NSEvent.modifierFlags.contains(.option)
        press = NSEvent.pressedMouseButtons == 0 ? nil : Press(start: NSEvent.mouseLocation)
        pointer = NSEvent.mouseLocation
        placeCatchers(NSWindow.Level(rawValue: under))
        push(items) { size in
            switch spot {
            case let .under(frame): BridgeyMenuPlacement.under(frame, size: size, in: Self.visibleFrame(around: frame))
            case let .pointer(point):
                BridgeyMenuPlacement.at(point, size: size, in: Self.visibleFrame(around: NSRect(origin: point, size: .zero)))
            }
        }
        takeKeyboardIfNeeded()
        observe()
        NSCursor.arrow.set()
        guard selectsFirst || voiceOver() else { return }
        // VoiceOver reads a heading at the top (how a device is connected) before the first item.
        if voiceOver(), items.first?.isHeader == true {
            speak(0, at: 0)
        } else {
            highlight(BridgeyMenuKeyboard.edge(last: false, in: items), at: 0, keyboard: true)
        }
    }

    func close(animated: Bool = true) {
        guard isOpen else { return }
        isOpen = false
        waiting?.cancel()
        waiting = nil
        stopObserving()
        let root = surfaces[0]
        NSAccessibility.post(element: root.list, notification: NSAccessibility.Notification(rawValue: "AXMenuClosed"))
        let givesBack = tookKeyboard && root.panel.isKeyWindow
        for surface in levels { surface.hide(animated: animated && !tookKeyboard && !reduceMotion()) }
        for catcher in catchers where catcher.isVisible { BridgeyWindows.orderOut(catcher) }
        if givesBack, let keyBefore, keyBefore.isVisible { keyBefore.makeKey() }
        depth = 0
        owner = nil
        keyHolder = nil
        keyBefore = nil
        tookKeyboard = false
        press = nil
        pointer = nil
        typed = ""
        wheeling = false
    }

    /// `window` lost the keyboard to its own menu, so it must not close.
    func holdsKeyboard(from window: NSWindow) -> Bool { isOpen && tookKeyboard && keyBefore === window }

    /// A window is going off screen by any of Bridgey's routes.
    func windowHidden(_ window: NSWindow) {
        if isOpen, owner === window { close() }
    }

    private func push(_ items: [PopUpMenuItem], place: (NSSize) -> BridgeyMenuPlacement.Place) {
        if surfaces.count == depth { surfaces.append(BridgeyMenuSurface()) }
        let surface = surfaces[depth]
        surface.show(items, style: style, level: level, appearance: appearance, animated: !reduceMotion(), place: place)
        // A popover closes on a click outside it, and only its child windows count as inside.
        if let owner, owner.className.contains("Popover") {
            owner.addChildWindow(surface.panel, ordered: .above)
            surface.panel.level = level
        }
        let index = depth
        surface.list.onPointerMoved = { [weak self] in self?.pointerMoved(to: NSEvent.mouseLocation) }
        surface.list.onPointerLeft = { [weak self] in self?.pointerMoved(to: NSEvent.mouseLocation) }
        for (row, view) in surface.list.rows.enumerated() {
            view.showsAlternate = optionHeld
            view.onPress = { [weak self] in self?.choose(row, at: index, keyboard: true) }
        }
        if let heading = items.first, heading.isHeader { surface.list.setAccessibilityLabel(heading.title) }
        NotificationCenter.default.addObserver(self, selector: #selector(scrolled), name: NSView.boundsDidChangeNotification,
                                               object: surface.scroll.contentView)
        depth += 1
        NSAccessibility.post(element: surface.list, notification: NSAccessibility.Notification(rawValue: "AXMenuOpened"))
    }

    /// Closes the submenus of `index` and deeper ones.
    private func closeSubmenus(of index: Int) {
        while depth > index + 1 {
            depth -= 1
            let surface = surfaces[depth]
            NotificationCenter.default.removeObserver(self, name: NSView.boundsDidChangeNotification, object: surface.scroll.contentView)
            surface.hide(animated: false)
        }
    }

    private func openSubmenu(_ row: Int, at index: Int, selectsFirst: Bool) {
        let parent = surfaces[index]
        guard parent.items.indices.contains(row), parent.items[row].canChoose, let submenu = parent.items[row].submenu else { return }
        if depth == index + 1 {
            let frame = parent.frame(ofRow: row)
            push(submenu) { size in
                BridgeyMenuPlacement.beside(parent.panel.frame, row: frame, padding: BridgeyMenuLayout.padding, size: size,
                                            in: Self.visibleFrame(around: parent.panel.frame))
            }
        }
        if selectsFirst { highlight(BridgeyMenuKeyboard.edge(last: false, in: submenu), at: index + 1, keyboard: true) }
    }

    private func choose(_ row: Int, at index: Int, keyboard: Bool = false) {
        guard isOpen, index < depth, surfaces[index].items.indices.contains(row) else { return }
        let item = surfaces[index].items[row]
        guard item.canChoose else { return }
        if item.submenu != nil {
            highlight(row, at: index)
            openSubmenu(row, at: index, selectsFirst: keyboard)
            return
        }
        perform(optionHeld ? item.alternate?.action ?? item.action : item.action)
    }

    /// The menu goes first, and the action runs after this event: it may open a save panel or another window.
    private func perform(_ action: @escaping () -> Void) {
        close()
        DispatchQueue.main.async { action() }
    }

    private func highlight(_ row: Int?, at index: Int, keyboard: Bool = false) {
        guard index < depth else { return }
        let list = surfaces[index].list
        if list.highlighted != row { closeSubmenus(of: index) }
        list.highlighted = row
        guard keyboard, let row else { return }
        list.reveal(row)
        speak(row, at: index)
    }

    /// What VoiceOver follows: the focus while the menu has the keyboard, and a real menu's own notification.
    private func speak(_ row: Int, at index: Int) {
        let view = surfaces[index].list.rows[row]
        if tookKeyboard, index == 0 { surfaces[0].panel.makeFirstResponder(view) }
        NSAccessibility.post(element: view, notification: .focusedUIElementChanged)
        NSAccessibility.post(element: view, notification: NSAccessibility.Notification(rawValue: "AXMenuItemSelected"))
    }

    // MARK: Screens

    private static func visibleFrame(around rect: NSRect) -> NSRect {
        let screens = NSScreen.screens
        guard let index = BridgeyMenuPlacement.screen(for: rect, among: screens.map(\.frame)) else { return rect }
        return screens[index].visibleFrame
    }

    /// One clear panel for each screen: a click on it closes the menu and goes nowhere else.
    private func placeCatchers(_ level: NSWindow.Level) {
        let screens = NSScreen.screens
        while catchers.count < screens.count {
            let panel = NSPanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
            panel.backgroundColor = .clear
            panel.isOpaque = false
            panel.hasShadow = false
            panel.hidesOnDeactivate = false
            panel.isReleasedWhenClosed = false
            panel.animationBehavior = .none
            panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient, .ignoresCycle]
            // Said outright, a clear window takes clicks; left alone they fall through it.
            panel.ignoresMouseEvents = false
            panel.setAccessibilityElement(false)
            panel.setAccessibilityHidden(true)
            catchers.append(panel)
        }
        for (screen, catcher) in zip(screens, catchers) {
            catcher.level = level
            catcher.setFrame(screen.frame, display: false)
            catcher.orderFrontRegardless()
        }
    }

    private static func corner(_ window: NSWindow) -> NSPoint { NSPoint(x: window.frame.minX, y: window.frame.maxY) }

    static func location(of event: NSEvent) -> NSPoint {
        event.window?.convertPoint(toScreen: event.locationInWindow) ?? event.locationInWindow
    }

    // MARK: What closes it

    /// The menu bar panel closes when it loses the keyboard, so it must know when its own menu took it. The panel has the
    /// keyboard while Bridgey is not the active app, and AppKit does not promise to name such a window as the key window;
    /// it does tell the panel's delegate that the keyboard went. So with no key window, the menu's own panel counts.
    private func takeKeyboardIfNeeded() {
        let current = keyWindow()
        guard needsKeyboard() || voiceOver() else {
            keyHolder = current
            return
        }
        keyBefore = current ?? (owner as? StatusPanel)
        tookKeyboard = true
        surfaces[0].panel.makeKey()
        keyHolder = surfaces[0].panel
    }

    private func observe() {
        let events: NSEvent.EventTypeMask = [.leftMouseDown, .rightMouseDown, .otherMouseDown, .leftMouseDragged, .rightMouseDragged,
                                             .leftMouseUp, .rightMouseUp, .scrollWheel, .keyDown, .flagsChanged]
        localMonitor = NSEvent.addLocalMonitorForEvents(matching: events) { [weak self] event in
            let handled = MainActor.assumeIsolated { self?.handle(event) ?? false }
            return handled ? nil : event
        }
        // Something drawn over the clear panels, by another app.
        globalMonitor = NSEvent.addGlobalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown]) { [weak self] _ in
            MainActor.assumeIsolated { self?.close() }
        }
        let center = NotificationCenter.default
        if let keyHolder {
            center.addObserver(self, selector: #selector(mustClose), name: NSWindow.didResignKeyNotification, object: keyHolder)
        }
        if let owner {
            for name in [NSWindow.willCloseNotification, NSWindow.willMiniaturizeNotification, NSWindow.willBeginSheetNotification] {
                center.addObserver(self, selector: #selector(mustClose), name: name, object: owner)
            }
            for name in [NSWindow.didMoveNotification, NSWindow.didResizeNotification] {
                center.addObserver(self, selector: #selector(ownerMoved), name: name, object: owner)
            }
            if owner.className.contains("Popover") {
                center.addObserver(self, selector: #selector(mustClose), name: NSPopover.willCloseNotification, object: nil)
            }
        }
        for name in [NSApplication.didResignActiveNotification, NSApplication.didHideNotification, NSApplication.didChangeScreenParametersNotification] {
            center.addObserver(self, selector: #selector(mustClose), name: name, object: nil)
        }
        let workspace = NSWorkspace.shared.notificationCenter
        for name in [NSWorkspace.activeSpaceDidChangeNotification, NSWorkspace.screensDidSleepNotification] {
            workspace.addObserver(self, selector: #selector(mustClose), name: name, object: nil)
        }
        workspace.addObserver(self, selector: #selector(applicationActivated(_:)), name: NSWorkspace.didActivateApplicationNotification, object: nil)
    }

    private func stopObserving() {
        if let localMonitor { NSEvent.removeMonitor(localMonitor) }
        if let globalMonitor { NSEvent.removeMonitor(globalMonitor) }
        localMonitor = nil
        globalMonitor = nil
        NotificationCenter.default.removeObserver(self)
        NSWorkspace.shared.notificationCenter.removeObserver(self)
    }

    @objc private func mustClose() { close() }

    @objc private func ownerMoved() {
        guard let owner else { return }
        // A panel that changes its height as the menu opens may come back rounded to a pixel: that is no move.
        let corner = Self.corner(owner)
        if abs(corner.x - ownerCorner.x) > 1 || abs(corner.y - ownerCorner.y) > 1 { close() }
    }

    @objc private func applicationActivated(_ note: Notification) {
        let app = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
        if app?.processIdentifier != ProcessInfo.processInfo.processIdentifier { close() }
    }

    // MARK: Events

    /// True when the event was the menu's own and goes no further.
    func handle(_ event: NSEvent) -> Bool {
        guard isOpen else { return false }
        switch event.type {
        case .keyDown:
            wheeling = false
            keyDown(event)
            return true
        case .flagsChanged:
            setOption(event.modifierFlags.contains(.option))
            return false
        case .scrollWheel:
            wheeling = true
            return !levels.contains { $0.panel === event.window }
        case .leftMouseDown, .rightMouseDown, .otherMouseDown:
            press = nil
            let point = Self.location(of: event)
            guard levelIndex(at: point) != nil else {
                close()
                return true
            }
            setOption(event.modifierFlags.contains(.option))
            pointerMoved(to: point, opensNow: true)
            return true
        case .leftMouseDragged, .rightMouseDragged:
            let point = Self.location(of: event)
            if let start = press?.start, press?.moved == false {
                guard hypot(point.x - start.x, point.y - start.y) > 4 else { return false }
                press?.moved = true
            }
            if let index = levelIndex(at: point) { surfaces[index].scrollAtEdge(point) }
            pointerMoved(to: point)
            // The window the press began in still gets its drags and its release, or its button would stay pressed.
            return press == nil
        case .leftMouseUp, .rightMouseUp:
            let opening = press
            press = nil
            if let opening, !opening.moved { return false }
            let point = Self.location(of: event)
            setOption(event.modifierFlags.contains(.option))
            if let index = levelIndex(at: point) {
                if let row = surfaces[index].row(at: point) { choose(row, at: index) }
            } else if opening != nil, !isOnButton(point) {
                close()
            }
            return opening == nil
        default:
            return false
        }
    }

    private func isOnButton(_ point: NSPoint) -> Bool {
        if case let .under(frame) = spot { return frame.contains(point) }
        return false
    }

    func setOption(_ held: Bool) {
        guard held != optionHeld else { return }
        optionHeld = held
        for surface in levels { surface.list.rows.forEach { $0.showsAlternate = held } }
    }

    @objc private func scrolled() {
        guard wheeling else { return }
        track(NSEvent.mouseLocation, from: nil, opensNow: false)
    }

    // MARK: Pointer

    /// The deepest menu under a point on screen.
    private func levelIndex(at point: NSPoint) -> Int? { levels.indices.last { surfaces[$0].panel.frame.contains(point) } }

    func pointerMoved(to point: NSPoint, opensNow: Bool = false) {
        guard isOpen, opensNow || point != pointer else { return }
        let before = pointer
        pointer = point
        track(point, from: before, opensNow: opensNow)
    }

    private func track(_ point: NSPoint, from before: NSPoint?, opensNow: Bool) {
        guard let index = levelIndex(at: point) else {
            // Out of every menu: the row that opened a submenu stays lit, the last menu's own does not.
            waiting?.cancel()
            surfaces[depth - 1].list.highlighted = nil
            return
        }
        let surface = surfaces[index], row = surface.row(at: point)
        if index + 1 < depth {
            if row == surface.list.highlighted {
                waiting?.cancel()
                return
            }
            if !opensNow, let before, BridgeyMenuPlacement.aims(from: before, to: point, at: surfaces[index + 1].panel.frame) {
                // On its way across other rows to the submenu: only a pointer that stops short changes the row.
                later(Self.aimDelay) { [weak self] in self?.track(NSEvent.mouseLocation, from: nil, opensNow: false) }
                return
            }
        }
        waiting?.cancel()
        highlight(row, at: index)
        guard let row, surface.items[row].submenu != nil else { return }
        if opensNow {
            openSubmenu(row, at: index, selectsFirst: false)
        } else {
            later(Self.submenuDelay) { [weak self] in
                guard let self, index < self.depth, self.surfaces[index].list.highlighted == row else { return }
                self.openSubmenu(row, at: index, selectsFirst: false)
            }
        }
    }

    private func later(_ seconds: TimeInterval, _ work: @escaping @MainActor () -> Void) {
        waiting?.cancel()
        waiting = Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
            guard !Task.isCancelled, self?.isOpen == true else { return }
            work()
        }
    }

    // MARK: Keyboard

    /// The menu the keys act in: the deepest one with a row highlighted.
    private var active: Int { levels.indices.last { surfaces[$0].list.highlighted != nil } ?? 0 }

    private func keyDown(_ event: NSEvent) {
        waiting?.cancel()
        let index = active
        let surface = surfaces[index], current = surface.list.highlighted
        let flags = event.modifierFlags.intersection([.command, .option, .control, .shift])
        func go(_ row: Int?) { if let row { highlight(row, at: index, keyboard: true) } }
        switch event.keyCode {
        case 53:
            close()
        case 125, 126:
            let up = event.keyCode == 126
            go(flags.isDisjoint(with: [.command, .option])
                ? BridgeyMenuKeyboard.next(after: current, by: up ? -1 : 1, in: surface.items)
                : BridgeyMenuKeyboard.edge(last: !up, in: surface.items))
        case 115, 116:
            go(BridgeyMenuKeyboard.edge(last: false, in: surface.items))
        case 119, 121:
            go(BridgeyMenuKeyboard.edge(last: true, in: surface.items))
        case 123:
            if depth > index + 1 { return closeSubmenus(of: index) }
            guard index > 0 else { return }
            closeSubmenus(of: index - 1)
            if let row = surfaces[index - 1].list.highlighted { speak(row, at: index - 1) }
        case 124:
            if let current { openSubmenu(current, at: index, selectsFirst: true) }
        case 36, 49, 76:
            // Not the repeats of the Space that opened it.
            if let current, !event.isARepeat { choose(current, at: index, keyboard: true) }
        case 48:
            break
        default:
            if !flags.isDisjoint(with: [.command, .control]) {
                if flags == .command, event.charactersIgnoringModifiers == "." { close() } else { chooseShortcut(event) }
            } else {
                typeToSelect(event, at: index)
            }
        }
    }

    private func chooseShortcut(_ event: NSEvent) {
        for item in levels.flatMap(\.items) where item.canChoose && item.submenu == nil {
            if item.shortcut?.matches(event) == true { return perform(item.action) }
            if let alternate = item.alternate, alternate.shortcut?.matches(event) == true { return perform(alternate.action) }
        }
    }

    private func typeToSelect(_ event: NSEvent, at index: Int) {
        guard let text = event.characters, !text.isEmpty, text.unicodeScalars.allSatisfy({
            !CharacterSet.controlCharacters.contains($0) && !(0xF700...0xF8FF).contains($0.value)
        }) else { return }
        typed = event.timestamp - typedAt > Self.typingPause ? text : typed + text
        typedAt = event.timestamp
        let list = surfaces[index].list
        if let row = BridgeyMenuKeyboard.match(typed, from: list.highlighted, in: surfaces[index].items) {
            highlight(row, at: index, keyboard: true)
        }
    }
}
