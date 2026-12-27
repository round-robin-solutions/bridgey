import AppKit
import CoreImage.CIFilterBuiltins
import SwiftUI

/// Setup's pair step: how to get Bridgey onto the phone. A QR code for the phone's camera, and the same address to copy.
struct GetBridgeyCard: View {
    private static let code = QRCode.image(SettingsLinks.androidDownload.absoluteString)
    @Environment(\.brand) private var c

    var body: some View {
        SettingsCard {
            HStack(alignment: .center, spacing: 16) {
                if let code = Self.code {
                    Image(decorative: code, scale: 1)
                        .interpolation(.none)
                        .resizable()
                        .frame(width: 96, height: 96)
                        .padding(8)
                        // A camera needs dark on light, with a light edge, whatever the theme.
                        .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(Color.white))
                        .accessibilityElement()
                        .accessibilityLabel(L10n.setup("setup.get.qr", fallback: "QR code for the Android download"))
                }
                VStack(alignment: .leading, spacing: 6) {
                    Text(L10n.setup("setup.get.title", fallback: "Get Bridgey on your phone"))
                        .font(BrandFont.body(14, .semibold))
                        .foregroundStyle(c.on)
                    Text(L10n.setup("setup.get.detail", fallback: "Scan this with your Android phone, then download the file ending in Android.apk and open it."))
                        .font(BrandFont.body(12))
                        .foregroundStyle(c.on2)
                        .fixedSize(horizontal: false, vertical: true)
                    Button(L10n.setup("setup.get.copy", fallback: "Copy link")) {
                        let pasteboard = AppPasteboard.current
                        pasteboard.clearContents()
                        pasteboard.setString(SettingsLinks.androidDownload.absoluteString, forType: .string)
                    }
                    .buttonStyle(PillButtonStyle(kind: .outline, height: 28))
                    .help(SettingsLinks.androidDownload.absoluteString)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.vertical, 14)
        }
    }
}

enum QRCode {
    /// One pixel per module, drawn larger without smoothing. Made on this Mac.
    static func image(_ text: String) -> CGImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage else { return nil }
        return CIContext().createCGImage(output, from: output.extent)
    }
}
