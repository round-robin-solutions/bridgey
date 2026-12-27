import AppKit
import SwiftUI

/*
 * The media card: what plays on every device, with its controls (MediaDevices.swift keeps the state). It fills the
 * width it is given and draws from a plain state, so any layout can place it and screenshots can render it. A control
 * the player does not have is not shown. The position moves once a second while the panel is open, never per frame.
 */

struct MediaCard: View {
    let state: MediaCardState
    let actions: MediaCardActions
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce
    @Environment(\.snapshotRendering) private var snapshot

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let source = state.shown {
                if state.sources.count > 1 { chips(shown: source.id) }
                MediaCardPlayer(source: source, live: state.live, send: { actions.send($0, source.id) })
                    // Another device is another player: a drag on the old one must not end on the new one.
                    .id(source.id)
                    .transition(.opacity)
            } else {
                ForEach(state.notes) { note in
                    MediaCardNoteRow(note: note, dismiss: { actions.dismissNote(note.id) })
                }
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 18, style: .continuous).fill(c.s2))
        .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: state.shown?.id)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(L10n.text("settings.card.media", fallback: "Media"))
    }

    @MainActor @ViewBuilder private func chips(shown: String) -> some View {
        if snapshot {
            chipRow(shown: shown).frame(maxWidth: .infinity, alignment: .leading).clipped()
        } else {
            ScrollView(.horizontal, showsIndicators: false) { chipRow(shown: shown) }
        }
    }

    @MainActor private func chipRow(shown: String) -> some View {
        HStack(spacing: 6) {
            ForEach(state.sources) { source in
                chip(source, selected: source.id == shown)
            }
        }
    }

    @MainActor private func chip(_ source: MediaCardSource, selected: Bool) -> MediaCardChip {
        // Only this Mac's chip has a menu: its player.
        let players: (() -> [PopUpMenuItem])? = source.id == MediaDevices.thisMac ? { playerItems() } : nil
        return MediaCardChip(source: source, selected: selected, players: players, select: { actions.select(source.id) })
    }

    /// This Mac's player: Automatic, Music, Spotify or another app (also in Settings).
    private func playerItems() -> [PopUpMenuItem] {
        state.choices.map { player in
            PopUpMenuItem(title: player.menuTitle, checked: player == state.player) { actions.setPlayer(player) }
        }
    }
}

/// A device on the card: its picture and name. This Mac's also has the menu of its player.
private struct MediaCardChip: View {
    let source: MediaCardSource
    let selected: Bool
    let players: (() -> [PopUpMenuItem])?
    let select: () -> Void
    @Environment(\.brand) private var c
    private static let nameLimit = 20

    var body: some View {
        HStack(spacing: 0) {
            Button(action: select) {
                HStack(spacing: 5) {
                    Image(systemName: DeviceRingView(state: .connected, platform: source.platform).symbol)
                        .font(.system(size: 11, weight: .medium))
                    Text(name)
                        .font(BrandFont.body(11, .medium))
                        .lineLimit(1)
                        .fixedSize()
                }
                .padding(.leading, 9)
                .padding(.trailing, players == nil ? 10 : 4)
                .frame(height: 24)
                .contentShape(Rectangle())
            }
            .buttonStyle(PressScaleStyle())
            .help(source.name)
            .accessibilityLabel(source.name)
            .accessibilityAddTraits(selected ? .isSelected : [])
            if let players {
                let label = L10n.text("media.card.player", fallback: "Player on this Mac")
                PopUpMenuButton(items: players) {
                    Image(systemName: "chevron.down")
                        .font(.system(size: 8, weight: .semibold))
                        .frame(width: 20, height: 24)
                        .contentShape(Rectangle())
                }
                .help(label)
                .accessibilityLabel(label)
            }
        }
        .foregroundStyle(selected ? c.on : c.on2)
        .background(Capsule().fill(selected ? c.tb : c.s3))
    }

    private var name: String {
        source.name.count > Self.nameLimit ? String(source.name.prefix(Self.nameLimit - 1)) + "\u{2026}" : source.name
    }
}

/// One device's track, position and controls.
private struct MediaCardPlayer: View {
    let source: MediaCardSource
    let live: Bool
    let send: (MediaAction) -> Void
    /// Where a drag is, 0 to 1; nil when nobody drags.
    @State private var seeking: Double?
    @State private var turning: Double?
    @Environment(\.brand) private var c

    private var state: MediaDeviceState { source.state }

    var body: some View {
        VStack(spacing: 8) {
            track
            // A live stream has no length: no bar and no times.
            if state.duration > 0 {
                if live, state.playing {
                    TimelineView(.periodic(from: state.at, by: 1)) { context in seekRow(now: context.date) }
                } else {
                    seekRow(now: Date())
                }
            }
            if !state.controls.isDisjoint(with: ["toggle", "next", "previous", "volume"]) { controls }
        }
        .onChange(of: source.failed) { failed in
            guard failed else { return }
            NSAccessibility.post(element: NSApplication.shared, notification: .announcementRequested, userInfo: [.announcement: failure])
        }
    }

    private var title: String { state.title.isEmpty ? state.player : state.title }
    private var failure: String { String(format: L10n.text("media.card.failed", fallback: "%@ did not do that"), source.name) }
    private var subtitle: String {
        [state.artist, state.title.isEmpty ? "" : state.player].filter { !$0.isEmpty }.joined(separator: " \u{00B7} ")
    }

    private var track: some View {
        HStack(spacing: 11) {
            artwork
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .font(BrandFont.body(14, .semibold))
                    .foregroundStyle(c.on)
                    .lineLimit(1)
                    .help(title)
                if source.failed || !subtitle.isEmpty {
                    Text(source.failed ? failure : subtitle)
                        .font(BrandFont.body(12))
                        .foregroundStyle(source.failed ? c.warn : c.on2)
                        .lineLimit(1)
                        .help(source.failed ? failure : subtitle)
                }
            }
            Spacer(minLength: 0)
        }
        .accessibilityElement(children: .combine)
    }

    @ViewBuilder private var artwork: some View {
        if let picture = state.artwork {
            Image(nsImage: picture.image)
                .resizable()
                .scaledToFill()
                .frame(width: 48, height: 48)
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .accessibilityHidden(true)
        } else {
            IconTile(symbol: "music.note", tint: .purple, size: 48, corner: 10)
        }
    }

    private func seekRow(now: Date) -> some View {
        let length = Double(state.duration)
        let seconds = seeking.map { $0 * length } ?? state.position(at: now)
        return HStack(spacing: 8) {
            time(seconds)
            MediaBar(fraction: seconds / length, fill: c.pri, enabled: state.allows("seek"),
                     label: L10n.text("media.card.position", fallback: "Position"),
                     value: String(format: L10n.text("media.card.position.value", fallback: "%1$@ of %2$@"),
                                   MediaTime.spoken(seconds), MediaTime.spoken(length)),
                     drag: { seeking = $0 },
                     commit: { send(.seek(Int(($0 * length).rounded()))); seeking = nil },
                     step: { send(.seek(Int(state.position(at: Date())) + $0 * 10)) })
            time(length)
        }
    }

    private func time(_ seconds: Double) -> some View {
        Text(MediaTime.text(seconds))
            .font(BrandFont.body(11).monospacedDigit())
            .foregroundStyle(c.on2)
            .fixedSize()
            // The bar says both.
            .accessibilityHidden(true)
    }

    private var controls: some View {
        ZStack {
            if state.allows("volume") {
                HStack(spacing: 0) {
                    volume
                    Spacer(minLength: 0)
                }
            }
            HStack(spacing: 8) {
                if state.allows("previous") {
                    button("backward.end.fill", L10n.text("media.card.previous", fallback: "Previous track")) { send(.previous) }
                }
                if state.allows("toggle") { playButton }
                if state.allows("next") {
                    button("forward.end.fill", L10n.text("media.card.next", fallback: "Next track")) { send(.next) }
                }
            }
        }
        .frame(height: 38)
        .frame(maxWidth: .infinity)
    }

    private var playButton: some View {
        let label = state.playing ? L10n.text("media.card.pause", fallback: "Pause") : L10n.text("media.card.play", fallback: "Play")
        return Button { send(.toggle) } label: {
            Circle()
                .fill(BrandPalette.aurora)
                .frame(width: 38, height: 38)
                .overlay(
                    Image(systemName: state.playing ? "pause.fill" : "play.fill")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(BrandPalette.midnight)
                )
                .contentShape(Circle())
        }
        .buttonStyle(PressScaleStyle())
        .help(label)
        .accessibilityLabel(label)
    }

    private func button(_ symbol: String, _ label: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(c.on)
                .frame(width: 32, height: 32)
                .contentShape(Rectangle())
        }
        .buttonStyle(PressScaleStyle())
        .help(label)
        .accessibilityLabel(label)
    }

    private var volume: some View {
        let percent = turning.map { Int(($0 * 100).rounded()) } ?? state.volume
        return HStack(spacing: 6) {
            Image(systemName: percent == 0 ? "speaker.slash.fill" : "speaker.wave.2.fill")
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(c.on2)
                .frame(width: 17)
                .accessibilityHidden(true)
            MediaBar(fraction: Double(percent) / 100, fill: c.on2, enabled: true,
                     label: L10n.text("media.card.volume", fallback: "Volume"),
                     value: String(format: L10n.text("progress.percent", fallback: "%d%%"), percent),
                     drag: { turning = $0 },
                     commit: { send(.volume(Int(($0 * 100).rounded()))); turning = nil },
                     step: { send(.volume(min(max(state.volume + $0 * 5, 0), 100))) })
                .frame(width: 52)
        }
    }
}

/// A thin bar for the position and the volume: a click, a drag, the arrow keys and VoiceOver change it.
private struct MediaBar: View {
    let fraction: Double
    let fill: Color
    /// Off: it only shows the value.
    let enabled: Bool
    let label: String
    let value: String
    let drag: (Double) -> Void
    let commit: (Double) -> Void
    /// One step down (-1) or up (1).
    let step: (Int) -> Void
    @State private var hovering = false
    @FocusState private var focused: Bool
    @Environment(\.brand) private var c

    var body: some View {
        if enabled {
            bar
                .onHover { hovering = $0 }
                .focusable()
                .focused($focused)
                .onMoveCommand { direction in
                    switch direction {
                    case .left: step(-1)
                    case .right: step(1)
                    default: break
                    }
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(label)
                .accessibilityValue(value)
                .accessibilityAdjustableAction { direction in
                    switch direction {
                    case .increment: step(1)
                    case .decrement: step(-1)
                    @unknown default: break
                    }
                }
        } else {
            bar
                .allowsHitTesting(false)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(label)
                .accessibilityValue(value)
        }
    }

    private var bar: some View {
        GeometryReader { proxy in
            let width = max(1, proxy.size.width)
            let filled = width * CGFloat(min(max(fraction, 0), 1))
            ZStack(alignment: .leading) {
                Capsule().fill(c.s4).frame(height: 4)
                Capsule().fill(fill).frame(width: filled, height: 4)
                if hovering || focused {
                    Circle()
                        .fill(c.on)
                        .frame(width: 10, height: 10)
                        .offset(x: min(max(filled - 5, 0), width - 10))
                }
            }
            .frame(width: width, height: proxy.size.height)
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { drag(Self.fraction($0.location.x, width)) }
                    .onEnded { commit(Self.fraction($0.location.x, width)) }
            )
        }
        .frame(height: 16)
    }

    private static func fraction(_ x: CGFloat, _ width: CGFloat) -> Double { Double(min(max(x / width, 0), 1)) }
}

/// Why a phone cannot show its player, until it is dismissed or put right.
private struct MediaCardNoteRow: View {
    let note: MediaCardNote
    let dismiss: () -> Void
    @Environment(\.brand) private var c

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            IconTile(symbol: "music.note", tint: .neutral)
            VStack(alignment: .leading, spacing: 2) {
                Text(note.name)
                    .font(BrandFont.body(13, .semibold))
                    .foregroundStyle(c.on)
                    .lineLimit(1)
                Text(note.text)
                    .font(BrandFont.body(12))
                    .foregroundStyle(c.on2)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .accessibilityElement(children: .combine)
            Spacer(minLength: 0)
            Button(action: dismiss) {
                Image(systemName: "xmark")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(c.on2)
                    .frame(width: 24, height: 24)
                    .contentShape(Rectangle())
            }
            .buttonStyle(PressScaleStyle())
            .help(L10n.text("action.dismiss", fallback: "Dismiss"))
            .accessibilityLabel(L10n.text("action.dismiss", fallback: "Dismiss"))
        }
    }
}

/// Times as the card writes them (2:14, 1:02:05) and as VoiceOver reads them.
enum MediaTime {
    static func text(_ seconds: Double) -> String {
        let whole = Int(max(0, seconds))
        let tail = String(format: "%02d", whole % 60)
        guard whole >= 3600 else { return "\(whole / 60):\(tail)" }
        return "\(whole / 3600):\(String(format: "%02d", whole / 60 % 60)):\(tail)"
    }

    static func spoken(_ seconds: Double) -> String {
        var calendar = Calendar(identifier: .gregorian)
        calendar.locale = Locale(identifier: L10n.language ?? L10n.bundle.preferredLocalizations.first ?? "en")
        let formatter = DateComponentsFormatter()
        formatter.calendar = calendar
        formatter.unitsStyle = .full
        formatter.allowedUnits = seconds >= 3600 ? [.hour, .minute, .second] : [.minute, .second]
        return formatter.string(from: max(0, seconds.rounded(.down))) ?? text(seconds)
    }
}
