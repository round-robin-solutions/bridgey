import CryptoKit
import Foundation

/// Where pairing sessions meet the saved keys: taking a `pairing.confirm`, saving the device, and forgetting it. Apart from
/// the coordinator (Pairing.swift), so tests run it on real sessions and a real pairing file without the app.
struct SessionTrust {
    let devices: MacTrustRegistry
    let sessions: SessionRegistry<Session>

    /// pairing.confirm: the key it carries against the saved one, then its proof and its signature over `transcript`.
    /// Throws when the session must close, with the reason on the session.
    func takeConfirm(_ message: PairingMessage, in current: Session, transcript: Data) throws {
        guard message.sessionId == current.id, let pairingKey = current.pairingKey,
              let remoteID = message.deviceId,
              remoteID == current.remoteDeviceID,
              let identityKey = message.identityKey,
              let proof = message.proof,
              let signature = message.signature else { throw PairingError.invalidMessage }
        let saved = devices.identityKey(for: remoteID)
        guard SessionSecurity.identityAllowed(saved: saved, received: identityKey, showedCode: current.showedCode) else {
            current.failure = saved == nil ? .invalid : .identityChanged
            if !current.showedCode { current.dropReason = "not_trusted" }
            throw PairingError.invalidMessage
        }
        current.failure = .codeRejected
        guard verifyConfirmationProof(proof, key: pairingKey, sessionID: current.id, deviceID: remoteID, identityKey: identityKey),
              Self.verifySignature(signature, identityKey: identityKey, data: transcript)
        else { throw PairingError.invalidMessage }
        current.failure = nil
        current.remoteIdentityKey = identityKey
        current.remoteConfirmed = true
    }

    /// The same check when both ends have confirmed, right before the session becomes the device's and is saved: the saved
    /// key may have gone or changed since the confirm came.
    func mayFinish(_ current: Session) -> Bool {
        guard let identityKey = current.remoteIdentityKey else { return false }
        return SessionSecurity.identityAllowed(saved: devices.identityKey(for: current.remoteDeviceID), received: identityKey,
                                               showedCode: current.showedCode)
    }

    /// Saves the device of a session both ends confirmed. A session without a code never makes a new record, also when the
    /// account list still names the device.
    /// `guestUntil`: a guest from here on. A reconnect keeps a guest the guest it is; a code confirmed without choosing
    /// guest makes a permanent device of one that was a guest.
    func save(_ current: Session, guestUntil: Int64? = nil) -> Bool {
        guard mayFinish(current), let identityKey = current.remoteIdentityKey,
              current.showedCode || !devices.isAccountOnly(current.remoteDeviceID) else { return false }
        return devices.remember(deviceID: current.remoteDeviceID, name: current.peerName, identityKey: identityKey,
                                guestUntil: guestUntil, keepsGuest: !current.showedCode)
    }

    /// Deletes the device's record. Returns the sessions still waiting that name the device, by its offer or answer, or by
    /// this Mac's dial or tunnel to it: the caller closes them.
    func forget(_ deviceID: String) -> [Session] {
        devices.remove(deviceID: deviceID)
        let id = deviceID.lowercased()
        return sessions.pendingSessions.filter { current in
            [current.remoteDeviceID, current.dialDeviceID, current.tunnel?.peer].contains { $0?.lowercased() == id }
        }
    }

    private static func verifySignature(_ value: String, identityKey: String, data: Data) -> Bool {
        guard let publicData = Data(base64Encoded: identityKey),
              let signatureData = Data(base64Encoded: value),
              let publicKey = try? P256.Signing.PublicKey(x963Representation: publicData),
              let signature = try? P256.Signing.ECDSASignature(derRepresentation: signatureData) else { return false }
        return publicKey.isValidSignature(signature, for: data)
    }
}
