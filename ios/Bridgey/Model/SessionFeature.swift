import Foundation

/// A feature that follows the session: the screens, the phone's messages and files, and its alerts. AppModel owns
/// one of each, tells it when a client starts or stops, and hands it every event in order, after applying it itself.
@MainActor
protocol SessionFeature: AnyObject {
    /// Called once, when AppModel is made.
    func attach(_ app: AppModel)
    /// A client started, or the session stopped (nil): the app left the screen or Bridgey stopped.
    func clientChanged(_ client: CoreClient?)
    func handle(_ e: CoreEvent)
}

extension SessionFeature {
    /// For Pull to refresh: comes back once `busy` is over. At most 20 seconds, because a device that goes away mid-way may
    /// never answer.
    func wait(while busy: () -> Bool) async {
        let end = Date().addingTimeInterval(20)
        while busy(), Date() < end, !Task.isCancelled { try? await Task.sleep(for: .milliseconds(100)) }
    }
}

/// Where the stream's navigation goes: pushed on iPhone, in the detail column on iPad.
enum Route: Hashable {
    case messages(deviceID: String)
    case phoneFiles(deviceID: String)
    case calls(deviceID: String)
    case clipboardHistory
    case notificationHistory
}
