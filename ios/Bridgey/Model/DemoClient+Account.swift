import Foundation

#if DEBUG
extension DemoClient {
    /// Screenshots: BRIDGEY_DEMO=account, account-key, account-approve, account-brought.
    @MainActor
    static func seedAccount(_ model: AppModel, screen: String) {
        switch screen {
        case "account-key": model.account.showDemo(key: "7K2M-Q9XR-4TBV-H3WN-8PDC-J5FY-6ZGA")
        case "account-approve":
            model.account.showDemo(ask: AccountAsk(kind: .request, key: "1", platform: "macos", link: ""), approval: AccountApproval(phase: .code("605271"), name: "MacBook Air"))
        case "account-brought":
            let brought = AccountDevice.list([["deviceId": pc, "name": "Studio PC", "platform": "windows"], ["deviceId": "c0ffee00-1234-4abc-8def-0123456789ab", "name": "Living room iPad", "platform": "ios"]])
            model.account.showDemo(removal: AccountRemoval(id: pixel, name: "Pixel 9", brought: brought, going: Set(brought.map(\.id))))
        default: break
        }
    }

    func demoAccount(command: [String: Any]) -> [String: Any] {
        let demo = ProcessInfo.processInfo.environment["BRIDGEY_DEMO"] ?? ""
        let unsaved = demo == "account-key", on = demo == "account" || demo == "account-brought" || unsaved
        let now = Date().timeIntervalSince1970 * 1_000
        let status: [String: Any] = ["state": on ? "on" : "off", "via": unsaved ? ["account"] : on ? ["tailscale"] : [], "devices": on ? 3 : 0, "recovery": unsaved ? "unsaved" : "none", "unconfirmed": false, "keyMissing": false, "write": false]
        let members: [[String: Any]] = [
            ["deviceId": deviceID, "entry": "a", "name": "My iPhone", "platform": "ios", "addedAt": now, "self": true],
            ["deviceId": Self.mac, "entry": "b", "name": "MacBook Pro", "platform": "macos", "addedAt": now, "addedBy": deviceID, "self": false],
        ]
        return ["ok": true, "status": status, "trust": ["members": on ? members : [], "waiting": [], "removed": []]]
    }
}
#endif
