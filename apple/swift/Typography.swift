import CoreText
import UIKit

// UIKit's fixed line height puts its extra leading above the baseline. Moving the
// baseline up by half that leading puts equal space above and below the font box.
func lineAttributes(
  _ font: UIFont, _ height: CGFloat?, _ alignment: NSTextAlignment,
  _ mode: NSLineBreakMode = .byWordWrapping, _ spacing: CGFloat = 0,
  _ direction: NSWritingDirection = .natural
) -> [NSAttributedString.Key: Any] {
  let p = NSMutableParagraphStyle()
  p.alignment = alignment
  p.lineBreakMode = mode
  p.baseWritingDirection = direction
  p.tabStops = []
  p.defaultTabInterval = 8 * (" " as NSString).size(withAttributes: [.font: font]).width
  var attributes: [NSAttributedString.Key: Any] = [
    .font: font, .paragraphStyle: p, .baselineOffset: 0,
  ]
  if let height = height {
    p.minimumLineHeight = height
    p.maximumLineHeight = height
    attributes[.baselineOffset] = (height - font.ascender + font.descender) / 2
  }
  // A zero kern disables the font's own kerning; normal leaves that attribute absent.
  if spacing != 0 { attributes[.kern] = spacing }
  return attributes
}
final class TypographyLabel: UILabel {
  // UIKit retains private tracking after removing its public attribute. A projection
  // of the whole current string has no history and keeps the mounted view's identity.
  private func projection(_ label: UILabel) -> UILabel {
    label.attributedText = attributedText
    label.numberOfLines = numberOfLines
    label.textColor = textColor.resolvedColor(with: traitCollection)
    return label
  }
  override func didMoveToSuperview() {
    super.didMoveToSuperview()
    setNeedsDisplay()
  }
  override func drawText(in rect: CGRect) {
    #if BUTTON || FIELD
      var at = superview
      while let view = at {
        if drawsItsOwnText(view) { return }
        at = view.superview
      }
    #endif
    projection(UILabel(frame: bounds)).drawText(in: bounds)
  }
  var lineHeight: CGFloat? {
    guard let text = attributedText, text.length > 0,
      let p = text.attribute(.paragraphStyle, at: 0, effectiveRange: nil) as? NSParagraphStyle,
      p.maximumLineHeight > 0
    else { return nil }
    return p.maximumLineHeight
  }
  override func sizeThatFits(_ size: CGSize) -> CGSize {
    sizeThatFits(size, projection: UILabel(frame: bounds))
  }

  func sizeThatFits(_ size: CGSize, projection label: UILabel) -> CGSize {
    var result = projection(label).sizeThatFits(size)
    if let h = lineHeight, result.height > 0 {
      result.height = h * max(1, (result.height / h).rounded())
    }
    return result
  }

}
extension SessionView {
  func writingDirection(_ id: UInt32) -> NSWritingDirection {
    guard let raw = textStyle(id)?.direction, raw != 0 else { return .natural }
    return raw - 1 == SceneKernelDirection.rtl.rawValue ? .rightToLeft : .leftToRight
  }
  func applyTypography(_ label: UILabel, _ id: UInt32) {
    let row = textStyle(id)
    let height = row.flatMap { $0.line_height_set == 0 ? nil : CGFloat($0.line_height) }
    let text = label.text ?? ""
    let settings = paragraphSettings(row?.clamp ?? 0, row?.overflow ?? 0, row?.whitespace ?? 0)
    label.numberOfLines = settings.0
    let mode = settings.1
    label.lineBreakMode = mode
    var attributes = lineAttributes(
      label.font, height, label.textAlignment, mode,
      CGFloat(row?.spacing ?? 0), writingDirection(id))
    attributes.merge(textDecoration(row?.decoration ?? 0)) { _, new in new }
    let content = NSAttributedString(string: text, attributes: attributes)
    label.attributedText = paragraphText(content, row?.whitespace ?? 0)
  }
}

func paragraphSettings(_ clamp: UInt32, _ overflow: UInt32, _ whitespace: UInt32) -> (
  Int, NSLineBreakMode
) {
  let white = SceneKernelWhiteSpace(rawValue: whitespace)!
  let lines = white == .nowrap ? 1 : Int(clamp)
  let wrap: NSLineBreakMode = white == .nowrap || white == .pre ? .byClipping : .byWordWrapping
  let mode: NSLineBreakMode =
    lines > 0 && overflow == SceneKernelTextOverflow.ellipsis.rawValue ? .byTruncatingTail : wrap
  return (lines, mode)
}
func paragraphText(_ source: NSAttributedString, _ whitespace: UInt32) -> NSAttributedString {
  let result = NSMutableAttributedString(attributedString: source)
  func replace(_ pattern: String, _ text: String, _ options: NSRegularExpression.Options = []) {
    let expression = try! NSRegularExpression(pattern: pattern, options: options)
    for match in expression.matches(
      in: result.string, range: NSRange(location: 0, length: result.length)
    ).reversed() {
      result.replaceCharacters(in: match.range, with: text)
    }
  }
  replace("\\r\\n?", "\n")
  switch SceneKernelWhiteSpace(rawValue: whitespace)! {
  case .normal, .nowrap:
    replace("[ \\t\\n\\r\\f]+", " ")
    replace("^ | $", "")
  case .preline:
    replace("[ \\t\\f]+", " ")
    replace("^ | $", "", .anchorsMatchLines)
  case .pre, .prewrap: break
  }
  return result
}

func typographyFont(_ base: UIFont, _ slant: UInt32, _ numeric: UInt32) -> UIFont {
  guard slant != 0 || numeric != 0 else { return base }
  let traits = base.fontDescriptor.symbolicTraits.union(
    slant == SceneKernelFontStyle.italic.rawValue ? .traitItalic : [])
  guard var descriptor = base.fontDescriptor.withSymbolicTraits(traits) else {
    preconditionFailure("platform font has no requested traits; provide a matching descriptor")
  }
  if numeric == SceneKernelFontVariantNumeric.tabularnums.rawValue {
    descriptor = descriptor.addingAttributes([
      .featureSettings: [
        [
          UIFontDescriptor.FeatureKey.type: kNumberSpacingType,
          UIFontDescriptor.FeatureKey.selector: kMonospacedNumbersSelector,
        ]
      ]
    ])
  }
  return UIFont(descriptor: descriptor, size: base.pointSize)
}
