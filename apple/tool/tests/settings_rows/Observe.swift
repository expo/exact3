import XCTest

final class Observe: XCTestCase {
  func testSelectRows() {
    let app = XCUIApplication(bundleIdentifier: "PRODUCT_IDENTIFIER")
    app.launch()
    let table = app.tables.firstMatch
    XCTAssertTrue(table.waitForExistence(timeout: 10))
    table.swipeDown()
    table.staticTexts["Unavailable"].tap()
    XCTAssertTrue(app.staticTexts["Settings visits 0"].exists)
    for (index, title) in ["Profile", "Profile", "Alerts"].enumerated() {
      table.staticTexts[title].tap()
      let destination = app.staticTexts["\(title.lowercased()) visit \(index + 1)"]
      XCTAssertTrue(destination.waitForExistence(timeout: 5))
      XCTAssertFalse(table.exists)
      app.buttons["Back to settings"].tap()
      XCTAssertTrue(table.waitForExistence(timeout: 5))
      XCTAssertTrue(app.staticTexts["Settings visits \(index + 1)"].exists)
    }
  }
}
