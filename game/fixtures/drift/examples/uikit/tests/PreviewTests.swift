import UIKit
import XCTest

final class PreviewTests: XCTestCase {
  private let drifter = [230, 200, 40]
  private let still = [60, 90, 200]
  private let mover = [60, 200, 90]
  private let empty = [0, 0, 0]

  private func check(_ map: XCUIElement, pixels: [(Int, Int, [Int])]) throws {
    XCTAssertTrue(map.waitForExistence(timeout: 10))
    let shot = map.screenshot()
    let captured = shot.image
    // Landscape element screenshots can carry their orientation as image metadata.
    let format = UIGraphicsImageRendererFormat()
    format.scale = captured.scale
    let upright = UIGraphicsImageRenderer(size: captured.size, format: format).image { _ in
      captured.draw(at: .zero)
    }
    let image = try XCTUnwrap(upright.cgImage)
    let width = image.width
    let height = image.height
    let space = try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB))
    let bitmap = try XCTUnwrap(
      CGContext(
        data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
        space: space,
        bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue))
    bitmap.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
    let bytes = try XCTUnwrap(bitmap.data).assumingMemoryBound(to: UInt8.self)
    let cell = min(width / 32, height / 8)
    XCTAssertGreaterThan(cell, 2)
    for (column, row, rgb) in pixels {
      let x = (width - cell * 32) / 2 + column * cell + cell / 2
      let y = (height - cell * 8) / 2 + row * cell + cell / 2
      let offset = (y * width + x) * 4
      for channel in 0..<3 {
        XCTAssertEqual(
          Int(bytes[offset + channel]), rgb[channel], accuracy: 3,
          "column \(column), row \(row), channel \(channel)")
      }
    }
  }

  @MainActor func testGameAndIndependentPicker() throws {
    let phone = XCUIDevice.shared
    phone.orientation = .portrait
    defer { phone.orientation = .portrait }
    let app = XCUIApplication()
    app.launch()
    let first = [(0, 0, drifter), (1, 0, still), (2, 0, mover)]
    try check(app.images["Drift map"], pixels: first)
    app.buttons["Play"].tap()
    app.buttons["Hold right"].press(forDuration: 0.3)
    app.buttons["Maps"].tap()
    let paused = app.staticTexts["pausedTime"]
    let pausedAt = try XCTUnwrap(UInt64(paused.label.split(separator: " ").last ?? ""))
    XCTAssertGreaterThan(pausedAt, 0)
    let map = app.images["Map preview"]
    try check(map, pixels: first)
    app.buttons["Still field"].tap()
    try check(map, pixels: [(0, 0, still), (2, 0, still), (1, 7, still)])
    phone.orientation = .landscapeLeft
    app.buttons["Short course"].tap()
    try check(map, pixels: [(0, 0, drifter), (1, 1, still), (1, 7, empty)])
    phone.press(.home)
    app.activate()
    XCTAssertEqual(paused.label, "Paused at tick \(pausedAt)")
    let closing = ProcessInfo.processInfo.systemUptime
    app.buttons["Close maps"].tap()
    let time = app.staticTexts["gameTime"]
    let resumed = NSPredicate { _, _ in
      let current = UInt64(time.label.split(separator: " ").last ?? "") ?? 0
      return current > pausedAt
    }
    XCTAssertEqual(
      XCTWaiter.wait(
        for: [XCTNSPredicateExpectation(predicate: resumed, object: nil)], timeout: 10), .completed)
    let after = try XCTUnwrap(UInt64(time.label.split(separator: " ").last ?? ""))
    let sinceClose = ProcessInfo.processInfo.systemUptime - closing
    XCTAssertLessThanOrEqual(after - pausedAt, UInt64(ceil(sinceClose * 60)) + 1)

  }
}
