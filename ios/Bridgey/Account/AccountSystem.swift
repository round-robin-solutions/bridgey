import AuthenticationServices
import LocalAuthentication
import UIKit
import UserNotifications

/// The sign-in page in the system's browser sheet; tests replace it.
@MainActor
protocol WebSignIn: AnyObject {
    /// Opens the page and returns the address it ends on, whose scheme is `scheme`.
    func open(_ url: URL, scheme: String) async throws -> URL
}

@MainActor
final class SystemWebSignIn: NSObject, WebSignIn, ASWebAuthenticationPresentationContextProviding {
    private var running: ASWebAuthenticationSession?

    /// A session that can't start may or may not call its handler as well.
    private final class Once: @unchecked Sendable {
        private let lock = NSLock()
        private var continuation: CheckedContinuation<URL, Error>?

        init(_ continuation: CheckedContinuation<URL, Error>) { self.continuation = continuation }

        func resume(_ result: Result<URL, AccountFault>) {
            let waiting = lock.withLock {
                defer { continuation = nil }
                return continuation
            }
            waiting?.resume(with: result.mapError { $0 as Error })
        }
    }

    func open(_ url: URL, scheme: String) async throws -> URL {
        defer { running = nil }
        return try await withCheckedThrowingContinuation { continuation in
            let once = Once(continuation)
            let session = ASWebAuthenticationSession(url: url, callbackURLScheme: scheme) { answer, error in
                if let answer {
                    once.resume(.success(answer))
                } else {
                    once.resume(.failure((error as? ASWebAuthenticationSessionError)?.code == .canceledLogin ? .cancelled : .google))
                }
            }
            session.presentationContextProvider = self
            running = session
            if !session.start() { once.resume(.failure(.google)) }
        }
    }

    func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        return scenes.flatMap(\.windows).first(where: \.isKeyWindow) ?? ASPresentationAnchor()
    }
}

enum UnlockResult: Equatable {
    case unlocked, cancelled
    /// There is no passcode, so nothing shows whose hands the device is in.
    case noPasscode
}

/// Face ID, Touch ID or the passcode; tests replace it.
@MainActor
protocol DeviceLock: AnyObject {
    func unlock(_ reason: String) async -> UnlockResult
}

@MainActor
final class SystemDeviceLock: DeviceLock {
    func unlock(_ reason: String) async -> UnlockResult {
        // A new context each time, so an earlier yes is never used again.
        let context = LAContext()
        guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: nil) else { return .noPasscode }
        return (try? await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)) == true ? .unlocked : .cancelled
    }
}

/// Reminds the person of a recovery key that is not saved; tests replace it.
@MainActor
protocol RecoveryReminding: AnyObject {
    func set(_ on: Bool)
}

/// One notification a day, with nothing of the key in it. It goes to Notification Centre without a sound, for which iOS asks the
/// person nothing.
@MainActor
final class RecoveryReminder: RecoveryReminding {
    private static let id = "account.recovery"

    func set(_ on: Bool) {
        let centre = UNUserNotificationCenter.current()
        centre.removePendingNotificationRequests(withIdentifiers: [Self.id])
        guard on else { return centre.removeDeliveredNotifications(withIdentifiers: [Self.id]) }
        let content = UNMutableNotificationContent()
        content.title = String(localized: "Save your recovery key")
        let request = UNNotificationRequest(identifier: Self.id, content: content, trigger: UNTimeIntervalNotificationTrigger(timeInterval: 86_400, repeats: true))
        Task {
            _ = try? await centre.requestAuthorization(options: [.alert, .provisional])
            try? await centre.add(request)
        }
    }
}

/// Tests and screenshots leave the system alone.
@MainActor
final class NoReminder: RecoveryReminding {
    func set(_ on: Bool) {}
}

/// What an iPhone app can know about Tailscale. iOS tells no app which others are installed unless they publish an address
/// scheme, and Tailscale documents none, so "not installed" can't be told from "not connected". Connected can be seen: its
/// tunnel then has an address from Tailscale's own IPv6 range. The IPv4 range is no proof, since other VPNs use it as well.
enum TailscaleLink {
    /// Its App Store page: the button there says Open when Tailscale is installed and Get when it isn't.
    static let storePage = URL(string: "https://apps.apple.com/app/tailscale/id1470499037")!

    /// fd7a:115c:a1e0::/48.
    private static let range: [UInt8] = [0xFD, 0x7A, 0x11, 0x5C, 0xA1, 0xE0]

    static func isTailscale(interface: String, address: [UInt8]) -> Bool {
        interface.hasPrefix("utun") && address.count == 16 && Array(address.prefix(6)) == range
    }

    static func connected() -> Bool {
        var first: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&first) == 0 else { return false }
        defer { freeifaddrs(first) }
        var next = first
        while let entry = next?.pointee {
            next = entry.ifa_next
            guard let address = entry.ifa_addr, address.pointee.sa_family == sa_family_t(AF_INET6), entry.ifa_flags & UInt32(IFF_UP) != 0 else { continue }
            let bytes = address.withMemoryRebound(to: sockaddr_in6.self, capacity: 1) { pointer in withUnsafeBytes(of: pointer.pointee.sin6_addr) { Array($0) } }
            if isTailscale(interface: String(cString: entry.ifa_name), address: bytes) { return true }
        }
        return false
    }
}
