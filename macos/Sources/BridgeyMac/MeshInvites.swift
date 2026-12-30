import CoreGraphics
import Foundation

/*
 * Invites `v: 2` (docs/protocol.md "Invites for every device"): this Mac pairs with another device of the person's own
 * that is somewhere else, by a link or its QR code. The shared Rust code makes and reads the links
 * (rust/proto/src/invite.rs, through the core library), so there is one strict reader. A server's `v: 1` invite is for
 * phones and the bridgey command only; this Mac refuses it. Android has the same rules in MeshInvite.kt.
 */

/// Both ends understand `runId` and `forward` in updates.start, and invites `v: 2`.
let meshFeatureKey = "mesh_draft1"

struct MeshInvite: Equatable {
    /// The core's label for the invite's one tunnel.
    let label: String
    let secret: Data
    /// base64(SHA-256(fragment)): both ends sign it, so an edited link cannot pair.
    let hash: String
    /// The inviter's name and kind as the link says them: only for the words before the code.
    let name: String
    let platform: String
    let expiresAt: Date
    /// Set for an invite made here: the link, and its QR code row by row (`1` is dark). Never logged.
    var link: String?
    var qr: [String] = []

    var madeHere: Bool { link != nil }
}

enum MeshInviteProblem: String, Equatable, Error {
    case invalid, expired, needsConnect
    case serverInvite = "version_1"
    case otherService = "other_service"

    var message: String {
        switch self {
        case .invalid: L10n.text("invite.invalid", fallback: "This is not a Bridgey invite.")
        case .expired: L10n.text("invite.expired", fallback: "This invite has ended. Make a new one.")
        case .needsConnect: L10n.text("invite.needsConnect", fallback: "Turn on Connect away from home first.")
        case .serverInvite: L10n.text("invite.server", fallback: "Open this link on your phone.")
        case .otherService: L10n.text("invite.otherService", fallback: "This invite is for another connection service.")
        }
    }
}

enum MeshInvites {
    static let linkPrefix = "bridgey://pair#"
    static let labelPrefix = "invite2:"
    static let ownPlatform = "macos"
    /// The kinds a signed confirm may name; the Rust reader holds links to the same list.
    static let platforms: Set<String> = ["android", "macos", "windows", "linux", "cli"]
    /// The joiner gives up after this long without a tunnel to the inviter.
    static let reachWithin: TimeInterval = 120

    /// One command to the shared code. Tests put the vectors here.
    nonisolated(unsafe) static var command: ([String: Any]) -> [String: Any] = { ConnectLibrary.shared()?.command(0, $0) ?? [:] }

    static func make(controlURL: String, name: String) -> MeshInvite? {
        let reply = command(["c": "invite.make", "controlUrl": controlURL, "name": name, "platform": ownPlatform])
        guard var invite = invite(reply), let link = reply["link"] as? String, let qr = reply["qr"] as? [String] else { return nil }
        invite.link = link
        invite.qr = qr
        return invite
    }

    static func read(_ text: String, controlURL: String) -> Result<MeshInvite, MeshInviteProblem> {
        let reply = command(["c": "invite.read", "controlUrl": controlURL, "text": text])
        if let invite = invite(reply) { return .success(invite) }
        return .failure((reply["error"] as? String).flatMap(MeshInviteProblem.init(rawValue:)) ?? .invalid)
    }

    private static func invite(_ reply: [String: Any]) -> MeshInvite? {
        guard reply["ok"] as? Bool == true, jsonInteger(reply["version"]) == 2,
              let label = reply["label"] as? String, label.hasPrefix(labelPrefix),
              let secret = (reply["secret"] as? String).flatMap({ Data(base64Encoded: $0) }), secret.count == 32,
              let hash = reply["hash"] as? String, let platform = reply["platform"] as? String, platforms.contains(platform),
              let expiresAt = jsonInteger(reply["expiresAt"]) else { return nil }
        return MeshInvite(label: label, secret: secret, hash: hash,
                          name: sanitizedPeerName(reply["name"] as? String, fallback: "Bridgey device"), platform: platform,
                          expiresAt: Date(timeIntervalSince1970: TimeInterval(expiresAt) / 1000))
    }

    /// What both ends sign: the tunnel's transcript, the link's hash, then both kinds of device.
    static func transcript(tunnel: Data, hash: String, initiator: String, responder: String) -> Data {
        tunnel + Data("\0\(hash)\0\(initiator)\0\(responder)".utf8)
    }

    /// The kind the other end says it is, or nil to end the pairing: on the fixed list, and the one the link named
    /// (`expected`) when this Mac joined.
    static func accepted(_ platform: String?, expected: String?) -> String? {
        guard let platform, platforms.contains(platform), expected == nil || expected == platform else { return nil }
        return platform
    }

    static func kindName(_ platform: String) -> String {
        switch platform {
        case "macos": L10n.text("invite.kind.macos", fallback: "a Mac")
        case "windows": L10n.text("invite.kind.windows", fallback: "a Windows PC")
        case "linux": L10n.text("invite.kind.linux", fallback: "a Linux computer")
        case "cli": L10n.text("invite.kind.cli", fallback: "a server")
        default: L10n.text("invite.kind.android", fallback: "a phone or tablet")
        }
    }
}

/// `bridgey://pair#...` opened from another app, kept until the pairing coordinator is there. Only one: the newest.
@MainActor
final class InviteLinkInbox {
    static let shared = InviteLinkInbox()
    private var pending: String?
    var onLink: ((String) -> Void)? {
        didSet {
            guard let onLink, let link = pending else { return }
            pending = nil
            onLink(link)
        }
    }

    nonisolated static func isInvite(_ url: URL) -> Bool { url.scheme?.lowercased() == "bridgey" && url.host?.lowercased() == "pair" }

    /// The link as it came, byte for byte: its hash is signed.
    func receive(_ url: URL) {
        if let onLink { onLink(url.absoluteString) } else { pending = url.absoluteString }
    }
}

/// Who takes part in what goes between more than two devices, by the pairing file and this Mac's settings.
@MainActor
struct MeshPeers {
    let trust: MacTrustRegistry
    let settings: BridgeySettings

    /// Guests are in a list of their own in the pairing file (MacPairingStore.swift).
    func isGuest(_ deviceID: String) -> Bool { trust.guest(deviceID) != nil }

    /// Settings sync: never with a guest or a restricted device.
    func syncs(_ deviceID: String) -> Bool { !settings.isAgent(deviceID) && !isGuest(deviceID) }

    /// A device of one's own in full: also not one paired by link.
    func relays(_ deviceID: String) -> Bool { syncs(deviceID) && settings.invitedDevices[deviceID] == nil }
}
