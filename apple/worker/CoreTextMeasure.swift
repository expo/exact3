import CoreGraphics
import CoreText
import Foundation
import ObjectiveC

/// Pure session-owned off-main CoreText measurer (`LLP 1250.001` D1, `P11`, `P12`).
/// Zero UIKit view calls (`UILabel`), zero `DispatchQueue.main.sync`, zero global mutable state.
/// Each worker session allocates its own instance and owns it exclusively on `exact.engine`.
final class WorkerCoreTextMeasurer {
  private struct FontKey: Hashable {
    let size: UInt32, weight: UInt32, slant: UInt32, family: UInt32, numeric: UInt32
  }
  private struct CacheKey: Hashable {
    let text: String
    let font: FontKey
    let widthBits: UInt32
    let lineHeightBits: UInt32
    let clamp: UInt32
    let spacingBits: UInt32
    let whitespace: UInt32
    let alignment: UInt32
    let direction: UInt32
  }
  private var fonts: [FontKey: CTFont] = [:]
  private var metricsCache: [CacheKey: ExactSceneMetrics] = [:]
  private var asciiWidths: [FontKey: (lineHeight: CGFloat, ascent: CGFloat, widths: [CGFloat])] =
    [:]

  func resolveFont(_ style: ExactSceneResolvedStyle) -> CTFont {
    let key = FontKey(
      size: style.size.bitPattern, weight: style.weight, slant: style.slant,
      family: style.family, numeric: style.numeric)
    if let hit = fonts[key] { return hit }
    let points = CGFloat(style.size)
    if style.family >= 3,
      let custom = resolveWorkerCustomFontHook(
        self, style.family, points, style.weight, style.slant)
    {
      var resolved = custom
      if style.numeric == 1 {
        let feat: [[CFString: Any]] = [
          [kCTFontFeatureTypeIdentifierKey: 6, kCTFontFeatureSelectorIdentifierKey: 0]
        ]
        let desc = CTFontDescriptorCreateWithAttributes(
          [kCTFontFeatureSettingsAttribute: feat] as CFDictionary)
        resolved = CTFontCreateCopyWithAttributes(custom, points, nil, desc)
      }
      if fonts.count >= 64 { fonts.removeAll(keepingCapacity: true) }
      fonts[key] = resolved
      return resolved
    }
    let wTrait = cssWeightTrait(style.weight)
    let base: CTFont
    if style.family == 5 || style.family == 6 {
      base =
        CTFontCreateUIFontForLanguage(.userFixedPitch, points, nil)
        ?? CTFontCreateUIFontForLanguage(.system, points, nil)!
    } else {
      base = CTFontCreateUIFontForLanguage(.system, points, nil)!
    }
    var resolved = base
    var traits: [CFString: Any] = [:]
    if wTrait != 0 { traits[kCTFontWeightTrait] = wTrait }
    if style.slant == 1 {
      traits[kCTFontSymbolicTrait] = CTFontSymbolicTraits.traitItalic.rawValue
    }
    var attrs: [CFString: Any] = [:]
    if !traits.isEmpty { attrs[kCTFontTraitsAttribute] = traits }
    if style.numeric == 1 {
      let feat: [[CFString: Any]] = [
        [kCTFontFeatureTypeIdentifierKey: 6, kCTFontFeatureSelectorIdentifierKey: 0]
      ]
      attrs[kCTFontFeatureSettingsAttribute] = feat
    }
    if !attrs.isEmpty {
      let desc = CTFontDescriptorCreateWithAttributes(attrs as CFDictionary)
      resolved = CTFontCreateCopyWithAttributes(base, points, nil, desc)
    }
    if fonts.count >= 64 { fonts.removeAll(keepingCapacity: true) }
    fonts[key] = resolved
    return resolved
  }

  private func cssWeightTrait(_ css: UInt32) -> CGFloat {
    if css == 0 || css == 400 { return 0.0 }
    let stops: [CGFloat] = [-0.8, -0.6, -0.4, 0.0, 0.23, 0.3, 0.4, 0.56, 0.62]
    let p = min(8.0, max(0.0, CGFloat(css) / 100.0 - 1.0))
    let lo = Int(p)
    let hi = min(8, lo + 1)
    return stops[lo] + (stops[hi] - stops[lo]) * (p - CGFloat(lo))
  }

  private static let whiteSpacePreWrap: UInt32 = 1
  private static let whiteSpaceNoWrap: UInt32 = 2
  private static let whiteSpacePreLine: UInt32 = 3
  private static let whiteSpacePre: UInt32 = 4

  private func normalizeWhitespace(_ text: String, _ whitespace: UInt32) -> String {
    guard !text.isEmpty else { return "" }
    // Matches `kernel/tables/schema.json` WhiteSpace: 0=normal, 1=pre-wrap, 2=nowrap, 3=pre-line, 4=pre.
    if whitespace == Self.whiteSpacePreWrap || whitespace == Self.whiteSpacePre {
      return text.contains("\r")
        ? text.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(
          of: "\r", with: "\n")
        : text
    }
    // Fast check: already clean ASCII / UTF-8 without collapsing needed.
    var needsCollapse = false
    var prevSpace = true
    for u in text.utf16 {
      if u == 0x20 {
        if prevSpace {
          needsCollapse = true
          break
        }
        prevSpace = true
      } else if u == 0x0A {
        if whitespace != Self.whiteSpacePreLine || prevSpace {
          needsCollapse = true
          break
        }
        prevSpace = true
      } else if u == 0x09 || u == 0x0C || u == 0x0D {
        needsCollapse = true
        break
      } else {
        prevSpace = false
      }
    }
    if !needsCollapse && !prevSpace { return text }
    var out = ""
    out.reserveCapacity(text.utf8.count)
    var inSpace = false
    for ch in text {
      if ch == "\r" { continue }
      if ch == "\n" {
        if whitespace == Self.whiteSpacePreLine {
          if out.last == " " { out.removeLast() }
          out.append("\n")
          inSpace = true
        } else {
          if !inSpace && !out.isEmpty {
            out.append(" ")
            inSpace = true
          }
        }
      } else if ch == " " || ch == "\t" || ch == "\u{000C}" {
        if !inSpace && !out.isEmpty {
          out.append(" ")
          inSpace = true
        }
      } else {
        out.append(ch)
        inSpace = false
      }
    }
    if out.last == " " { out.removeLast() }
    return out
  }

  func measure(
    _ runs: UnsafeBufferPointer<ExactSceneMeasureRun>,
    _ paragraph: ExactSceneMeasureParagraph,
    _ bytes: UnsafeBufferPointer<UInt8>,
    _ offer: Float
  ) -> ExactSceneMetrics {
    let width: Float = offer == 0 ? .infinity : offer
    guard !runs.isEmpty else { return ExactSceneMetrics(width: 0, height: 0, baseline: 0) }
    let fixedLH: CGFloat? =
      paragraph.strut.line_height_set == 0 ? nil : CGFloat(paragraph.strut.line_height)
    let nowrap = paragraph.whitespace == Self.whiteSpaceNoWrap
    let preserveNoWrap = paragraph.whitespace == Self.whiteSpacePre
    let clamp = nowrap ? 1 : Int(paragraph.clamp)
    let measureWidth: Float = preserveNoWrap ? .infinity : width

    // Fast single-run cached path (covers >99.9% of list row text).
    if runs.count == 1 {
      let run = runs[0]
      let start = Int(run.text_offset)
      let len = Int(run.text_count)
      guard len > 0, start >= 0, start + len <= bytes.count else {
        return ExactSceneMetrics(width: 0, height: 0, baseline: 0)
      }
      let rawText = String(
        decoding: UnsafeBufferPointer(rebasing: bytes[start..<(start + len)]), as: UTF8.self)
      let text = normalizeWhitespace(rawText, paragraph.whitespace)
      guard !text.isEmpty else { return ExactSceneMetrics(width: 0, height: 0, baseline: 0) }
      let fontKey = FontKey(
        size: run.style.size.bitPattern, weight: run.style.weight, slant: run.style.slant,
        family: run.style.family, numeric: run.style.numeric)
      let cacheKey = CacheKey(
        text: text, font: fontKey, widthBits: width.bitPattern,
        lineHeightBits: Float(fixedLH ?? -1).bitPattern, clamp: UInt32(clamp),
        spacingBits: run.style.spacing.bitPattern, whitespace: paragraph.whitespace,
        alignment: paragraph.alignment, direction: paragraph.direction)
      if let hit = metricsCache[cacheKey] { return hit }

      let ctFont = resolveFont(run.style)
      let ascent = CTFontGetAscent(ctFont)
      let descent = CTFontGetDescent(ctFont)
      let leading = CTFontGetLeading(ctFont)
      let naturalLH = ceil(ascent + descent + leading)
      let baselineShift = fixedLH.map { ($0 - ascent - descent) * 0.5 } ?? 0
      let baseAscender = ascent + baselineShift

      var attrs: [CFString: Any] = [kCTFontAttributeName: ctFont]
      if run.style.spacing != 0 {
        attrs[kCTKernAttributeName] = CGFloat(run.style.spacing)
      }
      let result: ExactSceneMetrics
      // Single-line CTLine fast path when no embedded newline and either nowrap, clamp==1, or fits in width.
      if !text.contains("\n") {
        let attrStr = CFAttributedStringCreate(
          kCFAllocatorDefault, text as CFString, attrs as CFDictionary)!
        let line = CTLineCreateWithAttributedString(attrStr)
        let lineW = CGFloat(CTLineGetTypographicBounds(line, nil, nil, nil))
        if clamp == 1 || !measureWidth.isFinite || ceil(lineW) <= CGFloat(measureWidth) {
          let h = Float(ceil(fixedLH ?? naturalLH))
          let w = Float(ceil(width.isFinite ? min(lineW, CGFloat(width)) : lineW))
          result = ExactSceneMetrics(
            width: w, height: h, baseline: clampBaseline(baseAscender, height: h))
          storeCache(cacheKey, result)
          return result
        }
      }
      // Multi-line CoreText framesetter path (pure off-main, handles clamp & fixed lineHeight).
      result = measureMultilineCoreText(
        text: text, font: ctFont, attrs: attrs, width: measureWidth, clamp: clamp, fixedLH: fixedLH,
        naturalLH: naturalLH, baseAscender: baseAscender)
      storeCache(cacheKey, result)
      return result
    }

    // Multi-run fallback using pure CoreText CTFramesetter.
    let combined = CFAttributedStringCreateMutable(kCFAllocatorDefault, 0)!
    var maxAscender: CGFloat = 0
    var maxNaturalLH: CGFloat = 0
    for run in runs {
      let start = Int(run.text_offset)
      let len = Int(run.text_count)
      guard len > 0, start >= 0, start + len <= bytes.count else { continue }
      let rawText = String(
        decoding: UnsafeBufferPointer(rebasing: bytes[start..<(start + len)]), as: UTF8.self)
      let ctFont = resolveFont(run.style)
      let a = CTFontGetAscent(ctFont)
      let d = CTFontGetDescent(ctFont)
      let l = CTFontGetLeading(ctFont)
      maxNaturalLH = max(maxNaturalLH, ceil(a + d + l))
      maxAscender = max(maxAscender, a + (fixedLH.map { ($0 - a - d) * 0.5 } ?? 0))
      var attrs: [CFString: Any] = [kCTFontAttributeName: ctFont]
      if run.style.spacing != 0 { attrs[kCTKernAttributeName] = CGFloat(run.style.spacing) }
      let part = CFAttributedStringCreate(
        kCFAllocatorDefault, rawText as CFString, attrs as CFDictionary)!
      CFAttributedStringReplaceAttributedString(
        combined, CFRange(location: CFAttributedStringGetLength(combined), length: 0), part)
    }
    return measureMultilineAttr(
      combined: combined, width: measureWidth, clamp: clamp, fixedLH: fixedLH,
      naturalLH: maxNaturalLH, baseAscender: maxAscender)
  }

  private func measureMultilineCoreText(
    text: String, font: CTFont, attrs: [CFString: Any], width: Float, clamp: Int,
    fixedLH: CGFloat?, naturalLH: CGFloat, baseAscender: CGFloat
  ) -> ExactSceneMetrics {
    var fullAttrs = attrs
    if let lh = fixedLH {
      var minLH = lh
      var maxLH = lh
      let para = withUnsafePointer(to: &minLH) { minPtr in
        withUnsafePointer(to: &maxLH) { maxPtr in
          let settings = [
            CTParagraphStyleSetting(
              spec: .minimumLineHeight, valueSize: MemoryLayout<CGFloat>.size, value: minPtr),
            CTParagraphStyleSetting(
              spec: .maximumLineHeight, valueSize: MemoryLayout<CGFloat>.size, value: maxPtr),
          ]
          return CTParagraphStyleCreate(settings, settings.count)
        }
      }
      fullAttrs[kCTParagraphStyleAttributeName] = para
    }
    let attrStr = CFAttributedStringCreate(
      kCFAllocatorDefault, text as CFString, fullAttrs as CFDictionary)!
    return measureMultilineAttr(
      combined: attrStr, width: width, clamp: clamp, fixedLH: fixedLH, naturalLH: naturalLH,
      baseAscender: baseAscender)
  }

  private func measureMultilineAttr(
    combined: CFAttributedString, width: Float, clamp: Int, fixedLH: CGFloat?,
    naturalLH: CGFloat, baseAscender: CGFloat
  ) -> ExactSceneMetrics {
    let framesetter = CTFramesetterCreateWithAttributedString(combined)
    let maxW: CGFloat = width.isFinite ? CGFloat(width) : 1_000_000.0
    if clamp == 0 {
      let fit = CTFramesetterSuggestFrameSizeWithConstraints(
        framesetter, CFRange(location: 0, length: 0), nil,
        CGSize(width: maxW, height: .greatestFiniteMagnitude), nil)
      let rawH =
        fixedLH.flatMap {
          $0 > 0 && fit.height > 0 ? $0 * max(1, (fit.height / $0).rounded()) : nil
        } ?? fit.height
      let mh = Float(ceil(rawH))
      return ExactSceneMetrics(
        width: Float(ceil(fit.width)), height: mh,
        baseline: clampBaseline(baseAscender, height: mh))
    }
    let path = CGPath(rect: CGRect(x: 0, y: 0, width: maxW, height: 100_000.0), transform: nil)
    let frame = CTFramesetterCreateFrame(framesetter, CFRange(location: 0, length: 0), path, nil)
    let lines = CTFrameGetLines(frame) as! [CTLine]
    let n = min(clamp, lines.count)
    guard n > 0 else { return ExactSceneMetrics(width: 0, height: 0, baseline: 0) }
    var maxLineW: CGFloat = 0
    var totalH: CGFloat = 0
    for i in 0..<n {
      var a: CGFloat = 0
      var d: CGFloat = 0
      var l: CGFloat = 0
      let lw = CGFloat(CTLineGetTypographicBounds(lines[i], &a, &d, &l))
      maxLineW = max(maxLineW, lw)
      totalH += fixedLH ?? ceil(a + d + l)
    }
    let mh = Float(ceil(totalH > 0 ? totalH : naturalLH * CGFloat(n)))
    return ExactSceneMetrics(
      width: Float(ceil(min(maxLineW, maxW))), height: mh,
      baseline: clampBaseline(baseAscender, height: mh))
  }

  private func storeCache(_ key: CacheKey, _ val: ExactSceneMetrics) {
    if metricsCache.count >= 4_096 { metricsCache.removeAll(keepingCapacity: true) }
    metricsCache[key] = val
  }
}

/// Session-owned off-main worker host bridge (`LLP 1250.001` D1/D3, `P2`, `P12`).
/// Attached to `SessionView` via associated object; installs a GCD main-queue wake callback
/// that triggers `SessionView.take()` whenever the worker publishes a new revision.
private final class WorkerHostAssocKey {
  static let token = WorkerHostAssocKey()
}

final class WorkerSessionHost {
  private weak var owner: SessionView?
  private let wakeBox: Unmanaged<WorkerWakeTarget>

  private final class WorkerWakeTarget {
    weak var host: WorkerSessionHost?
    weak var view: SessionView?
    init(_ view: SessionView) { self.view = view }
  }

  init(owner: SessionView, rawSession: UnsafeMutableRawPointer) {
    self.owner = owner
    let target = WorkerWakeTarget(owner)
    self.wakeBox = Unmanaged.passRetained(target)
    target.host = self
    let ctx = self.wakeBox.toOpaque()
    exact_worker_set_wake(
      rawSession,
      ctx,
      { rawCtx in
        guard let rawCtx else { return }
        // Retain target for the async dispatch block so teardown cannot UAF.
        let retained = Unmanaged<WorkerWakeTarget>.fromOpaque(rawCtx).retain()
        DispatchQueue.main.async {
          let target = retained.takeRetainedValue()
          // The same view can acquire a different session before this wake runs.
          guard target.host != nil else { return }
          target.view?.take()
        }
      },
      { rawCtx in
        guard let rawCtx else { return }
        Unmanaged<WorkerWakeTarget>.fromOpaque(rawCtx).release()
      }
    )
  }

  private static func assocKey() -> UnsafeRawPointer {
    UnsafeRawPointer(Unmanaged.passUnretained(WorkerHostAssocKey.token).toOpaque())
  }

  static func attach(to view: SessionView, session: UnsafeMutableRawPointer) {
    let host = WorkerSessionHost(owner: view, rawSession: session)
    objc_setAssociatedObject(view, assocKey(), host, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }

  static func detach(from view: SessionView) {
    objc_setAssociatedObject(view, assocKey(), nil, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }
}

/// C-callable constructors/destructors/measurer for session-owned off-main CoreText (`P12`).
func createWorkerCoreTextContext() -> UnsafeMutableRawPointer? {
  Unmanaged.passRetained(WorkerCoreTextMeasurer()).toOpaque()
}

func dropWorkerCoreTextContext(_ raw: UnsafeMutableRawPointer?) {
  guard let raw else { return }
  Unmanaged<WorkerCoreTextMeasurer>.fromOpaque(raw).release()
}

func measureWorkerCoreText(
  _ ctx: UnsafeMutableRawPointer?,
  _ runs: UnsafePointer<ExactSceneMeasureRun>?, _ count: Int,
  _ paragraph: UnsafePointer<ExactSceneMeasureParagraph>?,
  _ bytes: UnsafePointer<UInt8>?, _ byteCount: Int,
  _ width: Float, _ output: UnsafeMutablePointer<ExactSceneMetrics>?
) {
  guard let ctx, let runs, let paragraph, let bytes, let output else { return }
  let measurer = Unmanaged<WorkerCoreTextMeasurer>.fromOpaque(ctx).takeUnretainedValue()
  let styles = UnsafeBufferPointer(start: runs, count: count)
  let arena = UnsafeBufferPointer(start: bytes, count: byteCount)
  output.pointee = measurer.measure(styles, paragraph.pointee, arena, width)
}
@inline(__always) private func resolveWorkerCustomFontHook<T: AnyObject>(
  _: T, _: UInt32, _: CGFloat, _: UInt32, _: UInt32
) -> CTFont? { nil }
