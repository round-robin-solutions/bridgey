import CryptoKit
import Network
import XCTest
@testable import BridgeyMac

/// protocol/test-vectors/guest-v1.json (draft guest_draft1) against this app's own rules, as Android and rust/client do, and
/// the pairing file with a guest in it.
final class GuestTests: XCTestCase {
    private let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("../../../protocol").standardizedFileURL

    private func json(_ path: String) throws -> [String: Any] {
        try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: root.appendingPathComponent(path))) as? [String: Any])
    }

    private func vectors() throws -> [String: Any] { try json("test-vectors/guest-v1.json") }

    private func milliseconds(_ value: Any?) -> Int64 { (value as? NSNumber)?.int64Value ?? -1 }

    func testOnlyTheListedKindsPass() throws {
        let contract = try XCTUnwrap(json("messages.json")["messages"] as? [[String: Any]]).compactMap { $0["kind"] as? String }
        let allowed = try XCTUnwrap(vectors()["allowed"] as? [String: [String]])
        let open = Set(allowed["open"] ?? []), ending = Set(allowed["ending"] ?? [])
        for kind in contract + open + ["input.pointer", "speed.start", "not.a.kind"] {
            XCTAssertEqual(GuestRules.allowed(kind, .open), open.contains(kind), kind)
            XCTAssertEqual(GuestRules.allowed(kind, .ending), ending.contains(kind), kind)
            XCTAssertFalse(GuestRules.allowed(kind, .over), kind)
        }
        XCTAssertEqual(GuestRules.shown, Set(try XCTUnwrap(vectors()["shown"] as? [String])))
    }

    func testRestartAndClock() throws {
        for item in try XCTUnwrap(vectors()["start"] as? [[String: Any]]) {
            XCTAssertEqual(GuestRules.overAtStart(wall: milliseconds(item["wall"]), expiresAt: milliseconds(item["expiresAt"]), seenAt: milliseconds(item["seenAt"])),
                           item["over"] as? Bool, "\(item["name"] ?? "")")
        }
        for item in try XCTUnwrap(vectors()["clock"] as? [[String: Any]]) {
            let steps = try XCTUnwrap(item["steps"] as? [[String: Any]])
            var step = steps[0]
            let clock = GuestClock(wall: { self.milliseconds(step["wall"]) }, counter: { self.milliseconds(step["counter"]) })
            for next in steps {
                step = next
                XCTAssertEqual(clock.now(), milliseconds(next["now"]), "\(item["name"] ?? "")")
            }
        }
    }

    func testNetworksAndPayloads() throws {
        for item in try XCTUnwrap(vectors()["networks"] as? [[String: Any]]) {
            let peer = try XCTUnwrap(item["peer"] as? String)
            XCTAssertEqual(GuestRules.sameNetwork(peer: NWEndpoint.Host(peer), local: (item["local"] as? String).map { NWEndpoint.Host($0) }), item["same"] as? Bool, peer)
        }
        for item in try XCTUnwrap(vectors()["messages"] as? [[String: Any]]) {
            let plaintext = Data(try XCTUnwrap(item["plaintext"] as? String).utf8)
            if item["kind"] as? String == GuestKind.state {
                XCTAssertEqual(GuestRules.decodeState(plaintext), (item["secondsLeft"] as? NSNumber)?.int64Value)
            } else {
                XCTAssertEqual(GuestRules.decodeText(plaintext), item["text"] as? String)
            }
        }
    }

    func testASessionThatWasAGuestLinkNeverFallsBack() {
        let link = GuestLink()
        XCTAssertTrue(link.mayLeave("clipboard.update"), "a permanent device")
        link.open(until: 2_000_000, clock: GuestClock(wall: { 1_000_000 }, counter: { 0 }))
        XCTAssertFalse(link.mayLeave("clipboard.update"))
        XCTAssertTrue(link.mayLeave("files.offer"))
        link.end()
        XCTAssertEqual(link.phase, .over)
        XCTAssertFalse(link.mayLeave("clipboard.update"))
        XCTAssertTrue(link.mayLeave(GuestKind.state), "the word that it ended")
    }

    /// trust-v3.guest.json: the phones are permanent, the guest is in its own list, and it goes once its time is over.
    func testThePairingFileKeepsAGuestApartAndDropsItAfterItsTime() throws {
        let data = try Data(contentsOf: root.appendingPathComponent("test-vectors/migrations/macos/trust/trust-v3.guest.json"))
        let contents = try PairingFileFormat.decode(data)
        let guests = contents.devices.values.filter(\.isGuest)
        XCTAssertEqual(guests.map(\.name), ["Guest phone"])
        XCTAssertEqual(try PairingFileFormat.decode(PairingFileFormat.encode(contents)), contents)
        let written = try XCTUnwrap(JSONSerialization.jsonObject(with: PairingFileFormat.encode(contents)) as? [String: Any])
        XCTAssertEqual((written["devices"] as? [[String: Any]])?.contains { $0["name"] as? String == "Guest phone" }, false,
                       "an older build reads only this list, and must not find a guest in it")

        // Other code finds guests by these names (invites, Update all, settings sync): a rename would let them through.
        let record = try XCTUnwrap((written["guests"] as? [[String: Any]])?.first)
        XCTAssertEqual(record["guest"] as? Bool, true)
        XCTAssertNotNil(record["expiresAt"])

        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("bridgey-guest-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try data.write(to: directory.appendingPathComponent(MacPairingStore.fileName))
        let store = MacPairingStore(directory: directory)
        let phones = contents.devices.count - 1
        // The fixture's guest ends in 2100, further away than any guest link lasts: a damaged end time does not count.
        let registry = MacTrustRegistry(store: store, migrating: [])
        XCTAssertEqual(registry.devices.count, phones)
        XCTAssertTrue(registry.guests.isEmpty)
        XCTAssertFalse(String(decoding: try Data(contentsOf: directory.appendingPathComponent(MacPairingStore.fileName)), as: UTF8.self).contains("Guest phone"))
    }
}
