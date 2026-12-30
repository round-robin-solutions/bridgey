import XCTest

/// Light and dark screenshots of what comes in, with sample data: the phone's notifications, its call and ringing
/// (DemoClient+Alerts.swift), and a share of this screen, media, things that wait, calls and the histories
/// (DemoClient+Next.swift).
extension ScreenshotTests {
    func testAlertsLight() { captureAlerts("light") }

    func testAlertsDark() { captureAlerts("dark") }

    private func captureAlerts(_ appearance: String) {
        for (demo, waitFor) in [("alerts", "alert.copyCode"), ("call", "call.card"), ("ringing", "ring.stop"), ("share-ask", "share.ask.share"),
                                ("sharing", "share.card.stop"), ("media", "media.card"), ("waiting", "card.waiting"), ("calls", "calls.row"),
                                ("clipboard", "history.clip"), ("notifications", "history.alert")] {
            let app = launch(appearance, demo: demo)
            XCTAssertTrue(app.descendants(matching: .any)[waitFor].firstMatch.waitForExistence(timeout: 10), "\(demo) shows")
            shot(app, appearance, demo)
            app.terminate()
        }
    }
}
