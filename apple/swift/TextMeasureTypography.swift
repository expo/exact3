import UIKit

final class TextMeasurementResources {
  private struct Style: Hashable {
    let font: MeasurementFont, height: CGFloat?, alignment: UInt32, mode: NSLineBreakMode
    let spacing: Float, direction: UInt32
  }
  private var attributes: [Style: [NSAttributedString.Key: Any]] = [:]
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
    let settings = paragraphSettings(p.clamp, p.overflow, p.whitespace)
    let rtl = p.direction == SceneKernelDirection.rtl.rawValue
    if runs.count == 1 && runs[0].style.spacing == 0 && !rtl {
      let text = measurementText(runs[0], bytes)
      if !text.isEmpty && !text.contains("\n") && !text.contains("\t")
        && isCleanParagraph(text, SceneKernelWhiteSpace(rawValue: p.whitespace)!)
      {
        let font = resolveFont(runs[0].style)
        let s = (text as NSString).size(withAttributes: [.font: font])
        if (height.map { (s.height / $0).rounded() <= 1 } ?? true)
          && (!width.isFinite || ceil(s.width) <= CGFloat(width))
        {
          let base = font.ascender + (height.map { ($0 - font.ascender + font.descender) / 2 } ?? 0)
          return ExactSceneMetrics(
            width: Float(ceil(s.width)), height: Float(ceil(height ?? s.height)),
            baseline: Float(base))
        }
      }
    }
    func buildRun(_ run: ExactSceneMeasureRun) -> NSAttributedString {
      let font = resolveFont(run.style)
      baseline = max(
        baseline, font.ascender + (height.map { ($0 - font.ascender + font.descender) / 2 } ?? 0))
      let style = Style(
        font: MeasurementFont(run.style), height: height, alignment: p.alignment,
        mode: settings.1, spacing: run.style.spacing, direction: p.direction)
      let values =
        attributes[style]
        ?? {
          let built = lineAttributes(
            font, height, textAlignment(p.alignment), settings.1, CGFloat(run.style.spacing),
            rtl ? .rightToLeft : .leftToRight)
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
    let final = paragraphText(content, p.whitespace)
    if settings.0 == 0 && settings.1 == .byWordWrapping && runs.count == 1
      && runs[0].style.spacing == 0 && !rtl
    {
      let box = CGSize(
        width: width.isFinite ? CGFloat(width) : .greatestFiniteMagnitude,
        height: .greatestFiniteMagnitude)
      let m = final.boundingRect(
        with: box, options: [.usesLineFragmentOrigin, .usesFontLeading], context: nil
      ).size
      let h =
        height.flatMap { m.height > 0 ? $0 * max(1, (m.height / $0).rounded()) : nil } ?? m.height
      return ExactSceneMetrics(
        width: Float(ceil(m.width)), height: Float(ceil(h)), baseline: Float(baseline))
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
    return ExactSceneMetrics(
      width: Float(ceil(measured.width)), height: Float(ceil(measured.height)),
      baseline: Float(baseline))
  }
}
func resolveMeasurementFont(_ base: UIFont, _ slant: UInt32, _ numeric: UInt32, _: CGFloat)
  -> UIFont
{
  typographyFont(base, slant, numeric)
}
