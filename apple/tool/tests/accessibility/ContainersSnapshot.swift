import XCTest

final class Observe: XCTestCase {
  private func collect(_ node: any XCUIElementSnapshot) -> [any XCUIElementSnapshot] {
    [node] + node.children.flatMap { collect($0) }
  }

  private func check(_ publication: String, seed: Bool = false) throws {
    let kind = seed ? "containers-seed" : "containers"
    let app = XCUIApplication(
      bundleIdentifier: "org.exact.skeleton.accessibility-duplicate-\(kind).\(publication)")
    app.launch()
    defer { app.terminate() }

    XCTAssertTrue(app.buttons["menu"].firstMatch.waitForExistence(timeout: 5))
    let rows = collect(try app.snapshot())

    let buttonIds = [
      "menu",
      "onboarding-continue",
      "region-action",
      "region-group-btn",
      "group-action",
      "untagged-group-btn",
      "wrapped-group-action",
      "feed-item",
      "feed-group-btn",
      "scroll-region-btn",
      "outer-scroll-btn",
      "list-group-btn",
      "open-sheet",
      "open-inline-modal",
      "tab-home",
      "tab-detail",
    ]
    let containerIds = [
      "app-root",
      "drawer-stage",
      "screen-frame",
      "home-screen",
      "workspace-region",
      "region-stage",
      "region-card",
      "region-group",
      "direct-group",
      "group-wrap",
      "group-inner",
      "untagged-group",
      "tagged-outer",
      "wrapped-group",
      "wrapped-group-wrap",
      "wrapped-group-inner",
      "feed-scroll",
      "feed-group",
      "scroll-region",
      "scroll-region-group",
      "outer-wrap",
      "outer-scroll-group",
      "list-group",
      "app-tabs",
    ]

    var counts: [String: Int] = [:]
    for id in buttonIds {
      counts[id] = rows.filter { $0.elementType == .button && $0.identifier == id }.count
    }
    for id in containerIds {
      counts[id] = rows.filter { $0.identifier == id }.count
    }
    let summary = counts.sorted { $0.key < $1.key }.map { "\($0.key)=\($0.value)" }.joined(
      separator: " ")
    print("AX \(kind) \(publication) nodes=\(rows.count) \(summary)")

    for id in [
      "menu", "onboarding-continue", "region-action", "region-group-btn", "group-action",
      "untagged-group-btn", "wrapped-group-action", "feed-item", "feed-group-btn",
      "scroll-region-btn", "outer-scroll-btn", "list-group-btn", "open-sheet",
      "open-inline-modal", "tab-home",
    ] {
      let button = app.buttons[id].firstMatch
      XCTAssertTrue(button.exists && button.isHittable, "\(id) must exist and be hittable")
    }

    let differences = (buttonIds + containerIds).compactMap { id -> String? in
      let seen = counts[id, default: 0]
      return seen == 1 ? nil : "\(id) appeared \(seen) times, expected 1"
    }
    if seed {
      for id in [
        "menu", "onboarding-continue", "region-action", "group-action", "wrapped-group-action",
      ] {
        XCTAssertGreaterThan(
          counts[id, default: 0], 1,
          "scroll-only W1 seed must reproduce duplicate automation visits for \(id)"
        )
      }
      XCTExpectFailure("The scroll-only filter duplicates nested testId UIView containers") {
        XCTAssertTrue(differences.isEmpty, differences.joined(separator: "\n"))
      }
    } else {
      XCTAssertTrue(differences.isEmpty, differences.joined(separator: "\n"))

      app.buttons["open-inline-modal"].firstMatch.tap()
      XCTAssertTrue(app.buttons["dialog-cancel"].firstMatch.waitForExistence(timeout: 5))
      let modalRows = collect(try app.snapshot())
      let modalButtonIds = ["dialog-cancel", "dialog-group-action", "dialog-card-group-btn"]
      let modalContainerIds = [
        "inline-dialog", "dialog-group", "dialog-card", "dialog-card-group",
      ]
      var modalCounts: [String: Int] = [:]
      for id in modalButtonIds {
        modalCounts[id] =
          modalRows.filter { $0.elementType == .button && $0.identifier == id }.count
      }
      for id in modalContainerIds {
        modalCounts[id] = modalRows.filter { $0.identifier == id }.count
      }
      modalCounts["modal-host"] = modalRows.filter { $0.identifier == "modal-host" }.count
      let modalSummary = modalCounts.sorted { $0.key < $1.key }.map { "\($0.key)=\($0.value)" }
        .joined(separator: " ")
      print("AX \(kind)-inline-modal \(publication) nodes=\(modalRows.count) \(modalSummary)")
      for id in modalButtonIds {
        let button = app.buttons[id].firstMatch
        XCTAssertTrue(button.exists && button.isHittable, "modal \(id) must exist and be hittable")
      }
      var modalDiffs = (modalButtonIds + modalContainerIds).compactMap { id -> String? in
        let seen = modalCounts[id, default: 0]
        return seen == 1 ? nil : "inline-modal \(id) appeared \(seen) times, expected 1"
      }
      if modalCounts["modal-host", default: 0] != 0 {
        modalDiffs.append(
          "inline-modal modal-host appeared \(modalCounts["modal-host", default: 0]) times, expected 0"
        )
      }
      XCTAssertTrue(modalDiffs.isEmpty, modalDiffs.joined(separator: "\n"))
      app.buttons["dialog-cancel"].firstMatch.tap()
      XCTAssertTrue(app.buttons["open-sheet"].firstMatch.waitForExistence(timeout: 5))

      app.buttons["open-sheet"].firstMatch.tap()
      XCTAssertTrue(app.buttons["sheet-action"].firstMatch.waitForExistence(timeout: 5))
      let sheetRows = collect(try app.snapshot())
      let sheetButtonIds = ["sheet-action", "sheet-group-btn", "sheet-close"]
      let sheetContainerIds = ["sheet-card", "sheet-group"]
      var sheetCounts: [String: Int] = [:]
      for id in sheetButtonIds {
        sheetCounts[id] =
          sheetRows.filter { $0.elementType == .button && $0.identifier == id }.count
      }
      for id in sheetContainerIds {
        sheetCounts[id] = sheetRows.filter { $0.identifier == id }.count
      }
      let sheetSummary = sheetCounts.sorted { $0.key < $1.key }.map { "\($0.key)=\($0.value)" }
        .joined(separator: " ")
      print("AX \(kind)-sheet \(publication) nodes=\(sheetRows.count) \(sheetSummary)")
      let sheetDiffs = (sheetButtonIds + sheetContainerIds).compactMap { id -> String? in
        let seen = sheetCounts[id, default: 0]
        return seen == 1 ? nil : "sheet \(id) appeared \(seen) times, expected 1"
      }
      XCTAssertTrue(sheetDiffs.isEmpty, sheetDiffs.joined(separator: "\n"))
    }
  }

  func testContainersRelease() throws { try check("release") }
  func testContainersScrollOnlySeed() throws { try check("release", seed: true) }
}
