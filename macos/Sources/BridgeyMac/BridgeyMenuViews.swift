import AppKit
import SwiftUI

// How a Bridgey menu looks, and the SwiftUI side of it: the button that opens one, the right-click menu, and the anchor
// that says where on the screen a menu belongs. The rows are AppKit views, so each is a real menu item for VoiceOver.

struct BridgeyMenuStyle: Equatable {
    var palette: BrandPalette = .dark
    /// The system's Increase contrast.
    var contrast = false
}

/// The size of a menu and of each row in it (y down, from the top of the menu).
struct BridgeyMenuLayout {
    /// What stands before the titles.
    enum Leading { case nothing, check, symbol }

    static let padding: CGFloat = 6
    static let inset: CGFloat = 10
    static let maximumWidth: CGFloat = 380
    static var font: NSFont { BrandFont.nsBody(13, .medium) }
    static var headerFont: NSFont { BrandFont.nsBody(11, .semibold) }

    let leading: Leading
    /// Symbols take the leading column, so a checkmark goes to the end.
    let trailingCheck: Bool
    let frames: [NSRect]
    let size: NSSize

    init(_ items: [PopUpMenuItem]) {
        let symbols = items.contains { $0.symbol != nil }, checks = items.contains(where: \.checked)
        let leading: Leading = symbols ? .symbol : checks ? .check : .nothing
        let trailingCheck = symbols && checks
        let rowHeight: CGFloat = symbols ? 34 : 28
        func width(_ text: String, _ font: NSFont) -> CGFloat { ceil((text as NSString).size(withAttributes: [.font: font]).width) }
        var widest: CGFloat = symbols ? 180 : 140
        for item in items where !item.isSeparator {
            if item.isHeader {
                widest = max(widest, width(item.title, Self.headerFont) + 2 * (Self.inset + Self.padding))
                continue
            }
            var row = max(width(item.title, Self.font), item.alternate.map { width($0.title, Self.font) } ?? 0)
            row += Self.leadingWidth(leading) + 2 * (Self.inset + Self.padding)
            row += Self.trailingWidth(item, check: trailingCheck)
            widest = max(widest, row)
        }
        let total = min(widest, Self.maximumWidth)
        var y = Self.padding
        frames = items.map { item in
            let height: CGFloat = item.isSeparator ? 11 : item.isHeader ? 24 : rowHeight
            defer { y += height }
            return NSRect(x: Self.padding, y: y, width: total - 2 * Self.padding, height: height)
        }
        size = NSSize(width: total, height: y + Self.padding)
        self.leading = leading
        self.trailingCheck = trailingCheck
    }

    static func leadingWidth(_ leading: Leading) -> CGFloat {
        switch leading {
        case .nothing: 0
        case .check: 22
        case .symbol: 28
        }
    }

    static func trailingWidth(_ item: PopUpMenuItem, check: Bool) -> CGFloat {
        var width: CGFloat = check ? 26 : 0
        if item.submenu != nil { width += 22 }
        let shortcuts = [item.shortcut?.text, item.alternate?.shortcut?.text].compactMap { $0 }
        if let widest = shortcuts.map({ ceil(($0 as NSString).size(withAttributes: [.font: font]).width) }).max() { width += widest + 24 }
        return width
    }
}

/// One row: an item, a header or a separator.
final class BridgeyMenuRowView: NSView {
    private let item: PopUpMenuItem
    private let style: BridgeyMenuStyle
    private let metrics: BridgeyMenuLayout
    var onPress: () -> Void = {}
    var isHighlighted = false {
        didSet {
            guard isHighlighted != oldValue else { return }
            needsDisplay = true
            setAccessibilitySelected(isHighlighted)
        }
    }
    /// Option is held.
    var showsAlternate = false {
        didSet {
            guard showsAlternate != oldValue, item.alternate != nil else { return }
            needsDisplay = true
            setAccessibilityLabel(title)
        }
    }

    var title: String { (showsAlternate ? item.alternate?.title : nil) ?? item.title }
    private var shortcut: PopUpMenuShortcut? { showsAlternate && item.alternate != nil ? item.alternate?.shortcut : item.shortcut }

    /// `position` is what VoiceOver adds: "3 of 7".
    init(item: PopUpMenuItem, style: BridgeyMenuStyle, metrics: BridgeyMenuLayout, frame: NSRect, position: String) {
        self.item = item
        self.style = style
        self.metrics = metrics
        super.init(frame: frame)
        autoresizingMask = [.width]
        setAccessibilityElement(!item.isSeparator)
        guard !item.isSeparator else { return }
        if item.isHeader {
            setAccessibilityRole(.staticText)
            setAccessibilityValue(item.title)
            return
        }
        setAccessibilityRole(.menuItem)
        setAccessibilityLabel(item.title)
        setAccessibilityEnabled(item.canChoose)
        var state: [String] = []
        if item.checked { state.append(L10n.text("menu.selected", fallback: "Selected")) }
        if item.submenu != nil { state.append(L10n.text("menu.submenu", fallback: "Submenu")) }
        setAccessibilityValue((state + [position]).joined(separator: ", "))
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    override var isFlipped: Bool { true }
    /// VoiceOver follows the keyboard focus: while the menu has the keyboard, the highlighted row is the focus.
    override var acceptsFirstResponder: Bool { true }
    override var focusRingType: NSFocusRingType {
        get { .none }
        set {}
    }

    override func accessibilityPerformPress() -> Bool {
        guard item.canChoose else { return false }
        onPress()
        return true
    }

    override func draw(_ dirtyRect: NSRect) {
        let c = style.palette
        if item.isSeparator {
            NSColor(style.contrast ? c.on2 : c.ol).setFill()
            NSRect(x: 8, y: bounds.midY.rounded(.down), width: bounds.width - 16, height: 1).fill()
            return
        }
        if item.isHeader {
            draw(item.title, font: BridgeyMenuLayout.headerFont, color: NSColor(style.contrast ? c.on : c.on2), from: BridgeyMenuLayout.inset,
                 to: bounds.width - BridgeyMenuLayout.inset)
            return
        }
        if isHighlighted {
            let shape = NSBezierPath(roundedRect: bounds, xRadius: 9, yRadius: 9)
            NSColor(c.tb).setFill()
            shape.fill()
            if style.contrast {
                let outline = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.75, dy: 0.75), xRadius: 8.25, yRadius: 8.25)
                outline.lineWidth = 1.5
                NSColor(c.pri).setStroke()
                outline.stroke()
            }
        }
        let fade: CGFloat = item.canChoose ? 1 : style.contrast ? 0.6 : 0.4
        let words = NSColor(item.destructive ? c.warn : c.on).withAlphaComponent(fade)
        let marks = NSColor(item.destructive ? c.warn : c.tbi).withAlphaComponent(fade)
        let quiet = NSColor(style.contrast ? c.on : c.on2).withAlphaComponent(fade)
        var start = BridgeyMenuLayout.inset
        switch metrics.leading {
        case .nothing: break
        case .check: if item.checked { draw(symbol: "checkmark", size: 11, color: marks, centre: start + 7) }
        case .symbol: if let symbol = item.symbol { draw(symbol: symbol, size: 14, color: marks, centre: start + 8.5) }
        }
        start += BridgeyMenuLayout.leadingWidth(metrics.leading)
        var end = bounds.width - BridgeyMenuLayout.inset
        if item.submenu != nil {
            draw(symbol: "chevron.right", size: 10, color: quiet, centre: end - 5)
            end -= 22
        }
        if metrics.trailingCheck {
            if item.checked { draw(symbol: "checkmark", size: 11, color: marks, centre: end - 7) }
            end -= 26
        }
        if let text = shortcut?.text {
            let width = ceil((text as NSString).size(withAttributes: [.font: BridgeyMenuLayout.font]).width)
            draw(text, font: BridgeyMenuLayout.font, color: quiet, from: end - width, to: end)
            end -= width + 24
        }
        draw(title, font: BridgeyMenuLayout.font, color: words, from: start, to: end)
    }

    private func draw(_ text: String, font: NSFont, color: NSColor, from start: CGFloat, to end: CGFloat) {
        let paragraph = NSMutableParagraphStyle()
        paragraph.lineBreakMode = .byTruncatingTail
        let line = NSAttributedString(string: text, attributes: [.font: font, .foregroundColor: color, .paragraphStyle: paragraph])
        let height = ceil(line.size().height)
        line.draw(in: NSRect(x: start, y: ((bounds.height - height) / 2).rounded(), width: max(0, end - start) + 1, height: height))
    }

    private func draw(symbol: String, size: CGFloat, color: NSColor, centre: CGFloat) {
        let configuration = NSImage.SymbolConfiguration(pointSize: size, weight: .medium).applying(NSImage.SymbolConfiguration(paletteColors: [color]))
        guard let image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil)?.withSymbolConfiguration(configuration) else { return }
        let drawn = image.size
        image.draw(in: NSRect(x: centre - drawn.width / 2, y: (bounds.height - drawn.height) / 2, width: drawn.width, height: drawn.height),
                   from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
    }
}

/// The rows of one menu, one under the other.
final class BridgeyMenuListView: NSView {
    let items: [PopUpMenuItem]
    let menuLayout: BridgeyMenuLayout
    let rows: [BridgeyMenuRowView]
    var onPointerMoved: () -> Void = {}
    var onPointerLeft: () -> Void = {}
    private var tracking: NSTrackingArea?

    var highlighted: Int? {
        didSet {
            guard highlighted != oldValue else { return }
            if let oldValue { rows[oldValue].isHighlighted = false }
            if let highlighted { rows[highlighted].isHighlighted = true }
        }
    }

    init(items: [PopUpMenuItem], style: BridgeyMenuStyle) {
        let layout = BridgeyMenuLayout(items)
        let total = items.filter { !$0.isSeparator && !$0.isHeader }.count
        var place = 0
        self.items = items
        menuLayout = layout
        rows = zip(items, layout.frames).map { item, frame in
            if !item.isSeparator && !item.isHeader { place += 1 }
            return BridgeyMenuRowView(item: item, style: style, metrics: layout, frame: frame,
                                      position: String(format: L10n.text("menu.position", fallback: "%1$d of %2$d"), place, total))
        }
        super.init(frame: NSRect(origin: .zero, size: layout.size))
        for row in rows { addSubview(row) }
        setAccessibilityElement(true)
        setAccessibilityRole(.menu)
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    override var isFlipped: Bool { true }

    /// The menu never has to be key, or the app active, to follow the pointer.
    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let tracking { removeTrackingArea(tracking) }
        let area = NSTrackingArea(rect: bounds, options: [.mouseMoved, .mouseEnteredAndExited, .activeAlways, .inVisibleRect], owner: self)
        addTrackingArea(area)
        tracking = area
    }

    override func mouseMoved(with event: NSEvent) { onPointerMoved() }
    override func mouseExited(with event: NSEvent) { onPointerLeft() }

    /// The row at a point in this view, when it can be chosen.
    func row(at point: NSPoint) -> Int? {
        menuLayout.frames.indices.first { index in
            let frame = menuLayout.frames[index]
            return items[index].canChoose && point.y >= frame.minY && point.y < frame.maxY
        }
    }

    func reveal(_ index: Int) {
        let padding = BridgeyMenuLayout.padding
        rows[index].scrollToVisible(rows[index].bounds.insetBy(dx: 0, dy: -padding))
    }
}

// MARK: - SwiftUI

/// The place on screen a menu opens from: a view that `menuAnchor` marks.
final class BridgeyMenuAnchor {
    weak var view: NSView?
    /// The press that is still down opened the menu, so the click it ends in must not open it again.
    var openedByPress = false

    @MainActor var frame: NSRect? {
        guard let view, let window = view.window else { return nil }
        return window.convertToScreen(view.convert(view.bounds, to: nil))
    }
}

private struct BridgeyMenuAnchorView: NSViewRepresentable {
    let anchor: BridgeyMenuAnchor

    func makeNSView(context: Context) -> PassThroughView { PassThroughView() }
    func updateNSView(_ view: PassThroughView, context: Context) { anchor.view = view }

    final class PassThroughView: NSView {
        override func hitTest(_ point: NSPoint) -> NSView? { nil }
    }
}

private struct BridgeyMenuAnchorModifier: ViewModifier {
    let anchor: BridgeyMenuAnchor
    @Environment(\.snapshotRendering) private var snapshot

    func body(content: Content) -> some View {
        content.background { if !snapshot { BridgeyMenuAnchorView(anchor: anchor).accessibilityHidden(true) } }
    }
}

extension View {
    /// Marks this view as the place `anchor`'s menu opens from.
    func menuAnchor(_ anchor: BridgeyMenuAnchor) -> some View { modifier(BridgeyMenuAnchorModifier(anchor: anchor)) }

    /// Bridgey's own right-click menu (also Control-click, and VoiceOver's Show Menu). An inner one wins over an outer
    /// one. `more` adds a More action for VoiceOver, where nothing else says there is a menu.
    func popUpContextMenu(more: Bool = false, _ items: @escaping () -> [PopUpMenuItem]) -> some View {
        modifier(PopUpContextMenu(more: more, items: items))
    }
}

/// A button that opens a Bridgey menu under itself, on the press as Mac menus do: hold, drag to an item and let go also
/// works. Space and VoiceOver open it with the first item highlighted.
struct PopUpMenuButton<Label: View>: View {
    let items: () -> [PopUpMenuItem]
    /// Shrinks a little while pressed, as Bridgey's round buttons do.
    var scales = false
    @ViewBuilder let label: Label
    @State private var anchor = BridgeyMenuAnchor()

    var body: some View {
        Button {
            if anchor.openedByPress {
                anchor.openedByPress = false
            } else {
                PopUpMenuPresenter.show(items(), from: anchor, selectsFirst: true)
            }
        } label: {
            label
        }
        .buttonStyle(MenuPressStyle(scales: scales, onPress: { pressed($0) }))
        .menuAnchor(anchor)
    }

    @MainActor private func pressed(_ down: Bool) {
        guard down else {
            // After the click's own action, whichever of the two comes first.
            DispatchQueue.main.async { anchor.openedByPress = false }
            return
        }
        anchor.openedByPress = true
        let keyboard = NSApp.currentEvent?.type == .keyDown
        // Not in the middle of a view update.
        DispatchQueue.main.async { PopUpMenuPresenter.show(items(), from: anchor, selectsFirst: keyboard) }
    }
}

/// A button with a menu of its own: held down, right-clicked, or with VoiceOver's Show Menu. A plain click does `action`.
struct HoldMenuButton<Label: View>: View {
    let action: () -> Void
    let items: () -> [PopUpMenuItem]
    @ViewBuilder let label: Label
    @State private var anchor = BridgeyMenuAnchor()
    @State private var hold: Task<Void, Never>?

    var body: some View {
        Button {
            // The release that ends the hold is not a click.
            if anchor.openedByPress { anchor.openedByPress = false } else { action() }
        } label: {
            label
        }
        .buttonStyle(MenuPressStyle(scales: true, onPress: { pressed($0) }))
        .menuAnchor(anchor)
        .popUpContextMenu(more: true, items)
    }

    @MainActor private func pressed(_ down: Bool) {
        hold?.cancel()
        guard down else {
            // After the click's own action, whichever of the two comes first.
            DispatchQueue.main.async { anchor.openedByPress = false }
            return
        }
        hold = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(450))
            guard !Task.isCancelled, !BridgeyMenu.shared.isOpen else { return }
            anchor.openedByPress = true
            PopUpMenuPresenter.show(items(), from: anchor)
        }
    }
}

private struct MenuPressStyle: ButtonStyle {
    let scales: Bool
    let onPress: (Bool) -> Void
    @Environment(\.brandReduceMotion) private var reduce

    func makeBody(configuration: Configuration) -> some View {
        let pressed = configuration.isPressed
        return configuration.label
            .scaleEffect(pressed && scales && !reduce ? BrandMotion.pressScale : 1)
            .opacity(pressed && (!scales || reduce) ? 0.8 : 1)
            .animation(reduce || !scales ? nil : BrandMotion.small, value: pressed)
            .onChange(of: pressed) { onPress($0) }
    }
}

private struct PopUpContextMenu: ViewModifier {
    let more: Bool
    let items: () -> [PopUpMenuItem]
    @State private var anchor = BridgeyMenuAnchor()
    @Environment(\.snapshotRendering) private var snapshot

    func body(content: Content) -> some View {
        if snapshot {
            content
        } else if more {
            clickable(content)
                .accessibilityAction(named: Text(L10n.text("action.more", fallback: "More"))) { open() }
        } else {
            clickable(content)
        }
    }

    @MainActor private func clickable(_ content: Content) -> some View {
        content
            .overlay { RightClickReader(anchor: anchor, items: items).accessibilityHidden(true) }
            .accessibilityAction(.showMenu) { open() }
    }

    @MainActor private func open() { PopUpMenuPresenter.show(items(), from: anchor, selectsFirst: true) }
}

/// Lies over a view and takes right-clicks and Control-clicks only.
private struct RightClickReader: NSViewRepresentable {
    let anchor: BridgeyMenuAnchor
    let items: () -> [PopUpMenuItem]

    func makeNSView(context: Context) -> RightClickView { RightClickView() }

    func updateNSView(_ view: RightClickView, context: Context) {
        view.items = items
        anchor.view = view
    }
}

final class RightClickView: NSView {
    var items: () -> [PopUpMenuItem] = { [] }

    static func asksForMenu(_ event: NSEvent) -> Bool {
        event.type == .rightMouseDown || (event.type == .leftMouseDown && event.modifierFlags.contains(.control))
    }

    override func hitTest(_ point: NSPoint) -> NSView? {
        guard let event = NSApp.currentEvent, Self.asksForMenu(event) else { return nil }
        return super.hitTest(point)
    }

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func rightMouseDown(with event: NSEvent) { open(event) }
    override func mouseDown(with event: NSEvent) { open(event) }

    private func open(_ event: NSEvent) {
        // An outer view's layer lies over an inner one's (a message over its picture): the smallest one under the pointer
        // is the inner one.
        let here = window?.contentView.map { Self.all(in: $0) } ?? []
        let inner = here.filter { $0.visibleRect.contains($0.convert(event.locationInWindow, from: nil)) }
            .min { $0.bounds.width * $0.bounds.height < $1.bounds.width * $1.bounds.height }
        PopUpMenuPresenter.show((inner ?? self).items(), for: event)
    }

    private static func all(in view: NSView) -> [RightClickView] {
        view.isHidden ? [] : ((view as? RightClickView).map { [$0] } ?? []) + view.subviews.flatMap { all(in: $0) }
    }
}
