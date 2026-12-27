import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

/// Save screenshot in the phone's screen window: a PNG in Received files, named like the Mac's own screenshots.
enum PhoneScreenshot {
    /// "OnePlus 11 2026-12-27 at 18.07.09.png".
    static func fileName(phone: String, at date: Date, timeZone: TimeZone = .current) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = timeZone
        formatter.dateFormat = "yyyy-MM-dd 'at' HH.mm.ss"
        return PortableName.convert(phone) + " " + formatter.string(from: date) + ".png"
    }

    /// Writes `image` into `folder` without replacing anything there.
    static func save(_ image: CGImage, phone: String, to folder: URL, now: Date = Date()) throws -> URL {
        let data = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil) else {
            throw CocoaError(.fileWriteUnknown)
        }
        CGImageDestinationAddImage(destination, image, nil)
        guard CGImageDestinationFinalize(destination) else { throw CocoaError(.fileWriteUnknown) }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let name = fileName(phone: phone, at: now)
        var url = folder.appendingPathComponent(name)
        var copy = 2
        while FileManager.default.fileExists(atPath: url.path) {
            url = folder.appendingPathComponent((name as NSString).deletingPathExtension + " \(copy).png")
            copy += 1
        }
        try (data as Data).write(to: url, options: .withoutOverwriting)
        return url
    }
}
