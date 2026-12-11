#![cfg(target_os = "macos")]

//! Automated runtime CI test for `LLP 1238.000` (`apple/row-raster/RowRasterShelf.swift` and
//! `RowRasterPainter.swift`): compiles the real Swift sources natively and verifies off-main
//! rendering, upright `.image` pixel orientation, rounded-corner clipping, `.aspectFit`
//! letterboxing, checked 16-byte aligned stride byte accounting, `maxBytes` hard cap,
//! worker-lifetime cancel accounting, `.alreadyInFlight` dedup, stale generation rejection,
//! and E10 `trimRestingTo`.

use exact_apple_tool::{root, Result};
use std::{fs, process::Command};

const RUNTIME_HARNESS_SWIFT: &str = r#"
import CoreGraphics
import CoreText
import Foundation

@main
struct RowRasterRuntimeTests {
  static func makeTopRedBottomGreenImage() -> CGImage {
    let w = 20
    let h = 20
    let cs = CGColorSpaceCreateDeviceRGB()
    let ctx = CGContext(
      data: nil,
      width: w,
      height: h,
      bitsPerComponent: 8,
      bytesPerRow: w * 4,
      space: cs,
      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
    )!
    // CoreGraphics bottom-left coordinates: y=10..20 is TOP, y=0..10 is BOTTOM.
    ctx.setFillColor(red: 1, green: 0, blue: 0, alpha: 1)
    ctx.fill(CGRect(x: 0, y: 10, width: w, height: 10))
    ctx.setFillColor(red: 0, green: 1, blue: 0, alpha: 1)
    ctx.fill(CGRect(x: 0, y: 0, width: w, height: 10))
    return ctx.makeImage()!
  }

  static func main() {
    // 1. Checked 16-byte aligned stride math (1170 * 4 = 4680 -> align16 = 4688; * 216 = 1,012,608).
    let iphoneRowKey = RowRasterKey(contentDigest: 1, envEpoch: 1, widthPx: 1170, heightPx: 216)
    precondition(
      iphoneRowKey.alignedByteCount == 1_012_608,
      "expected 1,012,608 B aligned stride for 1170x216, got \(String(describing: iphoneRowKey.alignedByteCount))"
    )
    precondition(
      RowRasterKey(contentDigest: 2, envEpoch: 1, widthPx: 0, heightPx: 100).alignedByteCount == nil,
      "zero-width tile must return nil alignedByteCount"
    )
    precondition(
      RowRasterKey(contentDigest: 3, envEpoch: 1, widthPx: Int32.max, heightPx: Int32.max)
        .alignedByteCount == nil,
      "overflowing dimensions must fail closed with nil"
    )

    // 2. Off-main rendering (!Thread.isMainThread) + upright .image orientation + rounded clip.
    let src = makeTopRedBottomGreenImage()
    let imgKey = RowRasterKey(contentDigest: 99, envEpoch: 1, widthPx: 100, heightPx: 100)
    let snap = RowRasterSnapshot(
      key: imgKey,
      sizePt: CGSize(width: 50, height: 50),
      scale: 2.0,
      isOpaque: false,
      items: [
        .image(
          rect: CGRect(x: 0, y: 0, width: 50, height: 50),
          cgImage: src,
          cornerRadius: 12,
          contentMode: .aspectFill
        )
      ]
    )
    var rendered: CGImage?
    let q = DispatchQueue(label: "exact.row_raster.runtime.test", qos: .userInitiated)
    let sem = DispatchSemaphore(value: 0)
    q.async {
      precondition(!Thread.isMainThread, "RowRasterPainter must run off the main thread")
      rendered = RowRasterPainter.render(snap)
      sem.signal()
    }
    sem.wait()
    guard let out = rendered, let data = out.dataProvider?.data, let ptr = CFDataGetBytePtr(data)
    else {
      fatalError("failed to render image tile")
    }
    let bpr = out.bytesPerRow
    // RowRasterPainter renders in native Apple GPU BGRA8 (byteOrder32Little + premultipliedFirst):
    // bytes in memory are [B, G, R, A].
    func pixel(_ x: Int, _ y: Int) -> (UInt8, UInt8, UInt8, UInt8) {
      let o = y * bpr + x * 4
      return (ptr[o + 2], ptr[o + 1], ptr[o], ptr[o + 3])
    }
    precondition(pixel(0, 0).3 == 0, "corner (0,0) must be transparent due to cornerRadius=12")
    let topCenter = pixel(50, 20)
    precondition(
      topCenter.0 > 240 && topCenter.1 < 15 && topCenter.3 > 240,
      "expected upright top RED, got \(topCenter)"
    )
    let botCenter = pixel(50, 80)
    precondition(
      botCenter.1 > 240 && botCenter.0 < 15 && botCenter.3 > 240,
      "expected upright bottom GREEN, got \(botCenter)"
    )

    // 3. .aspectFit letterboxing (2:1 blue image inside 50x50 box -> top strip transparent, middle blue).
    let wideCtx = CGContext(
      data: nil,
      width: 40,
      height: 20,
      bitsPerComponent: 8,
      bytesPerRow: 40 * 4,
      space: CGColorSpaceCreateDeviceRGB(),
      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
    )!
    wideCtx.setFillColor(red: 0, green: 0, blue: 1, alpha: 1)
    wideCtx.fill(CGRect(x: 0, y: 0, width: 40, height: 20))
    let wideImg = wideCtx.makeImage()!
    let fitSnap = RowRasterSnapshot(
      key: RowRasterKey(contentDigest: 100, envEpoch: 1, widthPx: 100, heightPx: 100),
      sizePt: CGSize(width: 50, height: 50),
      scale: 2.0,
      isOpaque: false,
      items: [
        .image(
          rect: CGRect(x: 0, y: 0, width: 50, height: 50),
          cgImage: wideImg,
          cornerRadius: 0,
          contentMode: .aspectFit
        )
      ]
    )
    var fitOut: CGImage?
    let sem2 = DispatchSemaphore(value: 0)
    q.async {
      precondition(!Thread.isMainThread)
      fitOut = RowRasterPainter.render(fitSnap)
      sem2.signal()
    }
    sem2.wait()
    guard let fitImg = fitOut, let fitData = fitImg.dataProvider?.data,
      let fitPtr = CFDataGetBytePtr(fitData)
    else { fatalError("failed to render aspectFit tile") }
    let fitBpr = fitImg.bytesPerRow
    func fitPixel(_ x: Int, _ y: Int) -> (UInt8, UInt8, UInt8, UInt8) {
      let o = y * fitBpr + x * 4
      return (fitPtr[o + 2], fitPtr[o + 1], fitPtr[o], fitPtr[o + 3])
    }
    precondition(fitPixel(50, 5).3 == 0, "expected aspectFit top letterbox transparent")
    let fitMid = fitPixel(50, 50)
    precondition(fitMid.2 > 240 && fitMid.3 > 240, "expected aspectFit center BLUE, got \(fitMid)")

    // 4. Strict byte cap (maxBytes), .alreadyInFlight dedup, worker-lifetime cancel accounting,
    //    stale generation drop, and E10 trimRestingTo.
    let tileBytes = imgKey.alignedByteCount! // 40,000 B (100x100 @ align16(400)=400)
    let shelf = RowRasterShelf(sessionId: 7, maxBytes: tileBytes * 2)
    guard case .admitted(let s1) = shelf.reserve(node: 1, nodeGeneration: 1, key: imgKey) else {
      fatalError("expected first reserve admitted")
    }
    precondition(shelf.reservedBytes == tileBytes && shelf.totalChargedBytes <= shelf.maxBytes)

    // Dedup while in-flight.
    let dup = shelf.reserve(node: 1, nodeGeneration: 1, key: imgKey)
    precondition(dup == .alreadyInFlight, "expected .alreadyInFlight, got \(dup)")
    precondition(shelf.inFlightCount == 1 && shelf.reservedBytes == tileBytes)

    // Second tile fills budget to exactly 2 * tileBytes.
    let k2 = RowRasterKey(contentDigest: 101, envEpoch: 1, widthPx: 100, heightPx: 100)
    guard case .admitted(let s2) = shelf.reserve(node: 2, nodeGeneration: 1, key: k2) else {
      fatalError("expected second reserve admitted")
    }
    precondition(shelf.totalChargedBytes == tileBytes * 2)

    // Third tile MUST be refused while two in-flight jobs hold the budget.
    let k3 = RowRasterKey(contentDigest: 102, envEpoch: 1, widthPx: 100, heightPx: 100)
    let r3 = shelf.reserve(node: 3, nodeGeneration: 1, key: k3)
    precondition(
      r3 == .refusedPinnedBudget || r3 == .refusedBudgetDuringScroll,
      "expected budget refusal when saturated, got \(r3)"
    )
    precondition(shelf.totalChargedBytes <= shelf.maxBytes)

    // Worker-lifetime cancel accounting: cancel s2 via advanceEnvironmentEpoch -> bytes stay
    // charged in reservedBytes until worker finishes!
    shelf.advanceEnvironmentEpoch()
    precondition(
      shelf.reservedBytes == tileBytes * 2,
      "cancelled in-flight workers must stay charged until finishWorker releases their CGContext"
    )
    let admittedCancelled = shelf.finishWorker(stamp: s2, image: out, currentNodeGeneration: 1)
    precondition(!admittedCancelled, "cancelled worker must not enter resident shelf")
    precondition(shelf.reservedBytes == tileBytes && shelf.cachedCount == 0)

    // Stale generation drop on s1 releases its reservation cleanly.
    let admittedStale = shelf.finishWorker(stamp: s1, image: out, currentNodeGeneration: 99)
    precondition(!admittedStale, "stale generation must be dropped")
    precondition(shelf.reservedBytes == 0 && shelf.residentBytes == 0)

    // Fresh admit on current envEpoch, finish -> enters resident shelf, then verify E10 trimRestingTo.
    let k4 = RowRasterKey(contentDigest: 104, envEpoch: shelf.envEpoch, widthPx: 100, heightPx: 100)
    guard case .admitted(let s4) = shelf.reserve(node: 4, nodeGeneration: 1, key: k4) else {
      fatalError("expected k4 admitted after reservations released")
    }
    precondition(shelf.finishWorker(stamp: s4, image: out, currentNodeGeneration: 1))
    precondition(shelf.cachedCount == 1 && shelf.residentBytes == tileBytes)

    shelf.isScrolling = true
    shelf.trimRestingTo(targetBytes: 0)
    precondition(shelf.cachedCount == 1, "E10: trimRestingTo must be a no-op while scrolling")

    shelf.isScrolling = false
    shelf.trimRestingTo(targetBytes: 0)
    precondition(
      shelf.cachedCount == 0 && shelf.residentBytes == 0,
      "resting trim must reclaim unpinned tiles"
    )

    // 4. Monospace font rendering and RowRasterRenderCache key separation between sans and monospace.
    let fontCache = RowRasterRenderCache()
    let sansStyle = RowRasterTextStyle(weight: 400, monospace: false)
    let monoStyle = RowRasterTextStyle(weight: 400, monospace: true)
    guard let sansFont = fontCache.font(size: 16, style: sansStyle),
      let monoFont = fontCache.font(size: 16, style: monoStyle)
    else {
      fatalError("expected both sans and monospace CTFonts")
    }
    precondition(
      (CTFontCopyPostScriptName(sansFont) as String)
        != (CTFontCopyPostScriptName(monoFont) as String),
      "sans and monospace styles must resolve distinct cached fonts"
    )
    let monoSnap = RowRasterSnapshot(
      key: RowRasterKey(contentDigest: 105, envEpoch: 1, widthPx: 200, heightPx: 60),
      sizePt: CGSize(width: 100, height: 30),
      scale: 2.0,
      isOpaque: false,
      items: [
        .styledText(
          rect: CGRect(x: 0, y: 0, width: 100, height: 30),
          text: "012345",
          fontSize: 16,
          style: monoStyle,
          color: RowRasterRGBA(r: 1, g: 1, b: 1, a: 1)
        )
      ]
    )
    precondition(
      RowRasterPainter.render(monoSnap, cache: fontCache) != nil,
      "monospace styled text must render cleanly"
    )

    // 5. WhiteSpace modes 0 (normal), 1 (pre-wrap), 3 (pre-line), and 4 (pre) pixel parity:
    //    - `normal` collapses spaces & newlines into a single line;
    //    - `pre-line` preserves explicit `\n` breaks while collapsing multiple spaces to one;
    //    - `pre-wrap` preserves spaces and `\n` and soft-wraps long lines;
    //    - `pre` preserves spaces and `\n` without soft-wrapping long lines.
    func countLitRows(_ img: CGImage, yRange: Range<Int>) -> Int {
      guard let data = img.dataProvider?.data, let ptr = CFDataGetBytePtr(data) else { return 0 }
      let bpr = img.bytesPerRow
      var lit = 0
      for y in yRange where y < img.height {
        var rowHasInk = false
        for x in 0..<img.width {
          if ptr[y * bpr + x * 4 + 3] > 20 {
            rowHasInk = true
            break
          }
        }
        if rowHasInk { lit += 1 }
      }
      return lit
    }
    func maxInkX(_ img: CGImage) -> Int {
      guard let data = img.dataProvider?.data, let ptr = CFDataGetBytePtr(data) else { return 0 }
      let bpr = img.bytesPerRow
      var hi = 0
      for y in 0..<img.height {
        for x in 0..<img.width where ptr[y * bpr + x * 4 + 3] > 20 {
          if x > hi { hi = x }
        }
      }
      return hi
    }
    func renderText(_ text: String, whiteSpace: UInt8, widthPt: CGFloat, heightPt: CGFloat) -> CGImage {
      let s = RowRasterSnapshot(
        key: RowRasterKey(
          contentDigest: UInt64(whiteSpace) + 200, envEpoch: 1,
          widthPx: Int32(widthPt), heightPx: Int32(heightPt)),
        sizePt: CGSize(width: widthPt, height: heightPt),
        scale: 1.0,
        isOpaque: false,
        items: [
          .styledText(
            rect: CGRect(x: 0, y: 0, width: widthPt, height: heightPt),
            text: text,
            fontSize: 16,
            style: RowRasterTextStyle(weight: 400, whiteSpace: whiteSpace),
            color: RowRasterRGBA(r: 1, g: 1, b: 1, a: 1)
          )
        ]
      )
      guard let img = RowRasterPainter.render(s, cache: fontCache) else {
        fatalError("failed to render whiteSpace=\(whiteSpace)")
      }
      return img
    }
    // `normal` collapses CRLF + spaces onto 1 line; `pre-line` splits onto 2 lines AND collapses spaces.
    let normalImg = renderText("A      B\r\nC", whiteSpace: 0, widthPt: 260, heightPt: 60)
    let preLineImg = renderText("A      B\r\nC", whiteSpace: 3, widthPt: 260, heightPt: 60)
    let preWrapSpaces = renderText("A      B", whiteSpace: 1, widthPt: 260, heightPt: 40)
    let preLineSpaces = renderText("A      B", whiteSpace: 3, widthPt: 260, heightPt: 40)
    precondition(
      countLitRows(normalImg, yRange: 24..<58) == 0,
      "normal whitespace must collapse CRLF onto the first line"
    )
    precondition(
      countLitRows(preLineImg, yRange: 20..<58) > 0,
      "pre-line must preserve explicit CRLF line break onto second line"
    )
    precondition(
      maxInkX(preWrapSpaces) > maxInkX(preLineSpaces) + 12,
      "pre-wrap must preserve repeated spaces while pre-line collapses them (preWrap=\(maxInkX(preWrapSpaces)) preLine=\(maxInkX(preLineSpaces)))"
    )
    // Long unwrapped line in a narrow 60pt box: `pre-wrap` wraps onto line 2; `pre` clips on line 1.
    let preWrapLong = renderText("alpha beta gamma delta", whiteSpace: 1, widthPt: 60, heightPt: 80)
    let preLong = renderText("alpha beta gamma delta", whiteSpace: 4, widthPt: 60, heightPt: 80)
    precondition(
      countLitRows(preWrapLong, yRange: 22..<78) > 0,
      "pre-wrap must wrap long lines in narrow box"
    )
    precondition(
      countLitRows(preLong, yRange: 22..<78) == 0,
      "pre must not soft-wrap long lines"
    )
    // CRLF in `pre` and `pre-wrap` must split onto 2 lines (Swift treats `\r\n` as one Character).
    let preCrlf = renderText("A\r\nB", whiteSpace: 4, widthPt: 200, heightPt: 60)
    let preWrapCrlf = renderText("A\r\nB", whiteSpace: 1, widthPt: 200, heightPt: 60)
    precondition(
      countLitRows(preCrlf, yRange: 20..<58) > 0,
      "pre must normalize CRLF and draw the second line"
    )
    precondition(
      countLitRows(preWrapCrlf, yRange: 20..<58) > 0,
      "pre-wrap must normalize CRLF and draw the second line"
    )
    // Clamped `pre` hiding a second line must draw an ellipsis even when line 1 fits inside width.
    func renderPreClamped(_ text: String, ellipsis: Bool) -> CGImage {
      let s = RowRasterSnapshot(
        key: RowRasterKey(
          contentDigest: ellipsis ? 301 : 302, envEpoch: 1, widthPx: 200, heightPx: 40),
        sizePt: CGSize(width: 200, height: 40),
        scale: 1.0,
        isOpaque: false,
        items: [
          .styledText(
            rect: CGRect(x: 0, y: 0, width: 200, height: 40),
            text: text,
            fontSize: 16,
            style: RowRasterTextStyle(weight: 400, clamp: 1, ellipsis: ellipsis, whiteSpace: 4),
            color: RowRasterRGBA(r: 1, g: 1, b: 1, a: 1)
          )
        ]
      )
      return RowRasterPainter.render(s, cache: fontCache)!
    }
    let prePlain = renderPreClamped("short\nmore", ellipsis: false)
    let preEllip = renderPreClamped("short\nmore", ellipsis: true)
    precondition(
      maxInkX(preEllip) > maxInkX(prePlain) + 4,
      "clamped pre hiding later lines must append an ellipsis even when line 1 fits (ellip=\(maxInkX(preEllip)) plain=\(maxInkX(prePlain)))"
    )

    print("ROW_RASTER_RUNTIME_TESTS_PASSED")
  }
}
"#;

#[test]
fn row_raster_shelf_and_painter_runtime_invariants_hold() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let main_swift = tmp.path().join("RowRasterRuntimeTests.swift");
    let bin = tmp.path().join("row_raster_runtime_tests");
    fs::write(&main_swift, RUNTIME_HARNESS_SWIFT).map_err(|e| e.to_string())?;

    let compile = Command::new("xcrun")
        .args([
            "swiftc",
            "-O",
            "-parse-as-library",
            root()
                .join("apple/row-raster/RowRasterShelf.swift")
                .to_str()
                .unwrap(),
            root()
                .join("apple/row-raster/RowRasterPainter.swift")
                .to_str()
                .unwrap(),
            main_swift.to_str().unwrap(),
            "-o",
            bin.to_str().unwrap(),
        ])
        .output()
        .map_err(|e| e.to_string())?;
    assert!(
        compile.status.success(),
        "swiftc failed compiling row-raster runtime tests:\n{}",
        String::from_utf8_lossy(&compile.stderr)
    );

    let run = Command::new(&bin).output().map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        run.status.success(),
        "row-raster runtime tests failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.contains("ROW_RASTER_RUNTIME_TESTS_PASSED"),
        "missing pass sentinel:\n{stdout}"
    );
    Ok(())
}
