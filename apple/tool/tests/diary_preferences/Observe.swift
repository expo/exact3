import XCTest

final class Observe: XCTestCase {
  func testLinksCommitPreferencesAcrossLaunch() throws {
    let app = XCUIApplication(bundleIdentifier: "PRODUCT_IDENTIFIER")
    let scheme = "exact-diary-preferences"
    func visible(_ text: String) -> Bool { app.staticTexts[text].waitForExistence(timeout: 12) }
    app.launch()
    XCTAssertTrue(visible("Status"), app.debugDescription)
    XCTAssertTrue(app.textFields["Filter"].exists, app.debugDescription)
    for (action, expected) in [("disable", "Preference off"), ("enable", "Preference on")] {
      app.open(try XCTUnwrap(URL(string: "\(scheme):///settings/\(action)")))
      XCTAssertTrue(visible("Route \(action)"), app.debugDescription)
      XCTAssertTrue(visible(expected), app.debugDescription)
      app.terminate()
      app.launch()
      XCTAssertTrue(visible("Route settings"), app.debugDescription)
      XCTAssertTrue(visible(expected), app.debugDescription)
    }
  }
}
