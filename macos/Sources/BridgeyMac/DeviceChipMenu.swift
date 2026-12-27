import Foundation

/// What a connected device can be asked from here.
struct DeviceChipOffers: Equatable {
    var ping = false
    var find = false
    /// It rings because this Mac asked it to.
    var ringing = false
    var screen = false
    var photo = false
    var files = false
    /// Files are on the way, so it cannot be disconnected just now.
    var moving = false
}

extension PairingCoordinator {
    /// The offers that no other part of the panel needs; the panel knows screens, files and transfers already.
    func chipOffers(for id: String) -> DeviceChipOffers {
        DeviceChipOffers(ping: isFeatureAvailable(.ping, for: id), find: isFeatureAvailable(.findDevice, for: id),
                         ringing: connectedPhones.first { $0.id == id }?.state.ringing == true, photo: cameraAvailable(for: id))
    }
}

/// The menu of a device in the panel: how it is connected, then what it supports.
enum DeviceChipMenu {
    /// `chosen`: whether the panel sends to this device; nil while there is only one to choose.
    static func items(for ring: DeviceRing, offers: DeviceChipOffers, battery: RemoteBatteryStatus?, chosen: Bool?, rediscovering: Bool, now: Date,
                      actions: PanelActions) -> [PopUpMenuItem] {
        var groups: [[PopUpMenuItem]] = []
        if ring.state == .connected, let id = ring.deviceID {
            groups = connected(id, name: ring.name, offers: offers, chosen: chosen, actions: actions)
        } else {
            var connect: [PopUpMenuItem] = []
            if ring.canRetry, let id = ring.deviceID {
                connect.append(PopUpMenuItem(title: ring.held ? L10n.text("panel.connect", fallback: "Connect") : L10n.text("panel.retryNow", fallback: "Retry now"),
                                             symbol: ring.held ? "link" : "arrow.clockwise") { actions.retryDevice(id) })
                connect.append(PopUpMenuItem(title: L10n.text("panel.lookAgain", fallback: "Look for devices again"), symbol: "dot.radiowaves.left.and.right",
                                             enabled: !rediscovering, action: actions.lookForDevices))
            } else if ring.canConnect {
                connect.append(PopUpMenuItem(title: ring.trusted ? L10n.text("panel.connect", fallback: "Connect")
                                                 : String(format: L10n.text("panel.chip.pair.help", fallback: "Pair with %@"), ring.name),
                                             symbol: "link") { actions.connect(ring) })
            }
            groups = [connect, [settings(actions)]]
        }
        let items = Array(groups.filter { !$0.isEmpty }.joined(separator: [PopUpMenuItem.separator]))
        return [PopUpMenuItem.header(heading(ring, battery: battery, now: now))] + items
    }

    /// "Same Wi-Fi · Battery 82%", or why it is not connected.
    static func heading(_ ring: DeviceRing, battery: RemoteBatteryStatus?, now: Date) -> String {
        let status = ringStatusDetail(ring, now: now)
        guard ring.state == .connected, let battery else { return status }
        let level = String(format: battery.isCharging
            ? L10n.text("panel.battery.charging", fallback: "Battery %d%%, charging")
            : L10n.text("panel.battery", fallback: "Battery %d%%"), battery.level)
        return "\(status) \u{00B7} \(level)"
    }

    private static func connected(_ id: String, name: String, offers: DeviceChipOffers, chosen: Bool?, actions: PanelActions) -> [[PopUpMenuItem]] {
        var reach: [PopUpMenuItem] = []
        if offers.ping {
            reach.append(PopUpMenuItem(title: L10n.text("quick.ping", fallback: "Ping"), symbol: "dot.radiowaves.left.and.right") { actions.pingDevice(id) })
        }
        if offers.ringing {
            reach.append(PopUpMenuItem(title: L10n.text("action.stop", fallback: "Stop"), symbol: "stop.circle", action: actions.stopFinding))
        } else if offers.find {
            reach.append(PopUpMenuItem(title: L10n.text("quick.find", fallback: "Find"), symbol: "scope") { actions.findDevice(id) })
        }
        var use: [PopUpMenuItem] = []
        if offers.screen {
            use.append(PopUpMenuItem(title: L10n.text("menu.device.screen", fallback: "Show Screen"), symbol: "iphone") { actions.showPhoneScreen(id) })
        }
        if offers.photo {
            use.append(PopUpMenuItem(title: L10n.text("menu.device.photo", fallback: "Take a Photo"), symbol: "camera") { actions.takePhotoWith(id) })
        }
        if offers.files {
            use.append(PopUpMenuItem(title: L10n.text("menu.device.files", fallback: "Phone Files"), symbol: "folder") { actions.openPhoneFiles(id) })
        }
        var manage: [PopUpMenuItem] = []
        if let chosen {
            manage.append(PopUpMenuItem(title: String(format: L10n.text("panel.useDevice", fallback: "Use %@"), name), symbol: "paperplane", checked: chosen) {
                actions.selectDevice(id)
            })
        }
        manage.append(settings(actions))
        manage.append(PopUpMenuItem(title: offers.moving
                                        ? L10n.text("menu.device.disconnect.moving", fallback: "Disconnect (files are moving)")
                                        : L10n.text("menu.device.disconnect", fallback: "Disconnect"),
                                    symbol: "xmark", enabled: !offers.moving) { actions.disconnectDevice(id) })
        return [reach, use, manage]
    }

    private static func settings(_ actions: PanelActions) -> PopUpMenuItem {
        PopUpMenuItem(title: L10n.text("panel.deviceSettings", fallback: "Device Settings\u{2026}"), symbol: "gearshape", action: actions.openDeviceSettings)
    }
}
