import XCTest

final class Observe: XCTestCase {
  private func collect(_ node: any XCUIElementSnapshot) -> [any XCUIElementSnapshot] {
    [node] + node.children.flatMap { collect($0) }
  }

  private func assertCleanLeafButton(
    _ rows: [any XCUIElementSnapshot], identifier: String? = nil, label: String? = nil,
    expectedEnabled: Bool? = nil, file: StaticString = #filePath, line: UInt = #line
  ) {
    let matches = rows.filter { row in
      if let identifier { return row.identifier == identifier }
      if let label { return row.elementType == .button && row.label == label }
      return false
    }
    XCTAssertEqual(
      matches.count, 1,
      "Expected 1 match for id=\(identifier ?? "nil") label=\(label ?? "nil"), got \(matches.count)",
      file: file, line: line)
    if let match = matches.first {
      XCTAssertEqual(match.elementType, .button, file: file, line: line)
      XCTAssertTrue(
        match.children.isEmpty,
        "Alert action id=\(match.identifier) label=\(match.label) leaked \(match.children.count) child element(s)",
        file: file, line: line)
      if let expectedEnabled {
        XCTAssertEqual(match.isEnabled, expectedEnabled, file: file, line: line)
      }
    }
  }

  private func waitForPredicate(
    _ format: String, on element: XCUIElement, timeout: TimeInterval = 5,
    file: StaticString = #filePath, line: UInt = #line
  ) {
    let predicate = NSPredicate(format: format)
    let expectation = XCTNSPredicateExpectation(predicate: predicate, object: element)
    XCTAssertEqual(
      XCTWaiter.wait(for: [expectation], timeout: timeout), .completed,
      "Timed out waiting for \(format) on \(element)", file: file, line: line)
  }

  func testContractAlertControl() throws {
    let app = XCUIApplication(
      bundleIdentifier: "org.exact.skeleton.alert-action-duplicates-core.release")
    app.launch()
    defer { app.terminate() }

    let open = app.buttons["open-alert"]
    XCTAssertTrue(open.waitForExistence(timeout: 5))
    open.tap()
    XCTAssertTrue(app.staticTexts["Confirm action?"].waitForExistence(timeout: 5))

    let rows = collect(try app.snapshot())
    let cancelIds = rows.filter { $0.identifier == "alert-cancel" }.count
    let confirmIds = rows.filter { $0.identifier == "alert-confirm" }.count
    let cancelButtons = rows.filter { $0.elementType == .button && $0.label == "Cancel" }.count
    let confirmButtons = rows.filter { $0.elementType == .button && $0.label == "Confirm" }.count
    let cancelChildren = rows.first { $0.identifier == "alert-cancel" }?.children.count ?? -1
    let confirmChildren = rows.first { $0.identifier == "alert-confirm" }?.children.count ?? -1
    print(
      "AX contract control alert-cancel=\(cancelIds) alert-confirm=\(confirmIds) button-cancel=\(cancelButtons) button-confirm=\(confirmButtons) cancel-children=\(cancelChildren) confirm-children=\(confirmChildren)"
    )
    assertCleanLeafButton(rows, identifier: "alert-cancel", expectedEnabled: true)
    assertCleanLeafButton(rows, identifier: "alert-confirm", expectedEnabled: true)
    assertCleanLeafButton(rows, label: "Cancel", expectedEnabled: true)
    assertCleanLeafButton(rows, label: "Confirm", expectedEnabled: true)

    app.buttons["alert-cancel"].tap()
    XCTAssertTrue(app.staticTexts["choice:cancel"].waitForExistence(timeout: 5))
    XCTAssertFalse(app.staticTexts["Confirm action?"].exists)

    open.tap()
    XCTAssertTrue(app.staticTexts["Confirm action?"].waitForExistence(timeout: 5))
    app.buttons["alert-confirm"].tap()
    XCTAssertTrue(app.staticTexts["choice:confirm"].waitForExistence(timeout: 5))
    XCTAssertFalse(app.staticTexts["Confirm action?"].exists)
  }

  func testDirectDialogHostControl() throws {
    let app = XCUIApplication(bundleIdentifier: "org.exact.alert-action-dup.control")
    app.launch()
    defer { app.terminate() }

    XCTAssertTrue(app.staticTexts["synthetic:pass"].waitForExistence(timeout: 5))

    let open = app.buttons["open-alert"]
    XCTAssertTrue(open.waitForExistence(timeout: 5))
    open.tap()
    XCTAssertTrue(app.staticTexts["Confirm action?"].waitForExistence(timeout: 5))

    let rows = collect(try app.snapshot())
    let cancelIds = rows.filter { $0.identifier == "alert-cancel" }.count
    let confirmIds = rows.filter { $0.identifier == "alert-confirm" }.count
    let disabledIds = rows.filter { $0.identifier == "alert-disabled" }.count
    let reasonIds = rows.filter { $0.identifier == "alert-reason" }.count
    let cancelButtons = rows.filter { $0.elementType == .button && $0.label == "Cancel" }.count
    let confirmButtons = rows.filter { $0.elementType == .button && $0.label == "Confirm" }.count
    let moreButtons = rows.filter { $0.elementType == .button && $0.label == "More" }.count
    let disabledEnabled = rows.first { $0.identifier == "alert-disabled" }?.isEnabled
    let maxActionChildren =
      ["alert-cancel", "alert-confirm", "alert-disabled"].compactMap { id in
        rows.first { $0.identifier == id }?.children.count
      }.max() ?? -1
    print(
      "AX direct control alert-cancel=\(cancelIds) alert-confirm=\(confirmIds) alert-disabled=\(disabledIds) alert-reason=\(reasonIds) button-cancel=\(cancelButtons) button-confirm=\(confirmButtons) button-more=\(moreButtons) disabled-enabled=\(String(describing: disabledEnabled)) max-action-children=\(maxActionChildren)"
    )
    assertCleanLeafButton(rows, identifier: "alert-cancel", expectedEnabled: true)
    assertCleanLeafButton(rows, identifier: "alert-confirm", expectedEnabled: true)
    assertCleanLeafButton(rows, identifier: "alert-disabled", expectedEnabled: false)
    assertCleanLeafButton(rows, label: "Cancel", expectedEnabled: true)
    assertCleanLeafButton(rows, label: "Confirm", expectedEnabled: true)
    assertCleanLeafButton(rows, label: "More", expectedEnabled: true)
    XCTAssertEqual(reasonIds, 1)

    if #available(iOS 17.0, *) {
      var structuralIssues: [String] = []
      let structural: XCUIAccessibilityAuditType = [
        .elementDetection, .hitRegion, .sufficientElementDescription, .trait,
      ]
      // A full audit of a prompt can crash UIKit's alert collection layout on iOS 26.5.
      // Always run the four checks asserted here, including on that runtime.
      let types: XCUIAccessibilityAuditType =
        ProcessInfo.processInfo.operatingSystemVersion.majorVersion == 26 ? structural : .all
      var issueCount = 0
      try app.performAccessibilityAudit(for: types) { issue in
        issueCount += 1
        if !issue.auditType.intersection(structural).isEmpty {
          structuralIssues.append("\(issue.auditType.rawValue):\(issue.compactDescription)")
        }
        return true
      }
      print(
        "AX direct control audit-issues=\(issueCount) structural-issues=\(structuralIssues.count) details=\(structuralIssues)"
      )
      XCTAssertEqual(
        structuralIssues, [],
        "Alert actions must pass structural XCUIAccessibilityAudit checks without issues")
    }

    app.buttons["alert-cancel"].tap()
    XCTAssertTrue(app.staticTexts["choice:cancel"].waitForExistence(timeout: 5))
    XCTAssertTrue(
      app.staticTexts["vo-buttons:Cancel,Confirm,Disabled,More"].waitForExistence(timeout: 5),
      "All 4 alert actions must retain isAccessibilityElement == true for VoiceOver")

    // Live prompt entry + dynamic action.isEnabled toggle (false -> true AND true -> false) via refresh().
    open.tap()
    XCTAssertTrue(app.staticTexts["Confirm action?"].waitForExistence(timeout: 5))
    let field = app.textFields["alert-reason"]
    XCTAssertTrue(field.waitForExistence(timeout: 5))
    field.tap()
    field.typeText("enable")
    waitForPredicate("isEnabled == true", on: app.buttons["alert-disabled"])
    waitForPredicate("isEnabled == false", on: app.buttons["alert-confirm"])
    XCTAssertTrue(app.staticTexts["Updated while open."].waitForExistence(timeout: 5))
    let enabledRows = collect(try app.snapshot())
    assertCleanLeafButton(enabledRows, identifier: "alert-cancel", expectedEnabled: true)
    assertCleanLeafButton(enabledRows, identifier: "alert-confirm", expectedEnabled: false)
    assertCleanLeafButton(enabledRows, identifier: "alert-disabled", expectedEnabled: true)
    assertCleanLeafButton(enabledRows, label: "More", expectedEnabled: true)
    XCTAssertEqual(enabledRows.filter { $0.identifier == "alert-reason" }.count, 1)
    XCTAssertEqual(field.value as? String, "enable")
    print("AX direct dynamic-enable false->true disabled=true confirm=false prompt=enable")

    field.typeText("x")
    waitForPredicate("isEnabled == false", on: app.buttons["alert-disabled"])
    waitForPredicate("isEnabled == true", on: app.buttons["alert-confirm"])
    XCTAssertTrue(app.staticTexts["This action cannot be undone."].waitForExistence(timeout: 5))
    let revertedRows = collect(try app.snapshot())
    assertCleanLeafButton(revertedRows, identifier: "alert-cancel", expectedEnabled: true)
    assertCleanLeafButton(revertedRows, identifier: "alert-confirm", expectedEnabled: true)
    assertCleanLeafButton(revertedRows, identifier: "alert-disabled", expectedEnabled: false)
    assertCleanLeafButton(revertedRows, label: "More", expectedEnabled: true)
    XCTAssertEqual(field.value as? String, "enablex")
    print("AX direct dynamic-enable true->false disabled=false confirm=true prompt=enablex")

    app.buttons["alert-confirm"].tap()
    XCTAssertTrue(app.staticTexts["choice:confirm"].waitForExistence(timeout: 5))
    XCTAssertTrue(app.staticTexts["prompt:enablex"].waitForExistence(timeout: 5))

    // Live setTestIdentifier rename + setTestIdentifier(..., nil) clear.
    let openRename = app.buttons["open-rename-alert"]
    XCTAssertTrue(openRename.waitForExistence(timeout: 5))
    openRename.tap()
    XCTAssertTrue(app.buttons["alert-confirm-renamed"].waitForExistence(timeout: 5))
    let renamedRows = collect(try app.snapshot())
    let renamedIds = renamedRows.filter { $0.identifier == "alert-confirm-renamed" }.count
    let oldConfirmIds = renamedRows.filter { $0.identifier == "alert-confirm" }.count
    print("AX direct rename alert-confirm-renamed=\(renamedIds) alert-confirm=\(oldConfirmIds)")
    assertCleanLeafButton(renamedRows, identifier: "alert-confirm-renamed", expectedEnabled: true)
    assertCleanLeafButton(renamedRows, label: "Confirm", expectedEnabled: true)
    XCTAssertEqual(oldConfirmIds, 0)

    let renameField = app.textFields["alert-reason"]
    XCTAssertTrue(renameField.waitForExistence(timeout: 5))
    renameField.tap()
    renameField.typeText("clear")
    waitForPredicate("exists == false", on: app.buttons["alert-confirm-renamed"])
    let clearedRows = collect(try app.snapshot())
    let clearedRenamedIds = clearedRows.filter { $0.identifier == "alert-confirm-renamed" }.count
    let clearedOldIds = clearedRows.filter { $0.identifier == "alert-confirm" }.count
    print(
      "AX direct clear alert-confirm-renamed=\(clearedRenamedIds) alert-confirm=\(clearedOldIds)")
    XCTAssertEqual(clearedRenamedIds, 0)
    XCTAssertEqual(clearedOldIds, 0)
    assertCleanLeafButton(clearedRows, label: "Confirm", expectedEnabled: true)
    app.buttons["Confirm"].tap()
    XCTAssertTrue(app.staticTexts["choice:confirm"].waitForExistence(timeout: 5))
    XCTAssertTrue(app.staticTexts["prompt:clear"].waitForExistence(timeout: 5))

    let openSheet = app.buttons["open-sheet"]
    XCTAssertTrue(openSheet.waitForExistence(timeout: 5))
    openSheet.tap()
    XCTAssertTrue(app.staticTexts["Sheet options"].waitForExistence(timeout: 5))
    let sheetRows = collect(try app.snapshot())
    let sheetArchive = sheetRows.filter { $0.identifier == "sheet-archive" }.count
    let sheetDelete = sheetRows.filter { $0.identifier == "sheet-delete" }.count
    print("AX direct sheet sheet-archive=\(sheetArchive) sheet-delete=\(sheetDelete)")
    assertCleanLeafButton(sheetRows, identifier: "sheet-archive", expectedEnabled: true)
    assertCleanLeafButton(sheetRows, identifier: "sheet-delete", expectedEnabled: true)
    app.buttons["sheet-delete"].tap()
    XCTAssertTrue(app.staticTexts["choice:sheet-delete"].waitForExistence(timeout: 5))
  }

  func testDirectDialogHostSeedFailsOnDuplicates() throws {
    let app = XCUIApplication(bundleIdentifier: "org.exact.alert-action-dup.seed")
    app.launch()
    defer { app.terminate() }

    XCTAssertTrue(app.staticTexts["synthetic:fail"].waitForExistence(timeout: 5))

    let open = app.buttons["open-alert"]
    XCTAssertTrue(open.waitForExistence(timeout: 5))
    open.tap()
    XCTAssertTrue(app.staticTexts["Confirm action?"].waitForExistence(timeout: 5))

    let rows = collect(try app.snapshot())
    let cancelIds = rows.filter { $0.identifier == "alert-cancel" }.count
    let confirmIds = rows.filter { $0.identifier == "alert-confirm" }.count
    let cancelButtons = rows.filter { $0.elementType == .button && $0.label == "Cancel" }.count
    let confirmButtons = rows.filter { $0.elementType == .button && $0.label == "Confirm" }.count
    let osMajor = ProcessInfo.processInfo.operatingSystemVersion.majorVersion
    print(
      "AX direct seed ios=\(osMajor) alert-cancel=\(cancelIds) alert-confirm=\(confirmIds) button-cancel=\(cancelButtons) button-confirm=\(confirmButtons)"
    )
    XCTAssertGreaterThanOrEqual(cancelIds, 1, "alert-cancel action must remain present")
    XCTAssertGreaterThanOrEqual(confirmIds, 1, "alert-confirm action must remain present")
    XCTAssertGreaterThanOrEqual(cancelButtons, 1, "Cancel button must remain present")
    XCTAssertGreaterThanOrEqual(confirmButtons, 1, "Confirm button must remain present")
    if osMajor >= 27 {
      XCTAssertGreaterThanOrEqual(
        cancelIds, 2, "W1 seed must reproduce duplicate alert-cancel views on iOS 27+")
      XCTAssertGreaterThanOrEqual(
        confirmIds, 2, "W1 seed must reproduce duplicate alert-confirm views on iOS 27+")
      XCTAssertGreaterThanOrEqual(cancelButtons, 2)
      XCTAssertGreaterThanOrEqual(confirmButtons, 2)
      XCTExpectFailure("Skipping deduplicateAlertActionViews exposes duplicate alert action views")
      {
        XCTAssertEqual(cancelIds, 1)
        XCTAssertEqual(confirmIds, 1)
      }
    } else if cancelIds > 1 || confirmIds > 1 {
      XCTExpectFailure("Skipping deduplicateAlertActionViews exposes duplicate alert action views")
      {
        XCTAssertEqual(cancelIds, 1)
        XCTAssertEqual(confirmIds, 1)
      }
    }
  }
}
