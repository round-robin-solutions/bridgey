import SwiftUI

/// Connect away from home: the state line under the switch.
func connectStatusText(_ display: ConnectDisplay, enabled: Bool) -> String {
    if !display.available { return L10n.text("connect.status.unavailable", fallback: "Not available in this build") }
    if !enabled { return L10n.text("connect.status.off", fallback: "Off") }
    if !display.running { return L10n.text("connect.status.starting", fallback: "Starting\u{2026}") }
    switch display.presence {
    case "online": return L10n.text("connect.status.online", fallback: "On. Your devices can reach this Mac from other networks.")
    case "disabled": return L10n.text("connect.status.noService", fallback: "This build has no Round Robin service")
    case "unreachable": return L10n.text("connect.status.unreachable", fallback: "The Round Robin service can\u{2019}t be reached")
    default: return L10n.text("connect.status.connecting", fallback: "Connecting\u{2026}")
    }
}

/// The row shows only while something is in the way: off and online are what the switch already says.
func connectNeedsStatus(_ display: ConnectDisplay, enabled: Bool) -> Bool {
    !display.available || (enabled && !(display.running && display.presence == "online"))
}

/// Devices > Connect away from home (docs/connect-anywhere.md, section 12.1): the switch, its status while it is not up, then in More
/// options the identity reset and, in test builds, the service address and relay only.
struct ConnectAwayCard: View {
    let model: SettingsModel
    let actions: SettingsActions
    @State private var controlURL = ""

    var body: some View {
        FeatureCard(card: .away,
                    detail: L10n.text("connect.detail", fallback: "Encrypted data may pass through a Round Robin relay"),
                    toggle: CardToggle(title: SettingsPane.away.title, isOn: model.connectAway && model.connect.available,
                                       enabled: model.connect.available, set: actions.setConnectAway)) {
            if connectNeedsStatus(model.connect, enabled: model.connectAway) {
                SettingsRow(title: L10n.text("connect.status", fallback: "Status"), subtitle: connectStatusText(model.connect, enabled: model.connectAway)) { EmptyView() }
            }
        } more: {
            SettingsRow(title: L10n.text("connect.reset", fallback: "Reset away-from-home identity")) {
                Button(L10n.text("connect.reset.action", fallback: "Reset")) { actions.resetConnectIdentity() }
                    .buttonStyle(PillButtonStyle(kind: .outline, height: 28))
                    .disabled(!model.connect.running)
            }
            if model.connect.debug {
                SettingsCard(title: L10n.text("connect.debug", fallback: "Testing")) {
                    SettingsRow(title: L10n.text("connect.debug.url", fallback: "Service address"), subtitle: nil, divider: false) {
                        TextField("wss://", text: $controlURL)
                            .textFieldStyle(.roundedBorder)
                            .frame(width: 280)
                            .onSubmit { actions.setConnectControlURL(controlURL) }
                    }
                    SettingsToggle(title: L10n.text("connect.debug.relayOnly", fallback: "Relay only"),
                                   isOn: model.connect.relayOnly, set: actions.setConnectRelayOnly)
                }
                .onAppear { controlURL = model.connect.controlURL }
            }
        }
    }
}

/// Status is read from the official client, never inferred from installation or a generic VPN.
func tailscaleStatusText(_ display: TailscaleSetupDisplay) -> String {
    switch display.state {
    case .checking: return L10n.text("tailscale.status.checking", fallback: "Checking Tailscale…")
    case .notInstalled: return L10n.text("tailscale.status.notInstalled", fallback: "Set up Tailscale")
    case .needsLogin: return L10n.text("tailscale.status.needsLogin", fallback: "Sign in to Tailscale")
    case .stopped: return L10n.text("tailscale.status.stopped", fallback: "Tailscale is disconnected")
    case .needsApproval: return L10n.text("tailscale.status.needsApproval", fallback: "Waiting for device approval")
    case .starting: return L10n.text("tailscale.status.starting", fallback: "Tailscale is connecting…")
    case .running: return L10n.text("tailscale.status.running", fallback: "Tailscale is connected")
    case .unavailable: return L10n.text("tailscale.status.unavailable", fallback: "Couldn’t check Tailscale")
    }
}

struct TailscaleSetupCard: View {
    let display: TailscaleSetupDisplay
    let actions: SettingsActions
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduceMotion

    var body: some View {
        FeatureCard(card: .tailscale, headerAnchor: "Tailscale") {
            HStack(spacing: 8) {
                Text(tailscaleStatusText(display))
                    .font(BrandFont.body(13, .medium))
                    .foregroundStyle(c.on)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityIdentifier("tailscale-status")
                    .contentTransition(.opacity)
                    .animation(reduceMotion ? nil : .easeOut(duration: 0.12), value: display.state)
                Button(L10n.text("tailscale.action.check", fallback: "Check again"), action: actions.checkTailscale)
                    .buttonStyle(PillButtonStyle(kind: .outline, height: 28))
                    .disabled(display.refreshing)
                    .accessibilityIdentifier("tailscale-check")
                Button(primaryTitle, action: actions.openTailscaleSetup)
                    .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                    .disabled(display.state == .checking)
                    .accessibilityIdentifier("tailscale-open")
            }
            .padding(.vertical, 8)
            .frame(minHeight: 44)
            .frame(maxWidth: .infinity, alignment: .leading)
            .overlay(alignment: .top) { Rectangle().fill(c.olv).frame(height: 1) }
        }
    }

    private var primaryTitle: String { tailscaleActionTitle(display) }
}

/// What the one button does: it opens the app, the command line's guide, or the download.
func tailscaleActionTitle(_ display: TailscaleSetupDisplay) -> String {
    if display.hasApplication { return L10n.text("tailscale.action.open", fallback: "Open Tailscale") }
    if display.hasCommandLine { return L10n.text("tailscale.action.help", fallback: "Setup guide") }
    return L10n.text("tailscale.action.install", fallback: "Get Tailscale")
}

/// "Same Wi-Fi", "Private network", "Direct" or "Relay (Mumbai)" next to a connected device.
struct RouteChip: View {
    let text: String
    @Environment(\.brand) private var c

    var body: some View {
        Text(text)
            .font(BrandFont.body(11, .semibold))
            .foregroundStyle(c.tbi)
            .lineLimit(1)
            .padding(.horizontal, 8)
            .frame(height: 22)
            .background(Capsule().fill(c.tb))
            .fixedSize()
            .accessibilityLabel(String(format: L10n.text("connect.route.accessibility", fallback: "Connected through %@"), text))
    }
}
