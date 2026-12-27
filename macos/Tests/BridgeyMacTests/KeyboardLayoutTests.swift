import AppKit
import Carbon
import XCTest
@testable import BridgeyMac

/// Shortcuts in layouts that are not US QWERTY. Every Mac has these layouts, chosen or not.
@MainActor
final class KeyboardLayoutTests: XCTestCase {
    private func layout(_ name: String) throws -> Data {
        let filter = [kTISPropertyInputSourceID as String: "com.apple.keylayout.\(name)"] as CFDictionary
        let sources = TISCreateInputSourceList(filter, true)?.takeRetainedValue() as? [TISInputSource] ?? []
        guard let source = sources.first, let data = KeyboardLayout.data(source) else { throw XCTSkip("no \(name) layout on this Mac") }
        return data
    }

    /// The bug: Copy and Paste from the phone pressed the keys C and V have on a US keyboard, which are J and K in Dvorak.
    func testCopyAndPastePressTheKeysThatTypeCAndV() throws {
        let dvorak = try layout("Dvorak")
        XCTAssertEqual(RemoteEditAction.copy.stroke(layout: dvorak), KeyStroke(keyCode: 34, modifiers: .command))
        XCTAssertEqual(RemoteEditAction.paste.stroke(layout: dvorak), KeyStroke(keyCode: 47, modifiers: .command))
        let russian = try layout("Russian")
        XCTAssertEqual(RemoteEditAction.copy.stroke(layout: russian).keyCode, 8)
        XCTAssertEqual(RemoteEditAction.paste.stroke(layout: russian).keyCode, 9)
    }

    func testARecordedShortcutIsNamedAsOnTheKeyboard() throws {
        let french = try layout("French")
        let combo = ShortcutCombo(keyCode: 12, modifiers: UInt32(controlKey | optionKey))
        XCTAssertEqual(combo.label(layout: french), "\u{2303}\u{2325}A")
        XCTAssertEqual(combo.label(layout: nil), "\u{2303}\u{2325}Q")
    }

    /// The bug: with a Russian layout, Command-C and the others compared a Cyrillic letter with a Latin one.
    func testCommandKeysWorkInARussianLayout() throws {
        let event = try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: .command, timestamp: 1, windowNumber: 0,
                                                   context: nil, characters: "\u{441}", charactersIgnoringModifiers: "\u{441}", isARepeat: false,
                                                   keyCode: 8))
        XCTAssertTrue(event.types("c"))
        XCTAssertFalse(event.types("v"))
    }
}
