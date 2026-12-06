import XCTest

final class EditInput: XCTestCase {
  private let releaseBundle = "NOTEBOOK_BUNDLE"
  private let countedBundle = "COUNTED_BUNDLE"

  private struct PresentedRows: Equatable {
    let identifiers: [String]
    let titles: [String]
  }

  func testAddFromNativeField() {
    continueAfterFailure = false
    let seeded = PresentedRows(
      identifiers: (0..<37).reversed().map { String(format: "row-r%08d", $0) },
      titles: (0..<37).reversed().map { "note \($0)" })
    let app = launch(releaseBundle, record: "origin-edit.json")
    defer { app.terminate() }
    XCTAssertTrue(row(app, "note 36").waitForExistence(timeout: 8))
    let initial = presentedRows(app)
    XCTAssertGreaterThanOrEqual(
      initial.identifiers.count, 8,
      "the populated viewport must mount at least eight seeded rows")
    // The release run starts on exactly the 37 seeded notes: every presented row is one.
    checkEditedRows(initial, with: seeded, expectedCount: initial.identifiers.count)
    add(app, text: "existing")
    settle(app, "adding", failure: "add-failed")
    XCTAssertTrue(row(app, "existing").waitForExistence(timeout: 4))
    app.terminate()
    app.launch()
    XCTAssertTrue(row(app, "existing").waitForExistence(timeout: 8))
    let before = presentedRows(app)
    let viewportCount = initial.identifiers.count
    XCTAssertGreaterThanOrEqual(before.identifiers.count, viewportCount)
    XCTAssertEqual(before.titles.first, "existing")
    // The first edit leads, and the seeded notes follow it in their order.
    checkEditedRows(
      PresentedRows(
        identifiers: Array(before.identifiers.dropFirst()),
        titles: Array(before.titles.dropFirst())),
      with: seeded, expectedCount: viewportCount - 1)
    add(app, text: "a")
    let saved = checkNewestFirst(
      app, before: before, expectedCount: viewportCount, reuse: false)
    XCTAssertGreaterThanOrEqual(saved.identifiers.count, viewportCount)
    let keys = Array(saved.identifiers.prefix(3)) + [before.identifiers[0]]
    print("Release saved row IDs: \(keys.joined(separator: " "))")
    var swapped = saved.identifiers
    swapped.swapAt(3, 4)
    // Each seed below must be refused; a seed that passes fails the test.
    continueAfterFailure = true
    XCTExpectFailure("The mounted row check refuses an identifier swap below the third row") {
      checkEditedRows(
        PresentedRows(identifiers: swapped, titles: saved.titles),
        with: saved, expectedCount: viewportCount)
    }
    let mounted = mountedRows(app)
    XCTAssertEqual(presented(mounted), saved, "the mounted rows changed after the save")
    let other = "another title"
    expectRefusal(Self.unread, of: mounted) {
      $0.painted = other
      $0.button = "open-\(other)"
    } check: {
      _ = self.presented($0)
    }
    expectRefusal(Self.misnamed, of: mounted) {
      $0.button = "open-\(other)"
    } check: {
      _ = self.presented($0)
    }
    expectRefusal(Self.unwritten, of: mounted) {
      $0 = MountedRow(
        row: $0.row, button: "open-\(other)", label: other, readback: [other], painted: other)
    } check: {
      self.checkEditedRows(self.presented($0), with: saved, expectedCount: viewportCount)
    }
    // A row the window shows only by its top edge, with its label clipped below the window,
    // must not count as painted.
    app.terminate()
    app.launchArguments += ["--origin-label-clipped"]
    app.launch()
    XCTAssertTrue(row(app, "cold edit").waitForExistence(timeout: 8))
    let clipped = mountedRows(app)
    let options = XCTExpectedFailure.Options()
    options.issueMatcher = { issue in
      [Self.unread, Self.misnamed].contains { issue.compactDescription.contains($0) }
    }
    XCTExpectFailure(
      "The painted-title witness refuses a row whose label the window clips", options: options
    ) {
      _ = presented(clipped)
    }
  }

  private static let unread = "differed from what automation read back"
  private static let misnamed = "is named for another title"
  private static let unwritten = "differ from the titles the fixture wrote"

  /// Run `check` on `mounted` with its first row changed by `seed`, and expect it to fail with
  /// `refusal` and nothing else.
  private func expectRefusal(
    _ refusal: String, of mounted: [MountedRow], seed: (inout MountedRow) -> Void,
    check: ([MountedRow]) -> Void
  ) {
    guard !mounted.isEmpty else { return XCTFail("no mounted row to seed") }
    var seeded = mounted
    seed(&seeded[0])
    let options = XCTExpectedFailure.Options()
    options.issueMatcher = { $0.compactDescription.contains(refusal) }
    XCTExpectFailure("The mounted row check refuses a row that \(refusal)", options: options) {
      check(seeded)
    }
  }

  func testNewestFirstReusesNativeRows() {
    continueAfterFailure = false
    let app = addOne(
      countedBundle, record: "origin-edit-order.json",
      arguments: ["--origin-order-reuse"], text: "a")
    defer { app.terminate() }
    _ = checkNewestFirst(
      app, before: PresentedRows(identifiers: [], titles: []), expectedCount: 3, reuse: true)
  }

  private func checkNewestFirst(
    _ app: XCUIApplication, before: PresentedRows, expectedCount: Int, reuse: Bool
  ) -> PresentedRows {
    let draft = app.textFields["draft"]
    settle(app, "adding", failure: "add-failed")
    XCTAssertTrue(row(app, "a").waitForExistence(timeout: 4))
    var expected = presentedRows(app)
    checkInsertion(expected, title: "a", before: before)
    for (suffix, title) in [("b", "ab"), ("c", "abc")] {
      draft.tap()
      draft.typeText(suffix)
      app.buttons["add"].tap()
      settle(app, "adding", failure: "add-failed")
      XCTAssertTrue(row(app, title).waitForExistence(timeout: 4))
      let displayed = presentedRows(app)
      checkInsertion(displayed, title: title, before: expected)
      expected = displayed
    }
    save(app, from: "a", to: "edited", countingRows: reuse)
    settle(app, "saving", failure: "save-failed")
    XCTAssertTrue(row(app, "edited").waitForExistence(timeout: 4))
    let reordered = PresentedRows(
      identifiers: [expected.identifiers[2]] + expected.identifiers.prefix(2) + before.identifiers,
      titles: ["edited", "abc", "ab"] + before.titles)
    checkEditedRows(presentedRows(app), with: reordered, expectedCount: expectedCount)
    if reuse {
      waitForValue(app.buttons["save"], "3 reused, 0 rebuilt; button replacement detected")
      print("Edit check kept 3 native buttons and labels, and detected the seeded replacement")
    }
    app.buttons["done"].tap()
    XCTAssertTrue(draft.waitForExistence(timeout: 4), "Done did not return to the list")
    app.terminate()
    app.launch()
    XCTAssertTrue(row(app, "edited").waitForExistence(timeout: 8))
    checkEditedRows(presentedRows(app), with: reordered, expectedCount: expectedCount)
    // The cold launch has to stamp its next edit after the previous process's last save.
    save(app, from: "ab", to: "cold edit")
    settle(app, "saving", failure: "save-failed")
    XCTAssertTrue(row(app, "cold edit").waitForExistence(timeout: 4))
    let cold = PresentedRows(
      identifiers: [reordered.identifiers[2]] + reordered.identifiers.prefix(2)
        + before.identifiers,
      titles: ["cold edit", "edited", "abc"] + before.titles)
    let observed = presentedRows(app)
    checkEditedRows(observed, with: cold, expectedCount: expectedCount)
    return observed
  }

  private func checkInsertion(_ shown: PresentedRows, title: String, before: PresentedRows) {
    XCTAssertGreaterThanOrEqual(shown.identifiers.count, max(1, before.identifiers.count))
    XCTAssertEqual(shown.titles, Array(([title] + before.titles).prefix(shown.identifiers.count)))
    XCTAssertEqual(
      Array(shown.identifiers.dropFirst()),
      Array(before.identifiers.prefix(shown.identifiers.count - 1)))
    XCTAssertEqual(Set(shown.identifiers).count, shown.titles.count)
  }

  private func checkEditedRows(
    _ shown: PresentedRows, with expected: PresentedRows, expectedCount: Int
  ) {
    XCTAssertGreaterThanOrEqual(shown.identifiers.count, expectedCount)
    XCTAssertLessThanOrEqual(shown.identifiers.count, expected.identifiers.count)
    XCTAssertEqual(shown.identifiers.count, shown.titles.count)
    XCTAssertEqual(shown.identifiers, Array(expected.identifiers.prefix(shown.identifiers.count)))
    XCTAssertEqual(
      shown.titles, Array(expected.titles.prefix(shown.titles.count)),
      "the presented titles \(Self.unwritten)")
  }

  func testWaitedAdds() {
    continueAfterFailure = false
    let app = application(countedBundle)
    app.launchArguments = [
      "--tree", "origin-adds.json", "--origin-edit", "--origin-hold-first-add",
    ]
    app.launch()
    defer { app.terminate() }
    let draft = app.textFields["draft"]
    let add = app.buttons["add"]
    XCTAssertTrue(draft.waitForExistence(timeout: 10), "the counted draft did not mount")
    for index in 1...70 {
      if index <= 20 {
        draft.tap()
        draft.typeText("x")
      }
      add.tap()
      waitForValue(add, "\(index)/0/0/covered")
      XCTAssertFalse(app.staticTexts["add-failed"].exists, "Add \(index) showed a refusal")
      if index == 1 {
        let row = app.descendants(matching: .any)["open-x"].firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 4), "the first counted row did not appear")
      }
    }
    let list = app.descendants(matching: .any)["notes"].firstMatch
    XCTAssertTrue(list.exists, "the notes list did not mount for scrolling")
    let start = list.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.55))
    let end = list.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.10))
    start.press(forDuration: 0.08, thenDragTo: end)
  }

  func testTwentyVisibleAdds() {
    continueAfterFailure = false
    for group in 1...4 {
      let app = addOne(
        countedBundle, record: "origin-timing-\(group).json",
        arguments: ["--origin-sample", "\(group)"])
      defer { app.terminate() }
      settle(app, "adding", failure: "add-failed")
      XCTAssertTrue(row(app, "x").waitForExistence(timeout: 4))
      let draft = app.textFields["draft"]
      for size in 2...5 {
        draft.tap()
        draft.typeText("x")
        app.buttons["add"].tap()
        settle(app, "adding", failure: "add-failed", at: size)
        XCTAssertTrue(row(app, String(repeating: "x", count: size)).waitForExistence(timeout: 4))
      }
    }
  }

  func testDropsLastCharacter() {
    continueAfterFailure = false
    let app = addOne("DROP_LAST_BUNDLE", record: "origin-drop-last.json")
    defer { app.terminate() }
    settle(app, "adding", failure: "add-failed")
    XCTAssertTrue(
      row(app, "").waitForExistence(timeout: 4), "the shortened title was not committed")
    XCTAssertFalse(row(app, "x").exists, "the text seed kept the last character")
    print(
      "Edit check refused shortened text: the committed row did not contain the typed character")
  }

  func testStoreOnMain() {
    continueAfterFailure = false
    let app = addOne("STORE_ON_MAIN_BUNDLE", record: "origin-store-on-main.json")
    defer { app.terminate() }
    settle(app, "adding", failure: "add-failed")
    XCTAssertTrue(row(app, "x").waitForExistence(timeout: 4))
  }

  func testWithheldCoveringReads() {
    continueAfterFailure = false
    let app = addOne(
      "WITHHELD_COVERING_READS_BUNDLE", record: "origin-withheld-covering-reads.json",
      arguments: ["--origin-covering-read"])
    defer { app.terminate() }
    let add = app.buttons["add"]
    for index in 1...64 {
      waitForValue(add, "\(index)/0/", startsWith: true)
      XCTAssertFalse(app.staticTexts["add-failed"].exists, "Add \(index) showed a refusal")
      if index < 64 { add.tap() }
    }
    waitForValue(add, "64/0/64/uncovered")
    let draft = app.textFields["draft"]
    draft.tap()
    draft.typeText("z")
    let before = presentedRows(app)
    XCTAssertFalse(before.identifiers.isEmpty, "the check did not see any existing rows")
    XCTAssertEqual(before.titles, Array(repeating: "x", count: before.identifiers.count))
    add.tap()
    let refusal = app.staticTexts["add-failed"]
    XCTAssertTrue(refusal.waitForExistence(timeout: 4), "the sixty-fifth edit was not refused")
    XCTAssertEqual(
      refusal.label,
      "The note couldn't be added: 64 committed edits wait for a window to hold them: wait for it, then submit again"
    )
    XCTAssertEqual(presentedRows(app), before, "the refused edit changed presented rows")
    print(
      "Edit check refused the sixty-fifth Add with \(before.identifiers.count) presented rows unchanged"
    )
    sendToBackground(app)
    app.activate()
    waitForValue(add, "64/0/0/covered")
    add.tap()
    waitForValue(add, "65/0/0/covered")
    XCTAssertFalse(app.staticTexts["add-failed"].exists, "Add 65 showed another refusal")
    print("Edit check admitted the next Add after the covering reads returned")
  }

  func testUsesAnotherDirectory() {
    continueAfterFailure = false
    let app = addOne(
      "OTHER_DIRECTORY_BUNDLE", record: "origin-other-directory.json", text: "survivor")
    defer { app.terminate() }
    settle(app, "adding", failure: "add-failed")
    XCTAssertTrue(row(app, "survivor").waitForExistence(timeout: 4))
  }

  func testBackgroundDuringSave() {
    continueAfterFailure = false
    let release = addOne(releaseBundle, record: "origin-background-release.json")
    defer { release.terminate() }
    settle(release, "adding", failure: "add-failed")
    save(release, from: "x", to: "released")
    sendToBackground(release)
    release.activate()
    settle(release, "saving", failure: "save-failed")
    release.terminate()
    release.launch()
    XCTAssertTrue(row(release, "released").waitForExistence(timeout: 8))
    release.terminate()

    let counted = addOne(
      "BACKGROUND_BUNDLE", record: "origin-background-ack.json",
      arguments: ["--origin-background-ack"])
    defer { counted.terminate() }
    settle(counted, "adding", failure: "add-failed")
    save(counted, from: "x", to: "ack")
    XCTAssertTrue(counted.staticTexts["saving"].exists, "the counted save was not held")
    sendToBackground(counted)
    counted.activate()
    settle(counted, "saving", failure: "save-failed")
    waitForValue(counted.buttons["save"], "save recorded")
    counted.buttons["done"].tap()
    XCTAssertTrue(counted.textFields["draft"].waitForExistence(timeout: 4))
    waitForValue(counted.buttons["add"], "done recorded")
    counted.terminate()
    counted.launchArguments = [
      "--tree", "origin-background-abort.json", "--origin-edit", "--origin-background-abort",
    ]
    counted.launch()
    XCTAssertTrue(row(counted, "ack").waitForExistence(timeout: 8))
    save(counted, from: "ack", to: "never answered")
    XCTAssertTrue(counted.staticTexts["saving"].exists, "the interrupted save was not held")
    sendToBackground(counted)
    counted.terminate()
    counted.launchArguments = ["--tree", "origin-background-relaunch.json", "--origin-edit"]
    counted.launch()
    XCTAssertTrue(row(counted, "ack").waitForExistence(timeout: 8))
    XCTAssertFalse(row(counted, "never answered").exists)
  }

  private func sendToBackground(_ app: XCUIApplication) {
    // https://developer.apple.com/documentation/xctest/xcuidevice/press(_:)
    XCUIDevice.shared.press(.home)
    let background = XCTNSPredicateExpectation(
      predicate: NSPredicate { _, _ in
        let state = app.state
        return state == .runningBackground || state == .runningBackgroundSuspended
      }, object: nil)
    XCTAssertTrue(
      XCTWaiter.wait(for: [background], timeout: 5) == .completed,
      "Home did not background the app")
  }

  private func save(
    _ app: XCUIApplication, from previous: String, to replacement: String,
    countingRows: Bool = false
  ) {
    let opened = row(app, previous)
    XCTAssertTrue(opened.waitForExistence(timeout: 4))
    opened.tap()
    let title = app.textFields["title"]
    XCTAssertTrue(title.waitForExistence(timeout: 4))
    XCTAssertEqual(title.value as? String, previous)
    if countingRows { waitForValue(app.buttons["save"], "counting 3 rows") }
    title.tap()
    title.typeText(
      String(repeating: XCUIKeyboardKey.delete.rawValue, count: previous.count) + replacement)
    app.buttons["save"].tap()
  }

  private func addOne(
    _ bundle: String, record: String, arguments: [String] = [], text: String = "x"
  ) -> XCUIApplication {
    let app = launch(bundle, record: record, arguments: arguments)
    add(app, text: text)
    return app
  }

  private func launch(
    _ bundle: String, record: String, arguments: [String] = []
  ) -> XCUIApplication {
    let app = application(bundle)
    app.launchArguments = ["--tree", record, "--origin-edit"] + arguments
    app.launch()
    let draft = app.textFields["draft"]
    XCTAssertTrue(draft.waitForExistence(timeout: 10), "the new note field did not mount")
    return app
  }

  private func add(_ app: XCUIApplication, text: String) {
    let draft = app.textFields["draft"]
    draft.tap()
    draft.typeText(text)
    app.buttons["add"].tap()
  }

  private func application(_ bundle: String) -> XCUIApplication {
    let app = XCUIApplication(bundleIdentifier: bundle)
    addTeardownBlock { app.terminate() }
    return app
  }

  private func row(_ app: XCUIApplication, _ title: String) -> XCUIElement {
    app.descendants(matching: .any)["open-\(title)"].firstMatch
  }

  /// One mounted row as automation reads it: its identifier, its open button's identifier and
  /// accessibility label, the labels automation reads inside the button, and the title the
  /// witness read from the UILabel painted inside the row (the button's value).
  private struct MountedRow {
    var row: String
    var button: String
    var label: String
    var readback: [String]
    var painted: String?
  }

  private func presentedRows(_ app: XCUIApplication) -> PresentedRows {
    presented(mountedRows(app))
  }

  private func mountedRows(_ app: XCUIApplication) -> [MountedRow] {
    func elements(_ prefix: String) -> [(CGRect, XCUIElement)] {
      app.descendants(matching: .any).matching(
        NSPredicate(format: "identifier BEGINSWITH %@", prefix)
      ).allElementsBoundByIndex
        .map { ($0.frame, $0) }
        .sorted { $0.0.minY < $1.0.minY }
    }
    let rows = elements("row-")
    let buttons = elements("open-")
    XCTAssertEqual(rows.count, buttons.count, "every mounted row needs an open button")
    var mounted: [MountedRow] = []
    for (rowFrame, row) in rows {
      let matching = buttons.filter { rowFrame.contains(CGPoint(x: $0.0.midX, y: $0.0.midY)) }
      XCTAssertEqual(matching.count, 1, "expected one button inside \(row.identifier)")
      guard let (_, button) = matching.first else { continue }
      mounted.append(
        MountedRow(
          row: row.identifier, button: button.identifier, label: button.label,
          readback: button.staticTexts.allElementsBoundByIndex.map(\.label),
          painted: button.value as? String))
    }
    return mounted
  }

  /// The rows' identifiers and painted titles, once each painted title is the one label
  /// automation reads back, the button's label, and the title its open button is named for.
  private func presented(_ mounted: [MountedRow]) -> PresentedRows {
    for row in mounted {
      XCTAssertEqual(
        row.readback.count, 1, "expected one mounted UILabel inside \(row.row)")
      let readback = row.readback.first ?? ""
      XCTAssertEqual(
        row.label, readback,
        "button accessibility label differed from mounted UILabel in \(row.row)")
      XCTAssertEqual(
        row.painted, readback,
        "the UILabel painted inside \(row.row) \(Self.unread)")
      XCTAssertEqual(
        row.button, "open-\(row.painted ?? "")",
        "the open button inside \(row.row) \(Self.misnamed)")
    }
    return PresentedRows(identifiers: mounted.map(\.row), titles: mounted.map { $0.painted ?? "" })
  }

  private func waitForValue(_ element: XCUIElement, _ value: String, startsWith: Bool = false) {
    let expected = XCTNSPredicateExpectation(
      predicate: NSPredicate(format: startsWith ? "value BEGINSWITH %@" : "value == %@", value),
      object: element)
    XCTAssertTrue(
      XCTWaiter.wait(for: [expected], timeout: 8) == .completed,
      "expected \(value), saw \(String(describing: element.value))")
  }

  private func hasOutcome(_ app: XCUIApplication, _ pending: String) -> Bool {
    let element = app.staticTexts[pending]
    let cleared = XCTNSPredicateExpectation(
      predicate: NSPredicate(format: "exists == false"),
      object: element)
    return XCTWaiter.wait(for: [cleared], timeout: 4) == .completed
  }

  private func settle(
    _ app: XCUIApplication, _ pending: String, failure: String, at index: Int = 1
  ) {
    XCTAssertTrue(hasOutcome(app, pending), "edit \(index) never got its outcome")
    XCTAssertFalse(app.staticTexts[failure].exists, "edit \(index) showed an author refusal")
  }
}
