import CoreText
import UIKit

// Precomputed single-character advances for non-kerning tabular-nums ASCII measurement.
// Populated via NSString.size so OpenType tabular figures and optical tracking match
// `(text as NSString).size(withAttributes: [.font: font])` bit-for-bit.
// Space is excluded because SF Pro Display kerns `. ` and `, ` at 20 pt and above.
final class AsciiGlyphTable {
  private static let bytes: [UInt8] = Array("0123456789.,+-:%$".utf8)
  let lineHeight: CGFloat
  let advances: [CGFloat]

  init(_ font: UIFont) {
    let ctFont = font as CTFont
    var chars = Self.bytes.map { UniChar($0) }
    var glyphs = [CGGlyph](repeating: 0, count: chars.count)
    CTFontGetGlyphsForCharacters(ctFont, &chars, &glyphs, chars.count)
    let attrs: [NSAttributedString.Key: Any] = [.font: font]
    let baseHeight = ("0" as NSString).size(withAttributes: attrs).height
    lineHeight = baseHeight
    var adv = [CGFloat](repeating: .nan, count: 128)
    for i in 0..<Self.bytes.count where glyphs[i] != 0 {
      let code = Int(Self.bytes[i])
      let sz = (String(UnicodeScalar(code)!) as NSString).size(withAttributes: attrs)
      if sz.height == baseHeight { adv[code] = sz.width }
    }
    advances = adv
  }

  func measureWidth(_ bytes: UnsafeBufferPointer<UInt8>, start: Int, count: Int) -> CGFloat? {
    guard count > 0, start >= 0, start + count <= bytes.count else { return nil }
    var sum: CGFloat = 0
    for i in start..<(start + count) {
      let b = bytes[i]
      guard b < 128 else { return nil }
      let adv = advances[Int(b)]
      guard !adv.isNaN else { return nil }
      sum += adv
    }
    return sum
  }
}

final class TextMeasurementResources {
  private struct Style: Hashable {
    let font: MeasurementFont, height: CGFloat?, alignment: UInt32, mode: NSLineBreakMode
    let spacing: Float, direction: UInt32, useBounds: Bool, hyphenate: Bool
  }
  private var attributes: [Style: [NSAttributedString.Key: Any]] = [:]
  private var ascii: [UIFont: AsciiGlyphTable] = [:]
  private var configured: TypographyLabel?
  private var projection: UILabel?
  func measure(
    _ runs: UnsafeBufferPointer<ExactSceneMeasureRun>, _ p: ExactSceneMeasureParagraph,
    _ bytes: UnsafeBufferPointer<UInt8>, _ width: Float,
    _ resolveFont: (ExactSceneResolvedStyle) -> UIFont
  ) -> ExactSceneMetrics {
    var baseline: CGFloat = 0
    var height: CGFloat? = p.strut.line_height_set == 0 ? nil : CGFloat(p.strut.line_height)
    #if DEVELOPMENT
      if ProcessInfo.processInfo.arguments.contains("line-height-drawn-not-measured") {
        height = nil
      }
    #endif
    // Keep authored line boxes fractional through layout. Rounding each paragraph
    // before stacking it would move every following baseline.
    func fittedHeight(_ value: CGFloat) -> Float {
      if height != nil { return Float(value) }
      let scale = max(1, UITraitCollection.current.displayScale)
      return Float(ceil(value * scale) / scale)
    }
    let settings = paragraphSettings(p.clamp, p.overflow, p.whitespace)
    let rtl = p.direction == SceneKernelDirection.rtl.rawValue
    if runs.count == 1 && runs[0].style.spacing == 0 && !rtl {
      let run = runs[0]
      let start = Int(run.text_offset)
      let len = Int(run.text_count)
      if len > 0 && start + len <= bytes.count {
        let font = resolveFont(run.style)
        var size: CGSize?
        let fontKey = MeasurementFont(run.style, bytes)
        if run.style.numeric == SceneKernelFontVariantNumeric.tabularnums.rawValue
          && fontKey.usesPlainSystemFont
        {
          let tbl =
            ascii[font]
            ?? {
              let built = AsciiGlyphTable(font)
              if ascii.count == 64 { ascii.removeAll(keepingCapacity: true) }
              ascii[font] = built
              return built
            }()
          if let sum = tbl.measureWidth(bytes, start: start, count: len) {
            size = CGSize(width: sum, height: tbl.lineHeight)
          }
        }
        if size == nil {
          let text = measurementText(run, bytes)
          if !text.contains("\n") && !text.contains("\t")
            && isCleanParagraph(text, SceneKernelWhiteSpace(rawValue: p.whitespace)!)
          {
            size = (text as NSString).size(withAttributes: [.font: font])
          }
        }
        if let s = size,
          (height.map { (s.height / $0).rounded() <= 1 } ?? true)
            && (!width.isFinite || layoutAdvance(s.width) <= width)
        {
          let base = typographyBaseline(font, height)
          let h = fittedHeight(height ?? s.height)
          return ExactSceneMetrics(
            width: layoutAdvance(s.width), height: h,
            baseline: clampBaseline(base, height: h))
        }
      }
    }
    let hyphenate = p.hyphens == SceneKernelHyphens.auto.rawValue
    // Let the same label choose discretionary breaks in measurement and display.
    let useBounds =
      !hyphenate && settings.0 == 0 && settings.1 == .byWordWrapping && runs.count == 1
      && runs[0].style.spacing == 0 && !rtl
    func buildRun(_ run: ExactSceneMeasureRun) -> NSAttributedString {
      let font = resolveFont(run.style)
      baseline = max(baseline, typographyBaseline(font, height))
      let style = Style(
        font: MeasurementFont(run.style, bytes), height: height, alignment: p.alignment,
        mode: settings.1, spacing: run.style.spacing, direction: p.direction, useBounds: useBounds,
        hyphenate: hyphenate)
      let values =
        attributes[style]
        ?? {
          var built = lineAttributes(
            font, height, textAlignment(p.alignment), settings.1, CGFloat(run.style.spacing),
            rtl ? .rightToLeft : .leftToRight, hyphenate: hyphenate)
          // boundingRect shortens line fragments for a positive offset. The
          // baseline is measured separately. Keep UILabel's attributes intact.
          if useBounds, height != nil { built[.baselineOffset] = 0 }
          if attributes.count == 64 { attributes.removeAll(keepingCapacity: true) }
          attributes[style] = built
          return built
        }()
      return NSAttributedString(string: measurementText(run, bytes), attributes: values)
    }
    let content: NSAttributedString =
      runs.count == 1
      ? buildRun(runs[0])
      : runs.reduce(into: NSMutableAttributedString()) { $0.append(buildRun($1)) }
    let paragraph = paragraphText(content, p.whitespace)
    let final =
      p.whitespace == SceneKernelWhiteSpace.prewrap.rawValue
      ? prewrappedLayout(paragraph) : paragraph
    let minimum = width == 0 && width.sign == .minus
    let width = fittingWidth(width, final, p.wrap)
    if useBounds {
      let box = CGSize(
        width: width.isFinite ? CGFloat(width) : .greatestFiniteMagnitude,
        height: .greatestFiniteMagnitude)
      let m = final.boundingRect(
        with: box, options: [.usesLineFragmentOrigin, .usesFontLeading], context: nil
      ).size
      let h =
        height.flatMap { $0 > 0 && m.height > 0 ? $0 * max(1, (m.height / $0).rounded()) : nil }
        ?? m.height
      let mh = fittedHeight(h)
      // TextKit keeps the inline advance of preserved editor lines between physical pixels.
      let preservesWidth = minimum || p.whitespace == SceneKernelWhiteSpace.prewrap.rawValue
      return ExactSceneMetrics(
        width: preservesWidth ? layoutAdvance(m.width) : Float(ceil(m.width)), height: mh,
        baseline: clampBaseline(baseline, height: mh))
    }
    let label = configured ?? TypographyLabel()
    let measuring = projection ?? makeSizingLabel()
    (configured, projection, label.numberOfLines, label.lineBreakMode, label.attributedText) = (
      label, measuring, settings.0, settings.1, final
    )
    let measured = label.sizeThatFits(
      CGSize(width: CGFloat(width), height: .greatestFiniteMagnitude), projection: measuring)
    measuring.attributedText = nil
    label.attributedText = nil
    let mh = Float(measured.height)
    return ExactSceneMetrics(
      width: Float(ceil(measured.width)), height: mh,
      baseline: clampBaseline(baseline, height: mh))
  }
}
func resolveMeasurementFont(_ base: UIFont, _ slant: UInt32, _ numeric: UInt32, _: CGFloat)
  -> UIFont
{
  typographyFont(base, slant, numeric)
}
