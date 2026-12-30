import ReplayKit
import SwiftUI

/// Shares this screen with one device: iOS's own picker starts it, and while it runs this says who sees the screen.
struct ShareScreenView: View {
    let deviceID: String
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var share: ShareScreenModel
    @Environment(\.dismiss) private var dismiss
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    private var device: DeviceItem? { model.device(deviceID) }
    private var running: Bool { share.current?.deviceID == deviceID }

    var body: some View {
        NavigationStack {
            VStack(spacing: 20) {
                Spacer(minLength: 0)
                DeviceRingView(state: running ? .connected : .offline, platform: device?.platform, size: 96)
                if let text = running ? share.line : share.ending {
                    Text(text)
                        .font(.body)
                        .foregroundStyle(running ? c.on : c.warn)
                        .multilineTextAlignment(.center)
                        .transition(BrandMotion.arrival(reduce: reduce))
                        .accessibilityIdentifier("share.status")
                }
                Spacer(minLength: 0)
                if running {
                    Button("Stop sharing") { share.stop() }
                        .buttonStyle(PillButtonStyle(kind: .danger, fill: true))
                        .accessibilityIdentifier("share.stop")
                } else if let device {
                    BroadcastButton { share.prepare(device) }
                }
            }
            .padding(24)
            .frame(maxWidth: 480)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(c.bg.ignoresSafeArea())
            .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: share.current?.phase)
            .navigationTitle("Share screen with \(device?.name ?? "")")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
        }
        .presentationDetents([.medium, .large])
    }
}

/// iOS starts a broadcast only from its own button, so that button lies over ours and takes the tap.
private struct BroadcastButton: View {
    let prepare: () -> Void

    var body: some View {
        Button("Start sharing") {}
            .buttonStyle(PillButtonStyle(kind: .gradient, fill: true))
            .allowsHitTesting(false)
            .accessibilityHidden(true)
            .overlay { BroadcastPicker(prepare: prepare) }
    }
}

private struct BroadcastPicker: UIViewRepresentable {
    let prepare: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator(prepare) }

    func makeUIView(context: Context) -> RPSystemBroadcastPickerView {
        let picker = RPSystemBroadcastPickerView(frame: CGRect(x: 0, y: 0, width: 200, height: 48))
        picker.preferredExtension = Edition.broadcastExtensionID
        picker.showsMicrophoneButton = false
        picker.backgroundColor = .clear
        if let button = picker.subviews.compactMap({ $0 as? UIButton }).first {
            button.setImage(nil, for: .normal)
            button.frame = picker.bounds
            button.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            button.accessibilityLabel = String(localized: "Start sharing")
            button.accessibilityIdentifier = "share.start"
            // The extension reads who may see the screen, so that is written before iOS starts it.
            button.addTarget(context.coordinator, action: #selector(Coordinator.pressed), for: .touchDown)
            button.addTarget(context.coordinator, action: #selector(Coordinator.pressed), for: .primaryActionTriggered)
        }
        return picker
    }

    func updateUIView(_ picker: RPSystemBroadcastPickerView, context: Context) { context.coordinator.prepare = prepare }

    final class Coordinator: NSObject {
        var prepare: () -> Void
        init(_ prepare: @escaping () -> Void) { self.prepare = prepare }
        @objc func pressed() { prepare() }
    }
}

/// On the home: a device that asks to see this screen, and the share that runs.
struct ShareCards: View {
    @EnvironmentObject private var share: ShareScreenModel
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        Group {
            if let line = share.line {
                CardShell {
                    HStack(spacing: 12) {
                        IconTile(symbol: "rectangle.inset.filled.and.person.filled", tint: .purple)
                        Text(line).font(.body.weight(.semibold)).foregroundStyle(c.on).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                        Button("Stop") { share.stop() }
                            .buttonStyle(PillButtonStyle(kind: .danger))
                            .accessibilityLabel("Stop sharing")
                            .accessibilityIdentifier("share.card.stop")
                    }
                }
                .transition(BrandMotion.arrival(reduce: reduce))
            }
            ForEach(share.asks) { ask in
                CardShell {
                    HStack(spacing: 12) {
                        IconTile(symbol: "rectangle.on.rectangle", tint: .purple)
                        Text("\(ask.deviceName) wants to see this screen")
                            .font(.body.weight(.semibold)).foregroundStyle(c.on).fixedSize(horizontal: false, vertical: true)
                    }
                    HStack(spacing: 8) {
                        Button("Share screen") { share.open(ask.deviceID) }
                            .buttonStyle(PillButtonStyle(kind: .gradient))
                            .accessibilityIdentifier("share.ask.share")
                        Button("Not now") { share.decline(ask) }
                            .buttonStyle(PillButtonStyle(kind: .outline))
                            .accessibilityIdentifier("share.ask.decline")
                    }
                }
                .transition(BrandMotion.arrival(reduce: reduce))
            }
        }
        .animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce), value: share.asks)
        .animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce), value: share.current?.phase)
    }
}
