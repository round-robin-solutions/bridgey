import SwiftUI

/// What plays on a paired computer: the title, the buttons its player takes, the position and the volume.
struct MediaCard: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var media: MediaModel
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce
    /// While a slider is held it shows the finger, not the computer.
    @State private var seeking: Double?
    @State private var volume: Double?

    var body: some View {
        Group {
            if let id = media.source, let player = media.players[id] {
                CardShell {
                    HStack(spacing: 12) {
                        artwork(player)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(player.title.isEmpty ? player.name : player.title).font(.subheadline.weight(.semibold)).foregroundStyle(c.on).lineLimit(1)
                            if !player.artist.isEmpty { Text(player.artist).font(.subheadline).foregroundStyle(c.on2).lineLimit(1) }
                            source(id)
                        }
                        Spacer(minLength: 0)
                    }
                    HStack(spacing: 8) {
                        button("backward.fill", "Previous", "previous", player, id)
                        button(player.playing ? "pause.fill" : "play.fill", player.playing ? "Pause" : "Play", "toggle", player, id)
                        button("forward.fill", "Next", "next", player, id)
                        if player.controls.contains("volume") {
                            slider(value: volume ?? player.volume, in: 0...100, label: "Volume", symbol: "speaker.wave.2.fill") { volume = $0 } done: {
                                media.send("volume", value: $0, to: id)
                                volume = nil
                            }
                        }
                    }
                    if player.controls.contains("seek"), player.duration > 0 {
                        TimelineView(.periodic(from: .now, by: 1)) { context in
                            slider(value: seeking ?? player.position(at: context.date), in: 0...player.duration, label: "Position", symbol: nil) { seeking = $0 } done: {
                                media.send("seek", value: $0, to: id)
                                seeking = nil
                            }
                        }
                    }
                }
                .transition(BrandMotion.arrival(reduce: reduce))
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("media.card")
            }
        }
        .animation(BrandMotion.animation(BrandMotion.pop, reduce: reduce), value: media.source)
    }

    @ViewBuilder private func artwork(_ player: MediaModel.Player) -> some View {
        if let image = player.artwork {
            Image(uiImage: image).resizable().scaledToFill().frame(width: 48, height: 48)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .accessibilityHidden(true)
        } else {
            IconTile(symbol: "music.note", tint: .purple, size: 48)
        }
    }

    /// The computer's name; a menu when several play something.
    @ViewBuilder private func source(_ id: String) -> some View {
        let sources = media.sources
        if sources.count > 1 {
            Menu {
                ForEach(sources, id: \.self) { source in Button(model.deviceName(source)) { media.chosen = source } }
            } label: {
                HStack(spacing: 4) {
                    Text(model.deviceName(id))
                    Image(systemName: "chevron.up.chevron.down").font(.caption2)
                }
                .font(.caption.weight(.semibold))
                .foregroundStyle(c.on2)
            }
        } else {
            Text(model.deviceName(id)).font(.caption).foregroundStyle(c.on2)
        }
    }

    @ViewBuilder private func button(_ symbol: String, _ label: LocalizedStringKey, _ action: String, _ player: MediaModel.Player, _ id: String) -> some View {
        if player.controls.contains(action) {
            Button { media.send(action, to: id) } label: {
                Image(systemName: symbol).font(.body.weight(.semibold)).foregroundStyle(c.tbi).frame(width: 44, height: 44)
                    .background(Circle().fill(c.tb))
            }
            .buttonStyle(PressScaleStyle())
            .accessibilityLabel(label)
            .accessibilityIdentifier("media.\(action)")
        }
    }

    private func slider(value: Double, in range: ClosedRange<Double>, label: LocalizedStringKey, symbol: String?, moved: @escaping (Double) -> Void,
                        done: @escaping (Double) -> Void) -> some View {
        HStack(spacing: 8) {
            if let symbol { Image(systemName: symbol).font(.caption).foregroundStyle(c.on2).accessibilityHidden(true) }
            MediaSlider(value: min(max(value, range.lowerBound), range.upperBound), range: range, moved: moved, done: done)
                .tint(c.pri)
                .accessibilityLabel(label)
        }
    }
}

/// Sends where the thumb was let go, not every step on the way.
private struct MediaSlider: View {
    let value: Double
    let range: ClosedRange<Double>
    let moved: (Double) -> Void
    let done: (Double) -> Void
    @State private var last: Double = 0

    var body: some View {
        Slider(value: Binding(get: { value }, set: { last = $0; moved($0) }), in: range) { editing in
            if editing { last = value } else { done(last) }
        }
    }
}
