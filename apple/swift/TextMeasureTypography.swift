import UIKit

final class TextMeasurementResources {
  private struct Style: Hashable {
    let font: MeasurementFont
    let height: CGFloat?
    let alignment: UInt32
    let mode: NSLineBreakMode
    let spacing: Float
    let direction: UInt32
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
    let label = configured ?? TypographyLabel()
    configured = label
    let measuring = projection ?? makeSizingLabel()
    projection = measuring
    let settings = paragraphSettings(p.clamp, p.overflow, p.whitespace)
    label.numberOfLines = settings.0
    label.lineBreakMode = settings.1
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
            p.direction == SceneKernelDirection.rtl.rawValue ? .rightToLeft : .leftToRight)
          if attributes.count == 64 { attributes.removeAll(keepingCapacity: true) }
          attributes[style] = built
          return built
        }()
      label.font = font
      return NSAttributedString(string: measurementText(run, bytes), attributes: values)
    }
    let content: NSAttributedString =
      runs.count == 1
      ? buildRun(runs[0])
      : runs.reduce(into: NSMutableAttributedString()) { $0.append(buildRun($1)) }
    label.attributedText = paragraphText(content, p.whitespace)
    let measured = label.sizeThatFits(
      CGSize(width: CGFloat(width), height: .greatestFiniteMagnitude), projection: measuring)
    measuring.attributedText = nil
    label.attributedText = nil
    return ExactSceneMetrics(
      width: Float(ceil(measured.width)), height: Float(measured.height), baseline: Float(baseline))
  }
}
func resolveMeasurementFont(_ base: UIFont, _ slant: UInt32, _ numeric: UInt32, _: CGFloat)
  -> UIFont
{
  typographyFont(base, slant, numeric)
}
