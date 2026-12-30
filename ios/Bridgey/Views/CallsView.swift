import SwiftUI

/// Calls through the phone: type a name or a number, or pick a recent call. The phone places the call.
struct CallsView: View {
    let deviceID: String
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var calls: CallsModel
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        List {
            if let text = problem {
                Text(text).font(.subheadline).foregroundStyle(c.on2).listRowBackground(Color.clear).accessibilityIdentifier("calls.status")
            } else if calls.rows.isEmpty {
                HStack(spacing: 12) {
                    if calls.loading { ProgressView() }
                    Text(calls.loading ? "Asking \(calls.phoneName)…" : calls.query.isEmpty ? "No recent calls." : "Nothing found.")
                        .font(.subheadline).foregroundStyle(c.on2)
                }
                .listRowBackground(Color.clear)
            }
            ForEach(calls.rows) { row in CallRow(row: row).listRowBackground(c.s1) }
        }
        .listStyle(.insetGrouped)
        .scrollContentBackground(.hidden)
        .background(c.bg.ignoresSafeArea())
        .searchable(text: $calls.query, placement: .navigationBarDrawer(displayMode: .always), prompt: "Name or number")
        .autocorrectionDisabled()
        .textInputAutocapitalization(.words)
        .navigationTitle("Calls")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.visible, for: .navigationBar)
        .overlay(alignment: .top) { FeatureNotice(text: $calls.notice) }
        .confirmationDialog("Call from", isPresented: Binding(get: { calls.choosingSim != nil }, set: { if !$0 { calls.choosingSim = nil } }), titleVisibility: .visible) {
            if let choice = calls.choosingSim {
                ForEach(choice.sims) { sim in Button(sim.label) { calls.call(choice.address, sim: sim.id) } }
            }
        }
        .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: calls.rows.map(\.id))
        .onAppear { calls.show(deviceID) }
    }

    private var problem: String? {
        guard let device = model.device(deviceID), device.connected else { return String(localized: "\(model.deviceName(deviceID)) isn’t connected.") }
        return device.callsReady ? nil : String(localized: "Turn on Calls in Bridgey on \(device.name).")
    }
}

private struct CallRow: View {
    let row: CallsModel.Row
    @EnvironmentObject private var calls: CallsModel
    @Environment(\.brand) private var c
    @State private var choosing = false

    var body: some View {
        Button {
            if row.numbers.count > 1 { choosing = true } else if let number = row.numbers.first { calls.call(number.address) }
        } label: {
            HStack(spacing: 12) {
                IconTile(symbol: symbol, tint: missed ? .purple : .blue)
                VStack(alignment: .leading, spacing: 2) {
                    Text(row.name).font(.body.weight(.semibold)).foregroundStyle(missed ? c.warn : c.on).lineLimit(1)
                    if let detail { Text(detail).font(.caption).foregroundStyle(c.on2).lineLimit(1) }
                }
                Spacer(minLength: 0)
                if !row.numbers.isEmpty { Image(systemName: "phone.fill").foregroundStyle(c.tgi).accessibilityHidden(true) }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(row.numbers.isEmpty || calls.calling)
        .contextMenu {
            ForEach(row.numbers) { number in
                Button { calls.call(number.address) } label: { Label("Call \(number.address)", systemImage: "phone") }
            }
            ForEach(row.whatsapp) { entry in
                if let voice = entry.voice {
                    Button { calls.whatsapp(voice, video: false) } label: { Label("WhatsApp call", systemImage: "phone.bubble") }
                }
                if let video = entry.video {
                    Button { calls.whatsapp(video, video: true) } label: { Label("WhatsApp video", systemImage: "video") }
                }
            }
        }
        .confirmationDialog(row.name, isPresented: $choosing, titleVisibility: .visible) {
            ForEach(row.numbers) { number in
                Button(number.label.map { "\($0): \(number.address)" } ?? number.address) { calls.call(number.address) }
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityHint("Calls from \(calls.phoneName).")
        .accessibilityIdentifier("calls.row")
    }

    private var missed: Bool {
        if case .recent(type: "missed", date: _) = row.kind { return true }
        return false
    }

    private var symbol: String {
        switch row.kind {
        case .number: "phone"
        case .contact: "person.fill"
        case let .recent(type, _):
            switch type {
            case "outgoing": "phone.arrow.up.right"
            case "missed", "rejected": "phone.down"
            default: "phone.arrow.down.left"
            }
        }
    }

    private var detail: String? {
        switch row.kind {
        case .number: nil
        case .contact: row.numbers.count == 1 ? row.numbers[0].address : row.numbers.compactMap(\.label).joined(separator: ", ")
        case let .recent(_, date): date.formatted(.relative(presentation: .named))
        }
    }
}
