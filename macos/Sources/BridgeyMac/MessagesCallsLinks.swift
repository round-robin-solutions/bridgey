import Foundation

/// The way from Messages to Calls and back, and from the panel to either.
extension PairingCoordinator {
    /// Opens the Messages window on the conversation with `number` on that phone, or a new one to it.
    func openConversation(number: String, deviceID: String) {
        let known = textMessages.conversation(with: number, phoneID: deviceID)
        let target = known.map { MessagesTarget.thread($0) } ?? MessagesTarget.address(normalizedSmsAddress(number) ?? number)
        MessagesWindowController.show(pairing: self, phoneID: deviceID, target: target)
    }

    /// Calls `number` through that phone: in the Calls window when it is on for the phone (it asks for the SIM and says
    /// how the call went), else with a plain call request. False when nothing could be asked.
    @discardableResult
    func startCall(number: String, deviceID: String) -> Bool {
        guard let number = normalizedPhoneNumber(number) else { return false }
        if callsAvailable(for: deviceID) {
            CallsWindowController.start(number, pairing: self, phoneID: deviceID)
            return true
        }
        return sendCall(number, toDevice: deviceID)
    }

    /// Whether this Mac may call through the phone, one way or the other.
    func canCall(through deviceID: String) -> Bool { callsAvailable(for: deviceID) || isFeatureAvailable(.calls, for: deviceID) }
}
