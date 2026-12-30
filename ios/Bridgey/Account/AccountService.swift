import CryptoKit
import Foundation
import UIKit

/// Why a call to the sign-in or box service did not work. Never carries what the service said, only what it means here.
enum AccountFault: Error, Equatable {
    case offline, unavailable, slowDown, dailyLimit
    case wrongPassword, wrongCode, disabled, signUpClosed, google, otherAccount
    /// The sign-in has ended. The devices' list and keys on this device stay as they are.
    case signedOut
    /// The service wants the password or Google once more, for something a stolen device must not do by itself.
    case signInAgain
    /// The box doesn't list the key that signed, or has changed since the call was signed.
    case notListed, changed
    /// What was asked about is no longer there, or was answered elsewhere.
    case gone
    case cancelled

    var text: String {
        switch self {
        case .offline: String(localized: "Bridgey can’t reach the account service. Check your connection.")
        case .unavailable: String(localized: "The account service isn’t working right now. Try again later.")
        case .slowDown: String(localized: "Too many tries. Wait a minute.")
        case .dailyLimit: String(localized: "No more sign-up emails can go out today. Use Google, or try tomorrow.")
        case .wrongPassword: String(localized: "The email or password is wrong.")
        case .wrongCode: String(localized: "That code is wrong or too old.")
        case .disabled: String(localized: "This account can’t be used.")
        case .signUpClosed: String(localized: "New accounts are closed for now.")
        case .google: String(localized: "Google sign-in didn’t finish.")
        case .otherAccount: String(localized: "That is a different account.")
        case .signedOut, .signInAgain: String(localized: "Sign in again.")
        case .notListed, .changed: String(localized: "Another device changed this meanwhile. Try again.")
        case .gone: String(localized: "The request has ended. Ask again on the new device.")
        case .cancelled: ""
        }
    }
}

/// How a person proves who they are, inside the app.
enum AccountCredential: Equatable {
    case password(email: String, password: String)
    /// The code from the sign-up email, and the password chosen with it.
    case emailCode(email: String, code: String, password: String)
}

/// What is kept of a sign-in, in the app's own part of the Keychain. The access token lives five minutes and stays in memory.
struct AccountSession: Codable, Equatable {
    enum Method: String, Codable { case password, google }

    var refreshToken: String
    /// Names the session to end when signing out.
    var idToken: String?
    var email: String
    var method: Method

    /// Who it is, to tell another account from the same one.
    var subject: String? { AccountService.claims(idToken)["sub"] as? String }
}

/// The service's whole answer about the box. The library compares who may write it with the list inside.
struct AccountBox: Equatable {
    var revision: String
    var box: String
    var writers: [String] = []
    var recoveryWriter: String?
}

/// A call only a listed device may make, exactly as the library signed it (`box.call`, `box.deleted`).
struct AccountCall: Equatable {
    var method: String
    var path: String
    var body = ""
    var writer: String
    var signature: String
}

struct AccountBoxVersion: Equatable {
    var revision: String
    var writtenAt: Date
}

enum BoxWriteResult: Equatable {
    case written(revision: String)
    /// Somebody else wrote meanwhile: read, merge and write again.
    case changed
    /// This device is not one the service takes this write from, or only the recovery key may make it. Never retried by itself.
    case notAWriter
}

/// What the account screens need from the two services; tests replace it.
@MainActor
protocol AccountServing: AnyObject {
    var session: AccountSession? { get }
    func options() async throws -> AccountOptions
    func requestCode(email: String) async throws
    func resetPassword(email: String) async throws
    func signIn(_ credential: AccountCredential) async throws
    func signInWithGoogle() async throws
    /// Once more for the account that is signed in, with its password or, without one, Google. The older sign-in ends.
    func signInAgain(password: String?) async throws
    func signOut() async
    /// Ends every other sign-in of the account, within 10 minutes of signing in here. The devices stay on the list.
    func signOutOthers() async throws
    func deleteAccount(password: String) async throws
    var deletePage: URL? { get }
    /// Nil: the account has no box.
    func box() async throws -> AccountBox?
    func write(body: String, writer: String, signature: String) async throws -> BoxWriteResult
    func versions() async throws -> [AccountBoxVersion]
    func version(_ revision: String) async throws -> AccountBox?
    /// Boxes somebody deleted, kept for 7 days, as the library takes them.
    func deletedBoxes() async throws -> [[String: Any]]
    /// Deletes the box: signed by a listed device, or without a signature within 10 minutes of signing in. The sign-in stays.
    func deleteBox(_ signed: AccountCall?) async throws
    @discardableResult
    func send(_ call: AccountCall) async throws -> [String: Any]
    /// What both services hold about the person.
    func export() async throws -> [String: Any]
}

/// What the sign-in service offers now.
struct AccountOptions: Equatable {
    var signUp = true
    var google = true
    var shortestPassword: Int?
}

/// Sends requests; tests replace it.
protocol AccountTransport: Sendable {
    func send(_ request: URLRequest) async throws -> (Data, HTTPURLResponse)
}

/// No cookies, no cache and no redirects: a token goes only where it was addressed to.
final class LiveAccountTransport: NSObject, AccountTransport, URLSessionTaskDelegate, @unchecked Sendable {
    private lazy var session: URLSession = {
        let c = URLSessionConfiguration.ephemeral
        c.httpCookieStorage = nil
        c.httpShouldSetCookies = false
        c.urlCache = nil
        c.requestCachePolicy = .reloadIgnoringLocalCacheData
        c.timeoutIntervalForRequest = 20
        return URLSession(configuration: c, delegate: self, delegateQueue: nil)
    }()

    override init() {
        super.init()
        _ = session
    }

    func send(_ request: URLRequest) async throws -> (Data, HTTPURLResponse) {
        do {
            let (data, response) = try await session.data(for: request)
            guard let http = response as? HTTPURLResponse else { throw AccountFault.unavailable }
            return (data, http)
        } catch let error as URLError {
            throw error.code == .cancelled ? AccountFault.cancelled : AccountFault.offline
        }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest) async -> URLRequest? { nil }
}

/// The secret half of one sign-in and the half that is sent (PKCE, S256), with a state to match the answer.
struct SignInAttempt {
    let verifier: String
    let state: String

    init(verifier: String = SignInAttempt.random(), state: String = SignInAttempt.random()) {
        self.verifier = verifier
        self.state = state
    }

    var challenge: String { Data(SHA256.hash(data: Data(verifier.utf8))).base64URL }

    static func random() -> String {
        // SystemRandomNumberGenerator is the system's cryptographic one.
        Data((0..<32).map { _ in UInt8.random(in: .min ... .max) }).base64URL
    }
}

extension Data {
    var base64URL: String {
        base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }

    init?(base64URL text: String) {
        let plain = text.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        self.init(base64Encoded: plain + String(repeating: "=", count: (4 - plain.count % 4) % 4))
    }
}

/// The short time iOS gives an app that has just left the screen, until `end` or until it runs out.
@MainActor
private final class BackgroundTime {
    private var id = UIBackgroundTaskIdentifier.invalid

    init(_ name: String) {
        id = UIApplication.shared.beginBackgroundTask(withName: name) { [weak self] in MainActor.assumeIsolated { self?.end() } }
    }

    func end() {
        guard id != .invalid else { return }
        UIApplication.shared.endBackgroundTask(id)
        id = .invalid
    }
}

/// Bridgey's sign-in service and box service (docs/ios.md "Accounts"). Nothing it sends or gets is logged.
@MainActor
final class AccountService: AccountServing {
    static let client = "mobile"
    static let redirect = "in.roundrobin.bridgey:/oauth/callback"
    static let scope = "openid email offline_access"
    static let sessionKey = "session"

    private let services: AccountServices
    private let store: SecretStore
    private let transport: AccountTransport
    private let web: WebSignIn
    /// How long the box service asks to wait after a deletion, before a new token counts.
    private let settle: Duration

    private(set) var session: AccountSession?
    private var access: (token: String, until: Date)?
    private var refreshing: Task<String, Error>?

    init(services: AccountServices, store: SecretStore, transport: AccountTransport = LiveAccountTransport(), web: WebSignIn? = nil, settle: Duration = .seconds(6)) {
        self.services = services
        self.store = store
        self.transport = transport
        self.web = web ?? SystemWebSignIn()
        self.settle = settle
        session = (try? store.load(Self.sessionKey)).flatMap { try? JSONDecoder().decode(AccountSession.self, from: $0) }
    }

    private var issuer: String { services.signIn + "/api/auth" }
    var deletePage: URL? { URL(string: services.signIn + "/delete-account") }

    // MARK: Signing in

    func options() async throws -> AccountOptions {
        let (status, json) = try await call("GET", services.signIn + "/native/v1/config?client_id=\(Self.client)")
        guard status == 200 else { throw Self.fault(status, json) }
        return AccountOptions(signUp: json["sign_up"] as? Bool ?? false, google: json["google"] as? Bool ?? false,
                              shortestPassword: (json["password"] as? [String: Any])?["min_length"] as? Int)
    }

    func requestCode(email: String) async throws { try await ask("sign-up", ["email": email]) }

    func resetPassword(email: String) async throws { try await ask("password-reset", ["email": email]) }

    private func ask(_ route: String, _ fields: [String: Any]) async throws {
        let (status, json) = try await call("POST", services.signIn + "/native/v1/" + route, json: fields.merging(["client_id": Self.client]) { $1 })
        guard status == 200 else { throw Self.fault(status, json) }
    }

    func signIn(_ credential: AccountCredential) async throws { try await signIn(credential, again: nil) }

    func signInWithGoogle() async throws { try await google(again: nil) }

    func signInAgain(password: String?) async throws {
        guard let session else { throw AccountFault.signedOut }
        if session.method == .password {
            try await signIn(.password(email: session.email, password: password ?? ""), again: session)
        } else {
            try await google(again: session)
        }
    }

    private func signIn(_ credential: AccountCredential, again: AccountSession?) async throws {
        let attempt = SignInAttempt()
        let given: [String: Any]
        let email: String
        switch credential {
        case let .password(address, password):
            given = ["type": "password", "email": address, "password": password]
            email = address
        case let .emailCode(address, code, password):
            given = ["type": "email_code", "email": address, "code": code, "password": password]
            email = address
        }
        let (status, json) = try await call("POST", services.signIn + "/native/v1/authorize", json: [
            "client_id": Self.client, "redirect_uri": Self.redirect, "scope": Self.scope, "resource": services.box,
            "code_challenge": attempt.challenge, "code_challenge_method": "S256", "state": attempt.state, "credential": given,
        ])
        guard status == 200 else {
            let fault = Self.fault(status, json)
            if fault == .wrongPassword, case .emailCode = credential { throw AccountFault.wrongCode }
            throw fault
        }
        guard json["state"] as? String == attempt.state, json["iss"] as? String == issuer, let code = json["authorization_code"] as? String else {
            throw AccountFault.unavailable
        }
        try await redeem(code, attempt, email: email, method: .password, again: again)
    }

    private func google(again: AccountSession?) async throws {
        let attempt = SignInAttempt()
        var page = URLComponents(string: issuer + "/oauth2/authorize")
        page?.queryItems = [
            .init(name: "response_type", value: "code"), .init(name: "client_id", value: Self.client),
            .init(name: "redirect_uri", value: Self.redirect), .init(name: "scope", value: Self.scope),
            .init(name: "resource", value: services.box), .init(name: "code_challenge", value: attempt.challenge),
            .init(name: "code_challenge_method", value: "S256"), .init(name: "state", value: attempt.state),
        ]
        guard let url = page?.url, let scheme = URL(string: Self.redirect)?.scheme else { throw AccountFault.unavailable }
        let answer = try await web.open(url, scheme: scheme)
        try await redeem(Self.code(in: answer, state: attempt.state, issuer: issuer), attempt, email: "", method: .google, again: again)
    }

    /// The code in the address the browser came back to, if the answer belongs to this attempt and this service.
    static func code(in answer: URL, state: String, issuer: String) throws -> String {
        guard let parts = URLComponents(url: answer, resolvingAgainstBaseURL: false), answer.absoluteString.hasPrefix(redirect + "?") else { throw AccountFault.google }
        func one(_ name: String) -> String? {
            let found = (parts.queryItems ?? []).filter { $0.name == name }
            return found.count == 1 ? found[0].value : nil
        }
        guard one("state") == state, one("iss") == issuer, let code = one("code"), !code.isEmpty else { throw AccountFault.google }
        return code
    }

    /// `again`: the sign-in this one takes the place of. It has to be the same account.
    private func redeem(_ code: String, _ attempt: SignInAttempt, email: String, method: AccountSession.Method, again: AccountSession?) async throws {
        let (status, json) = try await token(["grant_type": "authorization_code", "code": code, "code_verifier": attempt.verifier, "redirect_uri": Self.redirect])
        guard status == 200, let refresh = json["refresh_token"] as? String else { throw status == 429 ? AccountFault.slowDown : AccountFault.unavailable }
        let id = json["id_token"] as? String
        let new = AccountSession(refreshToken: refresh, idToken: id, email: Self.claims(id)["email"] as? String ?? email, method: method)
        guard let again else { return try keep(new, json) }
        guard new.subject != nil, new.subject == again.subject else {
            await revoke(new)
            throw AccountFault.otherAccount
        }
        // Saved first: the older sign-in ends right after.
        try keep(new, json)
        await revoke(again)
    }

    /// What a token says, to show it or compare it. It came straight from the service over TLS; nothing is trusted because of it.
    nonisolated static func claims(_ token: String?) -> [String: Any] {
        guard let part = token?.split(separator: ".").dropFirst().first, let data = Data(base64URL: String(part)) else { return [:] }
        return (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
    }

    // MARK: Tokens

    private func token(_ fields: [String: String]) async throws -> (Int, [String: Any]) {
        try await call("POST", issuer + "/oauth2/token", form: fields.merging(["client_id": Self.client, "resource": services.box]) { $1 })
    }

    /// Saved before it is used: a refresh token works once.
    private func keep(_ new: AccountSession, _ json: [String: Any]) throws {
        guard let token = json["access_token"] as? String, let data = try? JSONEncoder().encode(new) else { throw AccountFault.unavailable }
        do { try store.store(Self.sessionKey, data) } catch { throw AccountFault.unavailable }
        session = new
        access = (token, Date().addingTimeInterval(((json["expires_in"] as? NSNumber)?.doubleValue ?? 300) - 30))
    }

    private func drop() {
        try? store.remove(Self.sessionKey)
        session = nil
        access = nil
    }

    private func accessToken() async throws -> String {
        if let access, access.until > Date() { return access.token }
        return try await refresh()
    }

    /// One refresh at a time, and only here: the extensions have no part in the sign-in. iOS may suspend the app any moment, so it
    /// asks for the time to finish. An answer that is lost is no harm: the same token gets a new one. An answer to a request
    /// that was given up on is never saved, since using it after a retry would look like theft.
    private func refresh() async throws -> String {
        if let refreshing { return try await refreshing.value }
        guard let old = session else { throw AccountFault.signedOut }
        let task = Task { @MainActor () throws -> String in
            let time = BackgroundTime("Bridgey sign-in")
            defer { time.end() }
            let (status, json) = try await token(["grant_type": "refresh_token", "refresh_token": old.refreshToken])
            guard status == 200 else {
                if json["error"] as? String == "invalid_grant" {
                    if session == old { drop() }
                    throw AccountFault.signedOut
                }
                throw Self.fault(status, json)
            }
            // Signed out, or in once more, while this was on its way: its answer is not this sign-in's.
            guard session == old else {
                guard session != nil, let access else { throw AccountFault.signedOut }
                return access.token
            }
            var new = old
            new.refreshToken = json["refresh_token"] as? String ?? old.refreshToken
            new.idToken = json["id_token"] as? String ?? old.idToken
            try keep(new, json)
            guard let token = json["access_token"] as? String else { throw AccountFault.unavailable }
            return token
        }
        refreshing = task
        defer { refreshing = nil }
        return try await task.value
    }

    /// Ends the sign-in here. The devices keep their list and stay paired.
    func signOut() async {
        guard let old = session else { return }
        drop()
        await revoke(old)
    }

    /// Ends one sign-in, and only that one.
    private func revoke(_ old: AccountSession) async {
        _ = try? await call("POST", issuer + "/oauth2/revoke", form: ["token": old.refreshToken, "client_id": Self.client])
    }

    func signOutOthers() async throws {
        let (status, json) = try await signed("POST", services.signIn + "/native/v1/sign-out", json: ["client_id": Self.client, "keep_this": true])
        guard status == 200, json["signed_out"] as? Bool == true else { throw Self.fault(status, json) }
    }

    func deleteAccount(password: String) async throws {
        let (status, json) = try await signed("POST", services.signIn + "/native/v1/account/delete",
                                              json: ["client_id": Self.client, "credential": ["type": "password", "password": password]])
        guard status == 200, json["deleted"] as? Bool == true else { throw Self.fault(status, json) }
        drop()
    }

    // MARK: The box

    func box() async throws -> AccountBox? { try await readBox("/v1/box") }

    func version(_ revision: String) async throws -> AccountBox? { try await readBox("/v1/box/versions/" + Self.path(revision)) }

    private func readBox(_ route: String) async throws -> AccountBox? {
        let (status, json) = try await signed("GET", services.box + route)
        if status == 404, ["no_box", "not_found"].contains(json["error"] as? String) { return nil }
        guard status == 200, let revision = json["revision"] as? String, let box = json["box"] as? String else { throw Self.fault(status, json) }
        return AccountBox(revision: revision, box: box, writers: json["writers"] as? [String] ?? [], recoveryWriter: json["recoveryWriter"] as? String)
    }

    func versions() async throws -> [AccountBoxVersion] {
        let (status, json) = try await signed("GET", services.box + "/v1/box/versions")
        guard status == 200 else { throw Self.fault(status, json) }
        return (json["versions"] as? [[String: Any]] ?? []).compactMap { v in
            guard let revision = v["revision"] as? String, let at = v["writtenAt"] as? NSNumber else { return nil }
            return AccountBoxVersion(revision: revision, writtenAt: Date(timeIntervalSince1970: at.doubleValue / 1_000))
        }
    }

    /// The body goes exactly as the core signed it.
    func write(body: String, writer: String, signature: String) async throws -> BoxWriteResult {
        let (status, json) = try await signed("PUT", services.box + "/v1/box", raw: Data(body.utf8), headers: ["Bridgey-Writer": writer, "Bridgey-Signature": signature])
        switch (status, json["error"] as? String) {
        case (200, _):
            guard let revision = json["revision"] as? String else { throw AccountFault.unavailable }
            return .written(revision: revision)
        case (412, _): return .changed
        case (403, "not_a_writer"), (403, "recovery_key_only"): return .notAWriter
        default: throw Self.fault(status, json)
        }
    }

    func deletedBoxes() async throws -> [[String: Any]] {
        let (status, json) = try await signed("GET", services.box + "/v1/box/deleted")
        guard status == 200 else { throw Self.fault(status, json) }
        return json["boxes"] as? [[String: Any]] ?? []
    }

    func deleteBox(_ call: AccountCall?) async throws {
        if let call { try await send(call) } else {
            let (status, json) = try await signed("DELETE", services.box + "/v1/account")
            guard status == 204 else { throw Self.fault(status, json) }
        }
        // Tokens from before the deletion no longer count.
        try await Task.sleep(for: settle)
        access = nil
        _ = try await refresh()
    }

    /// The path and the body go exactly as they were signed.
    @discardableResult
    func send(_ call: AccountCall) async throws -> [String: Any] {
        guard call.path.hasPrefix("/v1/") else { throw AccountFault.unavailable }
        let (status, json) = try await signed(call.method, services.box + call.path, raw: call.body.isEmpty ? nil : Data(call.body.utf8),
                                              headers: ["Bridgey-Writer": call.writer, "Bridgey-Signature": call.signature])
        guard (200..<300).contains(status) else { throw Self.fault(status, json) }
        return json
    }

    func export() async throws -> [String: Any] {
        let (one, signIn) = try await signed("GET", services.signIn + "/native/v1/account/export?client_id=\(Self.client)")
        guard one == 200 else { throw Self.fault(one, signIn) }
        let (two, box) = try await signed("GET", services.box + "/v1/export")
        guard two == 200 else { throw Self.fault(two, box) }
        return ["signIn": signIn, "box": box]
    }

    // MARK: Requests

    /// With the access token. A token that is refused is refreshed once. 410 means the data was deleted under an older
    /// token: after a wait a new one tells whether the account is still there.
    private func signed(_ method: String, _ url: String, json: [String: Any]? = nil, raw: Data? = nil, headers: [String: String] = [:]) async throws -> (Int, [String: Any]) {
        let first = try await call(method, url, json: json, raw: raw, headers: headers, token: accessToken())
        guard first.0 == 401 || first.0 == 410 else { return first }
        if first.0 == 410 { try await Task.sleep(for: settle) }
        access = nil
        let second = try await call(method, url, json: json, raw: raw, headers: headers, token: refresh())
        if second.0 == 401 { throw AccountFault.signedOut }
        return second
    }

    private func call(_ method: String, _ url: String, json: [String: Any]? = nil, form: [String: String]? = nil, raw: Data? = nil,
                      headers: [String: String] = [:], token: String? = nil) async throws -> (Int, [String: Any]) {
        guard let url = URL(string: url) else { throw AccountFault.unavailable }
        var request = URLRequest(url: url)
        request.httpMethod = method
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        if let json {
            request.httpBody = try JSONSerialization.data(withJSONObject: json)
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        } else if let raw {
            request.httpBody = raw
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        } else if let form {
            request.httpBody = Data(Self.form(form).utf8)
            request.setValue("application/x-www-form-urlencoded", forHTTPHeaderField: "Content-Type")
        }
        for (name, value) in headers { request.setValue(value, forHTTPHeaderField: name) }
        if let token { request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
        let (data, response) = try await transport.send(request)
        return (response.statusCode, (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:])
    }

    private static let unreserved = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")

    static func form(_ fields: [String: String]) -> String {
        fields.sorted { $0.key < $1.key }.map { "\($0.key)=\(path($0.value))" }.joined(separator: "&")
    }

    private static func path(_ text: String) -> String { text.addingPercentEncoding(withAllowedCharacters: unreserved) ?? "" }

    static func fault(_ status: Int, _ json: [String: Any]) -> AccountFault {
        switch (status, json["error"] as? String, json["code"] as? String) {
        case (_, _, "SIGN_UP_DAILY_LIMIT"): .dailyLimit
        case (429, _, _): .slowDown
        case (_, _, "INVALID_CODE"), (_, _, "INVALID_SETUP_TOKEN"): .wrongCode
        case (_, _, "ACCOUNT_DISABLED"): .disabled
        case (_, _, "SIGN_UP_DISABLED"): .signUpClosed
        case (_, _, "ACCOUNT_MISMATCH"): .otherAccount
        case (_, _, "SIGN_IN_AGAIN"), (403, "sign_in_again", _): .signInAgain
        case (403, "not_a_writer", _), (403, "recovery_key_only", _): .notListed
        case (412, _, _): .changed
        case (404, "not_found", _), (409, "already_answered", _): .gone
        case (401, _, _): .signedOut
        case (400, "invalid_grant", _): .wrongPassword
        default: .unavailable
        }
    }
}
