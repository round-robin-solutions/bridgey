import CoreGraphics

/// Settings > App > Panel layout: how the menu bar panel arranges its sections. This Mac only, never synced: screens differ.
enum PanelLayout: String, CaseIterable {
    /// One column (StandardPanelLayout.swift).
    case standard
    /// Two columns (WidePanelLayout.swift).
    case wide

    static let defaultsKey = "panel.layout"

    var width: CGFloat { self == .wide ? 620 : 360 }

    var title: String {
        switch self {
        case .standard: L10n.text("panel.layout.standard", fallback: "Standard")
        case .wide: L10n.text("panel.layout.wide", fallback: "Wide")
        }
    }

    /// Never chosen, or a value this version does not know: Standard.
    static func stored(_ value: String?) -> PanelLayout { value.flatMap(PanelLayout.init(rawValue:)) ?? .standard }

    /// The first run and a Mac with nothing paired have nothing for a second column, whatever was chosen.
    static func shown(_ chosen: PanelLayout, onboardingDone: Bool, hasPairedDevice: Bool) -> PanelLayout {
        onboardingDone && hasPairedDevice ? chosen : .standard
    }

    /// The least height for Wide: its right column does not scroll.
    static let wideMinimumHeight: CGFloat = 490

    /// Standard when Wide has no room on the screen; nil: the screen is not known yet.
    func fitting(_ room: CGSize?) -> PanelLayout {
        guard self == .wide, let room, room.width < width || room.height < Self.wideMinimumHeight else { return self }
        return .standard
    }
}
