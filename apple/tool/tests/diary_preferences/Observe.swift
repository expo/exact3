import XCTest

final class Observe: XCTestCase {
  func testLinksCommitPreferencesAcrossLaunch() throws {
    let app = XCUIApplication(bundleIdentifier: "PRODUCT_IDENTIFIER")
    let scheme = "exact-diary-preferences"
    func visible(_ text: String) -> Bool { app.staticTexts[text].waitForExistence(timeout: 12) }
    app.launch()
    XCTAssertTrue(visible("Status"), app.debugDescription)
    let input = app.textFields["Filter"]
    let sample = app.switches["Accent sample"]
    XCTAssertTrue(input.exists, app.debugDescription)
    func hasTint(_ red: Int, _ green: Int, _ blue: Int) -> Bool {
      guard sample.exists, let image = sample.screenshot().image.cgImage else { return false }
      let width = image.width
      let height = image.height
      var bytes = [UInt8](repeating: 0, count: 4 * width * height)
      return bytes.withUnsafeMutableBytes { pixels in
        guard let space = CGColorSpace(name: CGColorSpace.sRGB),
          let context = CGContext(
            data: pixels.baseAddress, width: width, height: height,
            bitsPerComponent: 8, bytesPerRow: 4 * width, space: space,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return false }
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        return stride(from: 0, to: pixels.count, by: 4).contains { i in
          abs(Int(pixels[i]) - red) <= 12 && abs(Int(pixels[i + 1]) - green) <= 12
            && abs(Int(pixels[i + 2]) - blue) <= 12
        }
      }
    }
    XCTAssertTrue(hasTint(20, 100, 40), "The on track should start green")
    input.tap()
    input.typeText("x")
    XCTAssertTrue(hasTint(172, 48, 133), "Editing the field should turn the on track purple")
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
