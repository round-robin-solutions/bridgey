import Foundation

/// What became of Answer, Decline or Hang up pressed on this Mac, until the phone's next word on that call.
struct CallCardProgress: Equatable {
    enum State: Equatable { case waiting, failed }

    /// The phone answers within a second or two; after this the card says it did not.
    static let patience: TimeInterval = 6
    /// How long the card stays to say so when the phone went away with the call.
    static let lostCardTime: TimeInterval = 6

    let deviceID: String
    let notificationID: String
    let caller: String
    /// The call's type when the button was pressed: answering changes it, ending removes the call.
    let callType: String
    let actionID: String
    let role: CallActionRole
    var state: State

    init(call: RemoteCallStatus, actionID: String, role: CallActionRole, state: State) {
        deviceID = call.deviceID
        notificationID = call.notificationID
        caller = call.caller
        callType = call.type
        self.actionID = actionID
        self.role = role
        self.state = state
    }

    /// Still the same call in the same state: once either changes, the phone has done something.
    func isAbout(_ call: RemoteCallStatus) -> Bool {
        call.deviceID == deviceID && call.notificationID == notificationID && call.type == callType && call.caller == caller
    }

    var failing: CallCardProgress {
        var copy = self
        copy.state = .failed
        return copy
    }
}

/// The card's line under the caller: which phone it is, or how the button that was pressed is going.
func callCardLine(_ call: RemoteCallStatus, _ progress: CallCardProgress?) -> String? {
    guard !call.deviceName.isEmpty else { return nil }
    switch progress?.state {
    case .waiting?:
        return String(format: progress?.role == .answer
                      ? L10n.text("callcard.answering", fallback: "Answering on %@\u{2026}")
                      : L10n.text("callcard.ending", fallback: "Ending the call on %@\u{2026}"), call.deviceName)
    case .failed?:
        return String(format: L10n.text("callcard.failed", fallback: "%@ didn\u{2019}t respond. Use the phone."), call.deviceName)
    case nil:
        return String(format: L10n.text("callcard.phone", fallback: "On %@"), call.deviceName)
    }
}
