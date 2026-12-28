import Carbon
import SwiftUI

enum ShortcutAction: String, CaseIterable, Identifiable {
    case clipboard, call, link, ping
    var id: String { rawValue }
    /// The letter used with Control and Option until one is chosen; nil is off.
    var defaultLetter: String? { switch self { case .clipboard: "C"; case .call: "P"; default: nil } }
}

/// A key and the modifiers held with it (Carbon's codes, which RegisterEventHotKey takes).
struct ShortcutCombo: Equatable {
    let keyCode: UInt32
    let modifiers: UInt32

    static let letters: [(String, UInt32)] = [
        ("A", 0), ("B", 11), ("C", 8), ("D", 2), ("E", 14), ("F", 3), ("G", 5), ("H", 4),
        ("I", 34), ("J", 38), ("K", 40), ("L", 37), ("M", 46), ("N", 45), ("O", 31),
        ("P", 35), ("Q", 12), ("R", 15), ("S", 1), ("T", 17), ("U", 32), ("V", 9),
        ("W", 13), ("X", 7), ("Y", 16), ("Z", 6),
    ]
    private static let others: [(String, UInt32)] = [
        ("0", 29), ("1", 18), ("2", 19), ("3", 20), ("4", 21), ("5", 23), ("6", 22), ("7", 26), ("8", 28), ("9", 25),
        ("F1", 122), ("F2", 120), ("F3", 99), ("F4", 118), ("F5", 96), ("F6", 97), ("F7", 98), ("F8", 100), ("F9", 101),
        ("F10", 109), ("F11", 103), ("F12", 111),
    ]
    /// Letters in some layouts: M in French, W, V and Z in Dvorak.
    private static let signs: [(String, UInt32)] = [(";", 41), (",", 43), (".", 47), ("/", 44)]
    private static let names = Dictionary(uniqueKeysWithValues: (letters + signs + others).map { ($0.1, $0.0) })
    private static let placed = Set((letters + signs).map(\.1))
    private static let marks: [(String, UInt32)] = [
        ("\u{2303}", UInt32(controlKey)), ("\u{2325}", UInt32(optionKey)), ("\u{21E7}", UInt32(shiftKey)), ("\u{2318}", UInt32(cmdKey)),
    ]

    /// "⌃⌥C", with the letter this key has in the layout in use.
    var label: String { label(layout: KeyboardLayout.current()) }

    func label(layout: Data?) -> String {
        let typed = Self.placed.contains(keyCode)
            ? layout.flatMap { KeyboardLayout.characters(UInt16(keyCode), modifiers: UInt32(cmdKey), in: $0) }?.uppercased() : nil
        return Self.marks.filter { modifiers & $0.1 != 0 }.map(\.0).joined() + (typed ?? Self.names[keyCode] ?? "")
    }

    var stored: String { "\(keyCode):\(modifiers)" }

    init(keyCode: UInt32, modifiers: UInt32) {
        self.keyCode = keyCode
        self.modifiers = modifiers
    }

    init?(stored: String) {
        let parts = stored.split(separator: ":").compactMap { UInt32($0) }
        guard parts.count == 2, Self.names[parts[0]] != nil else { return nil }
        self.init(keyCode: parts[0], modifiers: parts[1])
    }

    /// What a key press means while a shortcut is being recorded.
    enum Press: Equatable {
        case combo(ShortcutCombo)
        /// Delete on its own: no shortcut.
        case clear
        /// Escape on its own: keep what was there.
        case cancel
        /// One modifier or none would take a key other apps need (Command-C), everywhere.
        case needsModifiers
        case unsupportedKey
    }

    static func press(keyCode: UInt16, flags: NSEvent.ModifierFlags) -> Press {
        var modifiers: UInt32 = 0
        var held = 0
        let masks: [(NSEvent.ModifierFlags, Int)] = [(.control, controlKey), (.option, optionKey), (.shift, shiftKey), (.command, cmdKey)]
        for (flag, mask) in masks where flags.contains(flag) {
            modifiers |= UInt32(mask)
            held += 1
        }
        if held == 0 {
            if keyCode == UInt16(kVK_Escape) { return .cancel }
            if keyCode == UInt16(kVK_Delete) || keyCode == UInt16(kVK_ForwardDelete) { return .clear }
        }
        guard names[UInt32(keyCode)] != nil else { return .unsupportedKey }
        return held < 2 ? .needsModifiers : .combo(ShortcutCombo(keyCode: UInt32(keyCode), modifiers: modifiers))
    }
}

@MainActor
final class ShortcutSettings: ObservableObject {
    @Published private(set) var combos: [ShortcutAction: ShortcutCombo] = [:]
    @Published private(set) var error: String?
    private var registered: [GlobalHotKey] = []
    private let defaults: UserDefaults
    var perform: (ShortcutAction) -> Void = { _ in }

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        for action in ShortcutAction.allCases { combos[action] = Self.stored(action, in: defaults) }
    }

    private static let off = "off"
    private static func key(_ action: ShortcutAction) -> String { "shortcuts.\(action.rawValue).combo" }

    /// The recorded shortcut, else the letter chosen from the list this replaced (Control and Option, and Shift when
    /// that was on for all of them).
    static func stored(_ action: ShortcutAction, in defaults: UserDefaults) -> ShortcutCombo? {
        if let value = defaults.string(forKey: key(action)) {
            if value == off { return nil }
            if let combo = ShortcutCombo(stored: value) { return combo }
        }
        let letter = defaults.string(forKey: "shortcuts.\(action.rawValue)") ?? action.defaultLetter
        guard let code = ShortcutCombo.letters.first(where: { $0.0 == letter })?.1 else { return nil }
        let shift = defaults.bool(forKey: "shortcuts.shift") ? shiftKey : 0
        return ShortcutCombo(keyCode: code, modifiers: UInt32(controlKey | optionKey | shift))
    }

    /// nil turns the action's shortcut off.
    func set(_ combo: ShortcutCombo?, for action: ShortcutAction) {
        if let combo, combos.contains(where: { $0.key != action && $0.value == combo }) {
            error = L10n.text("shortcut.error.taken", fallback: "Another Bridgey shortcut already uses those keys.")
            return
        }
        combos[action] = combo
        defaults.set(combo?.stored ?? Self.off, forKey: Self.key(action))
        register()
    }

    /// While keys are being recorded no shortcut runs, so pressing the current one records it instead of using it.
    func setRecording(_ recording: Bool) {
        if recording {
            registered.removeAll()
            error = nil
        } else {
            activate()
        }
    }

    func register() {
        error = nil
        activate()
    }

    private func activate() {
        registered.removeAll()
        for (index, action) in ShortcutAction.allCases.enumerated() {
            guard let combo = combos[action] else { continue }
            let hotkey = GlobalHotKey(keyCode: combo.keyCode, modifiers: combo.modifiers,
                                      identifier: UInt32(index + 1)) { [weak self] in self?.perform(action) }
            if !hotkey.isRegistered { error = L10n.text("shortcut.error.inUse", fallback: "Another app uses those keys. Choose different ones.") }
            registered.append(hotkey)
        }
    }
}

/// Reads the next key press in Bridgey's window for a shortcut being recorded.
@MainActor
final class ShortcutRecorder: ObservableObject {
    @Published private(set) var recording = false
    /// What was wrong with the last press.
    @Published private(set) var problem: ShortcutCombo.Press?
    private var monitor: Any?
    private var resignObserver: NSObjectProtocol?
    private var finish: ((ShortcutCombo.Press) -> Void)?
    private static weak var current: ShortcutRecorder?

    /// `finish` gets a combination, clear or cancel, once.
    func start(finish: @escaping (ShortcutCombo.Press) -> Void) {
        Self.current?.stop()
        Self.current = self
        self.finish = finish
        problem = nil
        recording = true
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            let handled = MainActor.assumeIsolated { self?.handle(event) ?? false }
            return handled ? nil : event
        }
        resignObserver = NotificationCenter.default.addObserver(forName: NSWindow.didResignKeyNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.stop() }
        }
    }

    func stop() { end(.cancel) }

    private func handle(_ event: NSEvent) -> Bool {
        guard recording else { return false }
        if event.isARepeat { return true }
        let press = ShortcutCombo.press(keyCode: event.keyCode, flags: event.modifierFlags)
        switch press {
        case .combo, .clear, .cancel:
            end(press)
        case .needsModifiers, .unsupportedKey:
            problem = press
            NSSound.beep()
        }
        return true
    }

    private func end(_ press: ShortcutCombo.Press) {
        guard recording else { return }
        recording = false
        problem = nil
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
        if let resignObserver { NotificationCenter.default.removeObserver(resignObserver) }
        resignObserver = nil
        let done = finish
        finish = nil
        done?(press)
    }
}

/// The shortcut as a button: click it, then press the keys. The cross turns the shortcut off.
struct ShortcutRecorderButton: View {
    /// "⌃⌥C", or nil when off.
    let value: String?
    let name: String
    let onChange: (ShortcutCombo?) -> Void
    let onRecording: (Bool) -> Void
    @StateObject private var recorder = ShortcutRecorder()
    @Environment(\.brand) private var c

    var body: some View {
        HStack(spacing: 6) {
            Button(action: toggle) {
                Text(text)
                    .font(BrandFont.body(13, .medium))
                    .foregroundStyle(recorder.recording ? c.tbi : c.on)
                    .fixedSize(horizontal: true, vertical: false)
                    .padding(.horizontal, 12)
                    .frame(height: 28)
                    .background(Capsule().fill(recorder.recording ? c.tb : c.s3))
                    .contentShape(Capsule())
            }
            .buttonStyle(PressScaleStyle())
            .accessibilityLabel(name)
            .accessibilityValue(text)
            .help(L10n.text("shortcut.record", fallback: "Click, then press the keys"))
            if value != nil, !recorder.recording {
                Button { onChange(nil) } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 10, weight: .bold))
                        .foregroundStyle(c.on2)
                        .frame(width: 24, height: 28)
                        .contentShape(Rectangle())
                }
                .buttonStyle(PressScaleStyle())
                .accessibilityLabel(L10n.text("shortcut.remove", fallback: "Turn this shortcut off"))
                .help(L10n.text("shortcut.remove", fallback: "Turn this shortcut off"))
            }
        }
        .onDisappear { recorder.stop() }
    }

    private var text: String {
        guard recorder.recording else { return value ?? L10n.text("shortcut.off", fallback: "Off") }
        switch recorder.problem {
        case .needsModifiers: return L10n.text("shortcut.needsModifiers", fallback: "Hold two of \u{2303} \u{2325} \u{21E7} \u{2318}")
        case .unsupportedKey: return L10n.text("shortcut.unsupported", fallback: "Use a letter, number or F key")
        default: return L10n.text("shortcut.press", fallback: "Press the keys\u{2026}")
        }
    }

    private func toggle() {
        if recorder.recording {
            recorder.stop()
            return
        }
        recorder.start { press in
            switch press {
            case let .combo(combo): onChange(combo)
            case .clear: onChange(nil)
            case .cancel, .needsModifiers, .unsupportedKey: break
            }
            onRecording(false)
        }
        // After start: a recorder that was already open has just handed the shortcuts back.
        onRecording(true)
    }
}
