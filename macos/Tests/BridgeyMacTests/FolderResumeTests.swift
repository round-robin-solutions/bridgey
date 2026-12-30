import CryptoKit
import Foundation
import XCTest
@testable import BridgeyMac

/// A folder goes on inside its cut-off file (docs/protocol.md "Resuming inside folders"), and only there.
final class FolderResumeTests: XCTestCase {
    private let block = Int(FileResume.block)
    private let id = "4b0c9d5e-0000-4000-8000-00000000000a"
    private var base: URL!
    private var destination: URL!
    private var journals: ReceiveJournalStore!
    private lazy var film = bytes(3 * block + 500)
    private lazy var trip = memoryScan(rootName: "Trip", files: [("a.txt", Data("alpha".utf8)), ("b.mp4", film), ("c.txt", Data("last".utf8))])

    override func setUpWithError() throws {
        base = temporaryFolder("folder-resume")
        destination = base.appendingPathComponent("Received", isDirectory: true)
        try FileManager.default.createDirectory(at: destination, withIntermediateDirectories: true)
        journals = ReceiveJournalStore(directory: base.appendingPathComponent("journals"))
    }

    override func tearDownWithError() throws { try? FileManager.default.removeItem(at: base) }

    private func bytes(_ count: Int, _ seed: UInt8 = 0) -> Data { Data((0..<count).map { UInt8($0 * 31 % 251) ^ seed }) }
    private var part: URL { destination.appendingPathComponent("Trip/.b.mp4.bridgey-part") }
    private func exists(_ url: URL) -> Bool { FileManager.default.fileExists(atPath: url.path) }

    private final class Phone {
        let transport = FakeFolderTransport()
        let clock = ManualFolderClock(now: Date())
        let recorder = ReceiveRecorder()
        var session: FolderReceiveSession!
        var accept: FolderAcceptPayload? { transport.of(FolderKind.accept).last.map { transport.decode(FolderAcceptPayload.self, $0) } }
        var rejected: String? { transport.of(FolderKind.rejected).last.map { transport.decode(FolderRejectedPayload.self, $0).code } }
        var entryFailed: String? { transport.of(FolderKind.entryFailed).last.map { transport.decode(FolderEntryFailedPayload.self, $0).code } }
    }

    /// Offers `scan` with every page; `marked` as a sender with the key marks it. The cut-off file is read on the spot.
    private func deliver(_ scan: FolderScan, resume: Bool, marked: Bool? = nil, peer: String = "phone-1") -> Phone {
        let phone = Phone()
        phone.transport.resumesInsideFiles = true
        var plan = FolderSendPlan(folderTransferID: id, scan: scan, destination: nil, resume: resume)
        plan.resumable = marked ?? resume
        let receive = ReceivePlan(directory: destination, destinationLabel: "Received", policy: .ask, downloadRequestId: nil, purpose: nil, whereFrom: nil, displayName: "Trip")
        phone.session = FolderReceiveSession(offer: plan.offer, peerID: peer, peerName: "Phone", plan: receive, transport: phone.transport, clock: phone.clock,
                                             journals: journals, events: phone.recorder, readAgain: { descriptor, length, _, done in
            done(try? FileResume.hashPrefix(descriptor: descriptor, length: length))
            close(descriptor)
        })
        phone.session.start()
        for page in plan.pages { phone.session.manifestPage(page, plaintextBytes: 500) }
        phone.clock.advance(0)
        return phone
    }

    private func index(_ path: String, _ scan: FolderScan) -> Int { scan.entries.firstIndex { $0.path == path }! }

    @discardableResult
    private func offer(_ path: String, _ scan: FolderScan, to phone: Phone, at offset: Int64? = nil) -> String {
        let transfer = UUID().uuidString.lowercased(), entry = scan.entries[index(path, scan)]
        phone.session.fileOffer(FolderFileOfferPayload(transferId: transfer, name: path, mimeType: "application/octet-stream", size: entry.size!, sha256: entry.sha256!,
                                                       folderTransferId: id, entry: index(path, scan), path: path, offset: offset.map(FolderFileOffset.init)))
        return transfer
    }

    private func send(_ path: String, _ scan: FolderScan, _ data: Data, to phone: Phone, at offset: Int? = nil, upTo end: Int? = nil) {
        let transfer = offer(path, scan, to: phone, at: offset.map(Int64.init))
        var at = offset ?? 0, sequence: Int64 = 0
        while at < end ?? data.count {
            let next = min(data.count, at + 256 * 1024)
            phone.session.chunk(transfer, sequence: sequence, data: data.subdata(in: at..<next))
            (at, sequence) = (next, sequence + 1)
        }
        if end == nil { phone.session.fileComplete(transfer, sha256: scan.entries[index(path, scan)].sha256!) }
    }

    /// a.txt arrived, and b.mp4 up to a little over 2 MiB.
    private func cutOff() throws {
        let (scan, _) = trip
        let phone = deliver(scan, resume: false)
        send("a.txt", scan, Data("alpha".utf8), to: phone)
        send("b.mp4", scan, film, to: phone, upTo: 2 * block + 1)
        phone.session.interrupt()
        XCTAssertEqual(phone.recorder.finished.last?.0, .interrupted(resumable: true))
        XCTAssertTrue(exists(part), "the cut-off file is kept")
        XCTAssertEqual(try XCTUnwrap(journals.read(id)).kept.values.first?.length, Int64(2 * block))
    }

    private func complete(_ phone: Phone, sent: Int) {
        phone.session.folderComplete(FolderCompletePayload(folderTransferId: id, sentFiles: sent, failedCount: 0, failed: []))
    }

    func testTheFolderGoesOnInsideTheCutOffFile() throws {
        try cutOff()
        XCTAssertEqual(journals.recover().count, 1, "what a new run does first")
        XCTAssertTrue(exists(part))
        let (scan, _) = trip
        let phone = deliver(scan, resume: true)
        XCTAssertEqual(phone.transport.kinds.first, "files.resume.wait")
        XCTAssertEqual(phone.accept?.partial, FolderPartial(entry: index("b.mp4", scan), offset: Int64(2 * block), prefix: Data(SHA256.hash(data: film.prefix(2 * block)))))
        send("b.mp4", scan, film, to: phone, at: 2 * block)
        send("c.txt", scan, Data("last".utf8), to: phone)
        complete(phone, sent: 2)
        XCTAssertEqual(phone.recorder.finished.last?.0, .complete)
        XCTAssertEqual(phone.recorder.finished.last?.1.alreadyThere, Int64(5 + 2 * block), "neither a.txt nor the first 2 MiB went again")
        XCTAssertEqual(try Data(contentsOf: destination.appendingPathComponent("Trip/b.mp4")), film)
        XCTAssertFalse(exists(part))
        XCTAssertNil(journals.read(id))
    }

    func testAFileThatChangedAtItsSourceComesWholeAndWhatArrivedStays() throws {
        try cutOff()
        let newer = bytes(2 * block + 9, 7)
        let (changed, _) = memoryScan(rootName: "Trip", files: [("a.txt", Data("other".utf8)), ("b.mp4", newer), ("c.txt", Data("last".utf8))])
        let phone = deliver(changed, resume: true)
        XCTAssertNotNil(phone.accept)
        XCTAssertNil(phone.accept?.partial, "nothing of the old file is offered")
        XCTAssertFalse(exists(part), "and it goes")
        send("b.mp4", changed, newer, to: phone)
        send("c.txt", changed, Data("last".utf8), to: phone)
        complete(phone, sent: 2)
        XCTAssertEqual(try Data(contentsOf: destination.appendingPathComponent("Trip/b.mp4")), newer)
        XCTAssertEqual(try Data(contentsOf: destination.appendingPathComponent("Trip/a.txt")), Data("alpha".utf8))
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: destination.appendingPathComponent("Trip").path).sorted(), ["a.txt", "b.mp4", "c.txt"])
    }

    func testResumeDataFromAPeerIsCheckedLikeANewFolder() throws {
        try cutOff()
        let (scan, _) = trip
        XCTAssertEqual(deliver(scan, resume: true, peer: "phone-2").rejected, FolderCode.resumeUnavailable)
        let (other, _) = memoryScan(rootName: "Trip", files: [("a.txt", Data("alpha".utf8)), ("b.mp4", film), ("d.txt", Data("last".utf8))])
        XCTAssertEqual(deliver(other, resume: true).rejected, FolderCode.resumeUnavailable, "other paths")
        let (changed, _) = memoryScan(rootName: "Trip", files: [("a.txt", Data("alpha".utf8)), ("b.mp4", film), ("c.txt", Data("else".utf8))])
        XCTAssertEqual(deliver(changed, resume: true, marked: false).rejected, FolderCode.resumeUnavailable, "a change nobody marked")
        XCTAssertTrue(exists(part), "a refusal costs nothing")
        // Chunks may start only where this Mac said it stopped.
        let phone = deliver(scan, resume: true)
        offer("b.mp4", scan, to: phone, at: Int64(block))
        XCTAssertEqual(phone.entryFailed, FolderCode.invalidMessage)
        XCTAssertFalse(exists(part))
        let malformed = try JSONDecoder().decode(FolderFileOffset.self, from: Data("\"2\"".utf8))
        XCTAssertEqual(malformed.value, -1)
    }

    func testAPartSwappedForALinkIsNeverWrittenThrough() throws {
        try cutOff()
        let victim = base.appendingPathComponent("victim")
        try film.write(to: victim)
        try FileManager.default.removeItem(at: part)
        try FileManager.default.createSymbolicLink(at: part, withDestinationURL: victim)
        let (scan, _) = trip
        let phone = deliver(scan, resume: true)
        XCTAssertNotNil(phone.accept)
        XCTAssertNil(phone.accept?.partial)
        XCTAssertEqual(try Data(contentsOf: victim), film)
    }

    func testAnOlderSenderAndACancelLeaveNothingBehind() throws {
        try cutOff()
        let (scan, _) = trip
        let older = deliver(scan, resume: true, marked: false)
        XCTAssertNil(older.accept?.partial)
        XCTAssertFalse(older.transport.kinds.contains("files.resume.wait"))
        XCTAssertFalse(exists(part), "it sends that file again from byte zero")
        send("b.mp4", scan, film, to: older, upTo: 2 * block + 1)
        older.session.interrupt()
        XCTAssertTrue(exists(part))
        let cancelled = deliver(scan, resume: true)
        cancelled.session.cancelHere()
        XCTAssertFalse(exists(part))
        XCTAssertNil(journals.read(id))
        XCTAssertTrue(exists(destination.appendingPathComponent("Trip/a.txt")), "what arrived stays")
    }

    // MARK: Sending

    private func sender(_ partial: FolderPartial?, resumes: Bool = true) -> FakeFolderTransport {
        let transport = FakeFolderTransport(), clock = ManualFolderClock()
        transport.resumesInsideFiles = resumes
        let (scan, contents) = trip
        var plan = FolderSendPlan(folderTransferID: id, scan: scan, destination: nil, resume: true)
        plan.resumable = resumes
        let session = FolderSendSession(plan: plan, alreadyCompleted: [0], transport: transport, clock: clock, files: MemoryFolderFiles(contents: contents), events: nil)
        session.start()
        session.receivedAccept(FolderAcceptPayload(folderTransferId: id, rootName: "Trip", destinationLabel: "", choice: .none, completedBitmap: nil, partial: partial))
        clock.advance(0)
        return transport
    }

    func testTheSenderStartsWhereBothAgreeAndFromZeroOtherwise() {
        let prefix = Data(SHA256.hash(data: film.prefix(2 * block))), entry = 1
        let agreed = sender(FolderPartial(entry: entry, offset: Int64(2 * block), prefix: prefix))
        XCTAssertEqual(agreed.decode(FolderOfferPayload.self, agreed.messages[0]).resumable, LenientFlag(true))
        XCTAssertEqual(agreed.decode(FolderFileOfferPayload.self, agreed.of("files.offer")[0]).offset, FolderFileOffset(Int64(2 * block)))
        XCTAssertEqual(agreed.of("files.chunk").first?.payload?.prefix(1_000), film.subdata(in: 2 * block..<2 * block + 1_000))
        for partial in [FolderPartial(entry: entry, offset: Int64(block), prefix: prefix), FolderPartial(entry: entry, offset: 1_000_000, prefix: prefix),
                        FolderPartial(entry: 0, offset: 5, prefix: Data(SHA256.hash(data: Data("alpha".utf8)))), FolderPartial(entry: 99, offset: 1, prefix: prefix)] {
            let wire = sender(partial)
            XCTAssertNil(wire.decode(FolderFileOfferPayload.self, wire.of("files.offer")[0]).offset)
            XCTAssertEqual(wire.of("files.chunk").first?.payload?.prefix(1_000), film.prefix(1_000))
        }
        let older = sender(FolderPartial(entry: entry, offset: Int64(2 * block), prefix: prefix), resumes: false)
        XCTAssertNil(older.decode(FolderOfferPayload.self, older.messages[0]).resumable)
        XCTAssertNil(older.decode(FolderFileOfferPayload.self, older.of("files.offer")[0]).offset)
    }

    func testOnlyFilesThatChangedAreReadAgain() throws {
        let source = base.appendingPathComponent("Source", isDirectory: true)
        try FileManager.default.createDirectory(at: source, withIntermediateDirectories: true)
        for (name, text) in [("a.txt", "one"), ("b.txt", "two"), ("c.txt", "three")] { try Data(text.utf8).write(to: source.appendingPathComponent(name)) }
        let accepted = hashedScan(source)
        let store = FolderJournalStore(directory: base.appendingPathComponent("sends"))
        let journal = FolderJournal(folderTransferId: id, deviceID: "phone", deviceName: "Phone", rootPath: source.path, bookmark: nil, displayName: "Source",
                                    rootName: accepted.rootName, options: accepted.options, destination: nil, destinationLabel: nil,
                                    manifestSha256: accepted.manifestDigest, fileCount: 3, totalSize: accepted.totalSize, createdAt: Date(), lastProgressAt: Date(), completed: [0])
        store.saveEntries(id, scan: accepted, root: source)
        store.save(journal)
        XCTAssertEqual(store.load(now: Date()).count, 1)
        let loaded = try XCTUnwrap(store.loadEntries(journal, root: source), "a restart finds the manifest")
        XCTAssertEqual(loaded.entries, accepted.entries)
        for name in ["a.txt", "b.txt"] { try Data("changed".utf8).write(to: source.appendingPathComponent(name)) }
        let now = try XCTUnwrap(FolderHasher.lookAgain(loaded, done: [0]))
        XCTAssertEqual(now.entries[0], accepted.entries[0], "a finished file is not looked at")
        XCTAssertEqual(now.entries[1].sha256, sha256Base64(Data("changed".utf8)))
        XCTAssertEqual(now.entries[2], accepted.entries[2])
        XCTAssertEqual(FolderLayout.compute(rootName: now.rootName, entries: now.entries), FolderLayout.compute(rootName: accepted.rootName, entries: accepted.entries))
        store.delete(id)
        XCTAssertNil(store.loadEntries(journal, root: source))
    }

    // MARK: What is stored, and the shared vectors

    private func vectors(_ path: String) throws -> Data {
        var root = URL(fileURLWithPath: #filePath)
        while !FileManager.default.fileExists(atPath: root.appendingPathComponent("protocol/test-vectors").path) { root.deleteLastPathComponent() }
        return try Data(contentsOf: root.appendingPathComponent("protocol/test-vectors/\(path)"))
    }

    func testAJournalWithACutOffFileReadsBackAndBadLinesDoNot() throws {
        let text = try XCTUnwrap(String(data: vectors("migrations/macos/folder-receives-1.2/3b2f6c1a-8e4d-4f7a-b1c2-0d9e8f7a6b55.journal"), encoding: .utf8))
        let record = try XCTUnwrap(ReceiveJournalStore.parse(text, modified: Date()))
        XCTAssertTrue(record.header.isValid)
        XCTAssertNotNil(record.header.layoutSha256)
        XCTAssertEqual(Set(record.kept.keys), [1])
        XCTAssertEqual(record.kept[1]?.path, "/Users/test/Downloads/Bridgey/Trip/.b c.mp4.bridgey-part")
        XCTAssertNil(ReceiveJournalStore.folder("/etc", below: base.path))
        XCTAssertNil(ReceiveJournalStore.folder(base.path + "/../..", below: base.path))
    }

    func testSharedVectors() throws {
        let all = try XCTUnwrap(JSONSerialization.jsonObject(with: vectors("files-resume-v1.json")) as? [String: Any])
        for case let c as [String: Any] in try XCTUnwrap(all["folderAccept"] as? [Any]) {
            let sizes = c["entrySizes"] as? [String: Int64] ?? [:]
            var got: FolderPartial?
            if let raw = c["partial"] as? [String: Any] {
                let partial = try JSONDecoder().decode(FolderPartial.self, from: JSONSerialization.data(withJSONObject: raw))
                got = partial.fits(size: sizes[String(partial.entry)]) ? partial : nil
            }
            XCTAssertEqual(got.map { Int64($0.entry) }, ((c["expect"] as? [String: Any])?["entry"] as? NSNumber)?.int64Value, "\(c["name"] ?? "")")
            XCTAssertEqual(got?.offset, ((c["expect"] as? [String: Any])?["offset"] as? NSNumber)?.int64Value, "\(c["name"] ?? "")")
        }
        for case let c as [String: Any] in try XCTUnwrap(all["folderLayout"] as? [Any]) {
            let entries = (c["entries"] as? [[String: String]] ?? []).map { e in
                e["type"] == "dir" ? ManifestEntry.dir(e["path"]!) : ManifestEntry(type: .file, path: e["path"]!, size: nil, sha256: nil, modified: nil)
            }
            XCTAssertEqual(FolderLayout.compute(rootName: c["rootName"] as! String, entries: entries), c["layoutSha256"] as? String, "\(c["name"] ?? "")")
        }
    }

    func testLateCancelsAreToldOnceAndOnlyTheirOwnPartialGoes() {
        let file = base.appendingPathComponent("late-cancels.json"), at = Date(timeIntervalSince1970: 1_800_000_000)
        LateCancels(fileURL: file, clock: { at }).add(peer: "phone", folder: true, id: id)
        let restarted = LateCancels(fileURL: file, clock: { at.addingTimeInterval(60) })
        XCTAssertTrue(restarted.take("mac").isEmpty)
        XCTAssertEqual(restarted.take("phone").map(\.id), [id])
        XCTAssertTrue(LateCancels(fileURL: file, clock: { at }).take("phone").isEmpty)
        restarted.add(peer: "phone", folder: false, id: id)
        XCTAssertTrue(LateCancels(fileURL: file, clock: { at.addingTimeInterval(90_000) }).take("phone").isEmpty, "a day later its partial is gone by itself")

        let peer = "7e57d00d-0000-4000-8000-0000000000aa", hash = sha256Base64(Data("a".utf8))
        var store = ResumeStore(records: [ResumeRecord(peer: peer, size: 9, sha256: hash, length: 1, prefix: hash, dir: "/tmp/r", part: "a.bridgey-part", name: "a", updated: 5, transfer: id)])
        XCTAssertTrue(store.drop(peer: "7e57d00d-0000-4000-8000-0000000000bb", transfer: id).isEmpty)
        XCTAssertEqual(store.drop(peer: peer, transfer: id).map(\.lastPathComponent), ["a.bridgey-part"])
    }
}
