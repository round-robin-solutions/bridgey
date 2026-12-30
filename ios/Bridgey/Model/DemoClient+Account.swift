import Foundation

#if DEBUG
extension DemoClient {
    /// Screenshots: BRIDGEY_DEMO=account, account-key, account-approve, account-removed.
    @MainActor
    static func seedAccount(_ model: AppModel, screen: String) {
        switch screen {
        case "account-key": model.account.showDemo(step: .recoveryKey, key: "7K2M-Q9XR-4TBV-H3WN-8PDC-J5FY-6ZGA")
        case "account-approve":
            model.account.showDemo(ask: AccountAsk(kind: .request, key: "1", platform: "macos", link: ""), approval: AccountApproval(phase: .code("605271"), name: "MacBook Air"))
        default: break
        }
    }

    func demoAccount(command: [String: Any]) -> [String: Any] {
        let on = ProcessInfo.processInfo.environment["BRIDGEY_DEMO"] == "account"
        let now = Date().timeIntervalSince1970 * 1_000
        let status: [String: Any] = ["state": on ? "on" : "off", "via": on ? ["tailscale"] : [], "devices": on ? 3 : 0, "recovery": "none", "unconfirmed": false, "keyMissing": false, "write": false]
        let members: [[String: Any]] = [
            ["deviceId": deviceID, "entry": "a", "name": "My iPhone", "platform": "ios", "addedAt": now, "self": true],
            ["deviceId": Self.mac, "entry": "b", "name": "MacBook Pro", "platform": "macos", "addedAt": now, "addedBy": deviceID, "self": false],
        ]
        return ["ok": true, "status": status, "trust": ["members": on ? members : [], "waiting": [], "removed": []]]
    }
}
#endif
