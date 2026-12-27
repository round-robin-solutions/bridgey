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

    /// Standard when this one is wider than the room on the screen; nil: the screen is not known yet.
    func fitting(_ room: CGFloat?) -> PanelLayout {
        guard let room, width > room else { return self }
        return .standard
    }
}
