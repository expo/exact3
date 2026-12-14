import XCTest

final class Observe: XCTestCase {
  private let initial = [
    "native-button", "drawn-title", "editor-field", "empty-scroll",
    "home-tab", "row-0-at-0",
  ]

  private func query(_ id: String, in app: XCUIApplication) -> XCUIElementQuery {
    app.descendants(matching: .any).matching(NSPredicate(format: "identifier == %@", id))
  }

  private func element(_ id: String, in app: XCUIApplication) -> XCUIElement {
    query(id, in: app).firstMatch
  }

  private func launch(_ flavor: String, seed: String? = nil) -> XCUIApplication {
    let app = XCUIApplication(bundleIdentifier: "org.exact.skeleton.test-identifiers.\(flavor)")
    if let seed { app.launchArguments = ["--applier-seed", seed] }
    app.launch()
    return app
  }

  private func find(_ id: String, in app: XCUIApplication) -> Bool {
    let matches = query(id, in: app)
    return matches.firstMatch.waitForExistence(timeout: 2) && matches.count == 1
  }

  private func walk(_ flavor: String) {
    let app = launch(flavor)
    defer { app.terminate() }
    let missing = initial.filter { !find($0, in: app) }

    let open = app.buttons["Open details"]
    var rest = [String]()
    if open.exists {
      open.tap()
      if !find("dialog-content", in: app) { rest.append("dialog-content") }
      app.buttons["Close details"].tap()
      XCTAssertFalse(element("dialog-content", in: app).exists)
    } else {
      rest.append("dialog-content")
    }

    let next = app.buttons["Show next screen"]
    if next.exists {
      next.tap()
      if !find("authored-back", in: app) { rest.append("authored-back") }
      app.buttons["Previous screen"].tap()
    } else {
      rest.append("authored-back")
    }

    let failures = missing + rest
    print("UIKIT TEST IDENTIFIERS \(flavor) \(8 - failures.count)/8")
    XCTAssertEqual(failures, [], "missing or ambiguous authored identifiers")
    guard failures.isEmpty else {
      print(app.debugDescription)
      return
    }
    XCTAssertEqual(element("42", in: app).label, "Numeric identifier heading")

    let label = app.descendants(matching: .any).matching(
      NSPredicate(format: "label == %@", "Drawn title")
    ).firstMatch
    let initialLabel = element("drawn-title", in: app).label
    app.buttons["Advance identifier"].tap()
    XCTAssertTrue(find("renamed-title", in: app))
    XCTAssertFalse(element("drawn-title", in: app).exists)
    XCTAssertEqual(element("renamed-title", in: app).label, initialLabel)
    app.buttons["Advance identifier"].tap()
    XCTAssertFalse(element("renamed-title", in: app).exists)
    XCTAssertTrue(label.exists)
    XCTAssertTrue(
      UInt32(label.identifier) != nil, "the untagged drawn element keeps its numeric identifier")

    let list = element("recycled-list", in: app)
    XCTAssertTrue(list.exists)
    let first = element("row-0-at-0", in: app)
    let last = element("row-15", in: app)
    XCTAssertTrue(first.exists)
    XCTAssertFalse(last.exists, "the distant row starts unrealized")
    for _ in 0..<6 {
      if last.exists && app.staticTexts["Item 15"].isHittable { break }
      list.swipeUp(velocity: .slow)
    }
    checkRow(last, label: app.staticTexts["Item 15"])
    for _ in 0..<6 {
      if first.exists && app.staticTexts["Item 0"].isHittable { break }
      list.swipeDown(velocity: .slow)
    }
    checkRow(first, label: app.staticTexts["Item 0"])
    app.buttons["Reverse rows"].tap()
    for _ in 0..<6 {
      if last.exists && app.staticTexts["Item 15"].isHittable { break }
      list.swipeDown(velocity: .slow)
    }
    checkRow(last, label: app.staticTexts["Item 15"])
    if first.exists { XCTAssertFalse(first.frame.intersects(last.frame)) }
  }

  private func checkRow(_ row: XCUIElement, label: XCUIElement) {
    XCTAssertTrue(row.exists)
    XCTAssertTrue(label.isHittable)
    guard row.exists && label.exists else { return }
    XCTAssertTrue(
      row.frame.contains(CGPoint(x: label.frame.midX, y: label.frame.midY)),
      "the identifier follows its row's visible content")
  }

  func testDevelopment() { walk("development") }
  func testRelease() { walk("release") }

  private func retainedRowIdentifier(_ flavor: String, seed: String? = nil) {
    let app = launch(flavor, seed: seed)
    defer { app.terminate() }
    let original = element("row-0-at-0", in: app)
    let changed = element("row-0-at-1", in: app)
    let content = app.staticTexts["Item 0"]
    XCTAssertTrue(original.waitForExistence(timeout: 5))
    checkRow(original, label: content)
    app.buttons["Swap first rows"].tap()
    let rename = {
      XCTAssertTrue(changed.exists && !original.exists, "the retained row follows its new position")
    }
    if seed == "keeps-renamed-test-identifiers" {
      XCTExpectFailure(
        "A stale rename leaves the original identifier attached", failingBlock: rename)
      checkRow(original, label: content)
      return
    }
    rename()
    checkRow(changed, label: content)
    app.buttons["Clear first row identifier"].tap()
    let fallback = app.descendants(matching: .any)
      .matching(NSPredicate(format: "label == %@", "Retained row 0")).firstMatch
    let removal = {
      XCTAssertTrue(
        !changed.exists && !original.exists && fallback.exists
          && UInt32(fallback.identifier) != nil,
        "the retained row exposes its scene identifier after clearing testId")
    }
    if seed == "keeps-removed-test-identifiers" {
      XCTExpectFailure(
        "A stale removal leaves the authored identifier attached", failingBlock: removal)
    } else {
      removal()
    }
    checkRow(fallback, label: content)
  }

  func testDevelopmentRetainedRowIdentifier() { retainedRowIdentifier("development") }
  func testReleaseRetainedRowIdentifier() { retainedRowIdentifier("release") }
  func testStaleRenameIsRefused() {
    retainedRowIdentifier("development", seed: "keeps-renamed-test-identifiers")
  }
  func testStaleRemovalIsRefused() {
    retainedRowIdentifier("development", seed: "keeps-removed-test-identifiers")
  }

  private func nativeAlertIdentifier(_ flavor: String, seed: Bool = false) {
    let app = XCUIApplication(
      bundleIdentifier: "org.exact.skeleton.test-identifiers-alert.\(flavor)")
    if seed { app.launchArguments = ["--applier-seed", "drops-alert-identifier"] }
    app.launch()
    defer { app.terminate() }
    app.buttons["Open native alert"].tap()
    XCTAssertTrue(app.staticTexts["Fixture alert"].waitForExistence(timeout: 5))
    let presentation =
      app.alerts.firstMatch.exists ? app.alerts.firstMatch : app.popovers.firstMatch
    let byLabel = presentation.buttons["Finish work"].firstMatch
    guard byLabel.exists else {
      return XCTFail(
        "the presented confirmation did not expose its action: \(app.debugDescription)")
    }
    let action = presentation.buttons.matching(
      NSPredicate(format: "identifier == %@", "finish-native-alert")
    ).firstMatch
    if seed {
      XCTExpectFailure(
        "Dropping the identifier makes the presented action unaddressable by that identifier"
      ) {
        XCTAssertTrue(action.exists)
      }
      byLabel.tap()
    } else {
      guard action.exists else {
        return XCTFail(
          "the presented confirmation lacks finish-native-alert: \(presentation.debugDescription)")
      }
      action.tap()
    }
    XCTAssertTrue(app.staticTexts["Native alert action ran"].waitForExistence(timeout: 5))
    XCTAssertFalse(presentation.exists)
  }

  func testDevelopmentAlertIdentifier() { nativeAlertIdentifier("development") }
  func testReleaseAlertIdentifier() { nativeAlertIdentifier("release") }
  func testDroppedAlertIdentifierIsRefused() { nativeAlertIdentifier("development", seed: true) }

  func testNativeBarIdentifiers() {
    for flavor in ["development", "release"] {
      let app = launch(flavor)
      defer { app.terminate() }

      // 1. Native TabBar item binding: initial activation, live rename, live clear.
      let initialTab = app.tabBars.buttons["home-tab"]
      XCTAssertTrue(
        initialTab.waitForExistence(timeout: 5), "\(flavor): native tab bar exposes home-tab")
      app.tabBars.buttons["Other tab"].tap()
      XCTAssertTrue(
        app.staticTexts["Other screen"].waitForExistence(timeout: 5), "\(flavor): Other tab opens")
      initialTab.tap()
      XCTAssertTrue(
        app.buttons["Show next screen"].waitForExistence(timeout: 5),
        "\(flavor): home-tab selects home")

      app.tabBars.buttons["Other tab"].tap()
      XCTAssertTrue(app.buttons["Advance tab identifier"].waitForExistence(timeout: 5))
      app.buttons["Advance tab identifier"].tap()
      let renamedTab = app.tabBars.buttons["renamed-home-tab"]
      XCTAssertTrue(
        renamedTab.waitForExistence(timeout: 5), "\(flavor): renamed native tab appears")
      XCTAssertFalse(
        app.tabBars.buttons["home-tab"].exists, "\(flavor): previous tab identifier disappears")
      renamedTab.tap()
      XCTAssertTrue(
        app.buttons["Show next screen"].waitForExistence(timeout: 5),
        "\(flavor): renamed tab selects home")

      app.tabBars.buttons["Other tab"].tap()
      XCTAssertTrue(app.buttons["Advance tab identifier"].waitForExistence(timeout: 5))
      app.buttons["Advance tab identifier"].tap()
      XCTAssertTrue(app.tabBars.buttons["Home tab"].waitForExistence(timeout: 5))
      XCTAssertFalse(
        app.tabBars.buttons["renamed-home-tab"].exists,
        "\(flavor): cleared tab identifier disappears")
      XCTAssertFalse(app.tabBars.buttons["home-tab"].exists)
      app.tabBars.buttons["Home tab"].tap()
      XCTAssertTrue(
        app.buttons["Show next screen"].waitForExistence(timeout: 5),
        "\(flavor): untagged tab selects home")

      // 2. Native Back item binding: initial activation, live rename, live clear.
      app.buttons["Show next screen"].tap()
      let initialBack = app.navigationBars.buttons["authored-back"]
      XCTAssertTrue(
        initialBack.waitForExistence(timeout: 5), "\(flavor): native Back exposes authored-back")
      initialBack.tap()
      XCTAssertTrue(
        app.buttons["Show next screen"].waitForExistence(timeout: 5),
        "\(flavor): authored-back pops route")

      app.buttons["Show next screen"].tap()
      XCTAssertTrue(app.navigationBars.buttons["authored-back"].waitForExistence(timeout: 5))
      app.buttons["Advance back identifier"].tap()
      let renamedBack = app.navigationBars.buttons["renamed-back"]
      XCTAssertTrue(
        renamedBack.waitForExistence(timeout: 5), "\(flavor): renamed native Back appears")
      XCTAssertFalse(
        app.navigationBars.buttons["authored-back"].exists,
        "\(flavor): previous Back identifier disappears")

      app.buttons["Advance back identifier"].tap()
      XCTAssertFalse(
        app.navigationBars.buttons["renamed-back"].exists,
        "\(flavor): cleared Back identifier disappears")
      XCTAssertFalse(app.navigationBars.buttons["authored-back"].exists)
      let untaggedBack = app.navigationBars.buttons.firstMatch
      XCTAssertTrue(untaggedBack.waitForExistence(timeout: 5))
      untaggedBack.tap()
      XCTAssertTrue(
        app.buttons["Show next screen"].waitForExistence(timeout: 5),
        "\(flavor): untagged Back pops route")
    }
  }

  func testDroppedIdentifiersAreRefused() {
    let app = launch("development", seed: "drops-test-identifiers")
    defer { app.terminate() }
    XCTAssertTrue(app.buttons["Advance identifier"].waitForExistence(timeout: 5))
    XCTAssertEqual(initial.filter { !element($0, in: app).exists }, initial)
  }
}
