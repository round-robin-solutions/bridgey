# Accessibility and localisation

What the Mac and Android apps are held to, and the tests that check it. The first full review, before 1.0, found 35
problems: 33 are fixed, one is open and one we decided not to change.

## What we hold the apps to

- **Screen readers:** every control has a name, a role and a state in the app's language. Nothing is read twice, and an
  icon-only button has a label.
- **Keyboard on the Mac:** everything works without a mouse. Escape closes, and Return presses the default button.
- **Large text on Android:** nothing is cut at 200%. From 130%, titles and buttons wrap. Touch targets are at least 48 dp.
- **Contrast:** at least 4.5:1 for text and 3:1 for controls, in light and dark.
- **Motion:** the system's setting and Bridgey's own Reduce motion both turn animation off.
- **Colour** is never the only sign of a state.
- **Languages:** every word on screen comes from the string tables, complete in English and Russian, with real plural
  forms and the person's own formats for dates, sizes and speeds. English is British, plain and short, with no em dashes.

## The tests

| Check | App | What it fails on |
| --- | --- | --- |
| `LocalizationTests` | Mac | Keys or format arguments that differ between English and Russian; a missing Russian plural form; a key the code uses that a table lacks; text written directly in a view; American spelling or a dash in the copy |
| `AccessibilityAuditTests` | Mac | A control with no name or a symbol's name; an icon-only button without a label; a new tap gesture that is not on the reviewed list |
| `AccessibilityL10nScreenshots` | Mac | Nothing: it draws the main surfaces in English and Russian, light and dark, when `BRIDGEY_SCREENSHOT_DIR` is set |
| `StringResourcesTest` | Android | The same table checks, and copy written directly in UI code, notifications, toasts and window titles |
| `AccessibilityChecksTest` | Android | 14 screens at 100% and at 200% in Russian: any Accessibility Test Framework error, cut text, a switch or checkbox with no state, and anything read twice |
| `TextFieldContrastTest`, `RussianHyphenationTest` | Android | A text field border under 3:1; a text style that does not hyphenate in Russian |

Two limits. SwiftUI builds its accessibility nodes only when an assistive app such as VoiceOver connects, so the Mac test
walks the AppKit controls and source checks cover the SwiftUI ones. The Android tests run under Robolectric, without
speech. Nobody has yet recorded a full pass with TalkBack or VoiceOver speaking, so reports from people who use them are
welcome.

## Open, or not planned

- The Siri phrases of the Mac's App Shortcuts are English only. Translating them needs an `AppShortcuts.xcstrings`
  catalogue, a change to the metadata step in `build-app.sh`, and a check with Siri on a Mac in Russian.
- The Mac app has no text size setting of its own, because macOS has no app-wide text size to follow. macOS Zoom works.
