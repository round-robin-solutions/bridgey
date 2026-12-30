import AppKit
import SwiftUI

/*
 * The sections of the menu-bar panel. A layout (StandardPanelLayout.swift, WidePanelLayout.swift) arranges them. Each one
 * fills the width it is given, draws nothing when it has nothing, and leaves the outer padding and the gaps to the
 * layout (`PanelMetrics`). Two are different: PanelHeader and PanelDevices run from edge to edge and have their margins
 * inside, because the chips scroll to the panel's edge. They belong together on `panelTopBand`.
 */

enum PanelMetrics {
    /// Between two sections, and from the top band's line to the first row.
    static let gap: CGFloat = 14
    /// From the panel's edge to a section.
    static let margin: CGFloat = 12
}

// MARK: - Top band and scrolling

extension View {
    /// The band the header and the device chips sit on: one surface step from the panel, closed by a line. `scrolled`:
    /// content lies under it, so it casts a soft shadow. It draws over what follows it in a stack.
    func panelTopBand(scrolled: Bool) -> some View {
        modifier(PanelTopBand(scrolled: scrolled)).zIndex(1)
    }
}

private struct PanelTopBand: ViewModifier {
    let scrolled: Bool
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce
    @Environment(\.colorSchemeContrast) private var contrast

    private static let shadowHeight: CGFloat = 8

    func body(content: Content) -> some View {
        content
            .frame(maxWidth: .infinity)
            .background(c.s2)
            .overlay(alignment: .bottom) {
                Rectangle().fill(contrast == .increased ? c.on2 : c.ol).frame(height: 1)
            }
            .overlay(alignment: .bottom) { if contrast != .increased { shadow } }
    }

    /// Always there and only faded, so scrolling draws nothing new.
    private var shadow: some View {
        LinearGradient(colors: [Color.black.opacity(c.isDark ? 0.4 : 0.1), Color.black.opacity(0)], startPoint: .top, endPoint: .bottom)
            .frame(height: Self.shadowHeight)
            .offset(y: Self.shadowHeight)
            .opacity(scrolled ? 1 : 0)
            .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: scrolled)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }
}

/// The part of a layout that gives way: as tall as it needs, and scrolling once the screen has no more room, so the band,
/// the dock and the send bar are always in reach.
struct PanelScroll<Content: View>: View {
    /// Nil: never scrolls.
    let limit: CGFloat?
    /// Set while content lies above the top edge.
    @Binding var scrolled: Bool
    @ViewBuilder let content: Content
    @Environment(\.snapshotRendering) private var snapshot

    var body: some View {
        if let limit, !snapshot {
            ScrollView(.vertical) {
                VStack(spacing: 0) { content }
                    .modifier(PanelScrollEdge(scrolled: $scrolled))
            }
            .coordinateSpace(name: PanelScrollEdge.space)
            .modifier(StillWhenItFits())
            .frame(maxHeight: limit)
            .fixedSize(horizontal: false, vertical: true)
        } else {
            VStack(spacing: 0) { content }
        }
    }
}

/// On the content of a scroll view that carries `space`: tells when it leaves the top and when it is back, nothing between.
private struct PanelScrollEdge: ViewModifier {
    static let space = "panel.scroll"
    @Binding var scrolled: Bool

    func body(content: Content) -> some View {
        content.background {
            GeometryReader { proxy in
                let away = proxy.frame(in: .named(Self.space)).minY < -0.5
                Color.clear.onChange(of: away) { scrolled = $0 }
            }
            .onDisappear { if scrolled { scrolled = false } }
        }
    }
}

/// No rubber band while everything is visible.
private struct StillWhenItFits: ViewModifier {
    func body(content: Content) -> some View {
        if #available(macOS 13.3, *) { content.scrollBounceBehavior(.basedOnSize) } else { content }
    }
}

// MARK: - Header

struct PanelHeader: View {
    let model: PanelModel
    let actions: PanelActions
    @Environment(\.brand) private var c

    static let height: CGFloat = 52

    var body: some View {
        HStack(spacing: 4) {
            AuroraMark(size: 22)
            Text("Bridgey")
                .font(BrandFont.heading(17))
                .foregroundStyle(c.on)
                .padding(.leading, 4)
            Spacer(minLength: 0)
            // Before setup nothing looks for devices yet.
            if model.onboardingDone {
                LookAgainButton(rediscovering: model.rediscovering, action: actions.lookForDevices)
            }
            PopUpMenuButton(items: { menu }) { PanelHeaderIcon(symbol: "gearshape") }
                .help(L10n.text("panel.settings.help", fallback: "Settings and more"))
                .accessibilityLabel(L10n.text("panel.settings.help", fallback: "Settings and more"))
        }
        .padding(.leading, PanelMetrics.margin + 4)
        .padding(.trailing, PanelMetrics.margin - 4)
        .frame(height: Self.height)
    }

    private var menu: [PopUpMenuItem] {
        [
            PopUpMenuItem(title: L10n.text("panel.settings", fallback: "Settings\u{2026}"), symbol: "gearshape", action: actions.openSettings),
            PopUpMenuItem(title: L10n.text("transfers.window.title", fallback: "Transfers"), symbol: "arrow.up.arrow.down",
                          action: actions.showTransfers),
            .separator,
            PopUpMenuItem(title: L10n.text("panel.quit", fallback: "Quit Bridgey"), symbol: "power", action: actions.quit),
        ]
    }
}

private struct PanelHeaderIcon: View {
    let symbol: String
    @Environment(\.brand) private var c

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: 15, weight: .medium))
            .foregroundStyle(c.on2)
            .frame(width: 32, height: 32)
            .contentShape(Rectangle())
    }
}

/// "Look for devices again": restarts discovery and tries every dropped device now.
private struct LookAgainButton: View {
    let rediscovering: Bool
    let action: () -> Void

    var body: some View {
        let label = L10n.text("panel.lookAgain", fallback: "Look for devices again")
        Button(action: action) {
            PanelHeaderIcon(symbol: "arrow.clockwise").opacity(rediscovering ? 0.4 : 1)
        }
        .buttonStyle(PressScaleStyle())
        .disabled(rediscovering)
        .help(label)
        .accessibilityLabel(label)
    }
}

// MARK: - Devices

/// The device chips. A click picks the device that sends go to and opens its menu.
struct PanelDevices: View {
    let model: PanelModel
    let actions: PanelActions
    @Environment(\.snapshotRendering) private var snapshot

    static let height: CGFloat = 40

    var body: some View {
        if !model.rings.isEmpty {
            ViewThatFits(in: .horizontal) {
                row(fills: false)
                // Two always share the width, so neither is out of sight.
                if model.rings.count == 2 { row(fills: true) } else { scrolling }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .frame(height: Self.height)
        }
    }

    @ViewBuilder private var scrolling: some View {
        if snapshot {
            Color.clear
                .overlay(alignment: .leading) { row(fills: false).fixedSize() }
                .clipped()
        } else {
            ScrollView(.horizontal, showsIndicators: false) { row(fills: false) }
        }
    }

    private func row(fills: Bool) -> some View {
        HStack(spacing: 8) {
            ForEach(model.rings) { chip($0, fills: fills) }
        }
        .padding(.horizontal, PanelMetrics.margin)
    }

    private func chip(_ ring: DeviceRing, fills: Bool) -> some View {
        let battery = ring.state == .connected ? ring.deviceID.flatMap { model.batteries[$0] } : nil
        let isTarget = model.hasChoiceOfTarget && ring.deviceID != nil && ring.deviceID == model.targetDeviceID
        let status = ringSpokenStatus(ring, battery: battery, now: model.now)
        return PopUpMenuButton(items: {
            let items = menu(ring)
            pick(ring)
            return items
        }) {
            DeviceChip(ring: ring, battery: battery, isTarget: isTarget, fills: fills)
        }
        .help(ring.canRetry ? ringRetryHelp(ring) : status)
        .accessibilityLabel(ring.name)
        .accessibilityValue(status)
        .accessibilityAddTraits(isTarget ? .isSelected : [])
        .popUpContextMenu { menu(ring) }
    }

    private func pick(_ ring: DeviceRing) {
        if let id = Self.picked(ring) { actions.selectDevice(id) }
    }

    /// Only a connected device can be sent to: a click on another one must not take the pick away. The device sends go to
    /// already counts too: it may only be the latest to connect, and the click holds it when another one does.
    static func picked(_ ring: DeviceRing) -> String? { ring.state == .connected ? ring.deviceID : nil }

    private func menu(_ ring: DeviceRing) -> [PopUpMenuItem] {
        let id = ring.deviceID ?? ""
        var offers = model.chipOffers[id] ?? DeviceChipOffers()
        offers.screen = model.screenPhones.contains(id)
        offers.files = model.browsablePhones.contains(id)
        offers.moving = model.movingDevices.contains(id)
        return DeviceChipMenu.items(for: ring, offers: offers, battery: model.batteries[id], rediscovering: model.rediscovering, now: model.now,
                                    actions: actions)
    }
}

/// The device's picture in its ring, its name, its battery and the arrow of its menu. The ring says connected, connecting,
/// nearby or away; how it is connected is in the menu.
private struct DeviceChip: View {
    let ring: DeviceRing
    let battery: RemoteBatteryStatus?
    /// The one sends go to, while there is a choice.
    let isTarget: Bool
    /// Takes the width it is given instead of the name's own.
    let fills: Bool
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    /// A longer name is cut.
    private static let maximumNameWidth: CGFloat = 150

    var body: some View {
        let connected = ring.state == .connected
        HStack(spacing: 0) {
            DeviceRingView(state: ring.state, platform: ring.platform, size: 30)
                .padding(.trailing, 7)
            if fills {
                name
                    // "OnePlus 11 5G" shrinks a little before it is cut.
                    .minimumScaleFactor(0.8)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                WidthCap(maximum: Self.maximumNameWidth) { name }
            }
            if let battery {
                Image(systemName: batterySymbol(battery))
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(battery.level <= 20 && !battery.isCharging ? c.warn : c.on2)
                    .padding(.leading, 6)
            }
            Image(systemName: "arrowtriangle.down.fill")
                .font(.system(size: 7, weight: .semibold))
                .foregroundStyle(c.on2)
                .padding(.leading, 7)
        }
        .padding(.leading, 5)
        .padding(.trailing, 12)
        .frame(height: PanelDevices.height)
        .background(Capsule().fill(connected ? c.tb : c.s3))
        .overlay(Capsule().strokeBorder(isTarget ? c.pri : connected ? Color.clear : c.ol, lineWidth: isTarget ? 2 : 1))
        .contentShape(Capsule())
        .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: ring.state)
        .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: isTarget)
    }

    private var name: some View {
        Text(ring.name)
            .font(BrandFont.body(13, .semibold))
            .foregroundStyle(c.on)
            .lineLimit(1)
    }
}

/// As wide as its content, up to `maximum`; also where a scroll view offers any width.
private struct WidthCap: Layout {
    let maximum: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard let view = subviews.first else { return .zero }
        let width = min(view.sizeThatFits(.unspecified).width, maximum, proposal.width ?? maximum)
        return view.sizeThatFits(ProposedViewSize(width: width, height: proposal.height))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(at: bounds.origin, proposal: ProposedViewSize(bounds.size))
    }
}

// MARK: - Notices

/// What asks for an answer: looking for devices, pairing, permissions, the setup review and agents that wait.
struct PanelNotices: View {
    let model: PanelModel
    let actions: PanelActions

    var body: some View {
        if model.hasNotices {
            VStack(spacing: 10) {
                if model.rings.isEmpty {
                    SearchingCard(rediscovering: model.rediscovering, onLookAgain: actions.lookForDevices)
                }
                if model.showsPairingCard {
                    CardShell { pairing }
                }
                if model.showsAllowPairing {
                    AllowPairingRow(armedSeconds: model.pairingArmedSeconds, onAllow: actions.allowPairing, onStop: actions.stopAllowingPairing)
                }
                if let issue = model.pairingStoreIssue {
                    NoticeBanner(
                        symbol: "key",
                        text: pairingStoreIssueText(issue),
                        button: L10n.text("action.retry", fallback: "Retry"),
                        action: actions.retryPairingStore
                    )
                }
                if model.showsSetupReview {
                    SetupReviewBanner(onOpen: actions.openSetupReview, onDismiss: actions.dismissSetupReview)
                }
                if let prompt = model.notificationPrompt {
                    NoticeBanner(
                        symbol: "bell.badge",
                        text: L10n.text("panel.notifications.prompt", fallback: "Allow notifications on this Mac to see your phone\u{2019}s alerts."),
                        button: prompt == .request
                            ? L10n.text("panel.notifications.enable", fallback: "Allow")
                            : L10n.text("panel.notifications.settings", fallback: "Open Settings"),
                        action: actions.enableNotifications
                    )
                }
                if !model.agentsWaiting.isEmpty {
                    NoticeBanner(
                        symbol: "terminal",
                        text: AgentsText.waitingLine(model.agentsWaiting),
                        button: L10n.text("action.open", fallback: "Open"),
                        action: actions.openDeviceSettings
                    )
                }
            }
        }
    }

    @ViewBuilder private var pairing: some View {
        switch model.pairingFlow {
        case .idle, .connected:
            if let request = model.pairingRequest {
                PairingRequestContent(request: request, onAllow: actions.allowPairing, onDismiss: actions.dismissPairingRequest)
            }
        default:
            PairingFlowContent(state: model.pairingFlow, actions: PairingFlowActions(
                confirm: actions.confirm, reject: actions.reject, cancel: actions.cancel, retry: actions.retryPairing,
                openLocalNetworkSettings: actions.openLocalNetworkSettings
            ))
        }
    }
}

private struct CardShell<Content: View>: View {
    @ViewBuilder let content: Content
    @Environment(\.brand) private var c

    var body: some View {
        VStack(alignment: .leading, spacing: 10) { content }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(c.s2))
    }
}

private struct CardText: View {
    let title: String
    let detail: String?
    var detailLines = 2
    @Environment(\.brand) private var c

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title)
                .font(BrandFont.body(13, .semibold))
                .foregroundStyle(c.on)
                .lineLimit(1)
            if let detail, !detail.isEmpty {
                Text(detail)
                    .font(BrandFont.body(12))
                    .foregroundStyle(c.on2)
                    .lineLimit(detailLines)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

struct WelcomeCard: View {
    let onContinue: () -> Void
    @Environment(\.brand) private var c

    var body: some View {
        CardShell {
            AuroraMark(size: 36)
            Text(L10n.text("welcome.title", fallback: "Welcome to Bridgey"))
                .font(BrandFont.heading(17))
                .foregroundStyle(c.on)
            Text(L10n.text(
                "welcome.body",
                fallback: "Keep both devices on the same local network. Choose a device, compare the pairing code, and confirm it on both devices. Optional permissions are requested only when you use the related feature."
            ))
            .font(BrandFont.body(12))
            .foregroundStyle(c.on2)
            .fixedSize(horizontal: false, vertical: true)
            Button(action: onContinue) {
                Text(L10n.text("welcome.continue", fallback: "Get started")).frame(maxWidth: .infinity)
            }
            .buttonStyle(PillButtonStyle(kind: .gradient, height: 36))
            .accessibilityHint(L10n.text("welcome.continue.hint", fallback: "Closes the welcome guide and starts device discovery"))
        }
    }
}

private struct SearchingCard: View {
    var rediscovering = false
    var onLookAgain: () -> Void = {}

    var body: some View {
        CardShell {
            HStack(spacing: 10) {
                IconTile(symbol: "dot.radiowaves.left.and.right", tint: .blue, size: 32, corner: 10)
                CardText(
                    title: L10n.text("panel.searching", fallback: "Looking for devices"),
                    detail: L10n.text("panel.searching.detail", fallback: "Keep both devices on the same Wi-Fi network.")
                )
            }
            Button(L10n.text("panel.lookAgain", fallback: "Look for devices again"), action: onLookAgain)
                .buttonStyle(PillButtonStyle(kind: .outline, height: 28))
                .disabled(rediscovering)
        }
    }
}

/// One quiet line with an action, on a purple tint (the design's "away" banner style).
private struct NoticeBanner: View {
    let symbol: String
    let text: String
    let button: String
    let action: () -> Void
    @Environment(\.brand) private var c

    var body: some View {
        HStack(alignment: .center, spacing: 10) {
            Image(systemName: symbol)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(c.tpi)
            Text(text)
                .font(BrandFont.body(12))
                .foregroundStyle(c.on)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button(button, action: action)
                .buttonStyle(PillButtonStyle(kind: .neutral, height: 26))
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(c.tp))
    }
}

func pairingStoreIssueText(_ issue: PairingStoreIssue) -> String {
    switch issue {
    case .keychainAccessDenied:
        L10n.text("pairingStore.keychain", fallback: "Bridgey needs Keychain access one last time to move your pairing keys into a private file. After that, updates never ask. Your devices stay disconnected until then.")
    case .fileUnreadable:
        L10n.text("pairingStore.file", fallback: "Bridgey can't open its pairing file, so your devices stay disconnected.")
    }
}

// MARK: - Live cards

/// What needs an action now: calls, codes, links, updates and files on their way.
struct PanelLiveCards: View {
    let model: PanelModel
    let actions: PanelActions
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        if model.hasLiveCards {
            VStack(spacing: 8) {
                if let call = model.call {
                    let waitingFor = model.callProgress?.state == .waiting ? model.callProgress?.actionID : nil
                    LiveCard(symbol: "phone.fill", tint: .green, title: remoteCallStatusTitle(call.type),
                             detail: [call.caller.isEmpty ? call.applicationName : call.caller, callCardLine(call, model.callProgress)]
                                 .compactMap { $0 }.joined(separator: "\n"), detailLines: 3) {
                        if !call.actions.isEmpty {
                            ForEach(visibleCallActions(call.actions, limit: 3)) { action in
                                Button { actions.callAction(action) } label: {
                                    if waitingFor == action.id { ProgressView().controlSize(.small) } else { Text(action.title) }
                                }
                                .buttonStyle(PillButtonStyle(kind: callKind(action.title), height: 28))
                                .disabled(waitingFor != nil)
                                .accessibilityLabel(action.title)
                            }
                        } else if model.callProgress?.state != .failed {
                            // The line above already says it when the phone went away.
                            Text(L10n.text("panel.call.usePhone", fallback: "Use the phone to control this call."))
                                .font(BrandFont.body(12))
                        }
                    }
                    .id("call")
                    .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
                }
                ForEach(model.codes) { code in
                    let mark = model.codeMarks[code.id]
                    LiveCard(symbol: "key.fill", tint: .blue,
                             title: String(format: L10n.text("codes.card.title", fallback: "Code %@"), code.code),
                             detail: CodeCards.detail(code, mark: mark, now: model.now), detailLines: 3) {
                        Button(L10n.text("action.dismiss", fallback: "Dismiss")) { actions.dismissCode(code.id) }
                            .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
                        // An older, replaced code can still be copied, but the newer one is the one to use.
                        Button(L10n.text("codes.copy", fallback: "Copy code")) { actions.copyCode(code.id) }
                            .buttonStyle(PillButtonStyle(kind: mark == .older ? .neutral : .tonal, height: 28))
                    }
                    .opacity(mark == .older ? 0.6 : 1)
                    .id("code:\(code.id)")
                    .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
                }
                if let state = model.codeModel {
                    LiveCard(symbol: CodeModelPanelText.symbol(state).name, tint: CodeModelPanelText.symbol(state).tint,
                             title: CodeModelPanelText.title(state), detail: CodeModelPanelText.detail(state),
                             modelProgress: state.download.flatMap { $0.showsBar ? .some($0.state == .verifying ? nil : $0.fraction) : nil }) {
                        CodeModelPanelButtons(state: state, actions: actions.codeModel)
                    }
                    .accessibilityElement(children: .contain)
                    .id("codeModel")
                    .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
                }
                if let ringing = model.ringing {
                    LiveCard(symbol: "location.fill", tint: .purple, title: ringingTitle(ringing),
                             detail: L10n.text("panel.find.detail", fallback: "Find device")) {
                        Button(L10n.text("action.stop", fallback: "Stop"), action: actions.stopFinding)
                            .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                    }
                    .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
                }
                ForEach(model.guestAsks) { ask in
                    LiveCard(symbol: "doc.badge.arrow.up", tint: .green, title: ask.title, detail: ask.detail) {
                        Button(L10n.text("guest.decline", fallback: "Decline")) { actions.answerGuestFile(ask.id, false) }
                            .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
                        Button(L10n.text("guest.acceptAll", fallback: "Accept all")) { actions.acceptAllFromGuest(ask.deviceID, true) }
                            .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
                        Button(L10n.text("guest.accept", fallback: "Accept")) { actions.answerGuestFile(ask.id, true) }
                            .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                    }
                    .id("guestFile:\(ask.id)")
                    .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
                }
                if let text = model.guestText {
                    LiveCard(symbol: "text.bubble", tint: .blue,
                             title: String(format: L10n.text("stream.guest.text", fallback: "Text from %@"), text.deviceName), detail: text.text, detailLines: 6) {
                        Button(L10n.text("action.dismiss", fallback: "Dismiss")) { actions.guestTextDone(text.id, false) }
                            .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
                        Button(L10n.text("phonefiles.copy", fallback: "Copy")) { actions.guestTextDone(text.id, true) }
                            .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                    }
                    .id("guestText")
                    .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
                }
                if let link = model.receivedLink {
                    LiveCard(symbol: "link", tint: .blue,
                             title: String(format: L10n.text("panel.link.title", fallback: "Link from %@"), model.receivedLinkFrom ?? L10n.text("stream.device.unknown", fallback: "your device")),
                             detail: link) {
                        Button(L10n.text("action.dismiss", fallback: "Dismiss"), action: actions.dismissLink)
                            .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
                        Button(L10n.text("action.open", fallback: "Open"), action: actions.openLink)
                            .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                    }
                    .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
                }
                if model.updateAll.showsPanelCard {
                    UpdateAllPanelCard(display: model.updateAll, actions: actions.updateAll)
                        .id("updateAll")
                        .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
                }
                if model.showsUpdateCard {
                    let visual = updateFlowSymbol(model.update)
                    LiveCard(symbol: visual.symbol, tint: visual.tint,
                             title: UpdateFlowText.title(model.update, currentVersion: model.appVersion),
                             detail: UpdateFlowText.detail(model.update),
                             progress: model.update.isBusy ? .some(model.update.progress) : nil) {
                        UpdateFlowButtons(flow: model.update, actions: actions.update)
                    }
                    .accessibilityElement(children: .contain)
                    .accessibilityLabel(UpdateFlowText.line(model.update, currentVersion: model.appVersion))
                    .id("update")
                    .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
                }
                ForEach(model.transferCards) { card in
                    transferCard(card)
                        .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
                }
                ForEach(model.waiting) { card in
                    waitingCard(card)
                        .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
                }
            }
            .animation(BrandMotion.animation(BrandMotion.small, reduce: reduce), value: cardKeys)
            // The first card brings the stack with it.
            .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
        }
    }

    private var cardKeys: [String] {
        var keys: [String] = []
        if model.call != nil { keys.append("call") }
        keys += model.codes.map { "code:\($0.id)" }
        if model.codeModel != nil { keys.append("codeModel") }
        if model.ringing != nil { keys.append("ringing") }
        keys += model.guestAsks.map { "guestFile:\($0.id)" }
        if model.guestText != nil { keys.append("guestText") }
        if model.receivedLink != nil { keys.append("link") }
        if model.updateAll.showsPanelCard { keys.append("updateAll") }
        if model.showsUpdateCard { keys.append("update") }
        keys += model.transferCards.map { "transfer:\($0.id)" }
        keys += model.waiting.map(\.id)
        return keys
    }

    private func waitingCard(_ card: PanelWaiting) -> some View {
        LiveCard(symbol: "clock", tint: .neutral, title: card.title, detail: card.line) {
            if card.reason != .held { details }
            Button(PanelTransferText.cancel(card.itemIDs.count, files: card.onlyFiles)) { actions.cancelWaiting(card.itemIDs) }
                .buttonStyle(PillButtonStyle(kind: .danger, height: 28))
            if card.reason == .held {
                Button(L10n.text("panel.connect", fallback: "Connect")) { actions.retryDevice(card.deviceID) }
                    .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
            }
        }
    }

    @ViewBuilder private func transferCard(_ card: PanelTransferCard) -> some View {
        switch card {
        case let .single(transfer):
            if let folder = transfer.folder {
                FolderLiveCard(transfer: transfer, folder: folder, now: model.now, expandedAtFirst: model.expandedTransfers.contains(transfer.id),
                               actions: actions)
            } else {
                single(transfer)
            }
        case let .moving(batch):
            BatchLiveCard(batch: batch, device: model.deviceName(batch.deviceID) ?? batch.current?.folder?.phoneName
                            ?? L10n.text("stream.device.unknown", fallback: "your device"),
                          now: model.now, actions: actions)
        case let .failed(rows):
            LiveCard(symbol: "exclamationmark.arrow.triangle.2.circlepath", tint: .neutral, title: PanelTransferText.failedTitle(rows),
                     detail: PanelTransferText.names(rows), onDismiss: { actions.dismissTransfers(rows.map(\.id)) }) {
                details
                Button(L10n.text("updateAll.retryAll", fallback: "Retry all")) { rows.forEach { again($0) } }
                    .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
            }
        }
    }

    private func single(_ transfer: FileTransferRow) -> some View {
        LiveCard(symbol: transfer.queued ? "clock" : transfer.active ? "arrow.up.arrow.down" : "exclamationmark.arrow.triangle.2.circlepath",
                 tint: transfer.active ? .green : .neutral,
                 title: transfer.name, detail: StatusText.localized(transferDetail(transfer)),
                 onDismiss: transfer.active ? nil : { actions.dismissTransfers([transfer.id]) }) {
            // With Show in Finder and Retry there is no room for a third.
            if transfer.active || !transfer.retryable || transfer.localURL == nil { details }
            if transfer.active {
                Button(L10n.text("action.cancel", fallback: "Cancel")) { actions.cancelTransfer(transfer.id) }
                    .buttonStyle(PillButtonStyle(kind: .danger, height: 28))
            } else {
                if let url = transfer.localURL {
                    Button(L10n.text("phonefiles.showInFinder", fallback: "Show in Finder")) { actions.showInFinder(url) }
                        .buttonStyle(PillButtonStyle(kind: transfer.retryable ? .neutral : .tonal, height: 28))
                }
                if transfer.retryable {
                    Button(L10n.text("action.retry", fallback: "Retry")) { actions.retryTransfer(transfer.id) }
                        .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                }
            }
        }
    }

    private var details: some View {
        Button(L10n.text("panel.transfer.details", fallback: "Details"), action: actions.showTransfers)
            .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
    }

    /// A folder that can go on does; anything else starts again.
    private func again(_ row: FileTransferRow) {
        if row.folder?.canResume == true { actions.resumeTransfer(row.id) } else { actions.retryTransfer(row.id) }
    }

    private func ringingTitle(_ ringing: RingingState) -> String {
        switch ringing {
        case let .mac(name): String(format: L10n.text("panel.find.mac", fallback: "%@ is ringing this Mac"), name)
        case let .phone(name): String(format: L10n.text("panel.find.phone", fallback: "Ringing %@"), name)
        }
    }

    private func callKind(_ title: String) -> PillKind {
        switch callActionRole(title) {
        case .answer: .good
        case .end: .danger
        case .other: .neutral
        }
    }
}

/// Several files on their way to or from one device: "12 files to OnePlus 11", how many are done and what moves now.
private struct BatchLiveCard: View {
    let batch: TransferBatch
    let device: String
    let now: Date
    let actions: PanelActions
    @Environment(\.snapshotRendering) private var snapshot

    var body: some View {
        // A folder that waits for an answer shows the time left for it.
        if !snapshot, batch.current?.folder?.progress.phase.hasCountdown == true {
            TimelineView(.periodic(from: .now, by: 1)) { context in card(now: context.date) }
        } else {
            card(now: now)
        }
    }

    private func card(now: Date) -> some View {
        LiveCard(symbol: "arrow.up.arrow.down", tint: .green, title: PanelTransferText.title(batch, device: device),
                 detail: PanelTransferText.detail(batch, now: now), progress: .some(batch.fraction)) {
            Button(L10n.text("panel.transfer.details", fallback: "Details"), action: actions.showTransfers)
                .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
            // Waiting files first, so stopping one never starts the next.
            Button(PanelTransferText.cancel(batch.rows.count, files: !batch.hasFolders)) { actions.cancelTransfers(batch.rows.reversed().map(\.id)) }
                .buttonStyle(PillButtonStyle(kind: .danger, height: 28))
        }
    }
}

/// A folder's live card: "Photos → OnePlus 11 › Pictures/Trip", a bar by bytes, "37 of 124 files · 812 MB of
/// 2.3 GB · 12 MB/s · 2 min left", and a disclosure for the current file, failures and the last names.
private struct FolderLiveCard: View {
    let transfer: FileTransferRow
    let folder: FolderRowSummary
    let now: Date
    let expandedAtFirst: Bool
    let actions: PanelActions
    @State private var expanded: Bool?
    @Environment(\.brand) private var c
    @Environment(\.snapshotRendering) private var snapshot

    private var isExpanded: Bool { expanded ?? expandedAtFirst }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 10) {
                IconTile(symbol: symbol, tint: tint, size: 28, corner: 8)
                VStack(alignment: .leading, spacing: 2) {
                    Text(FolderText.title(folder))
                        .font(BrandFont.body(13, .semibold))
                        .foregroundStyle(c.on)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    status
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                Button { expanded = !isExpanded } label: {
                    Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(c.on2)
                        .frame(width: 22, height: 22)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help(L10n.text("folders.details.toggle", fallback: "Show files"))
                .accessibilityLabel(L10n.text("folders.details.toggle", fallback: "Show files"))
                .accessibilityValue(isExpanded ? L10n.text("settings.more.open", fallback: "Expanded") : L10n.text("settings.more.closed", fallback: "Collapsed"))
                if !transfer.active { DismissIconButton { actions.dismissTransfers([transfer.id]) } }
            }
            if showsBar {
                UpdateProgressBar(progress: folder.progress.bytesTotal > 0 ? Double(folder.progress.bytesDone) / Double(folder.progress.bytesTotal) : (folder.hashing ?? 0))
                    .padding(.leading, 38)
            }
            if isExpanded {
                FolderExpandedDetails(progress: folder.progress, maxHeight: 110)
                    .padding(.leading, 38)
            }
            HStack(spacing: 8) {
                Spacer(minLength: 0)
                // One that waits to go on: Cancel gives it up on both devices, Resume tries now.
                let waits = folder.state == .interrupted
                // No room for a third beside those two.
                if !waits {
                    Button(L10n.text("panel.transfer.details", fallback: "Details"), action: actions.showTransfers)
                        .buttonStyle(PillButtonStyle(kind: .neutral, height: 28))
                }
                if transfer.active || waits {
                    Button(L10n.text("action.cancel", fallback: "Cancel")) { actions.cancelTransfer(transfer.id) }
                        .buttonStyle(PillButtonStyle(kind: waits ? .neutral : .danger, height: 28))
                }
                if !transfer.active {
                    if let url = transfer.localURL, !folder.canSendAgain, !folder.canResume {
                        Button(L10n.text("phonefiles.showInFinder", fallback: "Show in Finder")) { actions.showInFinder(url) }
                            .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                    }
                    if folder.canSendAgain, !waits {
                        Button(L10n.text("folders.action.sendAgain", fallback: "Send Again")) { actions.retryTransfer(transfer.id) }
                            .buttonStyle(PillButtonStyle(kind: folder.canResume ? .neutral : .tonal, height: 28))
                    }
                    if folder.canResume {
                        Button(L10n.text("folders.action.resume", fallback: "Resume")) { actions.resumeTransfer(transfer.id) }
                            .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                    }
                }
            }
            .foregroundStyle(c.on2)
        }
        .padding(10)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(c.s2))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(c.tb, lineWidth: 1))
    }

    @ViewBuilder private var status: some View {
        if snapshot || !folder.progress.phase.hasCountdown {
            statusText(now: snapshot ? now : Date())
        } else {
            TimelineView(.periodic(from: .now, by: 1)) { context in statusText(now: context.date) }
        }
    }

    private func statusText(now: Date) -> some View {
        Text(FolderText.status(folder, now: now))
            .font(BrandFont.body(12).monospacedDigit())
            .foregroundStyle(c.on2)
            .lineLimit(2)
            .fixedSize(horizontal: false, vertical: true)
    }

    private var showsBar: Bool {
        switch folder.state {
        case .preparing: folder.hashing != nil
        case .running: folder.progress.phase == .sending || folder.progress.phase == .completing
        default: false
        }
    }

    private var symbol: String {
        switch folder.state {
        case .queued: "clock"
        case .done: "checkmark.circle"
        case .interrupted, .incomplete: "exclamationmark.arrow.triangle.2.circlepath"
        default: "folder"
        }
    }

    private var tint: TileTint {
        switch folder.state {
        case .interrupted, .incomplete: .neutral
        case .queued: .blue
        default: .green
        }
    }
}

extension FolderPhase {
    var hasCountdown: Bool {
        switch self {
        case .waiting, .asking: true
        default: false
        }
    }
}

private struct LiveCard<Buttons: View>: View {
    let symbol: String
    let tint: TileTint
    let title: String
    let detail: String?
    /// Outer nil: no bar. Inner nil: a step of unknown length.
    var progress: Double?? = nil
    /// The code model's bar (transform-only fill); same meaning as `progress`.
    var modelProgress: Double?? = nil
    var detailLines = 2
    /// Set: the card can be put away with its ×.
    var onDismiss: (() -> Void)? = nil
    @ViewBuilder let buttons: Buttons
    @Environment(\.brand) private var c

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 10) {
                IconTile(symbol: symbol, tint: tint, size: 28, corner: 8)
                CardText(title: title, detail: detail, detailLines: detailLines)
                if let onDismiss { DismissIconButton(action: onDismiss) }
            }
            if let progress {
                UpdateProgressBar(progress: progress)
                    .padding(.leading, 38)
            }
            if let modelProgress {
                CodeModelProgressBar(fraction: modelProgress)
                    .padding(.leading, 38)
            }
            HStack(spacing: 8) {
                Spacer(minLength: 0)
                buttons
            }
            .foregroundStyle(c.on2)
        }
        .padding(10)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(c.s2))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(c.tb, lineWidth: 1))
    }
}

// MARK: - Activity

/// The timeline: what moved, newest first, under its days. It shows `rows` of them and scrolls the rest.
struct PanelActivity: View {
    let model: PanelModel
    let actions: PanelActions
    let rows: Int
    /// Space above the first row that scrolls with the rows: right under the top band they then pass beneath it.
    var topInset: CGFloat = 0
    /// Set while rows lie above the top edge.
    var scrolled: Binding<Bool> = .constant(false)
    /// Off for a second list that starts with an earlier day: its first row is not the newest.
    var marksNewest = true
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    /// The first day has no space of its own above it: the layout's gap is there.
    static let firstHeaderHeight: CGFloat = 22
    static let headerHeight: CGFloat = 36
    static let rowHeight: CGFloat = 44

    var body: some View {
        if model.rows.isEmpty {
            if !model.hasLiveCards { empty }
        } else {
            BoundedScroll {
                VStack(spacing: 0) {
                    ForEach(model.rows) { row in
                        switch row {
                        case let .header(section):
                            header(section)
                        case let .item(item, section):
                            StreamRowView(item: item, section: section, highlighted: marksNewest && item.id == newestID, showPreviews: model.showPreviews,
                                          now: model.now, menu: menu(for: item), onDismiss: { actions.dismissActivity(item.id) },
                                          onOpen: open(item), file: item.kind.hasFile ? { actions.activityFile(item) } : nil)
                                .transition(BrandMotion.arrival(reduce: reduce).animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce)))
                        }
                    }
                }
                .padding(.top, topInset)
                .modifier(PanelScrollEdge(scrolled: scrolled))
            }
            .coordinateSpace(name: PanelScrollEdge.space)
            .frame(height: topInset + Self.height(of: model.rows, showing: rows), alignment: .top)
            .clipped()
            .animation(BrandMotion.animation(BrandMotion.small, reduce: reduce), value: model.rows.map(\.id))
        }
    }

    private func header(_ section: DaySection) -> some View {
        let first = model.rows.first == .header(section)
        // Sentence case and untracked, as the Settings card headings: no small tracked capitals.
        return HStack(spacing: 8) {
            Text(ActivityText.section(section))
                .font(BrandFont.body(12, .semibold))
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityAddTraits(.isHeader)
            Button(L10n.text("action.clear", fallback: "Clear")) { actions.clearActivity(ids(in: section)) }
                .buttonStyle(.plain)
                .font(BrandFont.body(12))
                .help(String(format: L10n.text("stream.clear.help", fallback: "Clear this list: %@"), ActivityText.section(section)))
        }
        .foregroundStyle(c.on2)
        .padding(.horizontal, 4)
        .padding(.top, first ? 0 : 14)
        .padding(.bottom, 6)
        .frame(height: first ? Self.firstHeaderHeight : Self.headerHeight)
    }

    /// Fixed row heights make the height exact, so the panel never jumps while it lays out.
    static func height(of list: [StreamRow], showing rows: Int) -> CGFloat {
        var height: CGFloat = 0
        var shown = 0
        for row in list {
            guard shown < rows else { break }
            if case .item = row {
                shown += 1
                height += rowHeight
            } else {
                height += height == 0 ? firstHeaderHeight : headerHeight
            }
        }
        return height
    }

    private var newestID: Int64? {
        for row in model.rows { if case let .item(item, _) = row { return item.id } }
        return nil
    }

    private func ids(in section: DaySection) -> [Int64] {
        model.rows.compactMap { row in
            if case let .item(item, day) = row, day == section { return item.id }
            return nil
        }
    }

    private func canCall(_ item: ActivityItem) -> Bool {
        item.kind.category == .calls && item.deviceID.map { model.callsDevices.contains($0) } == true
    }

    /// What a click does: alerts, files, folders, and calls while the Calls window can use that phone. Other rows only
    /// tell; a link's address is never kept, so its row has nothing to open.
    private func open(_ item: ActivityItem) -> (() -> Void)? {
        if item.kind == .notificationsShown { return { actions.showAlerts(item) } }
        if item.kind.category == .files || canCall(item) { return { actions.openActivity(item) } }
        return nil
    }

    /// The ⋯ menu; nil for rows that have nothing more. Mute and Stop forwarding need the app's package (kept with
    /// previews on); Stop forwarding only while the phone takes it.
    private func menu(for item: ActivityItem) -> [PopUpMenuItem]? {
        if item.kind.hasFile {
            return [
                PopUpMenuItem(title: L10n.text("phonefiles.showInFinder", fallback: "Show in Finder"), symbol: "magnifyingglass") { actions.revealActivity(item) },
                PopUpMenuItem(title: L10n.text("stream.menu.copy", fallback: "Copy"), symbol: "doc.on.doc") { actions.copyActivity(item) },
            ]
        }
        if item.kind == .callShown, canCall(item) {
            return [PopUpMenuItem(title: L10n.text("stream.menu.callBack", fallback: "Call Back"), symbol: "phone") { actions.callBack(item) }]
        }
        guard item.kind == .notificationsShown else { return nil }
        var entries: [PopUpMenuItem] = []
        if let app = item.appName, item.packageName != nil {
            entries.append(PopUpMenuItem(title: String(format: L10n.text("stream.menu.mute", fallback: "Mute %@ on this Mac"), app), symbol: "bell.slash") {
                actions.muteAlertApp(item)
            })
            if let device = item.deviceID, model.appOffDevices.contains(device) {
                entries.append(PopUpMenuItem(title: String(format: L10n.text("stream.menu.stopForwarding", fallback: "Stop forwarding %@"), app), symbol: "nosign") {
                    actions.stopForwardingAlertApp(item)
                })
            }
            entries.append(.separator)
        }
        entries.append(PopUpMenuItem(title: L10n.text("stream.menu.showAlerts", fallback: "Show Alerts"), symbol: "bell") { actions.showAlerts(item) })
        entries.append(PopUpMenuItem(title: L10n.text("stream.menu.notificationSettings", fallback: "Notification Settings\u{2026}"), symbol: "gearshape",
                                     action: actions.openNotificationSettings))
        return entries
    }

    private var empty: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(L10n.text("stream.empty.title", fallback: "Nothing has moved yet"))
                .font(BrandFont.body(13, .semibold))
                .foregroundStyle(c.on)
            Text(L10n.text("stream.empty.body", fallback: "Drop a file on the bar below to start. What moves between your devices shows here for 7 days."))
                .font(BrandFont.body(12))
                .foregroundStyle(c.on2)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 4)
    }
}

/// Icon and tint for a stream item.
func activityVisual(_ kind: ActivityKind) -> (symbol: String, tint: TileTint) {
    switch kind {
    case .clipboardSent, .clipboardReceived: ("doc.on.clipboard", .blue)
    case .fileSent, .fileReceived: ("doc.text", .green)
    case .fileFailed: ("exclamationmark.circle", .neutral)
    case .linkSent, .linkReceived: ("link", .blue)
    case .notificationsShown: ("bell", .purple)
    case .callShown, .callStarted: ("phone", .green)
    case .pingSent, .pingReceived: ("wave.3.right", .blue)
    case .findMac, .findPhone: ("location", .blue)
    case .paired: ("laptopcomputer.and.iphone", .purple)
    case .guestStarted: ("timer", .purple)
    case .guestText: ("text.bubble", .blue)
    case .guestEnded: ("timer", .neutral)
    case .clipOfferSent, .clipOfferReceived, .clipPasted: ("doc.on.clipboard", .blue)
    case .clipPasteFailed: ("exclamationmark.circle", .neutral)
    case .folderSent, .folderReceived: ("folder", .green)
    case .folderIncomplete: ("folder.badge.questionmark", .neutral)
    case .updateAutoDone, .updateAutoStartedBy: ("arrow.down.circle", .purple)
    case .updateAutoWaiting: ("hourglass", .neutral)
    case .updateAutoSkipped, .updateAutoFailed: ("exclamationmark.circle", .neutral)
    case .settingsSynced: ("arrow.triangle.2.circlepath", .neutral)
    }
}

/// Clipboard offers take their icon from what was copied.
func activityVisual(_ item: ActivityItem) -> (symbol: String, tint: TileTint) {
    guard item.kind.isClipOffer, item.kind != .clipPasteFailed else { return activityVisual(item.kind) }
    switch item.content {
    case "image": return ("photo", .blue)
    case "file": return ("doc", .green)
    default: return ("doc.on.clipboard", .blue)
    }
}

private struct StreamRowView: View {
    let item: ActivityItem
    let section: DaySection
    let highlighted: Bool
    let showPreviews: Bool
    let now: Date
    /// Alert, file and call rows: the More menu (the ⋯ button), also offered as the context menu.
    var menu: [PopUpMenuItem]? = nil
    var onDismiss: () -> Void = {}
    /// A click: the app's recent alerts, the file, or the Calls window.
    var onOpen: (() -> Void)? = nil
    /// File rows: what a drag takes out.
    var file: (() -> URL?)? = nil
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce
    @Environment(\.snapshotRendering) private var snapshot
    @State private var hovering = false
    /// How far a two-finger swipe has moved the row; negative is left.
    @State private var swipe: CGFloat = 0

    /// A swipe this far to the left dismisses the row.
    static let swipeThreshold: CGFloat = 72

    /// The icon and the words. On rows that open something it is a button: a click, or Space with keyboard navigation.
    @ViewBuilder private var main: some View {
        if let onOpen {
            Button(action: onOpen) { mainContent }
                .buttonStyle(.plain)
                .overlay { if let file, !snapshot { FileRowDrag(file: file, click: onOpen) } }
        } else {
            mainContent
        }
    }

    private var mainContent: some View {
        let visual = activityVisual(item)
        let detail = ActivityText.detail(item, showPreviews: showPreviews)
        return HStack(spacing: 10) {
            IconTile(symbol: visual.symbol, tint: visual.tint, size: 28, corner: 8)
            VStack(alignment: .leading, spacing: 1) {
                Text(ActivityText.title(item, showPreviews: showPreviews))
                    .font(BrandFont.body(13, .medium))
                    .foregroundStyle(c.on)
                    .lineLimit(1)
                if let detail {
                    Text(detail)
                        .font(BrandFont.body(11.5))
                        .foregroundStyle(item.sensitive || item.preview == nil || !showPreviews ? c.on2 : c.on.opacity(0.82))
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 8)
        }
        .contentShape(Rectangle())
    }

    var body: some View {
        HStack(spacing: 10) {
            main
            // The buttons take the time's place while the pointer is over the row, so the row never changes width.
            ZStack(alignment: .trailing) {
                Text(ActivityText.time(item.at, now: now, section: section))
                    .font(BrandFont.body(12))
                    .foregroundStyle(c.on2)
                    .lineLimit(1)
                    .fixedSize()
                    .opacity(hovering ? 0 : 1)
                buttons
                    .opacity(hovering ? 1 : 0)
                    .allowsHitTesting(hovering)
                    .accessibilityHidden(!hovering)
            }
        }
        .padding(.horizontal, 4)
        .frame(height: PanelActivity.rowHeight)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(highlighted || hovering ? c.s2 : Color.clear))
        .contentShape(Rectangle())
        .offset(x: reduce ? 0 : swipe)
        .opacity(swipeOpacity)
        .background(alignment: .trailing) { swipeLabel }
        .onHover { hovering = $0 }
        .background { if !snapshot { TrackpadSwipeReader(onChange: swipeChanged, onEnd: swipeEnded) } }
        .accessibilityElement(children: .combine)
        .accessibilityAction(named: Text(L10n.text("action.dismiss", fallback: "Dismiss")), onDismiss)
        .popUpContextMenu(more: menu != nil) { contextItems }
    }

    private var buttons: some View {
        HStack(spacing: 2) {
            if let menu {
                PopUpMenuButton(items: { menu }) { StreamRowIcon(symbol: "ellipsis") }
                    .help(L10n.text("action.more", fallback: "More"))
                    .accessibilityLabel(L10n.text("action.more", fallback: "More"))
            }
            DismissIconButton(action: onDismiss)
        }
    }

    private var contextItems: [PopUpMenuItem] {
        let dismiss = PopUpMenuItem(title: L10n.text("action.dismiss", fallback: "Dismiss"), symbol: "xmark", action: onDismiss)
        return menu.map { $0 + [.separator, dismiss] } ?? [dismiss]
    }

    /// 0 at rest, 1 once the swipe passes the threshold.
    private var swipeProgress: CGFloat { min(1, max(0, -swipe / Self.swipeThreshold)) }

    /// With Reduce Motion the row stays put and dims once a release would dismiss it.
    private var swipeOpacity: Double {
        if reduce { return swipeProgress >= 1 ? 0.45 : 1 }
        return 1 - 0.4 * Double(swipeProgress)
    }

    /// "Dismiss" under the row's trailing edge, uncovered as the row slides left.
    @ViewBuilder private var swipeLabel: some View {
        if !reduce, swipe < 0 {
            Text(L10n.text("action.dismiss", fallback: "Dismiss"))
                .font(BrandFont.body(12, .semibold))
                .foregroundStyle(swipeProgress >= 1 ? c.on : c.on2)
                .padding(.trailing, 8)
                .opacity(Double(swipeProgress))
                .accessibilityHidden(true)
        }
    }

    private func swipeChanged(_ offset: CGFloat) {
        swipe = min(0, offset)
    }

    private func swipeEnded(_ offset: CGFloat) {
        guard offset <= -Self.swipeThreshold else {
            withAnimation(BrandMotion.animation(BrandMotion.small, reduce: reduce)) { swipe = 0 }
            return
        }
        if reduce {
            onDismiss()
            return
        }
        withAnimation(BrandMotion.animation(BrandMotion.small, reduce: reduce)) { swipe = -StreamPanelView.width }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.18) { onDismiss() }
    }
}

/// × on a stream row, and on the card of a failed transfer.
private struct DismissIconButton: View {
    let action: () -> Void

    var body: some View {
        Button(action: action) { StreamRowIcon(symbol: "xmark") }
            .buttonStyle(PressScaleStyle())
            .help(L10n.text("action.dismiss", fallback: "Dismiss"))
            .accessibilityLabel(L10n.text("action.dismiss", fallback: "Dismiss"))
    }
}

/// The small round buttons a stream row shows under the pointer.
private struct StreamRowIcon: View {
    let symbol: String
    @Environment(\.brand) private var c

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: 11, weight: .semibold))
            .foregroundStyle(c.on2)
            .frame(width: 24, height: 24)
            .background(Circle().fill(c.s1))
            .contentShape(Circle())
    }
}

/// Two-finger horizontal swipes on a trackpad over a row, as in Notification Centre. Scrolls that start vertical pass
/// through, so the list still scrolls; the view takes no clicks. Left out while ImageRenderer draws.
private struct TrackpadSwipeReader: NSViewRepresentable {
    let onChange: (CGFloat) -> Void
    let onEnd: (CGFloat) -> Void

    func makeNSView(context: Context) -> TrackpadSwipeView {
        let view = TrackpadSwipeView()
        view.onChange = onChange
        view.onEnd = onEnd
        return view
    }

    func updateNSView(_ view: TrackpadSwipeView, context: Context) {
        view.onChange = onChange
        view.onEnd = onEnd
    }

    static func dismantleNSView(_ view: TrackpadSwipeView, coordinator: ()) {
        view.stopMonitoring()
    }
}

final class TrackpadSwipeView: NSView {
    var onChange: (CGFloat) -> Void = { _ in }
    var onEnd: (CGFloat) -> Void = { _ in }

    private enum Axis { case undecided, horizontal, vertical }
    /// The gesture over this row; nil when none is.
    private var axis: Axis?
    /// The finger movement so far; negative is left.
    private var offset: CGFloat = 0
    /// The momentum after a swipe is this row's too, never the list's.
    private var swallowMomentum = false
    private var monitor: Any?

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        stopMonitoring()
        guard window != nil else { return }
        monitor = NSEvent.addLocalMonitorForEvents(matching: .scrollWheel) { [weak self] event in
            let consumed = MainActor.assumeIsolated { self?.consumes(event) ?? false }
            return consumed ? nil : event
        }
    }

    func stopMonitoring() {
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
    }

    /// True when the event belongs to this row's swipe, so the list never sees it.
    private func consumes(_ event: NSEvent) -> Bool {
        guard event.window === window, event.hasPreciseScrollingDeltas else { return false }
        if !event.momentumPhase.isEmpty {
            guard swallowMomentum else { return false }
            if event.momentumPhase.contains(.ended) || event.momentumPhase.contains(.cancelled) { swallowMomentum = false }
            return true
        }
        if event.phase.contains(.began) {
            // visibleRect: a row scrolled out of the list never takes a swipe meant for what is drawn there now.
            axis = visibleRect.contains(convert(event.locationInWindow, from: nil)) ? .undecided : nil
            offset = 0
            swallowMomentum = false
        }
        guard var current = axis else { return false }
        let ending = event.phase.contains(.ended) || event.phase.contains(.cancelled)
        if current == .undecided {
            let dx = abs(event.scrollingDeltaX), dy = abs(event.scrollingDeltaY)
            if dx > dy { current = .horizontal } else if dy > dx { current = .vertical }
            axis = current
        }
        guard current == .horizontal else {
            if ending { axis = nil }
            return false
        }
        // Natural scrolling already follows the fingers; otherwise the deltas are the other way round.
        offset += event.isDirectionInvertedFromDevice ? event.scrollingDeltaX : -event.scrollingDeltaX
        if ending {
            axis = nil
            swallowMomentum = true
            onEnd(offset)
        } else {
            onChange(offset)
        }
        return true
    }
}

// MARK: - Media

/// What plays on every device (MediaCard.swift), and the call marked on this Mac while there is one.
struct PanelMedia: View {
    let model: PanelModel
    let actions: PanelActions

    var body: some View {
        if model.hasMedia {
            VStack(spacing: 8) {
                if let card = model.mediaCard { MediaCard(state: card, actions: actions.media) }
                if model.callMediaManual {
                    CallMarkPanelRow { actions.setManualCall(false) }
                        .padding(.horizontal, 4)
                }
            }
        }
    }
}

// MARK: - Dock

enum PanelDockItem: CaseIterable { case messages, calls, clipboard, transfers, tray }

/// The way into Bridgey's windows. What is off or cannot be used now has no button; the rest share the width.
struct PanelDock: View {
    let model: PanelModel
    let actions: PanelActions
    @Environment(\.brand) private var c

    static let height: CGFloat = 54

    var body: some View {
        let items = model.dockItems
        if !items.isEmpty {
            HStack(spacing: 0) {
                ForEach(items, id: \.self) { button($0) }
            }
            .padding(.horizontal, 4)
            .frame(height: Self.height)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(c.s2))
        }
    }

    @ViewBuilder private func button(_ item: PanelDockItem) -> some View {
        switch item {
        case .messages:
            let unread = model.messagesUnread ?? 0
            PanelDockButton(symbol: "message", title: L10n.text("sms.window", fallback: "Messages"),
                            help: L10n.text("sms.entry.help", fallback: "Read and answer your phone\u{2019}s texts"),
                            news: unread > 0 ? String(format: L10n.text("sms.unreadCount", fallback: "%d unread"), unread) : nil,
                            action: actions.openMessages)
        case .calls:
            PanelDockButton(symbol: "phone", title: L10n.text("calls.window", fallback: "Calls"),
                            help: L10n.text("calls.entry.help", fallback: "Call through your phone from this Mac"),
                            menu: CallMark.menu(enabled: model.callMediaEnabled, active: model.callMediaManual, set: actions.setManualCall),
                            action: actions.openCalls)
        case .clipboard:
            PanelDockButton(symbol: "doc.on.clipboard", title: L10n.text("dock.clipboard", fallback: "Clipboard"),
                            help: L10n.text("dock.clipboard.help", fallback: "Text and images from the last 7 days"), action: actions.openClipboardHistory)
        case .transfers:
            PanelDockButton(symbol: "arrow.up.arrow.down", title: L10n.text("transfers.window.title", fallback: "Transfers"),
                            help: L10n.text("history.entry.help", fallback: "Every file sent and received"),
                            news: model.transfers.contains(where: \.active) ? L10n.text("dock.transfers.moving", fallback: "Files are moving") : nil,
                            action: actions.showTransfers)
        case .tray:
            PanelDockButton(symbol: "tray", title: L10n.text("tray.title", fallback: "Tray"),
                            help: L10n.text("tray.subtitle.empty", fallback: "Collect now, send together"), action: actions.openTray)
        }
    }
}

private struct PanelDockButton: View {
    let symbol: String
    let title: String
    let help: String
    /// Shows a dot; VoiceOver says it in words.
    var news: String? = nil
    /// Opens with a right-click, or with the button held down.
    var menu: [PopUpMenuItem] = []
    let action: () -> Void
    @Environment(\.brand) private var c

    var body: some View {
        button
            .help(help)
            .accessibilityLabel(title)
            .accessibilityValue(news ?? "")
    }

    @ViewBuilder private var button: some View {
        if menu.isEmpty {
            Button(action: action) { face }.buttonStyle(PressScaleStyle())
        } else {
            HoldMenuButton(action: action, items: { menu }) { face }
        }
    }

    private var face: some View {
        VStack(spacing: 4) {
            Image(systemName: symbol)
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(c.tbi)
                .frame(height: 18)
                .overlay(alignment: .topTrailing) {
                    if news != nil { Circle().fill(c.pri).frame(width: 6, height: 6).offset(x: 5, y: -1) }
                }
            Text(title)
                .font(BrandFont.body(11, .medium))
                .foregroundStyle(c.on)
                .lineLimit(1)
                .minimumScaleFactor(0.8)
        }
        .padding(.horizontal, 2)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .contentShape(Rectangle())
    }
}

// MARK: - Send bar

/// The main action: send what is on the clipboard, or drop a file on the bar. The + sends something else.
struct PanelSend: View {
    let model: PanelModel
    let actions: PanelActions
    @State private var targeted = false
    @Environment(\.brand) private var c
    @Environment(\.snapshotRendering) private var snapshot

    static let height: CGFloat = 52

    var body: some View {
        HStack(spacing: 10) {
            more
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 8) {
                    Text(label)
                        .font(BrandFont.body(11))
                        .foregroundStyle(c.on2)
                        // Status lines and Russian run long: a second line rather than a cut-off sentence.
                        .lineLimit(2)
                        .fixedSize(horizontal: false, vertical: true)
                    if model.status != nil, model.statusHasUndo {
                        Button(L10n.text("drop.toast.undo", fallback: "Undo"), action: actions.undoStatus)
                            .buttonStyle(.plain)
                            .font(BrandFont.body(11, .semibold))
                            .foregroundStyle(c.tbi)
                            .fixedSize()
                    }
                }
                Text(line)
                    .font(BrandFont.body(13, .medium))
                    .foregroundStyle(model.clipboardLine == nil || model.clipboardHidden ? c.on2 : c.on)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button(action: actions.sendClipboard) {
                Circle()
                    .fill(BrandPalette.aurora)
                    .frame(width: 40, height: 40)
                    .overlay(
                        Image(systemName: "paperplane.fill")
                            .font(.system(size: 16, weight: .semibold))
                            .foregroundStyle(BrandPalette.midnight)
                    )
                    .opacity(canSendClipboard ? 1 : 0.4)
            }
            .buttonStyle(PressScaleStyle())
            .disabled(!canSendClipboard)
            .help(L10n.text("send.help", fallback: "Send the clipboard"))
            .accessibilityLabel(L10n.text("send.label", fallback: "Send clipboard"))
        }
        .padding(.horizontal, 6)
        .frame(height: Self.height)
        .background(Capsule().fill(c.s2))
        .overlay(Capsule().strokeBorder(targeted ? c.pri : Color.clear, lineWidth: 2))
        .modifier(FileDrop(enabled: !snapshot) { urls in
            guard canDrop, !urls.isEmpty else { return false }
            return actions.dropFiles(urls)
        } targeted: { targeted = $0 && canDrop })
    }

    private var more: some View {
        let label = L10n.text("panel.send.more", fallback: "Send something else")
        return PopUpMenuButton(items: { menu }) {
            Circle()
                .fill(c.s4)
                .frame(width: 36, height: 36)
                .overlay(
                    Image(systemName: "plus")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(c.on)
                )
                .contentShape(Circle())
                .opacity(menu.contains(where: \.enabled) ? 1 : 0.4)
        }
        .disabled(!menu.contains(where: \.enabled))
        .help(label)
        .accessibilityLabel(label)
    }

    private var menu: [PopUpMenuItem] {
        let links = model.isConnected && model.available.contains(.links)
        var items = [
            PopUpMenuItem(title: L10n.text("transfers.window.send", fallback: "Send Files\u{2026}"), symbol: "doc",
                          enabled: canDrop || model.hasSendTargets,
                          action: actions.chooseFile),
            PopUpMenuItem(title: L10n.text("quick.link.copied", fallback: "Send the Copied Link"), symbol: "link", enabled: links, action: actions.sendLink),
            PopUpMenuItem(title: model.browserName.map { String(format: L10n.text("quick.link.tab", fallback: "Send the Current %@ Tab"), $0) }
                              ?? L10n.text("quick.link.tab.none", fallback: "Send the Current Browser Tab"),
                          symbol: "safari", enabled: links && model.browserName != nil, action: actions.sendBrowserTab),
        ]
        // The Calls window dials any number; without it, the copied number is the one Bridgey can call.
        if model.isConnected, !model.callsAvailable, model.available.contains(.calls) {
            items.append(PopUpMenuItem(title: L10n.text("panel.send.callCopied", fallback: "Call the Copied Number"), symbol: "phone", action: actions.call))
        }
        return items
    }

    private var canSendClipboard: Bool { model.isConnected && model.available.contains(.clipboard) && model.clipboardLine != nil }
    private var canDrop: Bool { model.isConnected && model.available.contains(.files) }

    private var label: String {
        if let status = model.status { return status }
        guard let name = model.connectedName else {
            return model.rings.contains(where: \.trusted)
                ? L10n.text("send.connect", fallback: "Connect a device to send")
                : L10n.text("send.pair", fallback: "Pair a device to send")
        }
        if !model.available.contains(.clipboard) && !model.available.contains(.files) {
            return String(format: L10n.text("send.off", fallback: "Sending is off for %@"), name)
        }
        if model.hasChoiceOfTarget { return String(format: L10n.text("panel.sendTo", fallback: "Send to %@"), name) }
        if model.autoClipboard {
            return model.available.contains(.files)
                ? L10n.text("send.hint.auto", fallback: "Copies send automatically, or drop files or folders")
                : L10n.text("send.hint.autoOnly", fallback: "Copies send automatically")
        }
        return model.available.contains(.files)
            ? L10n.text("send.hint", fallback: "Clipboard, or drop files or folders")
            : L10n.text("send.hint.clipboard", fallback: "Clipboard")
    }

    private var line: String {
        if model.clipboardHidden { return L10n.text("send.hidden", fallback: "Hidden (password)") }
        return model.clipboardLine ?? L10n.text("send.empty", fallback: "Nothing copied yet")
    }
}

/// Accepts dropped files; left out while ImageRenderer draws (it cannot draw drop targets).
private struct FileDrop: ViewModifier {
    let enabled: Bool
    let perform: ([URL]) -> Bool
    let targeted: (Bool) -> Void

    func body(content: Content) -> some View {
        if enabled {
            content.dropDestination(for: URL.self) { urls, _ in perform(urls) } isTargeted: { targeted($0) }
        } else {
            content
        }
    }
}
