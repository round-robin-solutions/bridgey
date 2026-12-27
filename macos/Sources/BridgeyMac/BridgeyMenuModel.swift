import AppKit

// What a Bridgey menu holds, and the parts of its behaviour that need no window: which item the keyboard goes to next,
// what typed letters pick, and where on the screen the menu goes. BridgeyMenu.swift shows it.

struct PopUpMenuItem {
    let title: String
    /// An SF Symbol before the title.
    var symbol: String? = nil
    var checked = false
    var enabled = true
    /// Deletes something: drawn in the warning colour.
    var destructive = false
    /// Shown at the end of the row, and chosen by those keys while the menu is open.
    var shortcut: PopUpMenuShortcut? = nil
    var isSeparator = false
    /// Words above the items they belong to; never chosen.
    var isHeader = false
    /// A submenu ("Send to" and its devices); the item's own action is not used.
    var submenu: [PopUpMenuItem]? = nil
    /// What the item becomes while Option is held.
    var alternate: PopUpMenuAlternate? = nil
    let action: () -> Void

    static var separator: PopUpMenuItem { PopUpMenuItem(title: "", isSeparator: true, action: {}) }

    static func header(_ title: String) -> PopUpMenuItem { PopUpMenuItem(title: title, isHeader: true, action: {}) }

    /// The pointer and the keyboard stop here.
    var canChoose: Bool { enabled && !isSeparator && !isHeader && submenu?.isEmpty != true }

    /// The same item without what it does, for the views: a closed menu's panel is kept, and must not keep the window's
    /// models alive with it.
    var forDisplay: PopUpMenuItem {
        PopUpMenuItem(title: title, symbol: symbol, checked: checked, enabled: enabled, destructive: destructive, shortcut: shortcut,
                      isSeparator: isSeparator, isHeader: isHeader, submenu: submenu?.map(\.forDisplay),
                      alternate: alternate.map { PopUpMenuAlternate(title: $0.title, shortcut: $0.shortcut, action: {}) }, action: {})
    }
}

struct PopUpMenuAlternate {
    let title: String
    var shortcut: PopUpMenuShortcut? = nil
    let action: () -> Void
}

struct PopUpMenuShortcut: Equatable {
    static let delete = "\u{8}"

    let key: String
    var modifiers: NSEvent.ModifierFlags = .command

    /// As the menu bar writes it: Control, Option, Shift, Command, then the key.
    var text: String {
        var text = ""
        if modifiers.contains(.control) { text += "\u{2303}" }
        if modifiers.contains(.option) { text += "\u{2325}" }
        if modifiers.contains(.shift) { text += "\u{21E7}" }
        if modifiers.contains(.command) { text += "\u{2318}" }
        return text + (key == Self.delete ? "\u{232B}" : key.uppercased())
    }

    func matches(_ event: NSEvent) -> Bool {
        guard event.modifierFlags.intersection([.command, .option, .control, .shift]) == modifiers else { return false }
        if key == Self.delete { return event.keyCode == 51 }
        if event.charactersIgnoringModifiers?.lowercased() == key { return true }
        // A Russian layout types its own letters; with Command it gives the Latin ones, as the menu bar's shortcuts use.
        return event.characters(byApplyingModifiers: .command)?.lowercased() == key
    }
}

enum BridgeyMenuKeyboard {
    /// The next item that can be chosen; at the end it stays where it is. Nothing chosen yet: the first, or the last going up.
    static func next(after current: Int?, by step: Int, in items: [PopUpMenuItem]) -> Int? {
        guard let current else { return edge(last: step < 0, in: items) }
        let found = step > 0
            ? items.indices.first { $0 > current && items[$0].canChoose }
            : items.indices.last { $0 < current && items[$0].canChoose }
        return found ?? current
    }

    static func edge(last: Bool, in items: [PopUpMenuItem]) -> Int? {
        last ? items.indices.last { items[$0].canChoose } : items.indices.first { items[$0].canChoose }
    }

    /// Typed letters go to the first title that starts with them. The same letter again goes on to the next one.
    static func match(_ typed: String, from current: Int?, in items: [PopUpMenuItem]) -> Int? {
        guard !typed.isEmpty else { return nil }
        let found = items.indices.filter { index in
            items[index].canChoose
                && items[index].title.range(of: typed, options: [.anchored, .caseInsensitive, .diacriticInsensitive]) != nil
        }
        if typed.count == 1 {
            return found.first { $0 > (current ?? -1) } ?? found.first
        }
        if let first = found.first { return first }
        guard Set(typed.lowercased()).count == 1 else { return nil }
        return match(String(typed.prefix(1)), from: current, in: items)
    }
}

/// Where a menu goes, in screen coordinates (y up). `screen` is the visible frame of the screen it opens on.
enum BridgeyMenuPlacement {
    struct Place: Equatable {
        var frame: NSRect
        /// The point it grows from, in fractions of the frame (y up).
        var pivot: CGPoint
    }

    static let margin: CGFloat = 8
    static let gap: CGFloat = 6
    /// How far a submenu lies over the menu it belongs to.
    static let overlap: CGFloat = 4

    /// Under a button, lined up with its leading edge; over it when there is more room there. With room on neither side
    /// it covers the button, and it is never taller than the screen (the menu scrolls).
    static func under(_ anchor: NSRect, size: NSSize, in screen: NSRect) -> Place {
        let area = screen.insetBy(dx: margin, dy: margin)
        let width = min(size.width, area.width), height = min(size.height, area.height)
        let x = clamp(anchor.minX, area.minX, area.maxX - width)
        let below = anchor.minY - gap - area.minY, above = area.maxY - anchor.maxY - gap
        let up = height > below && (height <= above || above > below)
        let y = clamp(up ? anchor.maxY + gap : anchor.minY - gap - height, area.minY, area.maxY - height)
        return place(x, y, width, height, pivotX: anchor.midX, pivotY: up ? 0 : 1)
    }

    /// From the pointer, down and to the right; the other way where there is no room.
    static func at(_ point: NSPoint, size: NSSize, in screen: NSRect) -> Place {
        let area = screen.insetBy(dx: margin, dy: margin)
        let width = min(size.width, area.width), height = min(size.height, area.height)
        let x = clamp(point.x + width <= area.maxX ? point.x : point.x - width, area.minX, area.maxX - width)
        let up = point.y - height < area.minY && point.y + height <= area.maxY
        let y = clamp(up ? point.y : point.y - height, area.minY, area.maxY - height)
        return place(x, y, width, height, pivotX: point.x, pivotY: up ? 0 : 1)
    }

    /// Beside the menu it belongs to, its first item level with the row that opened it.
    static func beside(_ parent: NSRect, row: NSRect, padding: CGFloat, size: NSSize, in screen: NSRect) -> Place {
        let area = screen.insetBy(dx: margin, dy: margin)
        let width = min(size.width, area.width), height = min(size.height, area.height)
        let right = parent.maxX - overlap, left = parent.minX + overlap - width
        let goesLeft = right + width > area.maxX && left >= area.minX
        let x = clamp(goesLeft ? left : right, area.minX, area.maxX - width)
        let y = clamp(row.maxY + padding - height, area.minY, area.maxY - height)
        return place(x, y, width, height, pivotX: goesLeft ? parent.minX : parent.maxX, pivotY: 1)
    }

    /// The screen that holds most of `rect`, or the nearest one.
    static func screen(for rect: NSRect, among screens: [NSRect]) -> Int? {
        func shared(_ screen: NSRect) -> CGFloat {
            let width = min(screen.maxX, rect.maxX) - max(screen.minX, rect.minX)
            let height = min(screen.maxY, rect.maxY) - max(screen.minY, rect.minY)
            // A point has no area: one inside counts as a sliver.
            return width < 0 || height < 0 ? 0 : max(width, 0.01) * max(height, 0.01)
        }
        func distance(_ screen: NSRect) -> CGFloat {
            let dx = max(screen.minX - rect.midX, 0, rect.midX - screen.maxX)
            let dy = max(screen.minY - rect.midY, 0, rect.midY - screen.maxY)
            return hypot(dx, dy)
        }
        guard let most = screens.indices.max(by: { shared(screens[$0]) < shared(screens[$1]) }) else { return nil }
        if shared(screens[most]) > 0 { return most }
        return screens.indices.min { distance(screens[$0]) < distance(screens[$1]) }
    }

    /// The pointer crosses other rows on its way to an open submenu: true while it is heading there.
    static func aims(from start: NSPoint, to end: NSPoint, at submenu: NSRect) -> Bool {
        let edge = submenu.midX > start.x ? submenu.minX : submenu.maxX
        guard abs(edge - end.x) < abs(edge - start.x) else { return false }
        let y = start.y + (end.y - start.y) * (edge - start.x) / (end.x - start.x)
        return y >= submenu.minY - 12 && y <= submenu.maxY + 12
    }

    private static func place(_ x: CGFloat, _ y: CGFloat, _ width: CGFloat, _ height: CGFloat, pivotX: CGFloat, pivotY: CGFloat) -> Place {
        Place(frame: NSRect(x: x.rounded(), y: y.rounded(), width: width, height: height),
              pivot: CGPoint(x: width > 0 ? clamp((pivotX - x) / width, 0, 1) : 0, y: pivotY))
    }

    private static func clamp(_ value: CGFloat, _ low: CGFloat, _ high: CGFloat) -> CGFloat { max(low, min(value, high)) }
}
