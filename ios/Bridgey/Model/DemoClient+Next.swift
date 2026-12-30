import Foundation

#if DEBUG
extension DemoClient {
    /// Screenshots of a share, media, things that wait, calls and the histories: BRIDGEY_DEMO=share-ask, sharing, media,
    /// waiting, calls, clipboard, notifications.
    @MainActor
    static func seedNext(_ model: AppModel, screen: String) {
        let now = Date()
        switch screen {
        case "share-ask":
            model.settings.shareScreen = true
            model.applyDefaults()
            model.share.showDemo(asks: [.init(requestID: "1", deviceID: mac, deviceName: "MacBook Pro")])
        case "sharing":
            model.settings.shareScreen = true
            model.applyDefaults()
            model.share.showDemo(current: ShareStatus(phase: .sharing, deviceID: mac, deviceName: "MacBook Pro", lane: .phone))
        case "media":
            model.settings.mediaControls = true
            model.applyDefaults()
            let state = #"{"player":"Music","title":"Harbour Lights","artist":"The Late Trains","playing":true,"position":74,"duration":231,"volume":55,"detail":"","controls":["toggle","next","previous","seek","volume"]}"#
            model.handle(CoreEvent(kind: .media, deviceID: mac, name: "state", text: state))
        case "waiting":
            let files = ["Lease renewal.pdf", "Site walkthrough.mov"].map { OutboxItem(deviceID: pc, deviceName: "Studio PC", kind: .file, value: $0) }
            model.showDemo(waiting: [WaitingGroup(deviceID: pc, deviceName: "Studio PC", items: files)])
        case "calls":
            model.settings.callsWindow = true
            model.applyDefaults()
            model.targetID = pixel
            model.path = [.calls(deviceID: pixel)]
        case "clipboard":
            model.settings.clipboardHistory = true
            model.clips.showDemo([
                .init(text: "Table for four on Friday at 19:30", date: now.addingTimeInterval(-3 * 86_400), deviceName: "Pixel 9", received: true, pinned: true),
                .init(text: "https://roundrobin.in/bridgey", date: now.addingTimeInterval(-240), deviceName: "MacBook Pro", received: true),
                .init(text: "Bring the Q3 numbers.", date: now.addingTimeInterval(-5_400), deviceName: "Pixel 9", received: false),
            ])
            model.path = [.clipboardHistory]
        case "notifications":
            model.settings.alertHistory = true
            model.alertHistory.showDemo([
                .init(id: "1", date: now.addingTimeInterval(-600), appName: "WhatsApp", title: "Anna Kapoor", text: "Running ten minutes late. Order me a flat white?", deviceName: "Pixel 9"),
                .init(id: "2", date: now.addingTimeInterval(-90_000), appName: "Calendar", title: "Design review", text: "4:30 to 5:15 · Studio room", deviceName: "Pixel 9"),
            ])
            model.path = [.notificationHistory]
        default:
            break
        }
    }

    func demoCalls(command: [String: Any]) -> [String: Any] {
        let now = Date().timeIntervalSince1970 * 1_000
        switch command["op"] as? String {
        case "state":
            return ["ok": true, "available": true, "phone": ["place": true], "calling": false, "searching": false, "loadingRecents": false]
        case "rows":
            return ["ok": true, "rows": [
                ["rowId": "r:3", "kind": "recent", "name": "Anna Kapoor", "address": "+44 7700 900123", "type": "outgoing", "date": now - 1_800_000],
                ["rowId": "r:2", "kind": "recent", "name": "Rohan Mehta", "address": "+44 20 7946 0000", "type": "missed", "date": now - 7_200_000],
                ["rowId": "r:1", "kind": "recent", "address": "+44 1632 960960", "type": "incoming", "date": now - 90_000_000],
            ]]
        default:
            return ["ok": true]
        }
    }
}
#endif
