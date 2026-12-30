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
    /// A click on the chip has already made the device the one the panel sends to, so nothing here chooses it.
    static func items(for ring: DeviceRing, offers: DeviceChipOffers, battery: RemoteBatteryStatus?, rediscovering: Bool, now: Date,
                      actions: PanelActions) -> [PopUpMenuItem] {
        var groups: [[PopUpMenuItem]] = []
        if let guest = ring.guest, let id = ring.deviceID {
            var guestItems: [PopUpMenuItem] = []
            if guest.own {
                guestItems.append(PopUpMenuItem(title: L10n.text("guest.acceptAll.files", fallback: "Accept all files"), checked: guest.acceptAll) {
                    actions.acceptAllFromGuest(id, !guest.acceptAll)
                })
                guestItems.append(PopUpMenuItem(title: L10n.text("guest.extend", fallback: "Extend 1 hour"), symbol: "timer") { actions.extendGuest(id) })
            }
            guestItems.append(PopUpMenuItem(title: L10n.text("guest.end", fallback: "End now"), symbol: "xmark.circle", destructive: true) { actions.endGuest(id) })
            groups = [guestItems]
        } else if ring.state == .connected, let id = ring.deviceID {
            groups = connected(id, offers: offers, actions: actions)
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
            } else if ring.trusted, ring.state != .connecting, let id = ring.deviceID {
                // Not in sight: its known addresses are still worth a try.
                connect.append(PopUpMenuItem(title: L10n.text("panel.connect", fallback: "Connect"), symbol: "link") { actions.retryDevice(id) })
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

    private static func connected(_ id: String, offers: DeviceChipOffers, actions: PanelActions) -> [[PopUpMenuItem]] {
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
        var manage = [settings(actions)]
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
