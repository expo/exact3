import CoreText
import UIKit

// Size an explicit line in CSS pixels. Round the two font metrics separately,
// then put the smaller half of the leading above the baseline. The line itself
// keeps its fractional height, including when the leading is negative.
func typographyBaseline(_ font: UIFont, _ height: CGFloat?) -> CGFloat {
  guard let height else { return font.ascender }
  return floor((height + font.ascender.rounded() + font.descender.rounded()) / 2)
}

// A label may lay out a copy with extra break hints. Each insertion is one
// UTF-16 unit at the reported boundary in the original string.
@MainActor protocol ProjectedTextLabel: UILabel {
  var textContentBounds: CGRect { get }
  func layoutText(_ source: NSAttributedString, insertedAt: (Int) -> Void) -> NSAttributedString
}

func lineAttributes(
  _ font: UIFont, _ height: CGFloat?, _ alignment: NSTextAlignment,
  _ mode: NSLineBreakMode = .byWordWrapping, _ spacing: CGFloat = 0,
  _ direction: NSWritingDirection = .natural, hyphenate: Bool = false
) -> [NSAttributedString.Key: Any] {
  let (p, tab) = (NSMutableParagraphStyle(), (" " as NSString).size(withAttributes: [.font: font]))
  (p.alignment, p.lineBreakMode, p.baseWritingDirection, p.tabStops, p.defaultTabInterval) = (
    alignment, mode, direction, [], 8 * tab.width
  )
  var attributes: [NSAttributedString.Key: Any] = [
    .font: font, .paragraphStyle: p, .baselineOffset: 0,
  ]
  if let height {
    (p.minimumLineHeight, p.maximumLineHeight) = (height, height)
    // UIKit places the baseline one unrounded descent above the line bottom.
    attributes[.baselineOffset] = height + font.descender - typographyBaseline(font, height)
  }
  p.lineBreakStrategy = []
  if hyphenate { p.hyphenationFactor = 1 }
  // A zero kern disables the font's own kerning; normal leaves that attribute absent.
  if spacing != 0 { attributes[.kern] = spacing }
  return attributes
}

@MainActor
func applyEditorLineMetrics(_ editor: UITextView, _ font: UIFont, _ height: CGFloat?) {
  let attributes = lineAttributes(font, height, editor.textAlignment)
  let range = NSRange(location: 0, length: editor.textStorage.length)
  if let paragraph = attributes[.paragraphStyle] {
    editor.textStorage.addAttribute(.paragraphStyle, value: paragraph, range: range)
    editor.typingAttributes[.paragraphStyle] = paragraph
  }
  // A baseline offset shortens TextKit's editor line fragment even with a fixed paragraph height.
  editor.textStorage.removeAttribute(.baselineOffset, range: range)
  editor.typingAttributes.removeValue(forKey: .baselineOffset)
}

// Keep soft break hints in the layout copy. The published string still owns
// accessibility, inline attributes, selection and copy offsets.
func prewrappedLayout(
  _ text: NSAttributedString, insertedAt: (Int) -> Void = { _ in }
) -> NSAttributedString {
  var result: NSMutableAttributedString?
  var start = 0
  var previous: UInt16 = 0
  var before: UInt16 = 0
  for (offset, unit) in text.string.utf16.enumerated() {
    defer { (before, previous) = (previous, unit) }
    guard (0x21...0x7E).contains(unit) else { continue }
    let hint: String
    switch previous {
    case 0x2F:
      // Keep ASCII path segments together until they need an emergency break.
      hint = "\u{2060}"
    case 0x3A where unit == 0x2B:
      // A colon and plus sign in an option such as -X:+trace stay together.
      hint = "\u{2060}"
    case 0x2D:
      // Permit a break in release-123, but leave a negative number whole.
      func letter(_ value: UInt16) -> Bool { (0x61...0x7A).contains(value | 0x20) }
      func digit(_ value: UInt16) -> Bool { (0x30...0x39).contains(value) }
      guard letter(unit) || (digit(unit) && (letter(before) || digit(before))) else { continue }
      hint = "\u{200B}"
    default:
      continue
    }
    if result == nil { result = NSMutableAttributedString() }
    result?.append(text.attributedSubstring(from: NSRange(start..<offset)))
    let attributes = text.attributes(at: offset - 1, effectiveRange: nil)
    result?.append(NSAttributedString(string: hint, attributes: attributes))
    insertedAt(offset)
    start = offset
  }
  guard let result else { return text }
  result.append(text.attributedSubstring(from: NSRange(start..<text.length)))
  return result
}

private func needsPrewrapHints(_ text: String) -> Bool {
  text.utf8.contains { $0 == 0x2F || $0 == 0x2D || $0 == 0x3A }
}

private struct TextInsets: Equatable {
  init() {}
  #if NATIVE_HINTS
    private var edges = UIEdgeInsets.zero
    @MainActor init(_ host: SessionView, _ id: UInt32) {
      if let row: ExactSceneFieldInsets = host.snapshot?.row(id, .fieldinsets) {
        edges = UIEdgeInsets(
          top: CGFloat(row.top), left: CGFloat(row.left),
          bottom: CGFloat(row.bottom), right: CGFloat(row.right))
      }
    }
    var isEmpty: Bool { edges == .zero }
    func inset(_ bounds: CGRect) -> CGRect { bounds.inset(by: edges) }
  #else
    init(_: SessionView, _: UInt32) {}
    var isEmpty: Bool { true }
    func inset(_ bounds: CGRect) -> CGRect { bounds }
  #endif
}

private protocol TypographyApplied: UILabel {
  var applied: (ObjectIdentifier, String, TypographyAttrKey, UInt32)? { get set }
}
// UIKit rounds the last line's descent on the display grid, then rounds
// each baseline up. Undo the first rounding and move the second threshold
// from the next pixel to the nearest one. Keep ties on the next pixel by
// stopping half a layout unit short of the halfway point.
@MainActor private func alignBaselines(_ label: UILabel, _ content: CGRect) -> CGContext? {
  guard let text = label.attributedText, text.length > 0,
    let p = text.attribute(.paragraphStyle, at: 0, effectiveRange: nil) as? NSParagraphStyle,
    p.maximumLineHeight > 0, p.minimumLineHeight == p.maximumLineHeight,
    let context = UIGraphicsGetCurrentContext()
  else { return nil }
  let scale = label.traitCollection.displayScale
  guard scale > 0 else { return nil }
  let line = p.maximumLineHeight
  let height = (content.height / line).rounded() * line
  guard height > 0, abs(content.height - height) <= 1 / scale + 1.0 / 64 else { return nil }
  let bottom = (height + label.font.descender) * scale
  let offset = bottom - bottom.rounded() - (0.5 - 1.0 / 128)
  context.saveGState()
  context.translateBy(x: 0, y: offset / scale)
  return context
}

final class PlainTypographyLabel: UILabel, TypographyApplied {
  fileprivate var applied: (ObjectIdentifier, String, TypographyAttrKey, UInt32)?
  override func drawText(in rect: CGRect) {
    let context = alignBaselines(self, rect)
    defer { context?.restoreGState() }
    super.drawText(in: rect)
  }
}
class TypographyLabel: UILabel, TypographyApplied, ProjectedTextLabel {
  fileprivate var hadTracking = false, suppressedDraw = false, skipKernScan = false
  fileprivate var wrapHints = false {
    didSet { if wrapHints != oldValue { setNeedsDisplay() } }
  }
  func layoutText(_ source: NSAttributedString, insertedAt: (Int) -> Void) -> NSAttributedString {
    wrapHints ? prewrappedLayout(source, insertedAt: insertedAt) : source
  }
  var textContentBounds: CGRect { contentInsets.inset(bounds) }
  fileprivate var contentInsets = TextInsets() {
    didSet {
      if oldValue != contentInsets { setNeedsDisplay() }
    }
  }
  private var inSelfDrawingControl = false
  fileprivate var applied: (ObjectIdentifier, String, TypographyAttrKey, UInt32)?
  override var attributedText: NSAttributedString? {
    didSet {
      guard !hadTracking && !skipKernScan, let t = attributedText, t.length > 0 else { return }
      t.enumerateAttribute(.kern, in: NSRange(location: 0, length: t.length)) { v, _, stop in
        if v != nil { (hadTracking, stop.pointee) = (true, true) }
      }
    }
  }
  fileprivate func setText(
    _ plain: String?, _ attributed: NSAttributedString? = nil, tracked: Bool = false,
    key: (ObjectIdentifier, String, TypographyAttrKey, UInt32)
  ) {
    (hadTracking, skipKernScan, applied) = (hadTracking || tracked, true, key)
    if let attributed {
      attributedText = attributed
    } else {
      if attributedText != nil { attributedText = nil }
      text = plain
    }
    skipKernScan = false
  }
  fileprivate func clearAttributedTextPreservingTracking() {
    guard attributedText != nil else { return }
    skipKernScan = true
    attributedText = nil
    skipKernScan = false
  }
  fileprivate func resetRecycledTypographyState() {
    contentInsets = TextInsets()
    skipKernScan = true
    attributedText = nil
    text = nil
    (applied, skipKernScan, wrapHints) = (nil, false, false)
  }
  // UIKit retains private tracking after removing its public attribute. A projection
  // of the whole current string has no history and keeps the mounted view's identity.
  private func projection(_ label: UILabel, paint: Bool = false) -> UILabel {
    if paint { label.textColor = textColor.resolvedColor(with: traitCollection) }
    let content = wrapHints ? attributedText.map { prewrappedLayout($0) } : attributedText
    (label.attributedText, label.numberOfLines) = (content, numberOfLines)
    return label
  }
  override func didMoveToSuperview() {
    super.didMoveToSuperview()
    var selfDrawing = false
    #if BUTTON || FIELD || SELECT_CONTROL
      var at = superview
      while let view = at {
        if drawsItsOwnText(view) { (selfDrawing, at) = (true, nil) } else { at = view.superview }
      }
    #endif
    inSelfDrawingControl = selfDrawing
    if suppressedDraw && !selfDrawing {
      (suppressedDraw) = (false)
      setNeedsDisplay()
    }
  }
  override func drawText(in rect: CGRect) {
    if inSelfDrawingControl {
      suppressedDraw = true
      return
    }
    let projected = hadTracking || wrapHints
    let content = contentInsets.inset(projected ? bounds : rect)
    guard !content.isEmpty else { return }
    let context = alignBaselines(self, content)
    defer { context?.restoreGState() }
    projected
      ? projection(UILabel(frame: bounds), paint: true).drawText(in: content)
      : super.drawText(in: content)
  }
  var lineHeight: CGFloat? {
    guard let t = attributedText, t.length > 0,
      let p = t.attribute(.paragraphStyle, at: 0, effectiveRange: nil) as? NSParagraphStyle,
      p.maximumLineHeight > 0
    else { return nil }
    return p.maximumLineHeight
  }
  override func sizeThatFits(_ size: CGSize) -> CGSize {
    sizeThatFits(size, projection: UILabel(frame: bounds))
  }
  func sizeThatFits(_ size: CGSize, projection label: UILabel) -> CGSize {
    let s = projection(label).sizeThatFits(size)
    guard let h = lineHeight, s.height > 0 else { return s }
    return CGSize(width: s.width, height: h * max(1, (s.height / h).rounded()))
  }
}
private struct TypographyFontKey: Hashable {
  let base: UIFont
  let weight, slant, numeric: UInt32
}
private struct TypographyAttrKey: Hashable {
  let font: UIFont
  let height, spacing, packed: UInt64
}
private final class TypographyCache {
  var fonts: [TypographyFontKey: UIFont] = [:],
    attrs: [TypographyAttrKey: [NSAttributedString.Key: Any]] = [:]
}
extension SessionView {
  private var typoCache: TypographyCache {
    if let held = typographyCache as? TypographyCache { return held }
    let created = TypographyCache()
    typographyCache = created
    return created
  }
  func cachedTypographyFont(_ base: UIFont, _ weight: UInt32, _ slant: UInt32, _ numeric: UInt32)
    -> UIFont
  {
    guard weight != 0 || slant != 0 || numeric != 0 else { return base }
    let (cache, key) = (
      typoCache, TypographyFontKey(base: base, weight: weight, slant: slant, numeric: numeric)
    )
    if let held = cache.fonts[key] { return held }
    let resolved = typographyFont(
      weight == 0 ? base : .systemFont(ofSize: base.pointSize, weight: textWeight(weight)), slant,
      numeric)
    if cache.fonts.count == 64 { cache.fonts.removeAll(keepingCapacity: true) }
    cache.fonts[key] = resolved
    return resolved
  }
  func writingDirection(_ id: UInt32) -> NSWritingDirection {
    guard let raw = textStyle(id)?.direction, raw != 0 else { return .natural }
    return raw - 1 == SceneKernelDirection.rtl.rawValue ? .rightToLeft : .leftToRight
  }
  func needsTypographyDraw(_ id: UInt32) -> Bool {
    if textStyle(id)?.whitespace == SceneKernelWhiteSpace.prewrap.rawValue { return true }
    if !TextInsets(self, id).isEmpty || (textStyle(id)?.spacing ?? 0) != 0
      || views[id] is TypographyLabel
    {
      return true
    }
    var at = snapshot?.parent(id) ?? -1
    while at >= 0 {
      if let k = snapshot?.node(at)?.kind,
        k == SceneKind.button.rawValue || k == SceneKind.field.rawValue
          || k == SceneKind.select.rawValue
      {
        return true
      }
      at = snapshot?.parent(at) ?? -1
    }
    return false
  }
  func clearAttributedWithoutKernScan(_ label: UILabel) {
    if let typo = label as? TypographyLabel {
      typo.clearAttributedTextPreservingTracking()
    } else if label.attributedText != nil {
      label.attributedText = nil
    }
    if let cached = label as? TypographyApplied { cached.applied = nil }
  }
  func applyTypography(_ label: UILabel, _ id: UInt32, text rawText: String? = nil) {
    // Insets can change while the attributes and outer frame stay the same.
    (label as? TypographyLabel)?.contentInsets = TextInsets(self, id)
    let row = textStyle(id)
    let height = row.flatMap { $0.line_height_set == 0 ? nil : CGFloat($0.line_height) }
    let (text, white) = (rawText ?? label.text ?? "", row?.whitespace ?? 0)
    let (lines, mode) = paragraphSettings(row?.clamp ?? 0, row?.overflow ?? 0, white)
    if label.numberOfLines != lines { label.numberOfLines = lines }
    if label.lineBreakMode != mode {
      clearAttributedWithoutKernScan(label)
      label.lineBreakMode = mode
    }
    let (spacing, dir, dec) = (
      CGFloat(row?.spacing ?? 0), writingDirection(id), row?.decoration ?? 0
    )
    let hyphenate = row?.hyphens == SceneKernelHyphens.auto.rawValue
    let prewrap = white == SceneKernelWhiteSpace.prewrap.rawValue
    if let paragraph = inlineParagraph(self, id, label, height, dir, hyphenate, white) {
      (label as? TypographyLabel)?.wrapHints = prewrap && needsPrewrapHints(paragraph.string)
      (label as? TypographyApplied)?.applied = nil
      if label.attributedText?.isEqual(to: paragraph) != true { label.attributedText = paragraph }
      return
    }
    let packed =
      UInt64(label.textAlignment.rawValue & 0xff) | (UInt64(mode.rawValue & 0xff) << 8)
      | (UInt64(dir.rawValue & 0xff) << 16) | (UInt64(dec) << 24)
      | (height != nil ? 1 << 56 : 0) | (hyphenate ? 1 << 57 : 0)
    let (key, cache) = (
      TypographyAttrKey(
        font: label.font, height: Double(height ?? 0).bitPattern,
        spacing: Double(spacing).bitPattern, packed: packed), typoCache
    )
    let (next, cached, typo) = (
      (ObjectIdentifier(cache), text, key, white),
      label as? TypographyApplied, label as? TypographyLabel
    )
    if let prev = cached?.applied, prev == next { return }
    typo?.wrapHints = prewrap && needsPrewrapHints(text)
    if !hyphenate && height == nil && spacing == 0 && dec == 0 && dir == .natural
      && typo?.wrapHints != true
      && typo?.hadTracking != true && !text.contains("\t")
      && isCleanParagraph(text, SceneKernelWhiteSpace(rawValue: white)!)
    {
      if let typo {
        typo.setText(text, key: next)
      } else {
        cached?.applied = next
        if label.attributedText != nil { label.attributedText = nil }
        label.text = text
      }
      return
    }
    let attributes =
      cache.attrs[key]
      ?? {
        var built = lineAttributes(
          label.font, height, label.textAlignment, mode, spacing, dir, hyphenate: hyphenate)
        built.merge(textDecoration(dec)) { _, new in new }
        if cache.attrs.count == 128 { cache.attrs.removeAll(keepingCapacity: true) }
        cache.attrs[key] = built
        return built
      }()
    let content = NSAttributedString(string: text, attributes: attributes)
    let final = paragraphText(content, white)
    if let typo {
      typo.setText(nil, final, tracked: spacing != 0, key: next)
    } else {
      cached?.applied = next
      label.attributedText = final
    }
  }
  func resetRecycledTypography(_ view: UIView) {
    if let typo = view as? TypographyLabel {
      typo.resetRecycledTypographyState()
    } else if let label = view as? UILabel {
      label.attributedText = nil
      label.text = nil
      if let cached = label as? TypographyApplied { cached.applied = nil }
    }
  }
}
@inline(__always) private func inlineParagraph<T: UIView>(
  _: T, _: UInt32, _: UILabel, _: CGFloat?, _: NSWritingDirection, _: Bool, _: UInt32
)
  -> NSAttributedString?
{
  nil
}
func paragraphSettings(_ clamp: UInt32, _ overflow: UInt32, _ whitespace: UInt32) -> (
  Int, NSLineBreakMode
) {
  let white = SceneKernelWhiteSpace(rawValue: whitespace)!
  let lines = white == .nowrap ? 1 : Int(clamp)
  let wrap: NSLineBreakMode = white == .nowrap || white == .pre ? .byClipping : .byWordWrapping
  return (
    lines,
    lines > 0 && overflow == SceneKernelTextOverflow.ellipsis.rawValue ? .byTruncatingTail : wrap
  )
}
func isCleanParagraph(_ text: String, _ white: SceneKernelWhiteSpace) -> Bool {
  let utf16 = text.utf16
  if white == .pre || white == .prewrap { return !utf16.contains(0x0D) }
  var prev: UInt16 = 0x0A
  for u in utf16 {
    let bad =
      u == 0x20
      ? (prev == 0x20 || prev == 0x0A)
      : u == 0x0A ? (white != .preline || prev == 0x20) : (u == 0x09 || u == 0x0C || u == 0x0D)
    if bad { return false }
    prev = u
  }
  return prev != 0x20
}
func paragraphText(_ source: NSAttributedString, _ whitespace: UInt32) -> NSAttributedString {
  let white = SceneKernelWhiteSpace(rawValue: whitespace)!
  if isCleanParagraph(source.string, white) { return source }
  let result = NSMutableAttributedString(attributedString: source)
  func replace(_ pattern: String, _ text: String, _ options: NSRegularExpression.Options = []) {
    let re = try! NSRegularExpression(pattern: pattern, options: options)
    for m in re.matches(in: result.string, range: NSRange(location: 0, length: result.length))
      .reversed()
    {
      result.replaceCharacters(in: m.range, with: text)
    }
  }
  replace("\\r\\n?", "\n")
  if white == .normal || white == .nowrap {
    replace("[ \\t\\n\\r\\f]+", " ")
    replace("^ | $", "")
  } else if white == .preline {
    replace("[ \\t\\f]+", " ")
    replace("^ | $", "", .anchorsMatchLines)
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
    let t: [UIFontDescriptor.FeatureKey: Int] = [
      .type: kNumberSpacingType, .selector: kMonospacedNumbersSelector,
    ]
    descriptor = descriptor.addingAttributes([.featureSettings: [t]])
  }
  return UIFont(descriptor: descriptor, size: base.pointSize)
}
