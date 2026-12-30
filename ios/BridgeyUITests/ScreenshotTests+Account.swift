import XCTest

/// The account screens with sample data (BRIDGEY_DEMO=account, account-key, account-approve, account-brought), light and dark. Skipped in a build
/// without accounts (ACCOUNTS_ENABLED=0), whose Settings has no such row.
extension ScreenshotTests {
    @objc func testAccountScreensLight() throws { try captureAccount("light") }

    @objc func testAccountScreensDark() throws { try captureAccount("dark") }

    private func captureAccount(_ appearance: String) throws {
        for (demo, screen) in [("home", "account-start"), ("account", "account-list"), ("account-key", "account-key")] {
            let app = launch(appearance, demo: demo)
            XCTAssertTrue(app.buttons["toolbar.settings"].waitForExistence(timeout: 10))
            app.buttons["toolbar.settings"].tap()
            let row = app.buttons["settings.account"]
            if demo == "home", !row.waitForExistence(timeout: 5) { throw XCTSkip("This build has no accounts") }
            XCTAssertTrue(row.waitForExistence(timeout: 5))
            row.tap()
            XCTAssertTrue(app.navigationBars["Account"].waitForExistence(timeout: 5))
            shot(app, appearance, screen)
            app.terminate()
        }
        for (demo, button) in [("account-approve", "account.askMatch"), ("account-brought", "account.removeThose")] {
            let app = launch(appearance, demo: demo)
            XCTAssertTrue(app.buttons[button].waitForExistence(timeout: 10))
            shot(app, appearance, demo)
            app.terminate()
        }
    }
}
