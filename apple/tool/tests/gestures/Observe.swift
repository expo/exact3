import XCTest

final class Observe: XCTestCase {
  private func driveGestures(_ flavor: String) {
    let app = XCUIApplication(bundleIdentifier: "org.exact.skeleton.apple-gestures.\(flavor)")
    app.launch()
    defer { app.terminate() }

    XCTAssertTrue(
      app.staticTexts["Swipes: 0 (none)"].waitForExistence(timeout: 8),
      "Initial swipe subtitle did not render (\(flavor))"
    )

    // 1. Swipe card right past 64pt knee -> commits swiperight action!
    let swipeCard = app.descendants(matching: .any).matching(identifier: "swipe-card").firstMatch
    XCTAssertTrue(swipeCard.waitForExistence(timeout: 5), "swipe-card missing (\(flavor))")
    let swipeStart = swipeCard.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.5))
    let swipeRightEnd = swipeCard.coordinate(withNormalizedOffset: CGVector(dx: 0.85, dy: 0.5))
    swipeStart.press(forDuration: 0.05, thenDragTo: swipeRightEnd)
    XCTAssertTrue(
      app.staticTexts["Swipes: 1 (right)"].waitForExistence(timeout: 5),
      "swiperight commit action did not update state (\(flavor))"
    )

    // 2. Swipe-to-delete list row -> commits swipeleft(item) and unmounts row mid-spring!
    let row1 = app.descendants(matching: .any).matching(identifier: "swipe-row-Row A").firstMatch
    XCTAssertTrue(row1.waitForExistence(timeout: 5), "swipe-row-Row A missing (\(flavor))")
    let rowStart = row1.coordinate(withNormalizedOffset: CGVector(dx: 0.85, dy: 0.5))
    let rowEnd = row1.coordinate(withNormalizedOffset: CGVector(dx: 0.15, dy: 0.5))
    rowStart.press(forDuration: 0.05, thenDragTo: rowEnd)
    let gone = expectation(for: NSPredicate(format: "exists == false"), evaluatedWith: row1)
    wait(for: [gone], timeout: 5)
    XCTAssertTrue(
      app.staticTexts["Row B — swipe left to delete"].exists,
      "Sibling row should remain mounted after deleting Row A (\(flavor))"
    )

    // 3. Photo transform -> pan commits transformrelease, then double-tap (tap(taps=2)) resets to origin!
    let photo = app.descendants(matching: .any).matching(identifier: "photo-card").firstMatch
    XCTAssertTrue(photo.waitForExistence(timeout: 5), "photo-card missing (\(flavor))")
    let initialPhotoMinX = photo.frame.minX
    let photoStart = photo.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: 0.5))
    let photoEnd = photo.coordinate(withNormalizedOffset: CGVector(dx: 0.75, dy: 0.5))
    photoStart.press(forDuration: 0.05, thenDragTo: photoEnd)
    XCTAssertTrue(
      app.staticTexts["Photo commits: 1"].waitForExistence(timeout: 5),
      "transformrelease commit action did not fire (\(flavor))"
    )
    photo.doubleTap()
    Thread.sleep(forTimeInterval: 0.7)
    XCTAssertLessThan(
      abs(photo.frame.minX - initialPhotoMinX),
      16,
      "Double-tap did not spring photo-card back to origin (\(flavor))"
    )

    // 4. Hold + Drag (sequence(long-press, pan)) -> 0.55s hold commits longpress, drag commits panrelease!
    let holdCard = app.descendants(matching: .any).matching(identifier: "hold-drag-card").firstMatch
    XCTAssertTrue(holdCard.waitForExistence(timeout: 5), "hold-drag-card missing (\(flavor))")
    let holdStart = holdCard.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: 0.5))
    let holdEnd = holdCard.coordinate(withNormalizedOffset: CGVector(dx: 0.75, dy: 0.5))
    holdStart.press(forDuration: 0.55, thenDragTo: holdEnd)
    XCTAssertTrue(
      app.staticTexts["Holds: 1 · Drops: 1"].waitForExistence(timeout: 5),
      "sequence(long-press, pan) did not commit longpress + panrelease (\(flavor))"
    )

    // 5. Height drawer -> drag up commits heightrelease(124), Toggle Drawer springs back to 64!
    let drawer = app.descendants(matching: .any).matching(identifier: "height-drawer").firstMatch
    XCTAssertTrue(drawer.waitForExistence(timeout: 5), "height-drawer missing (\(flavor))")
    let drawerGrab = drawer.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
    let drawerUp = drawerGrab.withOffset(CGVector(dx: 0, dy: -90))
    drawerGrab.press(forDuration: 0.05, thenDragTo: drawerUp)
    XCTAssertTrue(
      app.staticTexts["Drawer: 124px"].waitForExistence(timeout: 5),
      "heightrelease commit action did not expand drawer to 124px (\(flavor))"
    )
    Thread.sleep(forTimeInterval: 0.6)
    XCTAssertGreaterThan(
      drawer.frame.height,
      108,
      "height-drawer did not animate to expanded height (got \(drawer.frame.height), \(flavor))"
    )
    let toggleDrawerBtn = app.buttons["Toggle Drawer"]
    XCTAssertTrue(toggleDrawerBtn.waitForExistence(timeout: 5), "Toggle Drawer missing (\(flavor))")
    toggleDrawerBtn.tap()
    XCTAssertTrue(
      app.staticTexts["Drawer: 64px"].waitForExistence(timeout: 5),
      "Toggle Drawer press did not update drawer state to 64px (\(flavor))"
    )
    Thread.sleep(forTimeInterval: 0.7)
    XCTAssertLessThan(
      abs(drawer.frame.height - 64),
      12,
      "Toggle Drawer did not spring height-drawer back to 64px (got \(drawer.frame.height), \(flavor))"
    )

    // 6. Drag detent sheet upward -> commits detentrelease(-220), Close Sheet springs back!
    let sheet = app.descendants(matching: .any).matching(identifier: "detent-sheet").firstMatch
    XCTAssertTrue(sheet.waitForExistence(timeout: 5), "detent-sheet missing (\(flavor))")
    let initialSheetMinY = sheet.frame.minY
    let sheetGrab = sheet.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.15))
    let sheetUpEnd = sheetGrab.withOffset(CGVector(dx: 0, dy: -260))
    sheetGrab.press(forDuration: 0.05, thenDragTo: sheetUpEnd)
    XCTAssertTrue(
      app.staticTexts["Detent: -220px"].waitForExistence(timeout: 5),
      "detentrelease commit action did not update detent to -220px (\(flavor))"
    )
    Thread.sleep(forTimeInterval: 0.6)
    let expandedMinY = sheet.frame.minY
    XCTAssertLessThan(
      expandedMinY,
      initialSheetMinY - 140,
      "Detent sheet did not stay translated upward (initial=\(initialSheetMinY), expanded=\(expandedMinY), \(flavor))"
    )
    let closeBtn = app.buttons["Close Sheet"]
    XCTAssertTrue(closeBtn.waitForExistence(timeout: 5), "Close Sheet button missing (\(flavor))")
    closeBtn.tap()
    XCTAssertTrue(
      app.staticTexts["Detent: 0px"].waitForExistence(timeout: 5),
      "Close Sheet press did not reset detent state to 0px (\(flavor))"
    )
    Thread.sleep(forTimeInterval: 0.9)
    let closedMinY = sheet.frame.minY
    XCTAssertLessThan(
      abs(closedMinY - initialSheetMinY),
      16,
      "Two-way state sync did not spring sheet back to Peek (initial=\(initialSheetMinY), closed=\(closedMinY), \(flavor))"
    )
  }

  func testDevelopment() { driveGestures("development") }
  func testRelease() { driveGestures("release") }
}
