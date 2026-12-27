import XCTest
@testable import BridgeyMac

/// Answer and Decline on the call card: which phone it is, waiting for it, and saying when it did not respond.
final class CallCardProgressTests: XCTestCase {
    private func call(_ type: String = "incoming", caller: String = "Mum") -> RemoteCallStatus {
        RemoteCallStatus(notificationID: "n1", deviceID: "d1", applicationName: "Phone", caller: caller, detail: "", type: type,
                         actions: [], deviceName: "OnePlus 11")
    }

    func testTheCardNamesThePhoneAndSaysHowTheButtonGoes() {
        let answer = CallCardProgress(call: call(), actionID: "a", role: .answer, state: .waiting)
        XCTAssertEqual(callCardLine(call(), nil), "On OnePlus 11")
        XCTAssertEqual(callCardLine(call(), answer), "Answering on OnePlus 11\u{2026}")
        XCTAssertEqual(callCardLine(call(), answer.failing), "OnePlus 11 didn\u{2019}t respond. Use the phone.")
    }

    func testTheWaitEndsWhenThePhoneChangesTheCall() {
        let answer = CallCardProgress(call: call(), actionID: "a", role: .answer, state: .waiting)
        XCTAssertTrue(answer.isAbout(call()))
        XCTAssertFalse(answer.isAbout(call("ongoing")), "answered")
        XCTAssertFalse(answer.isAbout(call(caller: "Dad")), "the next call under the same notification")
    }
}
