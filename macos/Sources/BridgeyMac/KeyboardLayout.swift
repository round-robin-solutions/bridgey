import AppKit
import Carbon

/// Which key gives which letter in the keyboard layout in use. A key code is a place on the keyboard: C is on another key
/// in Dvorak, A in French, and a Russian layout gives Latin letters only while Command is held.
enum KeyboardLayout {
    /// The layout in use, or the one under an input method such as Japanese. On the main thread only.
    static func current() -> Data? {
        guard let source = TISCopyCurrentKeyboardLayoutInputSource()?.takeRetainedValue() else { return nil }
        return data(source)
    }

    static func data(_ source: TISInputSource) -> Data? {
        guard let pointer = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData) else { return nil }
        return Unmanaged<CFData>.fromOpaque(pointer).takeUnretainedValue() as Data
    }

    /// The key that gives `letter` with Command, as apps read their shortcuts. Nil when the layout has none.
    static func keyCode(for letter: String, in layout: Data?) -> UInt16? {
        guard let layout else { return nil }
        for modifiers in [UInt32(cmdKey), 0] {
            if let code = (UInt16(0)..<128).first(where: { characters($0, modifiers: modifiers, in: layout)?.lowercased() == letter }) { return code }
        }
        return nil
    }

    /// What a key gives in this layout; `modifiers` in Carbon's codes.
    static func characters(_ keyCode: UInt16, modifiers: UInt32, in layout: Data) -> String? {
        layout.withUnsafeBytes { bytes -> String? in
            guard let table = bytes.bindMemory(to: UCKeyboardLayout.self).baseAddress else { return nil }
            let capacity = 4
            var units = [UniChar](repeating: 0, count: capacity)
            var dead: UInt32 = 0
            var length = 0
            let status = UCKeyTranslate(table, keyCode, UInt16(kUCKeyActionDown), (modifiers >> 8) & 0xFF, UInt32(LMGetKbdType()),
                                        OptionBits(1 << kUCKeyTranslateNoDeadKeysBit), &dead, capacity, &length, &units)
            guard status == noErr, length > 0 else { return nil }
            return String(utf16CodeUnits: units, count: length)
        }
    }
}

extension NSEvent {
    /// A key press that types this Latin letter, or gives it with Command as the menu bar's shortcuts do: a Russian layout
    /// types its own letters. The caller checks the modifiers.
    func types(_ letter: String) -> Bool {
        charactersIgnoringModifiers?.lowercased() == letter || characters(byApplyingModifiers: .command)?.lowercased() == letter
    }
}
