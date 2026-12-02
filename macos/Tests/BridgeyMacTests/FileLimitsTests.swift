import Foundation
import XCTest
@testable import BridgeyMac

/// Files over 10 GiB (draft files_large_draft1): protocol/test-vectors/files-large-v1.json with this app's own code, and
/// the send side's checks. A file over the device's limit fails before it is read; one whose length changes while it is
/// hashed is not offered. No test needs a large file on disk: a sparse file and a stubbed reader stand in.
final class FileLimitsTests: XCTestCase {
    private static let vector: [String: Any] = {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../protocol/test-vectors/files-large-v1.json").standardizedFileURL
        return (try? JSONSerialization.jsonObject(with: Data(contentsOf: url))) as? [String: Any] ?? [:]
    }()

    private func cases(_ key: String) throws -> [[String: Any]] { try XCTUnwrap(Self.vector[key] as? [[String: Any]], key) }

    func testLimits() throws {
        XCTAssertEqual(Self.vector["feature"] as? String, FileLimits.largeFeatureKey)
        let limits = try XCTUnwrap(Self.vector["limits"] as? [String: Any])
        XCTAssertEqual((limits["standard"] as? NSNumber)?.int64Value, FileLimits.standard)
        XCTAssertEqual((limits["large"] as? NSNumber)?.int64Value, FileLimits.large)
        XCTAssertEqual(FileLimits.gigabytes(FileLimits.standard), 10)
        XCTAssertEqual(FileLimits.gigabytes(FileLimits.large), 256)
    }

    func testNegotiation() throws {
        for c in try cases("negotiation") {
            var features: [String: Any] = ["clipboard": true, "files": true, "notifications": true, "battery": true, "find_device": true]
            for (key, value) in try XCTUnwrap(c["peer"] as? [String: Any]) { features[key] = value }
            let plaintext = try JSONSerialization.data(withJSONObject: ["version": 1, "features": features])
            let protocol2 = try XCTUnwrap(c["protocol2"] as? Bool)
            XCTAssertEqual(FileLimits.largeOn(protocol2: protocol2, featuresPlaintext: plaintext), c["expect"] as? Bool, c["name"] as? String ?? "")
        }
    }

    func testOfferSizes() throws {
        for c in try cases("offerSize") {
            let size = try XCTUnwrap((c["size"] as? NSNumber)?.int64Value)
            let large = try XCTUnwrap(c["large"] as? Bool)
            XCTAssertEqual(FileLimits.allows(size: size, large: large), c["expect"] as? Bool, c["name"] as? String ?? "")
        }
    }

    // MARK: Sending

    private func temporaryFile(_ name: String) throws -> URL {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("bridgey-limits-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        return folder.appendingPathComponent(name)
    }

    /// An 18 GiB film on a device without large files: refused at once, before anything reads it. The film is a sparse
    /// file, so it takes no room.
    func testAFilmOverTheLimitFailsBeforeItIsRead() throws {
        let film = try temporaryFile("film.mkv")
        XCTAssertTrue(FileManager.default.createFile(atPath: film.path, contents: nil))
        let handle = try FileHandle(forWritingTo: film)
        try handle.truncate(atOffset: 18 << 30)
        try handle.close()
        let started = Date()
        XCTAssertThrowsError(try OutgoingFileTransfer(url: film, transferID: UUID().uuidString.lowercased(), cancellation: FileCancellationToken())) {
            XCTAssertEqual($0 as? FileSendError, .tooLarge(limit: FileLimits.standard))
        }
        XCTAssertLessThan(Date().timeIntervalSince(started), 2, "not hashed")
        XCTAssertEqual(FileSendError.tooLarge(limit: FileLimits.standard).status, "Too large: Bridgey sends files up to 10 GB")
        XCTAssertNoThrow(try OutgoingFileTransfer.checkSize(18 << 30, limit: FileLimits.large), "a device with large files takes it")
        XCTAssertThrowsError(try OutgoingFileTransfer.checkSize(FileLimits.large + 1, limit: FileLimits.large)) {
            XCTAssertEqual($0 as? FileSendError, .tooLarge(limit: FileLimits.large))
        }
        XCTAssertNoThrow(try OutgoingFileTransfer.checkSize(FileLimits.standard, limit: FileLimits.standard), "exactly 10 GiB fits")
    }

    /// The hash describes the file as it was measured: a reader that gives fewer or more bytes (a download still
    /// running) is the file changing, said plainly, and a growing file is not read to its end.
    func testAFileThatChangesWhileItIsHashedIsNotOffered() throws {
        func reader(_ pieces: [Int]) -> (read: () throws -> Data?, calls: () -> Int) {
            var left = pieces
            var calls = 0
            return ({ calls += 1; return left.isEmpty ? nil : Data(count: left.removeFirst()) }, { calls })
        }
        let token = FileCancellationToken()
        let exact = reader([262_144, 262_144, 1_000])
        let hasher = try OutgoingFileTransfer.hash(expecting: 525_288, cancellation: token, read: exact.read)
        XCTAssertEqual(hasher.length, 525_288)
        let shorter = reader([262_144])
        XCTAssertThrowsError(try OutgoingFileTransfer.hash(expecting: 525_288, cancellation: token, read: shorter.read)) {
            XCTAssertEqual($0 as? FileSendError, .changed)
        }
        let growing = reader(Array(repeating: 262_144, count: 100))
        XCTAssertThrowsError(try OutgoingFileTransfer.hash(expecting: 300_000, cancellation: token, read: growing.read)) {
            XCTAssertEqual($0 as? FileSendError, .changed)
        }
        XCTAssertEqual(growing.calls(), 2, "stops once it is longer than measured")
        XCTAssertEqual(FileSendError.changed.status, "The file changed while Bridgey was reading it. Try again when it has finished.")
        // A small real file goes through the same checks.
        let small = try temporaryFile("notes.txt")
        try Data("short".utf8).write(to: small)
        XCTAssertEqual(try OutgoingFileTransfer(url: small, transferID: UUID().uuidString.lowercased(), cancellation: token).offer.size, 5)
        XCTAssertThrowsError(try OutgoingFileTransfer(url: small, transferID: UUID().uuidString.lowercased(), cancellation: token, limit: 4)) {
            XCTAssertEqual($0 as? FileSendError, .tooLarge(limit: 4))
        }
    }
}
