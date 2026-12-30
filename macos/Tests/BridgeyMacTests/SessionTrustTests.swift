import CryptoKit
import Foundation
import Network
import XCTest
@testable import BridgeyMac

/// Reconnects, pairings and Forget against the saved keys (SessionTrust.swift), on real sessions, the real handshake
/// functions and a pairing file in a temporary folder. Nothing here opens a connection.
final class SessionTrustTests: XCTestCase {
    private let macID = "11111111-0000-4000-8000-000000000001"
    private let phoneID = "a1b2c3d4-0000-4000-8000-000000000002"
    private let otherID = "a1b2c3d4-0000-4000-8000-000000000003"
    private var directory: URL!
    private var trust: SessionTrust!

    override func setUpWithError() throws {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent("bridgey-session-trust-\(UUID().uuidString)", isDirectory: true)
        trust = SessionTrust(devices: savedDevices(), sessions: SessionRegistry<Session>(localDeviceID: macID))
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    /// The pairing file as a new launch would read it.
    private func savedDevices() -> MacTrustRegistry {
        MacTrustRegistry(store: MacPairingStore(directory: directory, keychain: FakeKeychain()), migrating: [])
    }

    private func publicKey(_ key: P256.Signing.PrivateKey) -> String { key.publicKey.x963Representation.base64EncodedString() }

    private func remember(_ key: P256.Signing.PrivateKey, as id: String? = nil) {
        XCTAssertTrue(trust.devices.remember(deviceID: id ?? phoneID, name: "Phone", identityKey: publicKey(key)))
    }

    private func newSession() -> Session {
        Session(connection: NWConnection(host: "127.0.0.1", port: 9, using: .tcp), peerName: "Phone")
    }

    /// A session the phone opened, up to where both ends have the session key. Without a code it is a reconnect: this Mac
    /// answers it and confirms by itself, because the offer names a trusted device.
    private func offered(code: Bool, protocolVersion: Int64 = 2) throws -> Session {
        let trusted = trust.devices.identityKey(for: phoneID) != nil
        XCTAssertEqual(PairingRules.inboundOffer(trusted: trusted, committed: code, remoteProtocol: protocolVersion, armed: code),
                       .answer(chargesLimiter: code))
        let phone = P256.KeyAgreement.PrivateKey()
        let mac = P256.KeyAgreement.PrivateKey()
        let current = newSession()
        current.id = UUID().uuidString.lowercased()
        current.remoteDeviceID = phoneID
        current.remoteProtocol = protocolVersion
        current.privateKey = mac
        current.localEphemeralKey = mac.publicKey.x963Representation.base64EncodedString()
        current.remoteEphemeralKey = phone.publicKey.x963Representation.base64EncodedString()
        if code {
            current.remoteCommitment = SessionSecurity.commitment(sessionID: current.id, publicKey: current.remoteEphemeralKey)
        }
        let material = try pairingMaterial(privateKey: mac, remoteKey: current.remoteEphemeralKey, sessionID: current.id,
                                           sasKeys: code ? (current.remoteEphemeralKey, current.localEphemeralKey) : nil)
        current.code = material.code
        current.pairingKey = material.key
        if protocolVersion >= 2 { current.envelopeKey = SessionSecurity.envelopeKey(sessionKey: material.key) }
        XCTAssertEqual(PairingRules.autoConfirms(trusted: trusted, current.position), !code)
        if code { current.token = UUID().uuidString.lowercased() }
        current.localConfirmed = true
        trust.sessions.addPending(current, initiatedLocally: false)
        return current
    }

    private func transcript(_ current: Session) -> Data {
        Data(["bridgey-auth-v1", current.id, phoneID, macID, current.remoteEphemeralKey, current.localEphemeralKey]
            .joined(separator: "\0").utf8)
    }

    /// The phone's pairing.confirm with `key`, whole and correctly signed.
    private func confirm(_ current: Session, with key: P256.Signing.PrivateKey) throws -> PairingMessage {
        PairingMessage(
            kind: "pairing.confirm", sessionId: current.id, deviceId: phoneID, identityKey: publicKey(key),
            proof: confirmationProof(key: try XCTUnwrap(current.pairingKey), sessionID: current.id, deviceID: phoneID, identityKey: publicKey(key)),
            signature: try key.signature(for: transcript(current)).derRepresentation.base64EncodedString()
        )
    }

    /// What the coordinator does with a pairing.confirm. False: the session closed.
    private func deliver(_ message: PairingMessage, to current: Session) -> Bool {
        do { try trust.takeConfirm(message, in: current, transcript: transcript(current)) } catch { return false }
        guard trust.mayFinish(current) else { return false }
        return trust.save(current)
    }

    private func assertNothingSaved(file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertNil(trust.devices.identityKey(for: phoneID), "a record was saved", file: file, line: line)
        XCTAssertTrue(savedDevices().devices.isEmpty, "the pairing file has a record", file: file, line: line)
    }

    // MARK: Reconnects

    func testAReconnectWithTheSavedKeyConnects() throws {
        let key = P256.Signing.PrivateKey()
        remember(key)
        for version in [Int64(1), 2] {
            let current = try offered(code: false, protocolVersion: version)
            XCTAssertTrue(deliver(try confirm(current, with: key), to: current), "protocol \(version)")
            XCTAssertEqual(savedDevices().identityKey(for: phoneID), publicKey(key))
        }
    }

    func testAReconnectWithAnotherKeyCloses() throws {
        let key = P256.Signing.PrivateKey()
        remember(key)
        let current = try offered(code: false)
        XCTAssertFalse(deliver(try confirm(current, with: P256.Signing.PrivateKey()), to: current))
        XCTAssertEqual(savedDevices().identityKey(for: phoneID), publicKey(key))
    }

    func testAReconnectNeedsTheSavedKeyAfterForget() throws {
        let key = P256.Signing.PrivateKey()
        remember(key)
        let current = try offered(code: false)
        _ = trust.forget(phoneID)
        XCTAssertFalse(deliver(try confirm(current, with: key), to: current), "the session stayed open")
        XCTAssertEqual(current.dropReason, "not_trusted")
        assertNothingSaved()
    }

    func testAReconnectWithAnotherKeyAfterForgetCloses() throws {
        remember(P256.Signing.PrivateKey())
        let current = try offered(code: false)
        _ = trust.forget(phoneID)
        XCTAssertFalse(deliver(try confirm(current, with: P256.Signing.PrivateKey()), to: current), "the session stayed open")
        XCTAssertEqual(current.dropReason, "not_trusted")
        assertNothingSaved()
    }

    /// The record goes, or its key changes, after the confirm was taken.
    func testTheSavedKeyIsCheckedAgainBeforeSaving() throws {
        let key = P256.Signing.PrivateKey()
        remember(key)
        let forgotten = try offered(code: false)
        try trust.takeConfirm(try confirm(forgotten, with: key), in: forgotten, transcript: transcript(forgotten))
        _ = trust.forget(phoneID)
        XCTAssertFalse(trust.mayFinish(forgotten))
        XCTAssertFalse(trust.save(forgotten))
        assertNothingSaved()

        remember(key)
        let replaced = try offered(code: false)
        try trust.takeConfirm(try confirm(replaced, with: key), in: replaced, transcript: transcript(replaced))
        let newKey = P256.Signing.PrivateKey()
        remember(newKey)
        XCTAssertFalse(trust.mayFinish(replaced))
        XCTAssertFalse(trust.save(replaced))
        XCTAssertEqual(savedDevices().identityKey(for: phoneID), publicKey(newKey))
    }

    // MARK: Guests

    /// A phone paired with a code as a guest for an hour, which has reconnected once and is still a guest.
    private func pairedGuest(_ key: P256.Signing.PrivateKey) throws {
        let end = GuestRules.endsAt(now: trust.devices.guestClock.now(), length: GuestRules.hour)
        let first = try offered(code: true)
        try trust.takeConfirm(try confirm(first, with: key), in: first, transcript: transcript(first))
        XCTAssertTrue(trust.save(first, guestUntil: end))
        XCTAssertEqual(savedDevices().guest(phoneID)?.expiresAt, end)
        let again = try offered(code: false)
        XCTAssertTrue(deliver(try confirm(again, with: key), to: again))
        XCTAssertEqual(savedDevices().guest(phoneID)?.expiresAt, end, "a reconnect changed the guest")
    }

    func testAGuestsReconnectClosesAfterEndNow() throws {
        let key = P256.Signing.PrivateKey()
        try pairedGuest(key)
        let waiting = try offered(code: false)
        let another = try offered(code: false)
        let closed = trust.forget(phoneID).map(ObjectIdentifier.init)
        XCTAssertTrue(closed.contains(ObjectIdentifier(waiting)) && closed.contains(ObjectIdentifier(another)))
        // Also when its confirm was already on the way: with the old key, and with another one.
        XCTAssertFalse(deliver(try confirm(waiting, with: key), to: waiting), "the session stayed open")
        XCTAssertFalse(deliver(try confirm(another, with: P256.Signing.PrivateKey()), to: another), "the session stayed open")
        XCTAssertEqual(waiting.dropReason, "not_trusted")
        XCTAssertEqual(another.dropReason, "not_trusted")
        assertNothingSaved()
    }

    func testAGuestsReconnectClosesAfterItsTimeRanOut() throws {
        let key = P256.Signing.PrivateKey()
        try pairedGuest(key)
        let waiting = try offered(code: false)
        let another = try offered(code: false)
        let confirmed = try offered(code: false)
        try trust.takeConfirm(try confirm(confirmed, with: key), in: confirmed, transcript: transcript(confirmed))
        // The time is up and the record is still there: the timer that deletes it has not run yet.
        trust.devices.setGuest(phoneID, own: trust.devices.guestClock.now() - 1, peer: nil)
        XCTAssertNotNil(trust.devices.guest(phoneID))
        XCTAssertFalse(deliver(try confirm(waiting, with: key), to: waiting), "the session stayed open")
        XCTAssertEqual(waiting.dropReason, "not_trusted")
        XCTAssertFalse(trust.mayFinish(confirmed))
        XCTAssertFalse(trust.save(confirmed))
        // The timer ran.
        _ = trust.forget(phoneID)
        XCTAssertFalse(deliver(try confirm(another, with: P256.Signing.PrivateKey()), to: another), "the session stayed open")
        XCTAssertFalse(trust.save(confirmed))
        assertNothingSaved()
    }

    /// The record is gone and the account list still names the device: only that key goes on, and it is not saved.
    func testADeviceOnlyTheAccountListNamesIsNotSaved() throws {
        let key = P256.Signing.PrivateKey()
        remember(key)
        let waiting = try offered(code: false)
        let another = try offered(code: false)
        _ = trust.forget(phoneID)
        trust.devices.setAccountOnly([AccountPeer(id: phoneID, key: publicKey(key))])
        try trust.takeConfirm(try confirm(waiting, with: key), in: waiting, transcript: transcript(waiting))
        XCTAssertTrue(trust.mayFinish(waiting), "it may check this Mac's list")
        XCTAssertFalse(trust.save(waiting))
        XCTAssertFalse(deliver(try confirm(another, with: P256.Signing.PrivateKey()), to: another))
        XCTAssertTrue(savedDevices().devices.isEmpty, "the pairing file has a record")
    }

    // MARK: Pairings with a code

    func testAPairingWithACodeSavesANewDevice() throws {
        let key = P256.Signing.PrivateKey()
        let first = try offered(code: true)
        XCTAssertTrue(deliver(try confirm(first, with: key), to: first))
        XCTAssertEqual(savedDevices().identityKey(for: phoneID), publicKey(key))

        // Forgotten and paired again, with a new key.
        _ = trust.forget(phoneID)
        let newKey = P256.Signing.PrivateKey()
        let again = try offered(code: true)
        XCTAssertTrue(deliver(try confirm(again, with: newKey), to: again))
        XCTAssertEqual(savedDevices().identityKey(for: phoneID), publicKey(newKey))
    }

    func testAPairingWithACodeKeepsTheSavedKey() throws {
        let key = P256.Signing.PrivateKey()
        remember(key)
        let same = try offered(code: true)
        XCTAssertTrue(deliver(try confirm(same, with: key), to: same))
        let other = try offered(code: true)
        XCTAssertFalse(deliver(try confirm(other, with: P256.Signing.PrivateKey()), to: other))
        XCTAssertEqual(other.failure, .identityChanged)
        XCTAssertEqual(savedDevices().identityKey(for: phoneID), publicKey(key))
    }

    // MARK: Forget

    func testForgetClosesEveryWaitingSessionThatNamesTheDevice() throws {
        let key = P256.Signing.PrivateKey()
        remember(key)
        remember(P256.Signing.PrivateKey(), as: otherID)
        let waiting = try offered(code: false)
        let prompted = try offered(code: true)
        // Dialled, and not answered yet: only the dial names the device.
        let dialled = newSession()
        dialled.dialDeviceID = phoneID.uppercased()
        trust.sessions.addPending(dialled, initiatedLocally: true)
        let tunnelled = newSession()
        tunnelled.tunnel = ConnectTunnel(id: "t", port: 9, token: "", exporter: "", route: "direct", relay: nil, quicClient: true, peer: phoneID)
        trust.sessions.addPending(tunnelled, initiatedLocally: true)
        let other = newSession()
        other.dialDeviceID = otherID
        trust.sessions.addPending(other, initiatedLocally: true)
        let unnamed = newSession()
        trust.sessions.addPending(unnamed, initiatedLocally: false)

        let closed = trust.forget(phoneID)
        XCTAssertEqual(closed.map(ObjectIdentifier.init), [waiting, prompted, dialled, tunnelled].map(ObjectIdentifier.init))
        XCTAssertNotNil(trust.devices.identityKey(for: otherID))
    }
}
