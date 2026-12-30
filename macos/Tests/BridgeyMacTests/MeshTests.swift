import XCTest
@testable import BridgeyMac

/// Invites `v: 2` and Update all passed on once, against the vectors Android and Rust use too.
final class MeshTests: XCTestCase {
    private let run = "7e57d00d-0000-4000-8000-0000000000b1"
    private let t0 = Date(timeIntervalSince1970: 1_800_000_000)

    private func vectors(_ name: String) throws -> [String: Any] {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let data = try Data(contentsOf: root.appendingPathComponent("protocol/test-vectors/\(name)"))
        return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
    }

    func testSignsTheLinkAndBothKindsOfDevice() throws {
        let vectors = try vectors("invite-v2.json")
        let invite = try XCTUnwrap(vectors["invite"] as? [String: Any]), t = try XCTUnwrap(vectors["transcript"] as? [String: Any])
        let signed = MeshInvites.transcript(tunnel: Data(base64Encoded: t["tunnel"] as! String)!, hash: invite["hash"] as! String,
                                            initiator: t["initiatorPlatform"] as! String, responder: t["responderPlatform"] as! String)
        XCTAssertEqual(signed.base64EncodedString(), t["expected"] as? String)
        XCTAssertEqual(MeshInvites.platforms, Set(vectors["platforms"] as! [String]))
    }

    func testTakesOnlyKnownKindsAndTheOneTheLinkNamed() {
        XCTAssertEqual(MeshInvites.accepted("windows", expected: nil), "windows")
        XCTAssertNil(MeshInvites.accepted("cli", expected: "macos"), "the link said a Mac")
        XCTAssertNil(MeshInvites.accepted("ios", expected: nil))
        XCTAssertNil(MeshInvites.accepted(nil, expected: nil))
        XCTAssertFalse(TunnelRules.inviteAllowed(trusted: true, committed: true, protocolVersion: 2))
        XCTAssertFalse(TunnelRules.inviteAllowed(trusted: false, committed: false, protocolVersion: 2))
        XCTAssertFalse(TunnelRules.inviteAllowed(trusted: false, committed: true, protocolVersion: 1))
        XCTAssertTrue(TunnelRules.inviteAllowed(trusted: false, committed: true, protocolVersion: 2))
    }

    @MainActor func testPairedByLinkIsKeptApartAndNeverForwards() {
        let defaults = UserDefaults(suiteName: "mesh-tests")!
        defaults.removePersistentDomain(forName: "mesh-tests")
        let settings = BridgeySettings(defaults: defaults)
        settings.markInvited("a", platform: "macos")
        settings.markAgent("a")
        XCTAssertTrue(BridgeyFeature.allCases.allSatisfy { !settings.isEnabled($0, for: "a") }, "everything starts off")
        settings.unmarkAgent("a")
        settings.setForwardsUpdates("a", true)
        XCTAssertFalse(settings.updateForwarders.contains("a"))
        XCTAssertEqual(BridgeySettings(defaults: defaults).invitedDevices["a"], "macos", "the label stays")
        settings.removeDevice("a")
        XCTAssertNil(settings.invitedDevices["a"])
    }

    func testReadsAndWritesTheRun() throws {
        for case let item as [String: Any] in try XCTUnwrap(vectors("mesh-updates-v1.json")["start"] as? [Any]) {
            let name = item["name"] as! String, expect = item["expect"] as! [String: Any]
            let request = try XCTUnwrap(UpdateStartRequest.decode(JSONSerialization.data(withJSONObject: item["plaintext"]!)), name)
            XCTAssertEqual(request.runID, expect["runId"] as? String, name)
            XCTAssertEqual(request.forward, expect["forward"] as? Bool, name)
            XCTAssertEqual(try UpdateStartRequest.decode(JSONSerialization.data(withJSONObject: request.payload)), request, name)
        }
    }

    func testPassesARunOnOnce() throws {
        for case let item as [String: Any] in try XCTUnwrap(vectors("mesh-updates-v1.json")["steps"] as? [Any]) {
            var seen = SeenUpdateRuns()
            for step in item["steps"] as! [[String: Any]] {
                let request = UpdateStartRequest(requestID: "r", runID: run, forward: step["forward"] as! Bool)
                let got = seen.decide(from: step["from"] as! String, request, mayForward: step["mayForward"] as! Bool, now: t0)
                let expect: MeshStart = switch step["expect"] as! String {
                case "update_and_forward": .updateAndForward
                case "seen": .seen
                default: .updateOnly
                }
                XCTAssertEqual(got, expect, item["name"] as! String)
            }
        }
        let relayed = try XCTUnwrap(vectors("mesh-updates-v1.json")["relayedSettings"] as? [String])
        XCTAssertEqual(Set(relayed), Set(SyncKey.relayed.map(\.rawValue)))
    }

    /// 28 December: a Mac accepted, stayed connected and never finished, so the run never ended and blocked the next one.
    func testADeviceThatStopsGettingAnywhereNoLongerHoldsTheRun() {
        for stuck in [PeerUpdateState.checking, .downloading, .ready, .installing] {
            func status(_ state: PeerUpdateState, build: Int = 1) -> PeerUpdateStatus {
                PeerUpdateStatus(platform: .macos, edition: "rr", app: "1.0.\(build)", build: build, channel: .stable, state: state,
                                 target: state == .current ? nil : "1.0.2", remoteStart: true, checkedAt: 0)
            }
            let entry = UpdatePlanEntry(id: "a", name: "Office Mac", isLocal: false, app: "1.0.1", build: 1, channel: .stable, kind: .update(to: "1.0.2", toBuild: 2))
            let started = UpdateRun.start(plan: UpdatePlan(entries: [entry]), now: t0, newID: { UUID().uuidString.lowercased() })!
            var run = started.run
            XCTAssertEqual(started.starts[0].request.runID, run.id)
            XCTAssertTrue(started.starts[0].request.forward)
            run.result(from: "a", UpdateStartResult(requestID: started.starts[0].request.requestID), now: t0)
            run.status(from: "a", status(stuck), now: t0)
            _ = run.tick(now: t0.addingTimeInterval(UpdateRun.stallLimit))
            XCTAssertTrue(run.finished, "\(stuck)")
            XCTAssertEqual(run.items[0].step, .failed(.timedOut), "\(stuck)")
            run.status(from: "a", status(.current, build: 2), now: t0.addingTimeInterval(700))
            XCTAssertEqual(run.items[0].step, .done("1.0.2"), "\(stuck): it managed after all")
        }
    }
}
