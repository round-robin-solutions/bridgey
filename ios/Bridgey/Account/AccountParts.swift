import SwiftUI
import UniformTypeIdentifiers

/// One question or one step: a symbol, a heading, what it is about, and the actions at the bottom. It scrolls when the text
/// is large or the window small.
struct AccountPage<Content: View, Actions: View>: View {
    var symbol = "laptopcomputer.and.iphone"
    var tint = TileTint.blue
    /// Tailscale's mark instead of a symbol.
    var tailscale = false
    let title: String
    var detail: String?
    var failure: String?
    @ViewBuilder var content: Content
    @ViewBuilder var actions: Actions
    @Environment(\.brand) private var c
    @Environment(\.brandReduceMotion) private var reduce

    var body: some View {
        GeometryReader { frame in
            ScrollView {
                VStack(spacing: 20) {
                    if tailscale {
                        TailscaleMark(size: 48).padding(20).background(RoundedRectangle(cornerRadius: 26, style: .continuous).fill(c.s2))
                    } else {
                        IconTile(symbol: symbol, tint: tint, size: 88)
                    }
                    VStack(spacing: 8) {
                        Text(title)
                            .font(BrandFont.heading(30, relativeTo: .title))
                            .foregroundStyle(c.on)
                            .accessibilityAddTraits(.isHeader)
                            .accessibilityIdentifier("account.title")
                        if let detail { Text(detail).font(.body).foregroundStyle(c.on2) }
                    }
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                    content
                    if let failure { AccountFailure(text: failure).transition(.opacity) }
                }
                .frame(maxWidth: 480)
                .padding(.horizontal, 24)
                .padding(.vertical, 24)
                .frame(maxWidth: .infinity, minHeight: frame.size.height)
            }
            .scrollBounceBehavior(.basedOnSize)
            .scrollDismissesKeyboard(.interactively)
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            VStack(spacing: 10) { actions }
                .frame(maxWidth: 480)
                .padding(.horizontal, 24)
                .padding(.bottom, 16)
                .frame(maxWidth: .infinity)
        }
        .background(AccountWash().ignoresSafeArea())
        .animation(BrandMotion.animation(BrandMotion.effects, reduce: reduce), value: failure)
    }
}

extension AccountPage where Content == EmptyView {
    init(symbol: String = "laptopcomputer.and.iphone", tint: TileTint = .blue, tailscale: Bool = false, title: String, detail: String? = nil, failure: String? = nil,
         @ViewBuilder actions: () -> Actions) {
        self.init(symbol: symbol, tint: tint, tailscale: tailscale, title: title, detail: detail, failure: failure, content: { EmptyView() }, actions: actions)
    }
}

/// The aurora behind a step, painted once and still.
struct AccountWash: View {
    @Environment(\.brand) private var c

    var body: some View {
        ZStack {
            c.bg
            RadialGradient(colors: [BrandPalette.auroraPurple.opacity(c.isDark ? 0.32 : 0.2), .clear], center: .topLeading, startRadius: 0, endRadius: 460)
            RadialGradient(colors: [BrandPalette.auroraBlue.opacity(c.isDark ? 0.18 : 0.16), .clear], center: .bottomTrailing, startRadius: 0, endRadius: 520)
        }
        .accessibilityHidden(true)
    }
}

struct AccountFailure: View {
    let text: String
    @Environment(\.brand) private var c

    var body: some View {
        Text(text)
            .font(.subheadline.weight(.medium))
            .foregroundStyle(c.warn)
            .multilineTextAlignment(.center)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityIdentifier("account.failure")
            .onAppear { UIAccessibility.post(notification: .announcement, argument: text) }
            .onChange(of: text) { UIAccessibility.post(notification: .announcement, argument: text) }
    }
}

/// A field on a step.
struct AccountField: ViewModifier {
    @Environment(\.brand) private var c

    func body(content: Content) -> some View {
        content
            .padding(.horizontal, 16)
            .padding(.vertical, 14)
            .frame(minHeight: 50)
            .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(c.s1))
            .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(c.ol, lineWidth: 1))
            .foregroundStyle(c.on)
    }
}

/// Tailscale's nine dots.
struct TailscaleMark: View {
    var size: CGFloat = 20
    @Environment(\.brand) private var c

    var body: some View {
        Canvas { context, canvas in
            let step = canvas.width / 3, dot = step * 0.68
            for row in 0..<3 {
                for column in 0..<3 {
                    let lit = row == 1 || (row == 2 && column == 1)
                    let frame = CGRect(x: CGFloat(column) * step + (step - dot) / 2, y: CGFloat(row) * step + (step - dot) / 2, width: dot, height: dot)
                    context.fill(Path(ellipseIn: frame), with: .color(c.on.opacity(lit ? 1 : 0.35)))
                }
            }
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

/// "482 913", read out digit by digit.
struct AccountCode: View {
    let code: String
    @Environment(\.brand) private var c

    var body: some View {
        Text(verbatim: code.count == 6 ? "\(code.prefix(3)) \(code.suffix(3))" : code)
            .font(BrandFont.heading(60, relativeTo: .largeTitle))
            .monospacedDigit()
            .lineLimit(1)
            .minimumScaleFactor(0.5)
            .foregroundStyle(c.on)
            .accessibilityLabel(code.map(String.init).joined(separator: " "))
            .accessibilityIdentifier("account.code")
    }
}

/// A button's label while its work runs: the spinner takes the text's place, so nothing moves.
struct AccountBusyLabel: View {
    let title: LocalizedStringKey
    let busy: Bool

    init(_ title: LocalizedStringKey, busy: Bool) {
        self.title = title
        self.busy = busy
    }

    var body: some View {
        Text(title)
            .opacity(busy ? 0 : 1)
            .overlay { if busy { ProgressView().tint(BrandPalette.midnight) } }
    }
}

/// A file the person saves where they like; nothing is left in a temporary folder.
struct AccountFile: FileDocument {
    static let readableContentTypes: [UTType] = [.pdf, .json]
    let data: Data

    init(data: Data) { self.data = data }

    init(configuration: ReadConfiguration) throws { data = configuration.file.regularFileContents ?? Data() }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper { FileWrapper(regularFileWithContents: data) }
}

/// The recovery key on one page.
@MainActor
enum RecoveryKeyPage {
    static func pdf(_ key: String) -> Data {
        // A4 in points.
        let page = CGRect(x: 0, y: 0, width: 595, height: 842)
        let title = UIFont.systemFont(ofSize: 24, weight: .semibold), code = UIFont.monospacedSystemFont(ofSize: 28, weight: .medium), small = UIFont.systemFont(ofSize: 13)
        let format = UIGraphicsPDFRendererFormat()
        format.documentInfo = [kCGPDFContextTitle as String: String(localized: "Bridgey recovery key")]
        return UIGraphicsPDFRenderer(bounds: page, format: format).pdfData { context in
            context.beginPage()
            (String(localized: "Bridgey recovery key") as NSString).draw(at: CGPoint(x: 64, y: 72), withAttributes: [.font: title])
            for (i, group) in key.split(separator: "-").enumerated() {
                (String(group) as NSString).draw(at: CGPoint(x: 64 + CGFloat(i % 4) * 110, y: 140 + CGFloat(i / 4) * 48), withAttributes: [.font: code])
            }
            (String(localized: "Anyone with this key and your account can add a device. We can’t replace it.") as NSString)
                .draw(in: CGRect(x: 64, y: 256, width: 467, height: 60), withAttributes: [.font: small])
        }
    }
}

/// Asks before a device is removed, wherever Remove is.
struct RemoveDeviceDialog: ViewModifier {
    @Binding var device: RemoveTarget?
    /// Where the screen has no place of its own for what went wrong.
    var failed: (String) -> Void = { _ in }
    @EnvironmentObject private var account: AccountModel

    func body(content: Content) -> some View {
        content.confirmationDialog(device?.entry == nil ? "Remove \(device?.name ?? "")?" : "Remove the second \(device?.name ?? "")?", isPresented: Binding(get: { device != nil }, set: { if !$0 { device = nil } }), titleVisibility: .visible, presenting: device) { device in
            Button("Remove", role: .destructive) {
                Task {
                    await account.remove(device.id, entry: device.entry, name: device.name)
                    if let failure = account.failure { failed(failure) }
                }
            }
        } message: { device in
            // Nobody trusts a second claim to an ID.
            if device.entry == nil { Text("Devices that are off trust it until they next connect. It keeps what it has received.") }
        }
    }
}

/// A device with a tick, in a question about several.
struct AccountTick: View {
    let device: AccountDevice
    var detail: String?
    let on: Bool
    let change: (Bool) -> Void
    @Environment(\.brand) private var c

    var body: some View {
        Button { change(!on) } label: {
            HStack(spacing: 12) {
                DeviceRingView(state: .offline, platform: device.platform, size: 36)
                VStack(alignment: .leading, spacing: 2) {
                    Text(device.name).font(.body).foregroundStyle(c.on).lineLimit(1)
                    if let detail { Text(detail).font(.footnote).foregroundStyle(c.on2).multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true) }
                }
                Spacer(minLength: 8)
                Image(systemName: on ? "checkmark.circle.fill" : "circle").font(.title3).foregroundStyle(on ? c.pri : c.on2)
            }
            .padding(.vertical, 8)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(on ? .isSelected : [])
        .accessibilityIdentifier("account.tick")
    }
}

/// Rows of devices on one surface.
struct AccountDeviceBox<Content: View>: View {
    @ViewBuilder let content: Content
    @Environment(\.brand) private var c

    var body: some View {
        VStack(alignment: .leading, spacing: 0) { content }
            .padding(.horizontal, 16)
            .padding(.vertical, 6)
            .background(RoundedRectangle(cornerRadius: 20, style: .continuous).fill(c.s1))
    }
}

struct RemoveTarget: Equatable {
    var id: String
    /// Of a second device under that ID.
    var entry: String?
    var name: String
}
