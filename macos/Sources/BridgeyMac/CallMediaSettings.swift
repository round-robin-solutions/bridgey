import SwiftUI

extension CallMediaMode {
    var title: String {
        switch self {
        case .pauseThenMute: L10n.text("callMedia.mode.pauseMute", fallback: "Pause, then mute what cannot pause")
        case .pauseOnly: L10n.text("callMedia.mode.pause", fallback: "Pause only")
        case .muteOnly: L10n.text("callMedia.mode.mute", fallback: "Mute only")
        }
    }
}

extension CallMediaRestoration {
    /// Temporary Mac mutes always release at call end. Keep the old stored key readable,
    /// but do not offer two choices with the same sound-only behavior.
    static let macChoices: [CallMediaRestoration] = [.restoreAndResume, .restoreSound]
    var title: String {
        switch self {
        case .restoreAndResume: L10n.text("callMedia.restore.resume", fallback: "Restore sound and resume playback")
        case .restoreSound: L10n.text("callMedia.restore.sound", fallback: "Restore sound, leave playback paused")
        case .leaveAsIs: L10n.text("callMedia.restore.macManual", fallback: "Restore sound, resume playback manually")
        }
    }
}

struct CallMediaSettingsCard: View {
    let model: SettingsModel
    let actions: SettingsActions
    @Environment(\.brand) private var c

    private var enabled: Bool { model.globalFeatures[.callQuiet] == true }
    private var devices: [TrustedDeviceInfo] { model.trustedDevices.filter { !model.restrictedDevices.contains($0.id) } }

    var body: some View {
        FeatureCard(card: .callQuiet, detail: BridgeyFeature.callQuiet.subtitle, toggle: featureToggle(.callQuiet, model, actions),
                    footnote: L10n.text("callMedia.limits", fallback: "Allow each device in Devices. Music and Spotify have independent controls; other apps may be limited. Call audio is protected. Mac calls without an integration use the manual mark below.")) {
            SettingsRow(title: L10n.text("callMedia.mode", fallback: "During a call")) {
                ChoiceButton(value: model.callMediaMode.title) {
                    CallMediaMode.allCases.map { mode in
                        PopUpMenuItem(title: mode.title, checked: mode == model.callMediaMode) { actions.setCallMediaMode(mode) }
                    }
                }
            }.disabled(!enabled)
            Text(L10n.text("callMedia.audioAccess", fallback: "Mac muting needs macOS 14.2 or later and System Audio Recording access. Audio stays in memory and is discarded; nothing is recorded or sent."))
                .font(BrandFont.body(12)).foregroundStyle(c.on2).fixedSize(horizontal: false, vertical: true)
                .padding(.bottom, 8)
            SettingsRow(title: L10n.text("callMedia.restore", fallback: "After the last call"),
                        subtitle: L10n.text("callMedia.ownership", fallback: "Only changes made by Bridgey are restored. Later playback, volume and output choices stay yours.")) {
                let chosen: CallMediaRestoration = model.callMediaRestoration == .leaveAsIs ? .restoreSound : model.callMediaRestoration
                ChoiceButton(value: chosen.title) {
                    CallMediaRestoration.macChoices.map { choice in
                        PopUpMenuItem(title: choice.title, checked: choice == chosen) { actions.setCallMediaRestoration(choice) }
                    }
                }
            }.disabled(!enabled)
            DeviceChoicesRow(feature: SettingsCardID.callQuiet.title, chips: DeviceChoices.callQuiet(model, actions))
        } more: {
            SettingsRow(title: L10n.text("callMedia.manual", fallback: "This Mac's call status"),
                        subtitle: L10n.text("callMedia.manual.detail", fallback: "A manual mark for FaceTime, Zoom or browser calls. It never answers or ends an actual call.")) {
                Button(model.callMediaManual ? L10n.text("callMedia.offCall", fallback: "I'm off the call") : L10n.text("callMedia.onCall", fallback: "I'm on a call")) {
                    actions.setManualCall(!model.callMediaManual)
                }.buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
            }.disabled(!enabled)
            if !devices.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(devices) { device in
                        Text(device.name + ": " + (model.callMediaStatuses[device.id] ?? L10n.text("callMedia.waiting", fallback: "Waiting for its playback result")))
                            .font(BrandFont.body(12))
                            .foregroundStyle(c.on2)
                    }
                }.padding(.vertical, 8).settingsSearchSkip()
            }
            if !model.callMediaRecovery.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(model.callMediaRecovery) { item in
                        Label(item.temporaryMute ? String(format: L10n.text("callMedia.recovery.temporary",
                            fallback: "Bridgey could not finish sound recovery for %@. Try Restore sound."), item.appName) :
                            String(format: L10n.text("callMedia.recovery", fallback: "Open %@, restore its volume (previously %d%%), then check sound recovery or retry Reset Everything."),
                                     item.appName, item.originalVolume), systemImage: "exclamationmark.triangle")
                            .font(BrandFont.body(12)).foregroundStyle(c.warn)
                    }
                    Button(L10n.text("callMedia.recovery.check", fallback: "Check sound recovery"), action: actions.checkCallMediaRecovery)
                        .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                }.padding(.vertical, 6).settingsSearchSkip()
            }
            if model.callMediaCanRestoreSound {
                SettingsRow(title: L10n.text("callMedia.restore.backup", fallback: "Restore sound"),
                    subtitle: L10n.text("callMedia.restore.backup.detail", fallback: "Remove Bridgey's temporary mute without starting playback. This also works during a call.")) {
                    Button(L10n.text("callMedia.restore.backup", fallback: "Restore sound"), action: actions.restoreCallMediaSound)
                        .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
                }
            }
        }
    }
}

/// The mark for a call on this Mac itself (FaceTime, Zoom, a browser), as the menus offer it.
enum CallMark {
    /// Only while Quiet media during calls is on; checked while a call is marked, and then it takes the mark away.
    static func menu(enabled: Bool, active: Bool, set: @escaping (Bool) -> Void) -> [PopUpMenuItem] {
        guard enabled else { return [] }
        return [PopUpMenuItem(title: L10n.text("callMedia.menu", fallback: "I'm on a Call"), checked: active) { set(!active) }]
    }
}

/// While a call is marked, the panel says so and ends the mark.
struct CallMarkPanelRow: View {
    let end: () -> Void
    @Environment(\.brand) private var c

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "phone.fill").foregroundStyle(c.on2).accessibilityHidden(true)
            Text(L10n.text("callMedia.marked", fallback: "On a call"))
                .font(BrandFont.body(12)).foregroundStyle(c.on2)
            Spacer(minLength: 6)
            Button(L10n.text("callMedia.marked.end", fallback: "End"), action: end)
                .buttonStyle(PillButtonStyle(kind: .tonal, height: 28))
        }
        .frame(minHeight: 38)
        .help(L10n.text("callMedia.manual.detail", fallback: "A manual mark for FaceTime, Zoom or browser calls. It never answers or ends an actual call."))
    }
}
