import CoreTransferable
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

/// A photo or video from the picker, as the original file. iOS shows the picker outside the app, so Bridgey sees only what
/// the person picks and needs no permission.
struct PickedMedia: Transferable {
    let url: URL

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .movie, importing: Self.keep)
        FileRepresentation(importedContentType: .image, importing: Self.keep)
    }

    /// The picker's file is gone once this returns, so it is copied to a folder of its own, under its own name.
    @Sendable private static func keep(_ received: ReceivedTransferredFile) throws -> PickedMedia {
        PickedMedia(url: try AppModel.copyForSending(received.file))
    }
}

extension AppModel {
    /// Photos and videos picked for a device: fetched (from iCloud when they are only there), then sent as files.
    func sendMedia(_ picked: [PhotosPickerItem], to device: DeviceItem) {
        guard !picked.isEmpty else { return }
        Task {
            var files: [URL] = []
            for item in picked {
                if let media = try? await item.loadTransferable(type: PickedMedia.self) { files.append(media.url) }
            }
            if files.count < picked.count { notice = String(localized: "\(picked.count - files.count) of \(picked.count) couldn’t be read.") }
            guard !files.isEmpty else { return }
            // The device as it is now: getting a long video can take a while.
            sendFiles(files, to: self.device(device.id) ?? device)
            for file in files { try? FileManager.default.removeItem(at: file.deletingLastPathComponent()) }
        }
    }

    /// A photo just taken, without a location.
    func sendPhoto(_ image: UIImage, to device: DeviceItem) {
        let name = DateFormatter()
        name.locale = Locale(identifier: "en_GB_POSIX")
        name.dateFormat = "yyyy-MM-dd HH.mm.ss"
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("Photo \(name.string(from: Date())).jpg")
        guard let data = image.jpegData(compressionQuality: 0.9), (try? data.write(to: file)) != nil else { return }
        sendFiles([file], to: device)
        try? FileManager.default.removeItem(at: file)
    }
}

/// iOS's own camera, with its Retake and Use Photo.
struct CameraView: UIViewControllerRepresentable {
    let taken: (UIImage) -> Void
    @Environment(\.dismiss) private var dismiss

    static var available: Bool { UIImagePickerController.isSourceTypeAvailable(.camera) }

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        picker.delegate = context.coordinator
        return picker
    }

    func updateUIViewController(_ picker: UIImagePickerController, context: Context) {}

    final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
        private let view: CameraView
        init(_ view: CameraView) { self.view = view }

        func imagePickerController(_ picker: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
            if let image = info[.originalImage] as? UIImage { view.taken(image) }
            view.dismiss()
        }

        func imagePickerControllerDidCancel(_ picker: UIImagePickerController) { view.dismiss() }
    }
}
