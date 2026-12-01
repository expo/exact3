import XCTest

final class Observe: XCTestCase {
  private func collect(
    _ node: any XCUIElementSnapshot, _ scrolls: [String] = []
  ) -> [(node: any XCUIElementSnapshot, scrolls: [String])] {
    let descendants = node.elementType == .scrollView ? scrolls + [node.identifier] : scrolls
    return [(node, scrolls)] + node.children.flatMap { collect($0, descendants) }
  }

  private func check(_ kind: String, _ publication: String) throws {
    let app = XCUIApplication(
      bundleIdentifier: "org.exact.skeleton.accessibility-duplicate-\(kind).\(publication)")
    app.launch()
    defer { app.terminate() }

    let rows = collect(try app.snapshot())
    let paths = Dictionary(
      uniqueKeysWithValues: (0..<6).map { ("filter-\($0)", "filter-scroll") }
        + (0..<3).flatMap { strip in (0..<4).map { ("card-\(strip)-\($0)", "strip-\(strip)") } })
    let nested = app.scrollViews["catalogue-scroll"].scrollViews["filter-scroll"].firstMatch
    let text = app.staticTexts["filter-heading"].firstMatch
    let button = nested.buttons["filter-0"].firstMatch
    let textHittable = text.exists && text.isHittable
    let buttonHittable = button.exists && button.isHittable
    let titleCount = rows.filter {
      $0.node.identifier == "filter-0" && $0.node.elementType == .button
    }.flatMap { $0.node.children }.filter {
      $0.elementType == .staticText && $0.label == "Filter 0"
    }.count
    print(
      "AX \(kind) \(publication) nodes=\(rows.count) text=\(textHittable) button=\(buttonHittable) titles=\(titleCount)"
    )
    XCTAssertTrue(textHittable, "The nested Filters text is visible")
    if text.exists && nested.exists {
      XCTAssertTrue(nested.frame.contains(CGPoint(x: text.frame.midX, y: text.frame.midY)))
    }
    XCTAssertTrue(buttonHittable, "The nested Filter 0 button is visible")
    XCTAssertGreaterThanOrEqual(titleCount, 1, "UIKit exposes the title beneath its control")
    for (id, scroll) in paths.sorted(by: { $0.key < $1.key }) {
      let copies = rows.filter { $0.node.elementType == .button && $0.node.identifier == id }
        .map(\.scrolls)
      let expected = [["catalogue-scroll", scroll]]
      XCTAssertEqual(copies, expected, "\(id) has one native scroll path")
    }
    // A card's texts sit beneath a control that lists its own elements; each is still published once.
    for label in ["Card 1-0", "Detail 1-0", "Price 1-0", "Detail 2-3"] {
      let copies = rows.filter { $0.node.elementType == .staticText && $0.node.label == label }
      XCTAssertEqual(copies.count, 1, "\(label) is published once")
    }
    for id in ["tab-shop", "tab-saved", "tab-account"] {
      let copies = rows.filter { $0.node.elementType == .button && $0.node.identifier == id }
        .map(\.scrolls)
      XCTAssertEqual(copies, [[]], "\(id) is published once, outside every scroll view")
    }
  }

  func testPlainDevelopment() throws { try check("plain", "development") }
  func testPlainRelease() throws { try check("plain", "release") }
  func testRoutedDevelopment() throws { try check("routed", "development") }
  func testRoutedRelease() throws { try check("routed", "release") }
}
