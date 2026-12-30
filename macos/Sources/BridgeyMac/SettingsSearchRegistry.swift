import Foundation

/// One row search can offer, its text already in the app's language. `title` is the row's own title, the one the
/// row draws, so the group can find it to scroll to and highlight (`anchor` when the row is found by another
/// name). `card` is where the row lives now; `more` says it sits in that card's More options. `scope` is the device,
/// agent or card the row is told apart by; `place` names that device or agent in the breadcrumb.
struct SettingsSearchEntry: Identifiable {
    let id: String
    let card: SettingsCardID
    var section: String?
    let title: String
    var subtitle: String?
    var keywords: [String] = []
    /// The row's value syncs: found as synced and by its sync status ("waiting for permission").
    var syncKey: SyncKey?
    var scope: String?
    var place: String?
    /// The anchor to show when it differs from the title; "" opens the group without a row.
    var anchor: String?
    /// Inside the card's More options: a jump opens them first.
    var more = false
    /// Only offered while this holds (the Developer card, rows that only show in some states).
    var visible: (SettingsModel) -> Bool = { _ in true }
    /// A row hidden until a switch is on (the Calls window's options): that switch's title, and whether the row is
    /// drawn now. A result for it shows the switch while the row is hidden, so the jump never lands on nothing.
    var revealedBy: (title: String, shown: (SettingsModel) -> Bool)?

    var group: SettingsGroup { card.group }

    /// The title to scroll to and highlight in this state: the row, or the switch that shows it.
    func anchorTitle(in model: SettingsModel) -> String? {
        if let revealedBy, !revealedBy.shown(model) { return revealedBy.title }
        return anchorTitle
    }

    /// The card whose More options to open for a jump in this state: none while the row is hidden behind its switch,
    /// which sits in the header.
    func expands(in model: SettingsModel) -> SettingsCardID? {
        guard more else { return nil }
        if let revealedBy, !revealedBy.shown(model) { return nil }
        return card
    }

    /// The title search scrolls to, or nil to open the group only.
    var anchorTitle: String? {
        guard let anchor else { return title }
        return anchor.isEmpty ? nil : anchor
    }

    /// "Phone \u{203A} Codes from messages", "Sharing \u{203A} OnePlus 11".
    var breadcrumb: String {
        var parts = [group.title]
        if card != .pairedDevices, card.title != title { parts.append(card.title) }
        if let place, place != title { parts.append(place) }
        if let section, section != title, section != card.title, section != place { parts.append(section) }
        return parts.joined(separator: SettingsSearchRegistry.crumb)
    }

    var doc: SearchDoc {
        var pages = [group.title, card.title]
        if let place { pages.append(place) }
        return SearchDoc(title: title, subtitle: subtitle, section: section, page: pages.joined(separator: " "), keywords: keywords)
    }
}

/// Settings search's registry: every row in every Settings group, kept beside the cards. The drift test
/// (SettingsSearchTests) renders each group, with More options shut and open, and fails when a row has no entry
/// here, an entry no longer draws, or an entry's `more` is wrong.
/// Android keeps the same list (SettingsSearchRegistry.kt); keep the synonyms in step.
enum SettingsSearchRegistry {
    /// The breadcrumb separator: a single right-pointing angle quotation mark with spaces.
    static let crumb = " \u{203A} "

    // Synonyms, matched in either language. Keep them in step with Android (SettingsSearchRegistry.kt).
    static let codes = ["otp", "one-time code", "one time password", "2fa", "verification code", "sms code", "login code",
                        "код", "одноразовый код", "код подтверждения", "смс-код"]
    static let codesEmail = ["email", "gmail", "mail", "почта"]
    static let away = ["hotspot", "relay", "tailscale", "tailnet", "vpn", "internet", "mobile data", "cellular", "4g", "5g", "away",
                       "outside", "точка доступа", "ретранслятор", "удалённо", "мобильный интернет"]
    static let tailscaleSetup = ["tailscale", "tailnet", "vpn", "private network", "sign in", "login", "войти", "частная сеть"]
    static let account = ["account", "sign in", "login", "google", "email", "tailscale", "restore", "new phone", "new mac", "my devices",
                          "аккаунт", "учётная запись", "войти", "восстановить", "новый телефон"]
    static let recoveryKey = ["recovery", "backup key", "restore", "ключ восстановления"]
    static let updates = ["update", "upgrade", "version", "beta", "channel", "release", "обновление", "версия", "бета"]
    static let clipboard = ["copy", "paste", "universal clipboard", "копировать", "вставить", "буфер обмена"]
    static let notifications = ["alerts", "mirror", "уведомления", "оповещения"]
    static let sms = ["sms", "texts", "mms", "смс", "сообщения"]
    static let calls = ["phone", "dial", "звонок", "вызов"]
    static let contacts = ["contacts", "address book", "names", "phonebook", "контакты", "имена", "адресная книга"]
    static let callHistory = ["call history", "call log", "recent calls", "журнал звонков", "недавние"]
    static let files = ["send file", "airdrop", "share", "transfer", "transfers", "folder", "файлы", "передача", "передачи"]
    static let media = ["music", "spotify", "player", "play", "pause", "volume", "музыка", "громкость"]
    static let browsers = ["browser", "extension", "add-on", "chrome", "edge", "firefox", "brave", "arc", "native messaging",
                           "браузер", "расширение", "дополнение"]
    static let find = ["ring", "lost", "locate", "найти"]
    static let ping = ["alert", "пинг"]
    static let battery = ["charge", "power", "low battery", "батарея", "заряд"]
    static let remote = ["mouse", "trackpad", "touchpad", "keyboard", "slides", "presentation", "мышь", "клавиатура", "презентация"]
    static let screenShare = ["screen sharing", "share screen", "see screen", "view screen", "mirror", "remote desktop", "vnc",
                              "экран", "показ экрана", "трансляция экрана", "демонстрация экрана"]
    static let previews = ["privacy", "preview", "превью"]
    static let activity = ["history", "история"]
    static let logs = ["logs", "debug", "diagnostics", "логи", "журнал"]
    static let motion = ["animation", "motion", "accessibility", "анимация"]
    static let name = ["rename", "name", "имя", "переименовать"]
    static let sync = ["sync", "same settings", "синхронизация"]
    static let pair = ["pair", "add device", "connect", "qr", "сопряжение", "добавить устройство"]
    static let forget = ["unpair", "remove device", "забыть"]
    static let focus = ["do not disturb", "dnd", "не беспокоить"]
    static let reset = ["erase", "factory", "clear data", "сброс"]
    static let developer = ["debug", "speed test", "perf"]
    static let shortcut = ["hotkey", "keyboard shortcut", "shortcut", "сочетание клавиш"]
    static let login = ["startup", "autostart", "open at login", "автозапуск"]
    static let synced = ["sync", "synced", "синхронизация"]

    /// The Updates status card, found by this name whatever it says now.
    static var checkForUpdates: String { L10n.text("settings.search.checkUpdates", fallback: "Check for updates") }
    /// About's version line.
    static var version: String { L10n.text("settings.search.version", fallback: "Version") }

    /// A feature's switch, in its card's header. The id keeps the pane it was first registered under.
    private static func feature(_ feature: BridgeyFeature, _ pane: SettingsPane, _ card: SettingsCardID, section: String? = nil, _ keywords: [String]) -> SettingsSearchEntry {
        SettingsSearchEntry(id: "\(pane.rawValue).\(feature.rawValue)", card: card, section: section, title: feature.title,
                            subtitle: feature.subtitle, keywords: keywords, syncKey: SyncKey.key(for: feature))
    }

    private static func row(_ id: String, _ card: SettingsCardID, more: Bool = false, section: String? = nil, _ title: String, _ subtitle: String? = nil,
                            _ keywords: [String] = [], sync: SyncKey? = nil, scope: String? = nil, anchor: String? = nil,
                            visible: @escaping (SettingsModel) -> Bool = { _ in true },
                            revealedBy: (title: String, shown: (SettingsModel) -> Bool)? = nil) -> SettingsSearchEntry {
        SettingsSearchEntry(id: id, card: card, section: section, title: title, subtitle: subtitle, keywords: keywords,
                            syncKey: sync, scope: scope, anchor: anchor, more: more, visible: visible, revealedBy: revealedBy)
    }

    private static func featureWords(_ feature: BridgeyFeature) -> [String] {
        switch feature {
        case .clipboard: clipboard
        case .files: files
        case .notifications: notifications
        case .battery: battery
        case .findDevice: find
        case .ping: ping
        case .links: ["url", "web", "browser", "ссылки"]
        case .media: media
        case .calls: calls
        case .remoteInput: remote
        case .macActions: ["lock", "sleep", "shortcuts", "заблокировать"]
        case .callQuiet: ["mute", "pause", "call", "sound", "media", "звонок", "звук", "пауза"]
        case .dialer: ["dialer", "keypad", "contacts", "whatsapp", "sim", "recent", "клавиатура", "контакты", "набор"]
        case .contactsSync: contacts
        case .callHistorySync: calls + callHistory
        }
    }

    /// The fixed rows, in the order of the old panes, then the old sub-pages (on equal scores the earlier row is
    /// offered first). Each names the card it lives in now.
    static var staticEntries: [SettingsSearchEntry] {
        let shortcutCard = L10n.text("settings.shortcut", fallback: "Keyboard shortcut")
        let codesCard = L10n.text("codes.title", fallback: "Codes from messages")
        let focusCard = L10n.text("focus.title", fallback: "Focus")
        let historyCard = L10n.text("settings.history", fallback: "Notification history")
        let smsCard = L10n.text("sms.onThisMac", fallback: "On this Mac")
        let beforeSending = L10n.text("optimize.title", fallback: "Before sending")
        let quickActions = L10n.text("settings.quickActions", fallback: "Quick actions")
        let macActionsCard = L10n.text("settings.macActions", fallback: "Mac actions")
        let remoteDevices = L10n.text("remote.devices", fallback: "Devices allowed to control this Mac")
        let activityCard = L10n.text("settings.activity", fallback: "Activity")
        let loggingCard = L10n.text("settings.logging", fallback: "Logging")
        let licencesCard = L10n.text("licences.title", fallback: "Licences")
        let pairCard = L10n.text("devices.pair", fallback: "Pair a new device")
        let developerOn: (SettingsModel) -> Bool = { $0.developerMenu }
        let smsSwitch = L10n.text("sms.toggle", fallback: "Your phone\u{2019}s texts on this Mac")
        let bySms: (title: String, shown: (SettingsModel) -> Bool) = (smsSwitch, { $0.smsEnabled })
        let byCallsWindow: (title: String, shown: (SettingsModel) -> Bool) = (BridgeyFeature.dialer.title, { $0.globalFeatures[.dialer] == true })
        let optimizing: (SettingsModel) -> Bool = { _ in
            MainActor.assumeIsolated { SendPreferences.shared.optimization.imageMode == .optimize }
        }

        var entries: [SettingsSearchEntry] = [
            // This Mac
            row("thisMac.name", .thisMac, L10n.text("settings.deviceName", fallback: "Device name"), nil, name + ["device name", "this mac"]),
            row("thisMac.connection", .thisMac, L10n.text("thisMac.connection", fallback: "Connection"), nil, ["disconnect", "connected", "отключить"]),

            // Devices and permissions
            row("devices.lookAgain", .pair, L10n.text("panel.lookAgain", fallback: "Look for devices again"),
                L10n.text("devices.lookAgain.detail", fallback: "Announces this Mac again and retries every paired device now"),
                ["refresh", "discover", "retry", "найти устройства"]),
            row("devices.away", .away, SettingsPane.away.title,
                L10n.text("connect.detail", fallback: "Reach your paired devices from any network. They connect directly when they can, or through a Round Robin relay that only sees encrypted data. No account needed."),
                ["away"]),
            row("devices.pair", .pair, pairCard, L10n.text("devices.pair.detail", fallback: "Open Bridgey on both devices, on the same Wi-Fi or Tailscale network. Confirm only if the codes match."), pair),
            row("devices.pairAddress", .pair, section: pairCard, L10n.text("devices.pair.address", fallback: "Pair by tailnet name or address"),
                L10n.text("devices.pair.address.detail", fallback: "For a device on your tailnet. Tap Allow pairing there first."), pair + ["tailnet", "ip address"]),
            row("devices.pairInvite", .pair, section: pairCard, L10n.text("invite.title", fallback: "Pair by invite"), nil, pair + ["invite", "link", "qr code"]),
            row("devices.tailscaleSetup", .tailscale, L10n.text("tailscale.status.notInstalled", fallback: "Set up Tailscale"),
                nil, tailscaleSetup, anchor: "Tailscale"),

            // Account (AccountViews.swift)
            row("account", .account, AccountText.title, nil, account, visible: { $0.account.available }),
            row("account.key", .account, more: true, AccountText.newKey, nil, recoveryKey,
                visible: { $0.account.listed && $0.account.status.recovery != "none" }),
            row("account.copy", .account, more: true, AccountText.saveCopy, nil, ["export", "экспорт", "копия"], visible: { $0.account.listed }),
            row("account.stored", .account, more: true, AccountText.stored, nil, ["privacy", "конфиденциальность"], visible: { $0.account.listed }),
            row("account.delete", .account, more: true, AccountText.delete, nil, ["close account", "удалить"],
                visible: { $0.account.listed && $0.account.signedIn }),

            // Clipboard
            feature(.clipboard, .clipboard, .clipboard, clipboard),
            row("clipboard.auto", .clipboard, L10n.text("settings.autoClipboard", fallback: "Automatic clipboard"),
                L10n.text("settings.autoClipboard.detail", fallback: "Copy on one device, paste on the other."), clipboard, sync: .autoClipboard),
            row("clipboard.files", .clipboard, L10n.text("settings.clipboardFiles", fallback: "Copy images and files"),
                L10n.text("settings.clipboardFiles.detail", fallback: "Images, videos, files and long text. Big items move when you paste."),
                ["images", "photos", "картинки"], sync: .clipboardFiles),
            row("clipboard.history", .clipboard, L10n.text("cliphistory.settings", fallback: "Keep clipboard history"),
                L10n.text("cliphistory.settings.detail", fallback: "Text and images sent or received, for 7 days. Passwords, codes and files are never kept."),
                ["clipboard history", "clipboard manager", "pin", "pause", "история буфера"]),
            row("clipboard.historyWindow", .clipboard, L10n.text("cliphistory.title", fallback: "Clipboard History"), nil,
                ["clear history", "paste", "история буфера", "очистить"]),
            row("clipboard.handoff", .clipboard, more: true, HandoffText.title, HandoffText.detail, ["handoff", "universal clipboard", "apple"], sync: .handoffTakeover),
            row("clipboard.eager", .clipboard, more: true, L10n.text("settings.clipboardEager", fallback: "Send right away up to"),
                L10n.text("settings.clipboardEager.detail", fallback: "Smaller copies move as soon as you copy, so pasting is instant."), ["size", "limit", "mb", "размер"]),
            row("clipboard.shortcut", .clipboard, more: true, section: shortcutCard, ShortcutAction.clipboard.displayTitle, nil, shortcut + clipboard),

            row("notifications.presence", .notifications, more: true, L10n.text("settings.presence.share", fallback: "Share when I'm using this Mac"),
                L10n.text("settings.presence.detail", fallback: "Helps other devices send here. Only activity status and time since input are shared."),
                ["share", "activity", "presence", "active device", "активность"]),

            // Notifications
            feature(.notifications, .notifications, .notifications, notifications),
            row("notifications.mac", .notifications, L10n.text("settings.macNotifications", fallback: "Mac notifications"), nil,
                notifications + ["permission", "banner", "разрешение"]),
            row("notifications.codes", .codes, section: codesCard, L10n.text("codes.toggle", fallback: "Show codes from text messages"),
                L10n.text("codes.toggle.detail", fallback: "\u{201C}Code 482913 from HDFC Bank\u{201D} with a Copy button. Off by default."), codes, sync: .codesEnabled),
            row("notifications.codesEmail", .codes, more: true, section: codesCard, L10n.text("codes.email", fallback: "Also read codes in email"),
                L10n.text("codes.email.detail", fallback: "Gmail, Outlook, Proton Mail and Spark on your phone. Read on this Mac only, even when Cloud reads texts."),
                codes + codesEmail, sync: .codesEmail),
            row("notifications.mailAccounts", .codes, more: true, section: codesCard, MailAccountsText.title, nil,
                codes + codesEmail + ["imap", "icloud", "yahoo", "fastmail", "outlook", "app password", "mailbox", "ящик", "пароль приложения"]),
            row("notifications.codesEngine", .codes, section: codesCard, L10n.text("codes.engine", fallback: "Read codes"), nil,
                codes + ["cloud", "on this mac", "model", "download", "gemma", "облако", "модель"]),
            row("notifications.codesAutoCopy", .codes, section: codesCard, L10n.text("codes.autoCopy", fallback: "Copy automatically"),
                L10n.text("codes.autoCopy.detail", fallback: "Only while you are using this Mac. Any app can read the clipboard, so this is off by default."), codes + clipboard),
            row("notifications.codesFloat", .codes, more: true, section: codesCard, L10n.text("codes.float.title", fallback: "Keep the copy button on screen for"),
                L10n.text("codes.float.detail", fallback: "A small card at the top right with the code and a Copy button."), codes),
            row("notifications.localCodes", .codes, more: true, section: LocalAgentCodesText.title, LocalAgentCodesText.toggle, nil,
                codes + ["agent", "local", "socket", "otp"]),
            row("notifications.localCodesLifetime", .codes, more: true, section: LocalAgentCodesText.title, LocalAgentCodesText.lifetime, nil,
                codes + ["expiry", "minutes", "duration"]),
            row("notifications.localCodesBlocked", .codes, more: true, section: LocalAgentCodesText.title, LocalAgentCodesText.blocked, nil,
                codes + ["bank", "payment", "blocklist"]),
            row("notifications.codesAccess", .codes, more: true, section: codesCard, L10n.text("codes.access", fallback: "Code access"), nil,
                codes + ["bluetooth", "link your phone", "companion"]),
            row("notifications.focusShare", .focus, section: focusCard, L10n.text("focus.share", fallback: "Share Focus with your devices"),
                L10n.text("focus.share.detail", fallback: "Devices that follow this Mac turn on Do Not Disturb with your Focus"), focus, sync: .focusShare),
            row("notifications.focusFollow", .focus, section: focusCard, L10n.text("focus.follow", fallback: "Follow another device\u{2019}s Do Not Disturb"),
                L10n.text("focus.follow.detail", fallback: "Runs your Shortcut when Do Not Disturb turns on or off on a device that shares it"), focus, sync: .focusFollow),
            row("notifications.focusOn", .focus, section: focusCard, L10n.text("focus.follow.on", fallback: "When it turns on, run"), nil,
                focus + shortcut, visible: { $0.focusSync.follow }),
            row("notifications.focusOff", .focus, section: focusCard, L10n.text("focus.follow.off", fallback: "When it turns off, run"), nil,
                focus + shortcut, visible: { $0.focusSync.follow }),
            row("notifications.mutedApps", .notifications, L10n.text("settings.mutedApps", fallback: "Muted apps"),
                L10n.text("settings.mutedApps.detail", fallback: "Their alerts don\u{2019}t show on this Mac. Your other devices still get them."),
                notifications + ["mute", "unmute", "silence", "apps", "заглушить", "без звука", "приложения"]),
            row("notifications.history", .notifications, section: historyCard, L10n.text("settings.history.toggle", fallback: "Keep alerts for 7 days"),
                L10n.text("settings.history.detail", fallback: "Off by default. Keeps at most 200 alerts, with their text, on this Mac. Turning it off deletes them."),
                activity + notifications),
            row("notifications.alerts", .notifications, section: historyCard, L10n.text("alerts.window", fallback: "Alerts"), nil,
                activity + notifications + ["past alerts", "clear history", "очистить"]),

            // Text messages
            row("messages.switch", .messages, smsSwitch,
                L10n.text("sms.toggle.detail", fallback: "Read and answer conversations in the Messages window, and reply from text notifications. Off by default. Messages travel only between your phone and this Mac, encrypted; Bridgey never becomes the phone\u{2019}s default SMS app."),
                sms, sync: .featureSms),
            row("messages.limits", .messages, L10n.text("sms.limits", fallback: "Group conversations and pictures"),
                L10n.text("sms.limits.detail", fallback: "You can read them here. Reply to groups and send pictures from your phone."), sms + ["group", "pictures", "группа"],
                visible: { $0.smsEnabled }),
            row("messages.keep", .messages, more: true, section: smsCard, L10n.text("sms.keep", fallback: "Keep conversations on this Mac"),
                L10n.text("sms.keep.detail", fallback: "Up to 200 conversations, readable only by your account, so they open instantly. Off: they load from the phone each time. Images are never kept."), sms,
                revealedBy: bySms),
            row("messages.delete", .messages, more: true, section: smsCard, L10n.text("sms.delete", fallback: "Delete messages on this Mac"),
                L10n.text("sms.delete.detail", fallback: "Your phone keeps every message."), sms + ["clear", "удалить"], revealedBy: bySms),

            // Calls
            feature(.calls, .calls, .calls, calls),
            row("calls.phoneLinks", .calls, more: true, L10n.text("settings.phoneLinks", fallback: "Phone links"),
                L10n.text("settings.phoneLinks.detail", fallback: "Open tel: links from browsers and other apps with Bridgey, to call from the phone. The browser still asks first."),
                calls + ["tel", "browser", "default app"]),
            row("calls.otherApps", .calls, L10n.text("settings.calls.otherApps", fallback: "When another app asks to call"), nil, calls),
            row("calls.ring", .calls, L10n.text("settings.calls.ring", fallback: "Ring for incoming calls"), nil, calls + ["ringtone", "sound", "звук"]),
            row("calls.pause", .calls, more: true, L10n.text("settings.media.pauseForCalls", fallback: "Pause media during phone calls"), nil, calls + media),
            feature(.callQuiet, .calls, .callQuiet, calls + media + ["mute", "all devices", "без звука"]),
            row("calls.quietMode", .callQuiet, L10n.text("callMedia.mode", fallback: "During a call"), nil, calls + media + ["pause", "mute", "пауза"]),
            row("calls.quietRestore", .callQuiet, L10n.text("callMedia.restore", fallback: "After the last call"), nil, calls + media + ["resume", "restore", "продолжить"]),
            row("calls.manual", .callQuiet, more: true, L10n.text("callMedia.manual", fallback: "This Mac's call status"), nil, calls + ["manual", "FaceTime", "Zoom", "Teams", "вручную"]),
            row("calls.shortcut", .calls, more: true, section: shortcutCard, ShortcutAction.call.displayTitle, nil, shortcut + calls),
            feature(.dialer, .calls, .callsWindow, calls + ["dialer", "keypad", "contacts", "whatsapp", "клавиатура", "контакты"]),
            row("calls.window.open", .callsWindow, section: L10n.text("calls.window.title", fallback: "Calls window"),
                L10n.text("calls.window.open", fallback: "Open the Calls window"), L10n.text("calls.window.open.detail", fallback: "Also in the menu bar panel"),
                calls + ["dialer", "keypad", "open", "открыть"], revealedBy: byCallsWindow),
            row("calls.window.sim", .callsWindow, section: L10n.text("calls.window.title", fallback: "Calls window"),
                L10n.text("calls.window.sim", fallback: "Call from"), nil, calls + ["sim", "dual sim", "сим"], revealedBy: byCallsWindow),
            row("calls.window.whatsapp", .callsWindow, more: true, section: L10n.text("calls.window.title", fallback: "Calls window"),
                L10n.text("calls.window.whatsapp", fallback: "Show WhatsApp calls"), nil, calls + ["whatsapp", "video", "видео"], revealedBy: byCallsWindow),
            row("calls.window.recents", .callsWindow, more: true, section: L10n.text("calls.window.title", fallback: "Calls window"),
                L10n.text("calls.window.recents", fallback: "Recent calls"), nil, calls + ["history", "recent", "недавние"], revealedBy: byCallsWindow),
            feature(.contactsSync, .calls, .contacts, contacts),
            feature(.callHistorySync, .calls, .callHistory, calls + callHistory),

            // Files
            feature(.files, .files, .files, files),
            row("files.received", .files, L10n.text("settings.receivedFiles", fallback: "Received files"), nil, files + ["download", "save", "папка"]),
            row("files.autoResume", .files, L10n.text("settings.files.autoResume", fallback: "Resume interrupted files automatically"), nil,
                ["resume", "continue", "retry", "interrupted", "продолжить", "прерванные"]),
            row("files.hidden", .files, more: true, L10n.text("settings.folders.hidden", fallback: "Include hidden files when sending folders"),
                L10n.text("settings.folders.hidden.detail", fallback: "Files and folders whose names start with a dot, such as .gitignore or .config."),
                ["dotfiles", "hidden", "скрытые"], sync: .folderIncludeHidden),
            row("files.system", .files, more: true, L10n.text("settings.folders.system", fallback: "Include system files when sending folders"),
                L10n.text("settings.folders.system.detail", fallback: "Clutter the system makes, such as .DS_Store, ._ files and Thumbs.db."),
                ["ds_store", "thumbs.db", "системные"], sync: .folderIncludeSystem),
            row("files.foldersMode", .files, more: true, L10n.text("settings.folders.receive", fallback: "Folders sent to this Mac"), nil,
                files + ["save", "where", "сохранять"], sync: .folderDestination),
            row("files.conflict", .files, more: true, L10n.text("settings.folders.conflict", fallback: "When a folder already exists"), nil,
                ["merge", "replace", "conflict", "заменить"], sync: .folderConflict),
            row("files.tag", .files, more: true, L10n.text("settings.files.tag", fallback: "Tag received files in Finder"),
                L10n.text("settings.files.tag.detail", fallback: "Adds the Bridgey tag, so Finder can list everything received from other devices."), ["finder", "tag", "метка"]),
            row("files.camera", .files, more: true, L10n.text("camera.settings.clipboard", fallback: "Copy photos from the phone camera to the clipboard"),
                L10n.text("camera.settings.clipboard.detail", fallback: "Ready to paste as soon as the photo arrives"), ["camera", "photo", "take photo", "камера", "фото"]),
            row("files.phoneQuality", .files, more: true, L10n.text("settings.phoneFiles.quality", fallback: "Copy and download from the phone"), nil,
                ["phone files", "copy", "download", "optimize", "optimise", "original", "compress", "копировать", "загрузить", "оригинал", "сжать"]),
            row("files.photos", .files, more: true, section: beforeSending, L10n.text("optimize.images", fallback: "Photos"), nil, ["resize", "compress", "optimise", "optimize", "сжать"]),
            row("files.format", .files, more: true, section: beforeSending, L10n.text("optimize.format", fallback: "Format"), nil, ["webp", "jpeg", "heic"], visible: optimizing),
            row("files.quality", .files, more: true, section: beforeSending, L10n.text("optimize.quality", fallback: "Quality"), nil, ["compress", "качество"], visible: optimizing),
            row("files.stripLocation", .files, more: true, section: beforeSending, L10n.text("optimize.strip.location", fallback: "Remove location"),
                L10n.text("optimize.strip.location.detail", fallback: "Where a photo was taken. On by default."), ["gps", "exif", "metadata", "privacy", "геолокация"]),
            row("files.stripCamera", .files, more: true, section: beforeSending, L10n.text("optimize.strip.camera", fallback: "Remove camera details"),
                L10n.text("optimize.strip.camera.detail", fallback: "Make, model, lens and serial numbers."), ["exif", "metadata"]),
            row("files.stripDates", .files, more: true, section: beforeSending, L10n.text("optimize.strip.dates", fallback: "Remove dates"),
                L10n.text("optimize.strip.dates.detail", fallback: "When it was taken. Photo galleries sort by this."), ["exif", "metadata", "date"]),
            row("files.videos", .files, more: true, section: beforeSending, L10n.text("optimize.videos", fallback: "Videos"),
                L10n.text("optimize.videos.detail", fallback: "HEVC with this Mac's hardware encoder"), ["hevc", "compress", "video", "видео"]),
            row("files.folders", .files, more: true, section: beforeSending, L10n.text("optimize.folders", fallback: "Folders"), nil, ["zip", "folder", "папки"]),
            row("files.drop", .files, more: true, L10n.text("settings.drop", fallback: "When I drop on the menu-bar icon"), nil, ["drag", "drop", "tray", "menu bar", "перетащить"]),

            // Media and quick actions
            feature(.media, .media, .media, media),
            row("media.player", .media, L10n.text("settings.media.player", fallback: "Player"),
                L10n.text("settings.media.player.detail", fallback: "Automatic follows whatever is playing on this Mac. Or pick one app."), media),
            feature(.links, .media, .links, section: quickActions, featureWords(.links)),
            row("media.openLinks", .links, section: quickActions, L10n.text("settings.links.openRightAway", fallback: "Open links from other devices right away"),
                L10n.text("settings.links.openRightAway.detail", fallback: "Links shared from other devices open in the browser. Turn this off to keep them in Bridgey's menu bar."),
                ["url", "browser", "ссылки"]),
            feature(.ping, .media, .ping, section: quickActions, ping),
            feature(.findDevice, .media, .find, section: quickActions, find),
            feature(.battery, .media, .battery, section: quickActions, battery),
            row("media.browsers", .links, L10n.text("browser.support", fallback: "Browser extensions"),
                L10n.text("browser.support.detail", fallback: "Send pages and links to your devices from Chrome, Edge, Firefox, Brave and Arc"),
                browsers),
        ]
        entries.append(feature(.macActions, .media, .macActions, section: macActionsCard, featureWords(.macActions)))
        entries += MacActionSwitch.allCases.map { item in
            row("media.macAction.\(item.rawValue)", .macActions, more: item == .sleep || item == .screensaver, section: macActionsCard, macActionSwitchTitle(item), nil, featureWords(.macActions))
        }
        entries += [
            row("media.macActionsAccessibility", .macActions, section: macActionsCard, L10n.text("remote.accessibility", fallback: "Accessibility access"), nil,
                ["lock", "permission", "разрешение"], scope: SettingsCardID.macActions.rawValue,
                visible: { $0.globalFeatures[.macActions] == true && $0.macActions.isOn(.lock) && !$0.accessibilityTrusted }),
            row("media.apps", .macActions, more: true, L10n.text("actions.apps", fallback: "Apps a phone can open"), nil, ["open app", "launch", "приложения"]),
            row("media.shortcuts", .macActions, more: true, L10n.text("actions.shortcuts", fallback: "Shortcuts a phone can run"), nil, ["shortcuts", "automation", "быстрые команды"]),
            row("media.devices", .macActions, L10n.text("actions.devices", fallback: "Phones allowed to use Mac actions"), nil, ["allow", "permission", "разрешить"]),
            row("media.log", .macActions, more: true, L10n.text("actions.log", fallback: "Action log"), nil, logs + activity),
            row("media.shortcutLink", .links, more: true, section: shortcutCard, ShortcutAction.link.displayTitle, nil, shortcut + ["url", "link"]),
            row("media.shortcutPing", .ping, more: true, section: shortcutCard, ShortcutAction.ping.displayTitle, nil, shortcut + ping),

            // Remote control
            feature(.remoteInput, .remoteControl, .remoteControl, remote),
            row("remote.accessibility", .remoteControl, L10n.text("remote.accessibility", fallback: "Accessibility access"), nil, remote + ["permission", "разрешение"]),
            row("remote.stop", .remoteControl, L10n.text("remote.stop.title", fallback: "Stop at any time"), nil, ["escape", "stop", "остановить"]),
            row("remote.devices", .remoteControl, remoteDevices, nil, remote + ["allow", "разрешить"]),
            SettingsSearchEntry(id: "remote.displayShare.unattended", card: .macScreen,
                                title: MacScreenSettings.unattendedTitle, subtitle: MacScreenSettings.unattendedDetail,
                                keywords: screenShare + ["unattended", "without asking", "all my devices", "без вопроса", "все мои устройства"],
                                scope: MacScreenSettings.scope),
            SettingsSearchEntry(id: "remote.displayShare.display", card: .macScreen,
                                title: MacScreenSettings.displayTitle, keywords: screenShare + ["display", "monitor", "дисплей", "монитор"],
                                scope: MacScreenSettings.scope),
            SettingsSearchEntry(id: "remote.displayShare.recording", card: .macScreen,
                                title: MacScreenSettings.recordingTitle,
                                keywords: screenShare + ["permission", "screen recording", "privacy", "разрешение", "запись экрана"],
                                scope: MacScreenSettings.scope),
            row("remote.screen", .phoneScreen, section: PhoneScreenSettings.cardTitle, PhoneScreenSettings.switchTitle, PhoneScreenSettings.switchDetail,
                ["screen sharing", "mirror", "экран", "control phone", "tap phone", "type on phone", "управление телефоном"], sync: .featureScreen),
            row("remote.log", .remoteControl, more: true, L10n.text("remote.log", fallback: "Session log"), nil, logs + activity),

            // Privacy
            row("privacy.permissions", .permissions, L10n.setup("permissions.title", fallback: "Permissions"), nil, ["permissions", "access", "разрешения"]),
            row("privacy.previews", .activity, section: activityCard, L10n.text("settings.previews", fallback: "Show previews in activity"),
                L10n.text("settings.previews.detail", fallback: "Clipboard text, app names and callers. Off keeps only what happened."), previews, sync: .activityPreviews),
            row("privacy.activity", .activity, section: activityCard, L10n.text("settings.activity.clear", fallback: "Clear activity"),
                L10n.text("settings.activity.detail", fallback: "Kept only on this Mac, for 7 days. Never in diagnostics."), activity + ["clear", "delete", "очистить"]),
            row("privacy.logConnection", .logging, more: true, section: loggingCard, L10n.text("settings.logging.connection", fallback: "Connection events"),
                L10n.text("settings.logging.connection.detail", fallback: "Discovery, pairing, connects and reconnects"), logs),
            row("privacy.logCalls", .logging, more: true, section: loggingCard, L10n.text("settings.logging.calls", fallback: "Call events"),
                L10n.text("settings.logging.calls.detail", fallback: "Call states and the caller\u{2019}s name, so call problems can be traced"), logs),
            row("privacy.logCallNumbers", .logging, more: true, section: loggingCard, L10n.text("settings.logging.callNumbers", fallback: "Include phone numbers"),
                L10n.text("settings.logging.callNumbers.detail", fallback: "Off masks numbers in call events"), logs),
            row("privacy.logNotifications", .logging, more: true, section: loggingCard, L10n.text("settings.logging.notifications", fallback: "Notification events"),
                L10n.text("settings.logging.notifications.detail", fallback: "Which app posted and what happened to it"), logs),
            row("privacy.logNotificationContent", .logging, more: true, section: loggingCard, L10n.text("settings.logging.notificationContent", fallback: "Notification titles and text"),
                L10n.text("settings.logging.notificationContent.detail", fallback: "Adds what the notification says"), logs),
            row("privacy.logClipboard", .logging, more: true, section: loggingCard, L10n.text("settings.logging.clipboard", fallback: "Clipboard events"),
                L10n.text("settings.logging.clipboard.detail", fallback: "Sends and receipts, without the content"), logs),
            row("privacy.logClipboardPreviews", .logging, more: true, section: loggingCard, L10n.text("settings.logging.clipboardPreviews", fallback: "Clipboard previews"),
                L10n.text("settings.logging.clipboardPreviews.detail", fallback: "Adds the first 40 characters"), logs),
            row("privacy.logFileNames", .logging, more: true, section: loggingCard, L10n.text("settings.logging.fileNames", fallback: "File names"),
                L10n.text("settings.logging.fileNames.detail", fallback: "Adds file and folder names to transfer events"), logs),
            row("privacy.logRemote", .logging, more: true, section: loggingCard, L10n.text("settings.logging.remote", fallback: "Remote control sessions"),
                L10n.text("settings.logging.remote.detail", fallback: "When a session ends and why; the remote control audit keeps its own record"), logs),
            row("privacy.diagnostics", .logging, section: loggingCard, L10n.text("settings.diagnostics.export", fallback: "Export diagnostics"),
                L10n.text("settings.diagnostics.detail", fallback: "A bounded event log without clipboard text, notification content, file names, addresses or device identifiers."),
                logs + ["export", "report", "bug"]),
            row("privacy.clearLogs", .logging, section: loggingCard, L10n.text("settings.logging.clear", fallback: "Clear logs"),
                L10n.text("settings.logging.clear.detail", fallback: "Deletes the diagnostics log on this Mac"), logs),
            row("privacy.reset", .reset, L10n.setup("reset.title", fallback: "Reset Bridgey on this Mac"),
                L10n.setup("reset.row.detail", fallback: "Delete activity, caches, settings or everything"), reset),

            // Updates
            row("updates.status", .updates, checkForUpdates, nil, updates + ["install", "check now", "установить"]),
            row("updates.devices", .updates, more: true, L10n.text("updateAll.devices", fallback: "Your devices"),
                L10n.text("updateAll.devices.detail", fallback: "This Mac and the devices connected to it"), updates + ["update all", "phone", "devices"]),
            row("updates.channel", .updates, L10n.text("updates.channel", fallback: "Release channel"),
                L10n.text("updates.channel.note", fallback: "Switching to a steadier channel waits for its next release; nothing is downgraded."),
                updates + ["stable", "nightly", "стабильный"]),
            row("updates.automatic", .updates, more: true, L10n.text("updates.automatic", fallback: "Check automatically"), nil, updates + ["automatic", "автоматически"]),
            row("updates.auto", .updates, AutoUpdateText.title, AutoUpdateText.subtitle, updates + ["automatic", "автоматически"], sync: .updatesAutoAll),
            row("updates.remoteStart", .updates, more: true, L10n.text("updates.remoteStart", fallback: "Let paired devices start updates on this Mac"),
                L10n.text("updates.remoteStart.detail", fallback: "Only starts Bridgey\u{2019}s own signed update from this Mac\u{2019}s channel."), updates),

            // General
            row("general.login", .general, L10n.text("settings.launchAtLogin", fallback: "Launch at login"), nil, login),
            row("general.reduceMotion", .general, L10n.text("settings.reduceMotion", fallback: "Reduce motion"),
                L10n.text("settings.reduceMotion.detail", fallback: "Fade between screens; nothing moves or bounces"), motion, sync: .reduceMotion),
            row("general.panelLayout", .general, more: true, L10n.text("panel.layout", fallback: "Panel layout"), nil,
                ["menu bar", "panel", "wide", "width", "two columns", "standard", "панель", "широкий", "ширина", "две колонки"]),
            row("general.panelMotion", .general, more: true, L10n.text("settings.panelMotion", fallback: "Animate the menu bar panel"), nil,
                motion + ["menu bar", "panel", "animation", "панель", "анимация"]),
            row("general.sync", .sync, L10n.text("settings.sync", fallback: "Sync settings with paired devices"),
                L10n.text("settings.sync.detail", fallback: "Keeps settings and features the same on your devices. Permissions, pairing and folders stay on each device."), sync),
            row("general.syncChoose", .sync, L10n.text("sync.choose.title", fallback: "What syncs"), nil, sync + ["choose what syncs"]),
            row("general.setup", .general, more: true, L10n.setup("setup.again", fallback: "Run setup again"),
                L10n.setup("setup.again.detail", fallback: "Go through setup from the start. Pairings and settings are kept."), ["setup", "onboarding", "настройка"]),

            // About
            row("about.version", .about, version, nil, updates + ["build", "сборка"]),
            row("about.credit", .about, L10n.text("about.credit", fallback: "Built on Bridgey by Semyon Mikhailov (MIT)"),
                L10n.text("about.license", fallback: "Open source under the MIT License."), ["credit", "upstream", "open source", "github"]),
            row("about.fonts", .about, more: true, L10n.text("about.fonts", fallback: "Fonts"),
                L10n.text("about.fonts.detail", fallback: "Space Grotesk and Inter, under the SIL Open Font License 1.1."), ["font", "шрифты"]),
            row("about.data", .about, more: true, L10n.text("about.network", fallback: "Your data"),
                L10n.text("about.network.detail", fallback: "On the same network your devices talk directly. Away from home they may use a relay that sees only encrypted data."),
                ["privacy", "encryption", "шифрование"]),
        ]
        entries += LicenceDocument.allCases.map { document in
            row("about.licence.\(document.rawValue)", .about, more: true, section: licencesCard, document.title, nil, ["license", "licence", "open source", "лицензии"])
        }
        entries += [
            // Developer and experimental (only while it is on)
            row("developer.speed", .developer, section: L10n.text("speed.title", fallback: "Transfer speed"),
                L10n.text("speed.run", fallback: "Test transfer speed"), nil, developer, visible: developerOn),
            row("developer.perf", .developer, section: L10n.text("perf.title", fallback: "Performance test"),
                L10n.text("perf.intro.title", fallback: "File check cost"), nil, developer, visible: developerOn),
            row("developer.hide", .developer, L10n.text("developer.hide", fallback: "Hide developer settings"),
                L10n.text("developer.hide.detail", fallback: "Click the version in About five times to bring it back"), developer, visible: developerOn),

            // Devices › Connect away from home
            row("away.tailscaleSetup", .tailscale, "Tailscale", nil, tailscaleSetup),
            row("away.switch", .away, SettingsPane.away.title,
                L10n.text("connect.detail", fallback: "Reach your paired devices from any network. They connect directly when they can, or through a Round Robin relay that only sees encrypted data. No account needed."),
                away, sync: .connectAway),
            row("away.status", .away, L10n.text("connect.status", fallback: "Status"), nil, ["online", "relay", "в сети"]),
            row("away.reset", .away, more: true, L10n.text("connect.reset", fallback: "Reset away-from-home identity"),
                L10n.text("connect.reset.detail", fallback: "A new key for the Round Robin service, and new secrets with your devices. Pairings stay."), ["identity", "relay", "key"]),
            row("away.serviceAddress", .away, more: true, section: L10n.text("connect.debug", fallback: "Testing"), L10n.text("connect.debug.url", fallback: "Service address"), nil,
                ["url", "server"], visible: { $0.connect.debug }),
            row("away.relayOnly", .away, more: true, section: L10n.text("connect.debug", fallback: "Testing"), L10n.text("connect.debug.relayOnly", fallback: "Relay only"),
                L10n.text("connect.debug.relayOnly.detail", fallback: "Blocks every other route, to test the relay"), away, visible: { $0.connect.debug }),
        ]
        // Privacy › Permissions and Privacy › Reset
        entries += SetupPermission.allCases.map { permission in
            row("permissions.\(permission.rawValue)", .permissions, permission.name, permission.why, ["permission", "allow", "разрешение"])
        }
        entries += ResetChoice.allCases.map { choice in
            row("reset.\(choice.rawValue)", .reset, choice.title, choice.summary, reset)
        }
        return entries
    }

    /// What used to be the rows of a paired device's card on the Devices pane, in that card's order (the order keeps the
    /// "device.<id>.<index>" ids). Each now lives in its feature's card: a chip in the Devices row, the device's line
    /// in This Mac's screen, or its Battery alerts row; Connection health stays in the device's card. A restricted
    /// device (a server or agent) has no screen choice.
    struct DeviceRow {
        let title: String
        let keywords: [String]
        let card: SettingsCardID
        var more = false
        /// The row it lands on when that is not the device's own scoped row (This Mac's screen lists devices by name).
        var scope: String?
        var anchor: String?
    }

    static func deviceRows(_ device: TrustedDeviceInfo, restricted: Bool = false) -> [DeviceRow] {
        var rows: [DeviceRow] = []
        rows.append(DeviceRow(title: L10n.text("health.title", fallback: "Connection health"), keywords: ["route", "latency", "relay", "соединение"],
                              card: .pairedDevices))
        for feature in BridgeyFeature.allCases where !feature.needsDeviceGrant {
            rows.append(DeviceRow(title: feature.title, keywords: featureWords(feature), card: card(for: feature)))
            if feature == .battery {
                rows.append(DeviceRow(title: L10n.text("battery.alerts", fallback: "Battery alerts"), keywords: battery, card: .battery, more: true))
            }
            if feature == .clipboard {
                rows.append(DeviceRow(title: L10n.text("settings.autoClipboard", fallback: "Automatic clipboard"), keywords: clipboard, card: .clipboard, more: true))
            }
        }
        rows.append(DeviceRow(title: L10n.text("remote.grant", fallback: "Allow remote control"), keywords: remote, card: .remoteControl))
        if !restricted {
            rows.append(DeviceRow(title: MacScreenSettings.grantTitle, keywords: screenShare, card: .macScreen, scope: MacScreenSettings.scope, anchor: device.name))
        }
        rows.append(DeviceRow(title: L10n.text("actions.grant", fallback: "Allow Mac actions"), keywords: featureWords(.macActions), card: .macActions))
        rows.append(DeviceRow(title: L10n.text("callMedia.grant", fallback: "Allow call status and media quieting"), keywords: featureWords(.callQuiet), card: .callQuiet))
        rows.append(DeviceRow(title: L10n.text("settings.sync.device", fallback: "Sync settings with this device"), keywords: sync, card: .sync))
        return rows
    }

    /// The card a feature every device gets lives in.
    static func card(for feature: BridgeyFeature) -> SettingsCardID {
        switch feature {
        case .clipboard: .clipboard
        case .files: .files
        case .notifications: .notifications
        case .battery: .battery
        case .findDevice: .find
        case .ping: .ping
        case .links: .links
        case .media: .media
        case .calls: .calls
        case .callQuiet: .callQuiet
        case .remoteInput: .remoteControl
        case .macActions: .macActions
        case .dialer: .callsWindow
        case .contactsSync: .contacts
        case .callHistorySync: .callHistory
        }
    }

    /// Everything search can offer now: the fixed rows that show in this state, with synced rows marked and
    /// their sync status, then each paired device and agent, found by name, and the lists people fill in.
    static func entries(_ model: SettingsModel) -> [SettingsSearchEntry] {
        var out: [SettingsSearchEntry] = []
        for var entry in staticEntries where entry.visible(model) {
            if let key = entry.syncKey, model.syncs(key) {
                entry.keywords += synced
                let status = model.syncStatus[key] ?? SyncRowStatus()
                var lines: [String] = []
                if status.localWaiting { lines.append(L10n.text("sync.status.waiting", fallback: "On, waiting for permission")) }
                if !status.differentOn.isEmpty {
                    lines.append(String(format: L10n.text("sync.status.different", fallback: "Different on %@"), names(status.differentOn)))
                }
                if !status.peerWaiting.isEmpty {
                    lines.append(String(format: L10n.text("sync.status.peerWaiting", fallback: "Turned on, needs permission on %@"), names(status.peerWaiting)))
                }
                if !lines.isEmpty {
                    // The status replaces the description in the result; the description still matches.
                    if let subtitle = entry.subtitle { entry.keywords.append(subtitle) }
                    entry.keywords += ["waiting", "permission", "different", "ожидает", "разрешение"]
                    entry.subtitle = lines.joined(separator: ". ")
                }
            }
            out.append(entry)
        }
        out += dynamicEntries(model)
        return out
    }

    /// Paired devices and their cards, agents on each phone, per-phone grants, and the apps and Shortcuts listed
    /// for Mac actions.
    static func dynamicEntries(_ model: SettingsModel) -> [SettingsSearchEntry] {
        var out: [SettingsSearchEntry] = []
        let permissions = L10n.agents("tab.permissions", fallback: "Permissions")
        let remoteGrant = L10n.text("remote.grant", fallback: "Allow remote control")
        let macActionsGrant = L10n.text("actions.grant", fallback: "Allow Mac actions")
        for device in model.trustedDevices {
            out.append(SettingsSearchEntry(id: "device.\(device.id)", card: .pairedDevices, title: device.name, subtitle: permissions,
                                           keywords: ["device", "permissions", "устройство", "разрешения"] + forget + name, scope: device.id))
            for (index, row) in deviceRows(device, restricted: model.restrictedDevices.contains(device.id)).enumerated() {
                out.append(SettingsSearchEntry(id: "device.\(device.id).\(index)", card: row.card, title: row.title,
                                               keywords: row.keywords + [device.name, permissions], scope: row.scope ?? device.id, place: device.name,
                                               anchor: row.anchor, more: row.more))
            }
            if let state = model.agents.phones[device.id] {
                let section = String(format: L10n.agents("mac.section", fallback: "Servers paired with %1$@"), device.name)
                for agent in state.agents {
                    let scope = "agent:\(device.id):\(agent.deviceId)"
                    out.append(SettingsSearchEntry(id: "agent.\(device.id).\(agent.deviceId)", card: .pairedDevices, section: section, title: agent.name,
                                                   subtitle: AgentsText.subtitle(agent),
                                                   keywords: ["agent", "server", "cli", "агент", "сервер"], scope: scope, place: device.name))
                    for key in AgentGrantKey.allCases {
                        out.append(SettingsSearchEntry(id: "agent.\(device.id).\(agent.deviceId).\(key.rawValue)", card: .pairedDevices, section: section,
                                                       title: AgentsText.grantTitle(key), subtitle: AgentsText.grantDetail(key, agent: agent),
                                                       keywords: ["agent", "агент", agent.name], scope: scope, place: agent.name))
                    }
                }
            }
            // The phone's chip in Remote control's Devices row ("Devices allowed to control this Mac").
            out.append(SettingsSearchEntry(id: "remote.device.\(device.id)", card: .remoteControl,
                                           section: L10n.text("remote.devices", fallback: "Devices allowed to control this Mac"),
                                           title: device.name, keywords: remote + ["allow", "разрешить"], scope: device.id, anchor: remoteGrant))
            if !model.restrictedDevices.contains(device.id) {
                out.append(SettingsSearchEntry(id: "display.device.\(device.id)", card: .macScreen,
                                               title: device.name, keywords: screenShare + ["allow", "разрешить"],
                                               scope: MacScreenSettings.scope))
            }
            // Calls window: each phone's chip, drawn while the window is on (a Mac or restricted device is not listed).
            if model.globalFeatures[.dialer] == true, !model.restrictedDevices.contains(device.id), !model.macDevices.contains(device.id) {
                out.append(SettingsSearchEntry(id: "calls.device.\(device.id)", card: .callsWindow,
                                               title: device.name, keywords: featureWords(.dialer) + ["allow", "разрешить"],
                                               scope: device.id, anchor: BridgeyFeature.dialer.title))
            }
            // Contacts and Call history: each phone's chip, drawn while that switch is on.
            for book in PhonebookBook.allCases where model.globalFeatures[book.feature] == true
                && !model.restrictedDevices.contains(device.id) && !model.macDevices.contains(device.id) {
                out.append(SettingsSearchEntry(id: "\(book.rawValue).device.\(device.id)", card: card(for: book.feature),
                                               title: device.name, keywords: featureWords(book.feature) + ["allow", "разрешить"],
                                               scope: device.id, anchor: book.feature.title))
            }
            out.append(SettingsSearchEntry(id: "media.device.\(device.id)", card: .macActions,
                                           section: L10n.text("actions.devices", fallback: "Phones allowed to use Mac actions"),
                                           title: device.name, keywords: featureWords(.macActions) + ["allow", "разрешить"], scope: device.id, anchor: macActionsGrant))
        }
        for app in model.macActions.apps {
            out.append(SettingsSearchEntry(id: "media.app.\(app.bundleID)", card: .macActions, section: L10n.text("actions.apps", fallback: "Apps a phone can open"),
                                           title: app.name, subtitle: app.bundleID, keywords: ["app", "приложение"], more: true))
        }
        for shortcut in model.macActions.shortcuts {
            out.append(SettingsSearchEntry(id: "media.shortcut.\(shortcut.id)", card: .macActions, section: L10n.text("actions.shortcuts", fallback: "Shortcuts a phone can run"),
                                           title: shortcut.name, keywords: ["shortcut", "быстрая команда"], more: true))
        }
        return out
    }

    /// "OnePlus 11", or "OnePlus 11 and 2 more", as the sync status lines say it.
    private static func names(_ list: [String]) -> String {
        guard let first = list.first else { return "" }
        if list.count == 1 { return first }
        return String(format: L10n.text("sync.status.andMore", fallback: "%1$@ and %2$d more"), first, list.count - 1)
    }
}
