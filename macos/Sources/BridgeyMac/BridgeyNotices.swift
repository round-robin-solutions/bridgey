import AppKit
import Combine
import Foundation
import UserNotifications

/*
 * Bridgey's own macOS notifications that ask for something: a reply that did not go (with its text and Copy), a device
 * that wants to pair or a code to compare (a click opens the panel), and a send that failed while no Bridgey window
 * showed it. What they say never reaches the log or diagnostics.
 */

// MARK: - A reply that did not go

/// A reply typed in a notification that did not reach the phone, or may not have.
struct UnsentReply: Equatable {
    enum Reason: String {
        /// The phone was not connected.
        case away
        case failed
        case tooLong
        /// It was sent, and the connection dropped before the phone answered anything after it.
        case uncertain
    }

    static let maximumLength = 4_096

    let text: String
    var appName: String?
    var packageName: String?
    let deviceID: String
    let deviceName: String
    var reason: Reason
    /// A text message: it can go on in the Messages window, in this conversation when known.
    var sms = false
    var threadID: Int?
    /// Why the phone refused a text, in its own words.
    var detail: String?

    static func reason(connected: Bool, length: Int) -> Reason {
        if !connected { return .away }
        return length > maximumLength ? .tooLong : .failed
    }

    var title: String {
        if reason == .uncertain { return L10n.text("reply.unsent.uncertain", fallback: "Your reply may not have been sent") }
        guard let appName, !appName.isEmpty else { return L10n.text("sms.replyFailed", fallback: "Couldn\u{2019}t send your reply") }
        return String(format: L10n.text("reply.unsent.title", fallback: "Your reply in %@ was not sent"), appName)
    }

    var reasonText: String {
        if let detail { return detail }
        return switch reason {
        case .away: String(format: L10n.text("reply.unsent.away", fallback: "%@ is not connected."), deviceName)
        case .failed: String(format: L10n.text("reply.unsent.failed", fallback: "Notifications are not available from %@ now."), deviceName)
        case .tooLong: L10n.text("reply.unsent.tooLong", fallback: "It is too long to send from a notification.")
        case .uncertain: String(format: L10n.text("reply.unsent.dropped", fallback: "The connection to %@ dropped."), deviceName)
        }
    }

    private enum Key {
        static let text = "bridgeyReplyText", app = "bridgeyReplyApp", package = "bridgeyReplyPackage", device = "bridgeyReplyDevice"
        static let deviceName = "bridgeyReplyDeviceName", reason = "bridgeyReplyReason", sms = "bridgeyReplySms"
        static let thread = "bridgeyReplyThread", detail = "bridgeyReplyDetail"
    }

    var userInfo: [String: Any] {
        var info: [String: Any] = [Key.text: text, Key.device: deviceID, Key.deviceName: deviceName, Key.reason: reason.rawValue, Key.sms: sms]
        if let appName { info[Key.app] = appName }
        if let packageName { info[Key.package] = packageName }
        if let threadID { info[Key.thread] = threadID }
        if let detail { info[Key.detail] = detail }
        return info
    }
}

extension UnsentReply {
    /// From a notification's userInfo. Nil when it is not one of these.
    init?(userInfo: [AnyHashable: Any]) {
        guard let text = userInfo[Key.text] as? String, let deviceID = userInfo[Key.device] as? String else { return nil }
        self.init(text: text, appName: userInfo[Key.app] as? String, packageName: userInfo[Key.package] as? String, deviceID: deviceID,
                  deviceName: userInfo[Key.deviceName] as? String ?? "", reason: (userInfo[Key.reason] as? String).flatMap(Reason.init) ?? .failed,
                  sms: userInfo[Key.sms] as? Bool ?? false, threadID: userInfo[Key.thread] as? Int, detail: userInfo[Key.detail] as? String)
    }
}

/// Replies sent to a phone that it has not been heard from since. The phone does not acknowledge a reply, but it answers
/// pings in order: a ping sent right behind the reply comes back only once the reply arrived.
struct ReplyReceipts {
    private var waiting: [(ping: String, reply: UnsentReply)] = []

    mutating func sent(_ reply: UnsentReply, ping: String) { waiting.append((ping, reply)) }

    mutating func answered(ping: String?) {
        guard let ping, !waiting.isEmpty else { return }
        waiting.removeAll { $0.ping == ping }
    }

    /// The session ended: the replies nobody can vouch for.
    mutating func lost(deviceID: String) -> [UnsentReply] {
        let lost = waiting.filter { $0.reply.deviceID == deviceID }.map(\.reply)
        waiting.removeAll { $0.reply.deviceID == deviceID }
        return lost
    }
}

// MARK: - What a click does

enum BridgeyNotice: Equatable {
    case openPanel
    case openTransfers
    /// Settings > Devices > Account.
    case openAccount
    case copyReply(UnsentReply)
    case openReply(UnsentReply)
    /// Closed without choosing anything.
    case dismissed

    static let userInfoKey = "bridgeyNotice"
    static let panel = "panel", transfers = "transfers", reply = "reply", account = "account"
    static let replyCategory = "bridgey.reply.unsent"
    static let copyActionIdentifier = "bridgey.reply.copy"

    /// Nil when the notification is not one of Bridgey's notices.
    static func route(actionIdentifier: String, userInfo: [AnyHashable: Any]) -> BridgeyNotice? {
        guard let kind = userInfo[userInfoKey] as? String else { return nil }
        let clicked = actionIdentifier == UNNotificationDefaultActionIdentifier
        switch kind {
        case panel where clicked: return .openPanel
        case transfers where clicked: return .openTransfers
        case account where clicked: return .openAccount
        case reply:
            guard let unsent = UnsentReply(userInfo: userInfo) else { return .dismissed }
            if actionIdentifier == copyActionIdentifier { return .copyReply(unsent) }
            return clicked ? .openReply(unsent) : .dismissed
        default: return .dismissed
        }
    }

    static var replyNotificationCategory: UNNotificationCategory {
        UNNotificationCategory(
            identifier: replyCategory,
            actions: [UNNotificationAction(identifier: copyActionIdentifier, title: L10n.text("phonefiles.copy", fallback: "Copy"), options: [])],
            intentIdentifiers: [],
            options: []
        )
    }

    static func post(id: String, kind: String, title: String, subtitle: String = "", body: String, category: String? = nil,
                     userInfo: [String: Any] = [:]) {
        let content = UNMutableNotificationContent()
        content.title = title
        content.subtitle = subtitle
        content.body = body
        content.sound = .default
        if let category { content.categoryIdentifier = category }
        content.userInfo = userInfo.merging([userInfoKey: kind]) { $1 }
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: id, content: content, trigger: nil)) { error in
            if let error { BridgeyLog.notifications.error("notice delivery failed error=\(String(describing: error), privacy: .private)") }
        }
    }

    static func post(_ reply: UnsentReply, id: String = UUID().uuidString.lowercased()) {
        post(id: "bridgey.reply.unsent.\(id)", kind: Self.reply, title: reply.title, subtitle: reply.reasonText, body: reply.text,
             category: replyCategory, userInfo: reply.userInfo)
    }
}

/// The alert a phone app's banner showed, read back from the notification itself: history may be off.
func openedAlert(identifier: String, content: UNNotificationContent, date: Date) -> NotificationHistoryItem? {
    guard let packageName = content.userInfo["androidPackage"] as? String,
          let notificationID = content.userInfo["androidNotificationId"] as? String,
          let deviceID = content.userInfo["androidDeviceId"] as? String else { return nil }
    return NotificationHistoryItem(
        id: identifier, packageName: packageName, applicationName: content.userInfo["androidApplication"] as? String ?? content.title,
        title: content.subtitle, text: content.body, receivedAt: date, deviceID: deviceID, notificationID: notificationID,
        smsThreadID: content.userInfo[smsThreadUserInfoKey] as? Int,
        smsReply: content.userInfo[smsConversationUserInfoKey] as? Bool == true ? true : nil
    )
}

extension PairingCoordinator {
    func perform(_ notice: BridgeyNotice) {
        switch notice {
        case .openPanel:
            MenuBarHost.openPanel()
        case .openTransfers:
            showFileTransferWindow(history: true)
        case .openAccount:
            openSettingsPane?(.account)
        case let .copyReply(reply):
            UnsentReplyText.copy(reply.text)
        case let .openReply(reply):
            // Under what is typed in its conversation already.
            if let target = conversation(for: reply) {
                MessagesWindowController.show(pairing: self, phoneID: reply.deviceID, target: target, draft: reply.text)
            } else {
                AppAlertsWindowController.show(
                    pairing: self,
                    filter: AppAlertsFilter(packageName: reply.packageName, appName: reply.appName, deviceID: reply.deviceID),
                    unsent: reply
                )
            }
        case .dismissed:
            break
        }
    }

    /// The conversation an unsent text can go on in, also while its phone is away. Nil where Messages has no box to put it
    /// in (a group, or a phone that does not let Bridgey send texts): the alerts window has the text and Copy.
    private func conversation(for reply: UnsentReply) -> MessagesTarget? {
        guard reply.sms, let threadID = reply.threadID else { return nil }
        loadKeptMessages()
        guard textMessagesAvailable(for: reply.deviceID) || messagesPhones.contains(where: { $0.id == reply.deviceID }) else { return nil }
        return textMessages.data(reply.deviceID).replyTarget(threadID)
    }
}

enum UnsentReplyText {
    static func copy(_ text: String) {
        let pasteboard = AppPasteboard.current
        pasteboard.clearContents()
        pasteboard.setString(text, forType: .string)
    }
}

// MARK: - Pairing asks for attention

/// "<name> wants to pair" and the code to compare, as a notification while neither the panel nor setup's pair step
/// shows them. It goes away with what it is about.
@MainActor
final class PairingAttention {
    enum Ask: Equatable {
        case request(deviceID: String, name: String, oldVersion: Bool)
        case code(token: String, name: String)
    }

    private static let identifier = "bridgey.pairing.attention"
    private var current: Ask?
    private var posted = false

    nonisolated static func ask(request: PairingRequest?, flow: PairingState) -> Ask? {
        if case let .verification(prompt) = flow { return prompt.localConfirmed ? nil : .code(token: prompt.token, name: prompt.peerName) }
        return request.map { .request(deviceID: $0.deviceID, name: $0.peerName, oldVersion: $0.oldVersion) }
    }

    func update(request: PairingRequest?, flow: PairingState, onScreen: Bool) {
        let next = Self.ask(request: request, flow: flow)
        guard next != current else { return }
        current = next
        if posted {
            posted = false
            UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [Self.identifier])
        }
        guard let next, !onScreen else { return }
        posted = true
        let title: String, body: String
        switch next {
        case let .request(_, name, oldVersion):
            title = PairingCopy.request(name)
            body = oldVersion ? pairingOldVersionText(name) : PairingCopy.requestDetail
        case let .code(_, name):
            title = PairingCopy.checkTitle
            // The digits stay in the panel: both screens have to be read to compare them.
            body = String(format: L10n.text("pairing.notice.code", fallback: "Open Bridgey and compare it with %@."), name)
        }
        BridgeyNotice.post(id: Self.identifier, kind: BridgeyNotice.panel, title: title, body: body)
    }
}

// MARK: - A send that failed out of sight

enum SendFailures {
    static func title(_ device: String) -> String { String(format: L10n.text("send.failed.title", fallback: "Not sent to %@"), device) }

    /// A file or folder this Mac was sending that ended without arriving, and not because someone here cancelled it.
    static func isFailedSend(_ row: FileTransferRow) -> Bool {
        guard !row.active, row.retryable, !row.incoming else { return false }
        if let folder = row.folder {
            // An interrupted folder resumes when the device is back.
            return !folder.incoming && folder.state == .incomplete && folder.endText != L10n.text("folders.end.cancelled", fallback: "Cancelled")
        }
        return row.status != "Transfer cancelled"
    }

    static func body(_ names: [String]) -> String {
        let shown = names.prefix(3).joined(separator: ", ")
        guard names.count > 3 else { return shown }
        return String(format: L10n.text("received.items.more", fallback: "%1$@ and %2$@ more"), shown, FolderText.number(names.count - 3))
    }
}

/// Watches the transfers and reports, per device, the sends that failed while no Bridgey window showed them. It waits a
/// moment, so a batch is one notification and a file that goes again on its own is none.
@MainActor
final class SendFailureWatcher {
    static let settle: TimeInterval = 3

    private weak var pairing: PairingCoordinator?
    private var active: Set<String> = []
    private var ended: Set<String> = []
    private var waiting = false
    private var subscription: AnyCancellable?

    func watch(_ pairing: PairingCoordinator) {
        self.pairing = pairing
        subscription = pairing.$fileTransfers.sink { [weak self] rows in self?.changed(rows) }
    }

    private func changed(_ rows: [String: FileTransferRow]) {
        ended.formUnion(active.filter { rows[$0].map(SendFailures.isFailedSend) == true })
        active = Set(rows.values.lazy.filter(\.active).map(\.id))
        guard !ended.isEmpty, !waiting else { return }
        waiting = true
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.settle) { [weak self] in self?.report() }
    }

    private func report() {
        waiting = false
        let ids = ended
        ended = []
        guard let pairing, !pairing.transfersOnScreen else { return }
        let failed = ids.compactMap { pairing.fileTransfers[$0] }
            .filter { SendFailures.isFailedSend($0) && !pairing.resendsByItself($0.id) }
            .sorted { $0.startedAt < $1.startedAt }
        for (deviceID, rows) in Dictionary(grouping: failed, by: { $0.deviceID ?? "" }) {
            BridgeyNotice.post(
                id: "bridgey.send.failed.\(deviceID)", kind: BridgeyNotice.transfers,
                title: SendFailures.title(pairing.phoneName(deviceID)),
                body: SendFailures.body(rows.map { $0.folder?.displayName ?? $0.name })
            )
        }
    }
}
