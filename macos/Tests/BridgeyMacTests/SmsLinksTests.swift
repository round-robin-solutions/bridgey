import XCTest
@testable import BridgeyMac

/// Addresses and numbers in a text: what becomes clickable, and what stays text.
final class SmsLinksTests: XCTestCase {
    func testAddressesAndNumbersAreFound() {
        let links = SmsLinks.find(in: "Track it: https://example.com/t/1 or call +91 98765 43210")
        XCTAssertEqual(SmsLinks.addresses(links).map(\.absoluteString), ["https://example.com/t/1"])
        XCTAssertEqual(SmsLinks.numbers(links), ["+919876543210"])
    }

    func testCodesAndCutAddressesStayText() {
        XCTAssertTrue(SmsLinks.numbers(SmsLinks.find(in: "482913 is your code")).isEmpty)
        XCTAssertTrue(SmsLinks.find(in: "See https://example.com/lo", truncated: true).isEmpty, "half an address opens the wrong page")
    }

    func testOnlyWebAndEmailAddressesOpen() {
        XCTAssertTrue(SmsLinks.addresses(SmsLinks.find(in: "Open file:///etc/hosts now")).isEmpty)
    }
}
