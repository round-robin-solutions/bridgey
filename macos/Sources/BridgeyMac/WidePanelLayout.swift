import SwiftUI

/*
 * The menu-bar panel in two columns, 620 pt (Settings > App > Panel layout): the top band with the devices across both,
 * notices, live cards and the timeline on the left, media and the dock on the right, the send bar below. Only the left
 * column gives way on a small screen. Setup, searching and a Mac with nothing paired use the Standard layout
 * (`PanelLayout.shown`).
 */

struct WidePanelLayout: View {
    let model: PanelModel
    let actions: PanelActions
    /// The room on the screen; nil: as tall as it needs.
    let maximumHeight: CGFloat?
    @State private var columnScrolled = false
    @State private var activityScrolled = false

    init(model: PanelModel, actions: PanelActions, maximumHeight: CGFloat?) {
        self.model = model
        self.actions = actions
        self.maximumHeight = maximumHeight
    }

    /// The narrowest the media card can be with its volume clear of the previous button.
    static let rightWidth: CGFloat = 300
    static let leftWidth: CGFloat = PanelLayout.wide.width - 2 * PanelMetrics.margin - PanelMetrics.gap - rightWidth

    var body: some View {
        VStack(spacing: 0) {
            VStack(spacing: 0) {
                PanelHeader(model: model, actions: actions)
                PanelDevices(model: model, actions: actions)
                    .padding(.bottom, PanelMetrics.margin)
            }
            .accessibilityElement(children: .contain)
            .accessibilitySortPriority(3)
            .panelTopBand(scrolled: columnScrolled || (activityLeads && activityScrolled))
            // VoiceOver and Tab go down the left column, then down the right one, not across.
            HStack(alignment: .top, spacing: PanelMetrics.gap) {
                left
                    .frame(width: Self.leftWidth)
                    .focusSection()
                    .accessibilityElement(children: .contain)
                    .accessibilitySortPriority(2)
                right
                    .frame(width: Self.rightWidth)
                    .focusSection()
                    .accessibilityElement(children: .contain)
                    .accessibilitySortPriority(1)
            }
            PanelSend(model: model, actions: actions)
                .padding(.horizontal, PanelMetrics.margin)
                .padding(.top, PanelMetrics.gap)
                .padding(.bottom, PanelMetrics.margin)
                .accessibilityElement(children: .contain)
        }
        .frame(width: PanelLayout.wide.width)
    }

    private var left: some View {
        PanelScroll(limit: maximumHeight.map { max(Self.minimumColumnHeight, $0 - Self.fixedHeight) }, scrolled: $columnScrolled) {
            VStack(spacing: PanelMetrics.gap) {
                PanelNotices(model: model, actions: actions)
                PanelLiveCards(model: model, actions: actions)
                PanelActivity(model: showing(days.newest), actions: actions, rows: activityRows, topInset: activityLeads ? PanelMetrics.gap : 0,
                              scrolled: $activityScrolled)
            }
            .padding(.top, activityLeads ? 0 : PanelMetrics.gap)
        }
    }

    private var right: some View {
        VStack(spacing: PanelMetrics.gap) {
            PanelMedia(model: model, actions: actions)
            PanelDock(model: model, actions: actions)
            if !days.older.isEmpty {
                PanelActivity(model: showing(days.older), actions: actions, rows: Self.olderRows, marksNewest: false)
            }
        }
        .padding(.top, PanelMetrics.gap)
    }

    /// The timeline is right under the band, so its rows pass beneath it.
    private var activityLeads: Bool { !model.hasNotices && !model.hasLiveCards && !model.rows.isEmpty }

    // MARK: Two columns of about the same height

    /// Five rows are as tall as the media card with the dock, and as the dock with `olderRows` under it. With the dock
    /// alone on the right, four, as in the Standard layout.
    private var activityRows: Int { model.mediaCard != nil || !days.older.isEmpty ? 5 : 4 }
    private static let olderRows = 3

    private var days: (newest: [StreamRow], older: [StreamRow]) { Self.days(model.rows, besideMedia: model.mediaCard != nil) }

    /// Without a media card the right column has room under the dock: the days before the newest one go there. Whole days,
    /// so each keeps its heading and its Clear.
    static func days(_ rows: [StreamRow], besideMedia: Bool) -> (newest: [StreamRow], older: [StreamRow]) {
        let next = rows.indices.dropFirst().first { index in
            if case .header = rows[index] { return true }
            return false
        }
        guard !besideMedia, let next else { return (rows, []) }
        return (Array(rows[..<next]), Array(rows[next...]))
    }

    private func showing(_ rows: [StreamRow]) -> PanelModel {
        var part = model
        part.rows = rows
        return part
    }

    // MARK: Height

    private static let minimumColumnHeight: CGFloat = 120

    /// The band, the send bar and the space around it, which never scroll away.
    private static let fixedHeight: CGFloat = PanelHeader.height + PanelDevices.height + PanelMetrics.margin
        + PanelMetrics.gap + PanelSend.height + PanelMetrics.margin
}
