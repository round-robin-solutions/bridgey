import AppKit
import CryptoKit
import Foundation
import Network

/*
 * The two services behind an account: sign-in, and the locked box. Both addresses come from rr-edition.properties; while
 * either is empty this build offers neither Google nor email, and Tailscale works without them.
 *
 * Nothing here is ever logged: not an address, a token, a box or an answer.
 */

struct AccountServices: Equatable {
    /// `https://host` of the sign-in service, and the box service, which is also what a token is for.
    let auth: URL
    let box: URL

    static let client = "desktop"
    static let scope = "openid email offline_access"
    /// In-app sign-in sends it as it is; the browser's has the listening port in it.
    static let redirect = "http://127.0.0.1/oauth/callback"

    var issuer: String { Self.text(auth) + "/api/auth" }
    var resource: String { Self.text(box) }
    var deletePage: URL { auth.appendingPathComponent("delete-account") }

    init?(auth: String?, box: String?) {
        guard let auth = Self.address(auth), let box = Self.address(box) else { return nil }
        self.auth = auth
        self.box = box
    }

    static let shared = AccountServices(auth: Bundle.main.object(forInfoDictionaryKey: "BridgeyAccountsAuthURL") as? String,
                                        box: Bundle.main.object(forInfoDictionaryKey: "BridgeyAccountsURL") as? String)

    private static func address(_ text: String?) -> URL? {
        guard let text = text?.trimmingCharacters(in: .whitespaces), !text.isEmpty, let url = URL(string: text), url.scheme == "https",
              url.host?.isEmpty == false else { return nil }
        return url
    }

    private static func text(_ url: URL) -> String {
        let text = url.absoluteString
        return text.hasSuffix("/") ? String(text.dropLast()) : text
    }
}

enum AccountFault: Error, Equatable {
    /// No connection, or no answer.
    case offline
    /// The service answered that it cannot now.
    case unavailable
    case wrongPassword, wrongCode
    /// This address may not sign in here.
    case refused
    case slowDown(TimeInterval)
    case emailLimit
    /// The sign-in is over: sign in again. Pairings and the list stay.
    case signedOut
    case noBox
    /// Somebody else wrote the box meanwhile.
    case changed
    case notWriter
    /// The person has to give their password or use Google once more. A refresh does not help.
    case signInAgain
    /// They signed in again, as somebody else.
    case otherAccount
    case notFound
    case requestWaiting, requestsBlocked, answered
    case other
}

struct AccountBox: Equatable {
    let revision: String
    let box: String
    /// The service's word on who may write. The shared code compares it with the list in the box.
    var writers: [String] = []
    var recoveryWriter: String?
    var writtenAt: Int?

    init?(_ json: Any?) {
        guard let json = json as? [String: Any], let revision = json["revision"] as? String, let box = json["box"] as? String else { return nil }
        self.revision = revision
        self.box = box
        writers = json["writers"] as? [String] ?? []
        recoveryWriter = json["recoveryWriter"] as? String
        writtenAt = jsonInteger(json["writtenAt"])
    }

    /// The whole answer, for `box.read`.
    var fields: [String: Any] {
        ["revision": revision, "box": box, "writers": writers, "recoveryWriter": recoveryWriter ?? NSNull(), "writtenAt": writtenAt ?? NSNull()]
    }
}

struct AccountRequest: Equatable {
    let id: String
    let state: String
    let offer: String

    init?(_ json: Any?) {
        guard let json = json as? [String: Any], let id = json["id"] as? String, let state = json["state"] as? String else { return nil }
        (self.id, self.state, offer) = (id, state, json["offer"] as? String ?? "")
    }
}

struct AccountSignInConfig: Equatable {
    var signUp = true
    var google = true
    var shortestPassword = 12
}

enum AccountURL {
    static func base64(_ data: Data) -> String {
        data.base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }

    static func random() -> String { base64(Data((0..<32).map { _ in UInt8.random(in: .min ... .max) })) }

    /// Form and query values: everything but the unreserved characters is escaped, `+` included.
    static func form(_ values: [(String, String)]) -> String {
        let allowed = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")
        return values.map { "\($0.0)=\($0.1.addingPercentEncoding(withAllowedCharacters: allowed) ?? "")" }.joined(separator: "&")
    }
}

/// The verifier stays here; only its hash leaves with the request.
struct AccountPKCE {
    let verifier = AccountURL.random()
    let state = AccountURL.random()
    var challenge: String { AccountURL.base64(Data(SHA256.hash(data: Data(verifier.utf8)))) }
}

/// HTTPS without cookies, a cache or redirects: a token must never follow a redirect to another host.
final class AccountHTTP: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    struct Answer {
        let status: Int
        let json: [String: Any]
        let retryAfter: TimeInterval
        var error: String { json["error"] as? String ?? "" }
        var code: String { json["code"] as? String ?? "" }
    }

    private var session: URLSession!

    /// `protocols`: a made-up service, in tests.
    init(protocols: [AnyClass]? = nil) {
        super.init()
        let config = URLSessionConfiguration.ephemeral
        if let protocols { config.protocolClasses = protocols }
        config.httpShouldSetCookies = false
        config.httpCookieStorage = nil
        config.urlCache = nil
        config.timeoutIntervalForRequest = 20
        session = URLSession(configuration: config, delegate: self, delegateQueue: nil)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest) async -> URLRequest? { nil }

    func send(_ request: URLRequest) async throws -> Answer {
        do {
            let (data, response) = try await session.data(for: request)
            guard let http = response as? HTTPURLResponse, data.count <= 1 << 20 else { throw AccountFault.other }
            let json = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
            return Answer(status: http.statusCode, json: json, retryAfter: TimeInterval(http.value(forHTTPHeaderField: "Retry-After") ?? "") ?? 60)
        } catch let fault as AccountFault {
            throw fault
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            throw AccountFault.offline
        }
    }
}

@MainActor
final class AccountSession {
    let services: AccountServices
    private let store: AccountStore
    private let http: AccountHTTP
    private var access: (token: String, until: Date)?
    private var refreshing: Task<String, Error>?
    /// The service ended the sign-in.
    var onSignedOut: () -> Void = {}

    init(services: AccountServices, store: AccountStore, http: AccountHTTP = AccountHTTP()) {
        self.services = services
        self.http = http
        self.store = store
    }

    /// The service takes no token from before a deletion, and none made in the same moment. Tests do not wait.
    nonisolated(unsafe) static var afterDeletion: UInt64 = 6_000_000_000

    var signedIn: Bool { store.tokens != nil }

    // MARK: Signing in

    func config() async -> AccountSignInConfig {
        var request = URLRequest(url: url(services.auth, "native/v1/config", [("client_id", AccountServices.client)]))
        request.httpMethod = "GET"
        guard let answer = try? await http.send(request), answer.status == 200 else { return AccountSignInConfig() }
        let password = answer.json["password"] as? [String: Any]
        return AccountSignInConfig(signUp: jsonBool(answer.json["sign_up"]) ?? true, google: jsonBool(answer.json["google"]) ?? true,
                                   shortestPassword: jsonInteger(password?["min_length"]) ?? 12)
    }

    func sendCode(to email: String) async throws { try await native("native/v1/sign-up", ["email": email]) }
    func resetPassword(_ email: String) async throws { try await native("native/v1/password-reset", ["email": email]) }

    func signIn(email: String, password: String) async throws {
        try await signIn(["type": "password", "email": email, "password": password], email: email)
    }

    func signIn(email: String, code: String, password: String) async throws {
        try await signIn(["type": "email_code", "email": email, "code": code, "password": password], email: email)
    }

    private func signIn(_ credential: [String: String], email: String) async throws {
        let pkce = AccountPKCE()
        let answer = try await post(services.auth, "native/v1/authorize", [
            "client_id": AccountServices.client, "redirect_uri": AccountServices.redirect, "scope": AccountServices.scope, "resource": services.resource,
            "code_challenge": pkce.challenge, "code_challenge_method": "S256", "state": pkce.state, "credential": credential,
        ])
        guard answer.status == 200 else { throw fault(answer, code: credential["code"] != nil) }
        guard answer.json["state"] as? String == pkce.state, answer.json["iss"] as? String == services.issuer,
              let code = answer.json["authorization_code"] as? String else { throw AccountFault.other }
        try await redeem(code, pkce: pkce, redirect: AccountServices.redirect, email: email, google: false)
    }

    /// The person gave their password or used Google here within `seconds`, as far as this Mac knows.
    func signedIn(within seconds: TimeInterval) -> Bool {
        guard signedIn, let at = store.record.signedInAt else { return false }
        let age = Date().timeIntervalSince1970 - TimeInterval(at) / 1000
        return age >= 0 && age < seconds
    }

    /// Once more with the password, or with Google without one, as the same person. The sign-in before it is ended, or it would
    /// stay until it expires.
    func signInAgain(password: String?) async throws {
        guard let old = store.tokens else { throw AccountFault.signedOut }
        if let password {
            guard let email = store.record.email else { throw AccountFault.signedOut }
            try await signIn(email: email, password: password)
        } else {
            try await signInWithGoogle(as: Self.claim("sub", old.id))
        }
        await revoke(old.refresh)
    }

    /// Google in the person's own browser. The answer comes back to this Mac alone, on a port that listens for one request.
    func signInWithGoogle(as person: String? = nil) async throws {
        let pkce = AccountPKCE()
        let listener = AccountLoopback(state: pkce.state, issuer: services.issuer)
        let port = try await listener.start()
        let redirect = "http://127.0.0.1:\(port)/oauth/callback"
        let page = url(services.auth, "api/auth/oauth2/authorize", [
            ("response_type", "code"), ("client_id", AccountServices.client), ("redirect_uri", redirect), ("scope", AccountServices.scope),
            ("resource", services.resource), ("code_challenge", pkce.challenge), ("code_challenge_method", "S256"), ("state", pkce.state),
        ])
        guard NSWorkspace.shared.open(page) else {
            listener.stop()
            throw AccountFault.other
        }
        let code = try await listener.code()
        NSApp.activate(ignoringOtherApps: true)
        try await redeem(code, pkce: pkce, redirect: redirect, email: nil, google: true, as: person)
    }

    private func redeem(_ code: String, pkce: AccountPKCE, redirect: String, email: String?, google: Bool, as person: String? = nil) async throws {
        let answer = try await token([("grant_type", "authorization_code"), ("code", code), ("code_verifier", pkce.verifier), ("redirect_uri", redirect)])
        guard answer.status == 200 else { throw answer.error == "invalid_grant" ? .other : fault(answer) }
        let id = answer.json["id_token"] as? String
        if let person, Self.claim("sub", id) != person {
            if let refresh = answer.json["refresh_token"] as? String { await revoke(refresh) }
            throw AccountFault.otherAccount
        }
        let email = email ?? Self.claim("email", id)
        // The same account as before, also after the service ended the sign-in. What is kept about its box is for no other.
        let same = Self.claim("sub", store.tokens?.id).map { $0 == Self.claim("sub", id) }
            ?? (email != nil && email?.lowercased() == store.record.email?.lowercased())
        _ = try keep(answer)
        store.update {
            if !same {
                $0.revision = nil
                $0.replacesBox = false
            }
            $0.email = email ?? $0.email
            $0.google = google
            $0.signedInAt = Int64(Date().timeIntervalSince1970 * 1_000)
        }
    }

    /// The new refresh token is on disk before the access token is used.
    private func keep(_ answer: AccountHTTP.Answer) throws -> String {
        guard let token = answer.json["access_token"] as? String, let refresh = answer.json["refresh_token"] as? String else { throw AccountFault.other }
        guard store.setTokens(AccountTokens(refresh: refresh, id: answer.json["id_token"] as? String ?? store.tokens?.id)) else { throw AccountFault.other }
        access = (token, Date().addingTimeInterval(TimeInterval(jsonInteger(answer.json["expires_in"]) ?? 300) - 30))
        return token
    }

    /// The address in the ID token, only to show whose account this is, or `sub`, to see that it is still the same one.
    nonisolated static func claim(_ name: String, _ token: String?) -> String? {
        let parts = (token ?? "").split(separator: ".")
        guard parts.count == 3 else { return nil }
        var text = parts[1].replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        text += String(repeating: "=", count: (4 - text.count % 4) % 4)
        guard let data = Data(base64Encoded: text), let claims = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { return nil }
        return claims[name] as? String
    }

    // MARK: Tokens

    /// One refresh at a time, whoever asks: a token sent twice looks like a stolen one.
    private func accessToken() async throws -> String {
        if let access, access.until > Date() { return access.token }
        if let refreshing { return try await refreshing.value }
        let task = Task { try await refresh() }
        refreshing = task
        defer { refreshing = nil }
        return try await task.value
    }

    private func refresh() async throws -> String {
        guard let refresh = store.tokens?.refresh else {
            ended()
            throw AccountFault.signedOut
        }
        let form = [("grant_type", "refresh_token"), ("refresh_token", refresh)]
        // The same request again within 30 seconds gets the same answer, so one lost on the way costs nothing.
        let answer: AccountHTTP.Answer
        do { answer = try await token(form) } catch AccountFault.offline { answer = try await token(form) }
        // Signed out meanwhile, or signed in anew: this answer belongs to a sign-in that is over, and saving it would look like
        // a stolen token to the service.
        guard store.tokens?.refresh == refresh else { throw AccountFault.signedOut }
        if answer.status == 200 { return try keep(answer) }
        guard answer.error == "invalid_grant" else { throw fault(answer) }
        ended()
        throw AccountFault.signedOut
    }

    private func ended() {
        access = nil
        guard store.tokens != nil else { return }
        store.setTokens(nil)
        onSignedOut()
    }

    /// Ends this sign-in at the service when it can be reached, and here in any case.
    func signOut() async {
        let tokens = store.tokens
        access = nil
        store.setTokens(nil)
        forgetSignIn()
        if let tokens { await revoke(tokens.refresh) }
    }

    /// Ends the one sign-in this token belongs to.
    private func revoke(_ refresh: String) async {
        var request = URLRequest(url: url(services.auth, "api/auth/oauth2/revoke"))
        request.httpMethod = "POST"
        request.setValue("application/x-www-form-urlencoded", forHTTPHeaderField: "Content-Type")
        request.httpBody = Data(AccountURL.form([("token", refresh), ("client_id", AccountServices.client)]).utf8)
        _ = try? await http.send(request)
    }

    /// Ends every sign-in but this one. Within ten minutes of signing in the service takes it without a password.
    func signOutOthers() async throws {
        let body = try JSONSerialization.data(withJSONObject: ["client_id": AccountServices.client, "keep_this": true] as [String: Any])
        let answer = try await signed(services.auth, "POST", "native/v1/sign-out", body: body)
        guard answer.status == 200 else { throw fault(answer) }
    }

    private func forgetSignIn() {
        store.update {
            $0.email = nil
            $0.revision = nil
            $0.google = false
            $0.signedInAt = nil
            $0.replacesBox = false
        }
    }

    // MARK: The account

    func deleteAccount(password: String) async throws {
        let body: [String: Any] = ["client_id": AccountServices.client, "credential": ["type": "password", "password": password]]
        let answer = try await signed(services.auth, "POST", "native/v1/account/delete", body: try JSONSerialization.data(withJSONObject: body))
        guard answer.status == 200 else { throw fault(answer) }
        access = nil
        store.setTokens(nil)
        forgetSignIn()
    }

    /// What each service holds about the person.
    func copies() async throws -> (account: [String: Any], box: [String: Any]) {
        let account = try await signed(services.auth, "GET", "native/v1/account/export", [("client_id", AccountServices.client)])
        guard account.status == 200 else { throw fault(account) }
        let box = try await signed(services.box, "GET", "v1/export")
        guard box.status == 200 else { throw fault(box) }
        return (account.json, box.json)
    }

    // MARK: The box

    /// Nil: unchanged since `revision`.
    func box(unless revision: String? = nil) async throws -> AccountBox? {
        let answer = try await signed(services.box, "GET", "v1/box", headers: revision.map { ["If-None-Match": "\"\($0)\""] } ?? [:])
        if answer.status == 304 { return nil }
        guard answer.status == 200, let box = AccountBox(answer.json) else { throw fault(answer) }
        return box
    }

    /// The versions the service still holds, the newest first.
    func versions() async throws -> [String] {
        let answer = try await signed(services.box, "GET", "v1/box/versions")
        guard answer.status == 200 else { throw fault(answer) }
        return (answer.json["versions"] as? [[String: Any]] ?? []).compactMap { $0["revision"] as? String }
    }

    func version(_ revision: String) async throws -> AccountBox? {
        guard let name = revision.addingPercentEncoding(withAllowedCharacters: .alphanumerics.union(CharacterSet(charactersIn: "-_"))) else { return nil }
        let answer = try await signed(services.box, "GET", "v1/box/versions/\(name)")
        if answer.status == 404 { return nil }
        guard answer.status == 200 else { throw fault(answer) }
        return AccountBox(answer.json)
    }

    /// Deleted boxes the service still keeps, for the shared code to look through.
    func deletedBoxes() async throws -> [[String: Any]] {
        let answer = try await signed(services.box, "GET", "v1/box/deleted")
        guard answer.status == 200 else { throw fault(answer) }
        return answer.json["boxes"] as? [[String: Any]] ?? []
    }

    /// Sends what the shared code signed, as it is.
    private func send(_ call: AccountCall) async throws -> AccountHTTP.Answer {
        try await signed(services.box, call.method, String(call.path.dropFirst()), headers: ["Bridgey-Writer": call.writer, "Bridgey-Signature": call.signature],
                         body: call.body.isEmpty ? nil : Data(call.body.utf8))
    }

    /// Puts a deleted box back with its versions and revision.
    func putBack(_ call: AccountCall) async throws {
        let answer = try await send(call)
        guard answer.status == 200 else { throw fault(answer) }
    }

    /// The box's new revision.
    func put(_ write: AccountBoxWrite) async throws -> String {
        let answer = try await signed(services.box, "PUT", "v1/box", headers: ["Bridgey-Writer": write.writer, "Bridgey-Signature": write.signature],
                                      body: Data(write.body.utf8))
        guard answer.status == 200, let revision = answer.json["revision"] as? String else { throw fault(answer) }
        return revision
    }

    /// Deletes the box, which the service keeps for seven days; the sign-in stays. Signed by a device of the old list, or
    /// without a signature within ten minutes of signing in. The service takes no older token afterwards, so this waits for one.
    func startFresh(_ call: AccountCall?) async throws {
        var answer: AccountHTTP.Answer?
        if let call { answer = try await send(call) }
        // Signed for an older box than there is now, or by a device that may not write any more.
        if answer?.status != 204 { answer = try await signed(services.box, "DELETE", "v1/account") }
        guard let answer, answer.status == 204 else { throw answer.map { fault($0) } ?? .other }
        access = nil
        // It is deleted: nothing from here on may read as a failure.
        try? await Task.sleep(nanoseconds: Self.afterDeletion)
    }

    // MARK: Requests

    func ask(_ offer: String) async throws -> String {
        let answer = try await signed(services.box, "POST", "v1/approvals", body: try JSONSerialization.data(withJSONObject: ["offer": offer]))
        guard answer.status == 201, let id = answer.json["id"] as? String else { throw fault(answer) }
        return id
    }

    /// Signed: only a listed device may see, answer or decline a request.
    func waitingRequest(_ call: AccountCall) async throws -> AccountRequest? {
        let answer = try await send(call)
        guard answer.status == 200 else { throw fault(answer) }
        return (answer.json["approvals"] as? [Any])?.compactMap { AccountRequest($0) }.first { $0.state == "waiting" }
    }

    func request(_ id: String) async throws -> AccountRequest? {
        let answer = try await signed(services.box, "GET", "v1/approvals/\(id)")
        guard answer.status == 200 else { throw fault(answer) }
        return AccountRequest(answer.json)
    }

    /// Only says yes: it is `{"v":1}`, and the code on both screens does the rest.
    static let reply = "{\"reply\":\"" + AccountURL.base64(Data("{\"v\":1}".utf8)) + "\"}"

    /// `answer` or `decline`.
    func settle(_ call: AccountCall) async throws {
        let answer = try await send(call)
        guard answer.status == 204 else { throw fault(answer) }
    }

    func cancel(_ id: String) async { _ = try? await signed(services.box, "DELETE", "v1/approvals/\(id)") }

    // MARK: Requests over HTTP

    private func url(_ base: URL, _ path: String, _ query: [(String, String)] = []) -> URL {
        let url = base.appendingPathComponent(path)
        guard !query.isEmpty, var parts = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return url }
        parts.percentEncodedQuery = AccountURL.form(query)
        return parts.url ?? url
    }

    private func post(_ base: URL, _ path: String, _ body: [String: Any]) async throws -> AccountHTTP.Answer {
        var request = URLRequest(url: url(base, path))
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONSerialization.data(withJSONObject: body)
        return try await http.send(request)
    }

    private func native(_ path: String, _ body: [String: Any]) async throws {
        let answer = try await post(services.auth, path, body.merging(["client_id": AccountServices.client]) { $1 })
        guard answer.status == 200 else { throw fault(answer) }
    }

    private func token(_ form: [(String, String)]) async throws -> AccountHTTP.Answer {
        var request = URLRequest(url: url(services.auth, "api/auth/oauth2/token"))
        request.httpMethod = "POST"
        request.setValue("application/x-www-form-urlencoded", forHTTPHeaderField: "Content-Type")
        request.httpBody = Data(AccountURL.form(form + [("client_id", AccountServices.client), ("resource", services.resource)]).utf8)
        return try await http.send(request)
    }

    /// With the access token; a refused one is replaced once.
    private func signed(_ base: URL, _ method: String, _ path: String, _ query: [(String, String)] = [], headers: [String: String] = [:],
                        body: Data? = nil) async throws -> AccountHTTP.Answer {
        var used = ""
        func once() async throws -> AccountHTTP.Answer {
            var request = URLRequest(url: url(base, path, query))
            request.httpMethod = method
            for (name, value) in headers { request.setValue(value, forHTTPHeaderField: name) }
            if let body {
                request.httpBody = body
                request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            }
            used = try await accessToken()
            request.setValue("Bearer \(used)", forHTTPHeaderField: "Authorization")
            return try await http.send(request)
        }
        let first = try await once()
        guard first.status == 401 || first.status == 410 else { return first }
        // 410: the token is older than a deletion of this account's data.
        if first.status == 410 { try await Task.sleep(nanoseconds: Self.afterDeletion) }
        // Somebody else may have got a new one meanwhile: that one is used, not replaced.
        if access?.token == used { access = nil }
        let second = try await once()
        guard second.status == 401 else { return second }
        ended()
        throw AccountFault.signedOut
    }

    private func fault(_ answer: AccountHTTP.Answer, code: Bool = false) -> AccountFault {
        if answer.code == "SIGN_UP_DAILY_LIMIT" { return .emailLimit }
        if answer.code == "SIGN_IN_AGAIN" || answer.error == "sign_in_again" { return .signInAgain }
        switch answer.status {
        case 429: return .slowDown(answer.retryAfter)
        case 500...: return .unavailable
        case 412: return .changed
        default: break
        }
        switch answer.error {
        case "invalid_grant": return code ? .wrongCode : .wrongPassword
        case "access_denied", "interaction_required": return .refused
        case "no_box": return .noBox
        case "not_a_writer", "recovery_key_only": return .notWriter
        case "not_found": return .notFound
        case "approval_waiting": return .requestWaiting
        case "approvals_blocked": return .requestsBlocked
        case "already_answered": return .answered
        default: return .other
        }
    }
}

/// Takes the browser's answer on 127.0.0.1: one request to the callback, then it stops listening.
final class AccountLoopback: @unchecked Sendable {
    private let state: String
    private let issuer: String
    private let queue = DispatchQueue(label: "in.roundrobin.bridgey.account.callback")
    private var listener: NWListener?
    private var ready: CheckedContinuation<UInt16, Error>?
    private var waiting: CheckedContinuation<String, Error>?
    private var result: Result<String, Error>?

    init(state: String, issuer: String) {
        self.state = state
        self.issuer = issuer
    }

    func start() async throws -> UInt16 {
        let parameters = NWParameters.tcp
        // This Mac only: nothing on the network can reach it.
        parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: .any)
        let listener = try NWListener(using: parameters)
        return try await withCheckedThrowingContinuation { continuation in
            queue.async { [self] in
                self.listener = listener
                self.ready = continuation
                listener.stateUpdateHandler = { [weak self] state in
                    guard let self else { return }
                    switch state {
                    case .ready:
                        self.ready?.resume(returning: listener.port?.rawValue ?? 0)
                        self.ready = nil
                    case .failed, .cancelled:
                        self.ready?.resume(throwing: AccountFault.other)
                        self.ready = nil
                    default: break
                    }
                }
                listener.newConnectionHandler = { [weak self] in self?.accept($0) }
                listener.start(queue: self.queue)
            }
        }
    }

    /// The authorisation code. Ends with the task, and by itself after ten minutes.
    func code() async throws -> String {
        queue.asyncAfter(deadline: .now() + 600) { [weak self] in self?.finish(.failure(CancellationError())) }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                queue.async {
                    if let result = self.result { continuation.resume(with: result) } else { self.waiting = continuation }
                }
            }
        } onCancel: { stop() }
    }

    func stop() { queue.async { self.finish(.failure(CancellationError())) } }

    private func finish(_ outcome: Result<String, Error>) {
        guard result == nil else { return }
        result = outcome
        listener?.cancel()
        listener = nil
        waiting?.resume(with: outcome)
        waiting = nil
    }

    private func accept(_ connection: NWConnection) {
        connection.start(queue: queue)
        queue.asyncAfter(deadline: .now() + 10) { connection.cancel() }
        read(connection, Data())
    }

    private func read(_ connection: NWConnection, _ before: Data) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 8_192) { [weak self] data, _, done, error in
            guard let self else { return connection.cancel() }
            let text = before + (data ?? Data())
            guard let end = text.range(of: Data("\r\n".utf8)) else {
                guard !done, error == nil, text.count < 16_384 else { return connection.cancel() }
                return self.read(connection, text)
            }
            self.answer(connection, String(decoding: text[text.startIndex..<end.lowerBound], as: UTF8.self))
        }
    }

    private func answer(_ connection: NWConnection, _ line: String) {
        guard result == nil, let outcome = Self.outcome(line, state: state, issuer: issuer) else {
            return reply(connection, status: "404 Not Found", text: "")
        }
        reply(connection, status: "200 OK", text: L10n.text("account.browser.done", fallback: "Return to Bridgey."))
        finish(outcome)
    }

    /// Nil for a request that is not the callback, such as the page's icon.
    static func outcome(_ line: String, state: String, issuer: String) -> Result<String, Error>? {
        let parts = line.split(separator: " ")
        guard parts.count == 3, parts[0] == "GET", let url = URLComponents(string: String(parts[1])), url.path == "/oauth/callback" else { return nil }
        func value(_ name: String) -> String? {
            let found = (url.queryItems ?? []).filter { $0.name == name }
            return found.count == 1 ? found[0].value : nil
        }
        guard value("state") == state, value("iss") == issuer else { return .failure(AccountFault.other) }
        // The person closed Google's page or said no.
        if value("error") == "access_denied" { return .failure(CancellationError()) }
        guard let code = value("code"), !code.isEmpty else { return .failure(AccountFault.other) }
        return .success(code)
    }

    private func reply(_ connection: NWConnection, status: String, text: String) {
        let page = "<!doctype html><meta charset=utf-8><meta name=color-scheme content='light dark'><title>Bridgey</title>"
            + "<body style='font:600 22px system-ui;display:grid;place-items:center;height:90vh;margin:0'>\(text)"
        let head = "HTTP/1.1 \(status)\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: \(page.utf8.count)\r\n"
            + "Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n"
        connection.send(content: Data((head + page).utf8), completion: .contentProcessed { _ in connection.cancel() })
    }
}
