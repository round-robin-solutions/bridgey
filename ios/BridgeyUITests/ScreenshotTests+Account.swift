import XCTest

/// The account screens with sample data (BRIDGEY_DEMO=account, account-key, account-approve), light and dark.
extension ScreenshotTests {
    @objc func testAccountScreensLight() { captureAccount("light") }

    @objc func testAccountScreensDark() { captureAccount("dark") }

    private func captureAccount(_ appearance: String) {
        for (demo, screen) in [("home", "account-start"), ("account", "account-list"), ("account-key", "account-key")] {
            let app = launch(appearance, demo: demo)
            XCTAssertTrue(app.buttons["toolbar.settings"].waitForExistence(timeout: 10))
            app.buttons["toolbar.settings"].tap()
            let row = app.buttons["settings.account"]
            XCTAssertTrue(row.waitForExistence(timeout: 5))
            row.tap()
            XCTAssertTrue(app.navigationBars["Account"].waitForExistence(timeout: 5))
            shot(app, appearance, screen)
            app.terminate()
        }
        let app = launch(appearance, demo: "account-approve")
        XCTAssertTrue(app.buttons["account.askMatch"].waitForExistence(timeout: 10))
        shot(app, appearance, "account-approve")
        app.terminate()
    }
}
