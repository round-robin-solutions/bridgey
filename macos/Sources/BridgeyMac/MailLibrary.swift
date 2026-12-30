import Darwin
import Foundation

/*
 * The mailbox part (rust/mail, libbridgey_mail.dylib), loaded at run time with dlopen as the Connect core is
 * (ConnectCore.swift), so the app and its tests build without Rust. JSON in and out: rust/mail/src/ffi.rs has the
 * commands and events. Commands can hold a password, so neither side ever logs one.
 */

/// A provider the mailbox part knows, with its server filled in.
struct MailProvider: Codable, Equatable, Identifiable {
    enum Auth: String, Codable { case password, microsoft }

    let id: String
    let name: String
    /// Empty: the person types the server.
    let host: String
    let port: Int
    let auth: Auth
    let helpUrl: String
    let stripSpaces: Bool

    static let otherID = "other"
    var isOther: Bool { id == Self.otherID }
    var helpURL: URL? { helpUrl.isEmpty ? nil : URL(string: helpUrl) }
    var title: String { isOther ? L10n.text("codes.mail.provider.other", fallback: "Other") : name }
}

/// What the app needs of the mailbox part; tests stand in for it.
protocol MailCore: AnyObject, Sendable {
    func providers() -> [MailProvider]
    func start(microsoftClientID: String) -> UInt64?
    @discardableResult func command(_ handle: UInt64, _ command: [String: Any]) -> Bool
    func nextEvent(_ handle: UInt64, timeoutMs: UInt32) -> [String: Any]?
    func stop(_ handle: UInt64)
}

final class MailLibrary: MailCore, @unchecked Sendable {
    private typealias TextFunction = @convention(c) () -> UnsafeMutablePointer<CChar>?
    private typealias StartFunction = @convention(c) (UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
    private typealias CommandFunction = @convention(c) (UInt64, UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
    private typealias NextEventFunction = @convention(c) (UInt64, UInt32) -> UnsafeMutablePointer<CChar>?
    private typealias StopFunction = @convention(c) (UInt64) -> Void
    private typealias FreeFunction = @convention(c) (UnsafeMutablePointer<CChar>?) -> Void

    private let providersFunction: TextFunction
    private let startFunction: StartFunction
    private let commandFunction: CommandFunction
    private let nextEventFunction: NextEventFunction
    private let stopFunction: StopFunction
    private let freeFunction: FreeFunction

    /// The app's Frameworks folder; in debug builds BRIDGEY_MAIL_DYLIB first, as for the Connect core.
    static func load() -> MailLibrary? {
        var paths: [String] = []
        #if DEBUG
        if let override = ProcessInfo.processInfo.environment["BRIDGEY_MAIL_DYLIB"], !override.isEmpty { paths.append(override) }
        #endif
        if let frameworks = Bundle.main.privateFrameworksPath { paths.append((frameworks as NSString).appendingPathComponent("libbridgey_mail.dylib")) }
        return paths.lazy.compactMap { MailLibrary(path: $0) }.first
    }

    init?(path: String) {
        guard FileManager.default.fileExists(atPath: path), let handle = dlopen(path, RTLD_NOW | RTLD_LOCAL) else { return nil }
        func symbol<T>(_ name: String, as type: T.Type) -> T? {
            dlsym(handle, name).map { unsafeBitCast($0, to: type) }
        }
        guard let providers = symbol("bridgey_mail_providers", as: TextFunction.self),
              let start = symbol("bridgey_mail_start", as: StartFunction.self),
              let command = symbol("bridgey_mail_command", as: CommandFunction.self),
              let next = symbol("bridgey_mail_next_event", as: NextEventFunction.self),
              let stop = symbol("bridgey_mail_stop", as: StopFunction.self),
              let free = symbol("bridgey_mail_free", as: FreeFunction.self) else {
            dlclose(handle)
            return nil
        }
        providersFunction = providers
        startFunction = start
        commandFunction = command
        nextEventFunction = next
        stopFunction = stop
        freeFunction = free
    }

    private func take(_ pointer: UnsafeMutablePointer<CChar>?) -> Data? {
        guard let pointer else { return nil }
        defer { freeFunction(pointer) }
        return Data(bytes: pointer, count: strlen(pointer))
    }

    private static func object(_ data: Data?) -> [String: Any]? {
        data.flatMap { (try? JSONSerialization.jsonObject(with: $0)) as? [String: Any] }
    }

    private static func text(_ object: [String: Any]) -> String? {
        (try? JSONSerialization.data(withJSONObject: object)).flatMap { String(data: $0, encoding: .utf8) }
    }

    func providers() -> [MailProvider] {
        take(providersFunction()).flatMap { try? JSONDecoder().decode([MailProvider].self, from: $0) } ?? []
    }

    func start(microsoftClientID: String) -> UInt64? {
        guard let config = Self.text(["microsoftClientId": microsoftClientID]),
              let reply = Self.object(take(config.withCString { startFunction($0) })), reply["ok"] as? Bool == true else { return nil }
        return (reply["handle"] as? NSNumber)?.uint64Value
    }

    @discardableResult
    func command(_ handle: UInt64, _ command: [String: Any]) -> Bool {
        guard let text = Self.text(command) else { return false }
        return Self.object(take(text.withCString { commandFunction(handle, $0) }))?["ok"] as? Bool == true
    }

    func nextEvent(_ handle: UInt64, timeoutMs: UInt32) -> [String: Any]? { Self.object(take(nextEventFunction(handle, timeoutMs))) }

    func stop(_ handle: UInt64) { stopFunction(handle) }
}
