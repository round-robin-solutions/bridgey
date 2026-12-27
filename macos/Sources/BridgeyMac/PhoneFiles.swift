import CryptoKit
import Foundation

// Files 2.0, second slice (draft, protocol.md "Draft: phone files, media and folders both ways"): what the
// Phone files window, the send sheet and the Tray need from the transfer engine. The engine
// (PhoneFilesController, owned by PairingCoordinator) implements `PhoneFilesService`; the UI only talks to the
// protocol, and tests and screenshots use fakes. Every callback arrives on the main thread.

/// One item on the phone (protocol `ref`): an item in a place, or a photo or video from the media library.
enum PhoneRef: Hashable, Codable {
    case place(placeId: String, path: String, name: String)
    case media(id: String)

    /// Stable text for cache keys and table identity (never shown, never logged).
    var identity: String {
        switch self {
        case let .place(placeId, path, name): return "p\u{1F}\(placeId)\u{1F}\(path)\u{1F}\(name)"
        case let .media(id): return "m\u{1F}\(id)"
        }
    }
}

enum PhoneMediaAccess: String, Codable, Equatable {
    case full, partial, none
}

struct PhonePlace: Identifiable, Equatable, Hashable {
    let id: String
    let label: String
    let available: Bool
    let freeBytes: Int64?
}

/// `places.listed` for browsing.
struct PhoneBrowseInfo: Equatable {
    var places: [PhonePlace]
    /// "Allow other devices to change files here" on the phone: uploads are allowed.
    var writable: Bool
    var media: PhoneMediaAccess
    /// At least one place is indexed for recent documents.
    var documents: Bool
}

/// A file or folder as the phone listed it (`places.files_page` entry or `media.page` item).
struct PhoneFileEntry: Identifiable, Equatable, Hashable {
    let ref: PhoneRef
    let name: String
    let isDirectory: Bool
    let size: Int64?
    let modified: Date?
    let mimeType: String?
    let hasThumbnail: Bool
    var width: Int? = nil
    var height: Int? = nil
    var durationMs: Int64? = nil
    /// Display path ("Camera", "Documents/Invoices"), from media.page.
    var location: String? = nil
    /// When the photo or video was taken (else added): the phone sorts the gallery by it, so the grid's day
    /// headers use it too. Older phones leave it out; then the modified date stands in.
    var taken: Date? = nil

    var id: String { ref.identity }

    /// The date that heads the item's day in the grid.
    var dayDate: Date? { taken ?? modified }

    var isImage: Bool { mimeType?.hasPrefix("image/") == true }
    var isVideo: Bool { mimeType?.hasPrefix("video/") == true }

    /// Content-addressed cache key (protocol: device ID, ref, modified and size always mean the same bytes).
    /// A SHA-256 hex digest, so no name ever reaches the disk cache's file names.
    func cacheKey(phoneID: String) -> String {
        let modifiedMillis = modified.map { Int64(($0.timeIntervalSince1970 * 1000).rounded()) } ?? -1
        return PhoneFilesDigest.hex("\(phoneID)\u{1F}\(ref.identity)\u{1F}\(modifiedMillis)\u{1F}\(size ?? -1)")
    }
}

enum PhoneFileSort: String, CaseIterable, Codable {
    case name, modified, size, kind
}

struct PhoneFilesPage: Equatable {
    var entries: [PhoneFileEntry]
    var folderCount: Int
    var fileCount: Int
    var nextCursor: String?
    var writable: Bool
}

enum PhoneMediaKind: String, CaseIterable, Codable {
    /// Photos and videos, newest first.
    case media
    /// Recent documents from indexed places.
    case files
    /// Both, newest first.
    case recent
}

struct PhoneMediaPage: Equatable {
    var items: [PhoneFileEntry]
    var nextCursor: String?
    var access: PhoneMediaAccess
    /// The phone is refreshing its document index; list again later for more.
    var indexing: Bool
}

/// A decoded-ready thumbnail or preview image as the phone sent it (WebP or JPEG bytes).
struct PhoneImage: Equatable {
    let data: Data
    let mimeType: String
    let width: Int
    let height: Int
    /// Average colour, 0xRRGGBB, for placeholders.
    let tint: UInt32?
}

enum PhoneFilesError: Error, Equatable {
    /// The phone is not connected.
    case notConnected
    /// The phone did not advertise files_browse_draft1 (older Bridgey, or browsing is off on the phone).
    case notBrowsable
    /// No answer within 8 seconds.
    case timeout
    /// places.error or folders.rejected with its code (`read_only`, `not_found`, `busy`, ...).
    case code(String)
    /// Cancelled by the caller.
    case cancelled
    /// A download stopped when the phone disconnected (or its app restarted) and did not continue in time.
    case interrupted
}

/// A running request or transfer that the caller can stop.
final class PhoneFilesCancellable {
    private var onCancel: (() -> Void)?

    init(_ onCancel: @escaping () -> Void) { self.onCancel = onCancel }

    static let none = PhoneFilesCancellable {}

    func cancel() {
        let action = onCancel
        onCancel = nil
        action?()
    }
}

/// Progress of a download or upload (a folder transfer underneath).
struct PhoneTransferProgress: Equatable {
    enum Phase: String { case preparing, waiting, transferring, finishing }
    var phase: Phase = .preparing
    var filesDone = 0
    var filesTotal = 0
    var bytesDone: Int64 = 0
    var bytesTotal: Int64 = 0
    var bytesPerSecond: Int64 = 0

    var fraction: Double { bytesTotal > 0 ? min(1, Double(bytesDone) / Double(bytesTotal)) : 0 }
}

/// Where a download lands and how it shows.
enum PhoneDownloadPurpose: Equatable {
    /// Download button: the Received files folder, a transfer row, history, Finder metadata.
    case save
    /// Dragged to Finder (a file promise): the folder Finder named; a row and history too.
    case dragOut
    /// Opened for Quick Look or preview: a private cache folder, no row, no history.
    case preview
}

/// The route to a phone; hover prefetch runs on LAN only (relay and metered routes later).
enum PhoneRoute: Equatable {
    case lan, relay, unknown
}

struct BrowsablePhone: Identifiable, Equatable {
    let id: String
    let name: String
    /// Advertised files_browse_draft1 (else the window explains how to turn browsing on).
    let browsable: Bool
    let route: PhoneRoute
    /// The phone's features have arrived in this session. Until they do, just after a reconnect, `browsable` is
    /// false and says nothing about the phone's switch.
    var featuresKnown = true
}

@MainActor
protocol PhoneFilesService: AnyObject {
    /// Connected phones, browsable or not.
    var phones: [BrowsablePhone] { get }
    /// Called whenever `phones` changes (connects, disconnects, features.update).
    var onPhonesChanged: (() -> Void)? { get set }

    func places(phoneID: String, completion: @escaping (Result<PhoneBrowseInfo, PhoneFilesError>) -> Void)

    func listFiles(phoneID: String, placeId: String, path: String, sort: PhoneFileSort, descending: Bool, cursor: String?,
                   completion: @escaping (Result<PhoneFilesPage, PhoneFilesError>) -> Void)

    func listMedia(phoneID: String, kind: PhoneMediaKind, cursor: String?, limit: Int,
                   completion: @escaping (Result<PhoneMediaPage, PhoneFilesError>) -> Void)

    /// Thumbnails in the order given (visible first), batched on the media lane. A new call with the same
    /// `lane` replaces the previous one (what was not sent yet is cancelled on the phone). `size` is the longest
    /// edge to ask for, per entry (entries of one size share a request). `deliver` runs once per thumbnail as it
    /// arrives; `finished` once with the entries that have no thumbnail.
    @discardableResult
    func thumbnails(phoneID: String, entries: [PhoneFileEntry], size: (PhoneFileEntry) -> Int, lane: String,
                    deliver: @escaping (PhoneFileEntry, PhoneImage) -> Void,
                    finished: @escaping (Result<[PhoneFileEntry], PhoneFilesError>) -> Void) -> PhoneFilesCancellable

    /// A preview-size image (videos: the poster frame), on the media lane. `urgent` (someone is looking at it
    /// now) goes ahead of thumbnails and prefetches still waiting for a slot.
    @discardableResult
    func preview(phoneID: String, entry: PhoneFileEntry, size: Int, urgent: Bool,
                 completion: @escaping (Result<PhoneImage, PhoneFilesError>) -> Void) -> PhoneFilesCancellable

    /// Media requests sent to the phone in its last 10-second window, queued ones included. The phone answers
    /// `busy` past 60, so the grid and hover prefetch keep below it and leave room for the viewer.
    func mediaRequestsInWindow(phoneID: String) -> Int

    /// Raw bytes of a file, unverified, for previews only (a video's first seconds, streamed playback).
    /// `progress` reports bytes received so far, so a caller can decide whether to keep a half-done prefetch.
    @discardableResult
    func range(phoneID: String, entry: PhoneFileEntry, offset: Int64, length: Int64,
               progress: @escaping (Int64) -> Void,
               completion: @escaping (Result<Data, PhoneFilesError>) -> Void) -> PhoneFilesCancellable

    /// Downloads into `directory` (verified folder transfer; clashing names become copies). `completion` gets
    /// the top-level items as saved.
    @discardableResult
    func download(phoneID: String, refs: [PhoneRef], into directory: URL, purpose: PhoneDownloadPurpose,
                  progress: @escaping (PhoneTransferProgress) -> Void,
                  completion: @escaping (Result<[URL], PhoneFilesError>) -> Void) -> PhoneFilesCancellable

    /// Uploads local files and folders into a folder of a place (`into` offer). Fails with `read_only` when
    /// the phone does not allow changes. Shows as a transfer row like any send.
    @discardableResult
    func upload(phoneID: String, urls: [URL], placeId: String, path: String,
                progress: @escaping (PhoneTransferProgress) -> Void,
                completion: @escaping (Result<Void, PhoneFilesError>) -> Void) -> PhoneFilesCancellable

    /// Sends local files and folders to the phone's default folder, as Send does. False when nothing was sent.
    func sendToDefaultFolder(phoneID: String, urls: [URL]) -> Bool

    /// The phone can make folders in its places (places_draft1).
    func canCreateFolders(phoneID: String) -> Bool

    /// Makes a folder in a folder of a place; the answer is its name as the phone made it.
    func createFolder(phoneID: String, placeId: String, path: String, name: String,
                      completion: @escaping (Result<String, PhoneFilesError>) -> Void)

    /// Copy put files from the phone on the pasteboard at `changeCount`: Automatic clipboard must not send
    /// them back.
    func copiedToPasteboard(phoneID: String, changeCount: Int)

    /// Download Optimized saved copies made on this Mac in Received files: History, Finder metadata and the
    /// received notification, as a download gets.
    func savedCopies(_ urls: [URL], phoneID: String)
}

extension PhoneFilesService {
    func mediaRequestsInWindow(phoneID: String) -> Int { 0 }
    func sendToDefaultFolder(phoneID: String, urls: [URL]) -> Bool { false }
    func canCreateFolders(phoneID: String) -> Bool { false }
    func createFolder(phoneID: String, placeId: String, path: String, name: String,
                      completion: @escaping (Result<String, PhoneFilesError>) -> Void) {
        completion(.failure(.notBrowsable))
    }
    func copiedToPasteboard(phoneID: String, changeCount: Int) {}
    func savedCopies(_ urls: [URL], phoneID: String) {}

    /// A preview that waits its turn (hover prefetch).
    @discardableResult
    func preview(phoneID: String, entry: PhoneFileEntry, size: Int,
                 completion: @escaping (Result<PhoneImage, PhoneFilesError>) -> Void) -> PhoneFilesCancellable {
        preview(phoneID: phoneID, entry: entry, size: size, urgent: false, completion: completion)
    }

    /// Thumbnails all asked at one size.
    @discardableResult
    func thumbnails(phoneID: String, entries: [PhoneFileEntry], size: Int, lane: String,
                    deliver: @escaping (PhoneFileEntry, PhoneImage) -> Void,
                    finished: @escaping (Result<[PhoneFileEntry], PhoneFilesError>) -> Void) -> PhoneFilesCancellable {
        thumbnails(phoneID: phoneID, entries: entries, size: { _ in size }, lane: lane, deliver: deliver, finished: finished)
    }
}

/// Until the engine is wired: nothing is browsable.
final class UnavailablePhoneFiles: PhoneFilesService {
    var phones: [BrowsablePhone] { [] }
    var onPhonesChanged: (() -> Void)?

    func places(phoneID: String, completion: @escaping (Result<PhoneBrowseInfo, PhoneFilesError>) -> Void) {
        completion(.failure(.notBrowsable))
    }

    func listFiles(phoneID: String, placeId: String, path: String, sort: PhoneFileSort, descending: Bool, cursor: String?,
                   completion: @escaping (Result<PhoneFilesPage, PhoneFilesError>) -> Void) {
        completion(.failure(.notBrowsable))
    }

    func listMedia(phoneID: String, kind: PhoneMediaKind, cursor: String?, limit: Int,
                   completion: @escaping (Result<PhoneMediaPage, PhoneFilesError>) -> Void) {
        completion(.failure(.notBrowsable))
    }

    func thumbnails(phoneID: String, entries: [PhoneFileEntry], size: (PhoneFileEntry) -> Int, lane: String,
                    deliver: @escaping (PhoneFileEntry, PhoneImage) -> Void,
                    finished: @escaping (Result<[PhoneFileEntry], PhoneFilesError>) -> Void) -> PhoneFilesCancellable {
        finished(.failure(.notBrowsable))
        return .none
    }

    func preview(phoneID: String, entry: PhoneFileEntry, size: Int, urgent: Bool,
                 completion: @escaping (Result<PhoneImage, PhoneFilesError>) -> Void) -> PhoneFilesCancellable {
        completion(.failure(.notBrowsable))
        return .none
    }

    func range(phoneID: String, entry: PhoneFileEntry, offset: Int64, length: Int64,
               progress: @escaping (Int64) -> Void,
               completion: @escaping (Result<Data, PhoneFilesError>) -> Void) -> PhoneFilesCancellable {
        completion(.failure(.notBrowsable))
        return .none
    }

    func download(phoneID: String, refs: [PhoneRef], into directory: URL, purpose: PhoneDownloadPurpose,
                  progress: @escaping (PhoneTransferProgress) -> Void,
                  completion: @escaping (Result<[URL], PhoneFilesError>) -> Void) -> PhoneFilesCancellable {
        completion(.failure(.notBrowsable))
        return .none
    }

    func upload(phoneID: String, urls: [URL], placeId: String, path: String,
                progress: @escaping (PhoneTransferProgress) -> Void,
                completion: @escaping (Result<Void, PhoneFilesError>) -> Void) -> PhoneFilesCancellable {
        completion(.failure(.notBrowsable))
        return .none
    }
}

enum PhoneFilesDigest {
    private static let digits = Array("0123456789abcdef".utf8)

    /// Lowercase hex SHA-256. Built from a table: `String(format:)` per byte made every grid flush spend
    /// most of its time formatting (beta 6's CPU report on the work Mac, 2026-10-28).
    static func hex(_ text: String) -> String {
        var out = [UInt8](repeating: 0, count: 64)
        var index = 0
        for byte in SHA256.hash(data: Data(text.utf8)) {
            out[index] = digits[Int(byte >> 4)]
            out[index + 1] = digits[Int(byte & 0x0F)]
            index += 2
        }
        return String(decoding: out, as: UTF8.self)
    }
}
