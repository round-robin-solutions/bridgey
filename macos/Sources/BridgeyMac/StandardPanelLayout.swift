import SwiftUI

/*
 * The menu-bar panel in one column, 360 pt: the top band with the devices, then notices, live cards, the timeline and
 * media, then the dock and the send bar. With more than the screen has room for, the part between the band and the dock
 * scrolls.
 */

struct StandardPanelLayout: View {
    let model: PanelModel
    let actions: PanelActions
    /// The room on the screen; nil: as tall as it needs.
    let maximumHeight: CGFloat?
    @State private var contentScrolled = false
    @State private var activityScrolled = false

    /// The timeline shows this many rows and scrolls the rest.
    static let activityRows = 4

    var body: some View {
        VStack(spacing: 0) {
            VStack(spacing: 0) {
                PanelHeader(model: model, actions: actions)
                if showsDevices {
                    PanelDevices(model: model, actions: actions)
                        .padding(.bottom, PanelMetrics.margin)
                }
            }
            .panelTopBand(scrolled: contentScrolled || (activityLeads && activityScrolled))
            if model.onboardingDone {
                PanelScroll(limit: maximumHeight.map { max(Self.minimumContentHeight, $0 - fixedHeight) }, scrolled: $contentScrolled) { content }
                bottom
            } else {
                WelcomeCard(onContinue: actions.completeOnboarding)
                    .padding(.horizontal, PanelMetrics.margin)
                    .padding(.top, PanelMetrics.gap)
                    .padding(.bottom, PanelMetrics.margin)
            }
        }
        .frame(width: PanelLayout.standard.width)
    }

    private var content: some View {
        VStack(spacing: PanelMetrics.gap) {
            PanelNotices(model: model, actions: actions)
            PanelLiveCards(model: model, actions: actions)
            PanelActivity(model: model, actions: actions, rows: Self.activityRows, topInset: activityLeads ? PanelMetrics.gap : 0,
                          scrolled: $activityScrolled)
            PanelMedia(model: model, actions: actions)
        }
        .padding(.horizontal, PanelMetrics.margin)
        .padding(.top, activityLeads ? 0 : PanelMetrics.gap)
    }

    private var bottom: some View {
        VStack(spacing: PanelMetrics.gap) {
            PanelDock(model: model, actions: actions)
            PanelSend(model: model, actions: actions)
        }
        .padding(.horizontal, PanelMetrics.margin)
        .padding(.top, PanelMetrics.gap)
        .padding(.bottom, PanelMetrics.margin)
    }

    private var showsDevices: Bool { model.onboardingDone && !model.rings.isEmpty }

    /// The timeline is right under the band, so its rows pass beneath it.
    private var activityLeads: Bool { !model.hasNotices && !model.hasLiveCards && !model.rows.isEmpty }

    private static let minimumContentHeight: CGFloat = 64

    /// The band, the dock and the send bar, which never scroll away.
    private var fixedHeight: CGFloat {
        let devices = showsDevices ? PanelDevices.height + PanelMetrics.margin : 0
        let dock = model.dockItems.isEmpty ? 0 : PanelDock.height + PanelMetrics.gap
        return PanelHeader.height + devices + PanelMetrics.gap + dock + PanelSend.height + PanelMetrics.margin
    }
}
