import UIKit

func referenceStyledText(
  _ runs: UnsafePointer<ExactSceneMeasureRun>?, _ count: Int,
  _ paragraph: UnsafePointer<ExactSceneMeasureParagraph>?, _ bytes: UnsafePointer<UInt8>?,
  _ byteCount: Int, _ width: Float, _ output: UnsafeMutablePointer<ExactSceneMetrics>?
) {
  guard let runs = runs, let paragraph = paragraph, let bytes = bytes, let output = output else {
    return
  }
  #if TYPOGRAPHY
    referenceTypography(runs, count, paragraph, bytes, byteCount, width, output)
    return
  #else
    let content = NSMutableAttributedString(string: "")
    let p = NSMutableParagraphStyle()
    p.alignment = textAlignment(paragraph.pointee.alignment)
    p.baseWritingDirection =
      paragraph.pointee.direction == SceneKernelDirection.rtl.rawValue ? .rightToLeft : .leftToRight
    var baseline: CGFloat = 0
    for run in UnsafeBufferPointer(start: runs, count: count) {
      let s = run.style
      var font = UIFont.systemFont(ofSize: CGFloat(s.size), weight: textWeight(s.weight))
      #if DEVELOPMENT
        if ProcessInfo.processInfo.arguments.contains("weighted-label-measured-regular") {
          font = .systemFont(ofSize: CGFloat(s.size), weight: .regular)
        }
      #endif
      if s.slant == SceneKernelFontStyle.italic.rawValue,
        let descriptor = font.fontDescriptor.withSymbolicTraits(.traitItalic)
      {
        font = UIFont(descriptor: descriptor, size: CGFloat(s.size))
      }
      baseline = max(baseline, font.ascender)
      let text = String(
        decoding: UnsafeBufferPointer(
          rebasing: UnsafeBufferPointer(start: bytes, count: byteCount)[
            Int(run.text_offset)..<Int(run.text_offset + run.text_count)]), as: UTF8.self)
      content.append(
        NSAttributedString(string: text, attributes: [.font: font, .paragraphStyle: p]))
    }
    let label = UILabel()
    label.numberOfLines = Int(paragraph.pointee.clamp)
    label.attributedText = content
    let width = textLayoutWidth(width, content)
    let measured = label.sizeThatFits(
      CGSize(width: CGFloat(width), height: .greatestFiniteMagnitude))
    let h = Float(measured.height)
    let b = Float(baseline)
    output.pointee = ExactSceneMetrics(
      width: Float(ceil(measured.width)), height: h,
      baseline: b.isFinite && h.isFinite && h > 0 ? min(max(0, b), h) : 0)
  #endif
}

#if TYPOGRAPHY
  private final class ReferenceTypographyLabel: UILabel {
    override func sizeThatFits(_ size: CGSize) -> CGSize {
      let label = UILabel(frame: bounds)
      label.attributedText = attributedText
      label.numberOfLines = numberOfLines
      label.textColor = textColor.resolvedColor(with: traitCollection)
      var result = label.sizeThatFits(size)
      if let text = attributedText, text.length > 0,
        let p = text.attribute(.paragraphStyle, at: 0, effectiveRange: nil) as? NSParagraphStyle,
        p.maximumLineHeight > 0, result.height > 0
      {
        let height = p.maximumLineHeight
        result.height = height * max(1, (result.height / height).rounded())
      }
      return result
    }
  }

  func referenceTypography(
    _ runs: UnsafePointer<ExactSceneMeasureRun>, _ count: Int,
    _ paragraph: UnsafePointer<ExactSceneMeasureParagraph>, _ bytes: UnsafePointer<UInt8>,
    _ byteCount: Int, _ width: Float, _ output: UnsafeMutablePointer<ExactSceneMetrics>
  ) {
    let content = NSMutableAttributedString(string: "")
    var baseline: CGFloat = 0
    let p = paragraph.pointee
    var height: CGFloat? = p.strut.line_height_set == 0 ? nil : CGFloat(p.strut.line_height)
    #if DEVELOPMENT
      if ProcessInfo.processInfo.arguments.contains("line-height-drawn-not-measured") {
        height = nil
      }
    #endif
    let label = ReferenceTypographyLabel()
    let settings = paragraphSettings(p.clamp, p.overflow, p.whitespace)
    label.numberOfLines = settings.0
    label.lineBreakMode = settings.1
    for run in UnsafeBufferPointer(start: runs, count: count) {
      var font = UIFont.systemFont(
        ofSize: CGFloat(run.style.size), weight: textWeight(run.style.weight))
      #if DEVELOPMENT
        if ProcessInfo.processInfo.arguments.contains("weighted-label-measured-regular") {
          font = .systemFont(ofSize: CGFloat(run.style.size), weight: .regular)
        }
      #endif
      font = typographyFont(font, run.style.slant, run.style.numeric)
      let h = height
      let ascent = font.ascender.rounded()
      let leading = h.map { $0 - ascent + font.descender.rounded() }
      baseline = max(baseline, leading.map { ascent + floor($0 / 2) } ?? font.ascender)
      let text = String(
        decoding: UnsafeBufferPointer(
          rebasing: UnsafeBufferPointer(start: bytes, count: byteCount)[
            Int(run.text_offset)..<Int(run.text_offset + run.text_count)]), as: UTF8.self)
      content.append(
        NSAttributedString(
          string: text,
          attributes: lineAttributes(
            font, h, textAlignment(p.alignment), settings.1, CGFloat(run.style.spacing),
            p.direction == SceneKernelDirection.rtl.rawValue ? .rightToLeft : .leftToRight)))
      label.font = font
    }
    let final = paragraphText(content, p.whitespace)
    label.attributedText = final
    let white = SceneKernelWhiteSpace(rawValue: p.whitespace)!
    let offer: Float =
      width == minContentOffer && (white == .nowrap || white == .pre) ? .infinity : width
    let width = textLayoutWidth(offer, final)
    let measured = label.sizeThatFits(
      CGSize(width: CGFloat(width), height: .greatestFiniteMagnitude))
    let mh = Float(measured.height)
    let b = Float(baseline)
    output.pointee = ExactSceneMetrics(
      width: Float(ceil(measured.width)), height: mh,
      baseline: b.isFinite && mh.isFinite && mh > 0 ? min(max(0, b), mh) : 0)
  }
#endif
