import AppKit
import CoreText
import Foundation

func macTextWeight(_ css: UInt32) -> NSFont.Weight {
  let weights: [NSFont.Weight] = [
    .ultraLight, .thin, .light, .regular, .medium, .semibold, .bold, .heavy, .black,
  ]
  let clamped = min(8, max(0, CGFloat(css) / 100.0 - 1.0))
  let lo = Int(clamped)
  let hi = min(8, lo + 1)
  let frac = clamped - CGFloat(lo)
  return NSFont.Weight(
    rawValue: weights[lo].rawValue + (weights[hi].rawValue - weights[lo].rawValue) * frac)
}

func resolveMacFont(
  size: CGFloat, weight: UInt32, slant: UInt32, numeric: UInt32, family: UInt32 = 0
)
  -> NSFont
{
  let points = max(1, size)
  let w = weight == 0 ? NSFont.Weight.regular : macTextWeight(weight)
  var font: NSFont
  switch family {
  case 5, 6:
    font = NSFont.monospacedSystemFont(ofSize: points, weight: w)
  case 3, 4, 7:
    let sys = NSFont.systemFont(ofSize: points, weight: w)
    if let desc = sys.fontDescriptor.withDesign(family == 7 ? .rounded : .serif),
      let designed = NSFont(descriptor: desc, size: points)
    {
      font = designed
    } else {
      font = sys
    }
  default:
    font = NSFont.systemFont(ofSize: points, weight: w)
  }
  if slant != 0 {
    let desc = font.fontDescriptor.withSymbolicTraits(
      font.fontDescriptor.symbolicTraits.union(.italic))
    if let italic = NSFont(descriptor: desc, size: points) {
      font = italic
    }
  }
  if numeric == 1 {
    let settings: [[NSFontDescriptor.FeatureKey: Any]] = [
      [.typeIdentifier: kNumberSpacingType, .selectorIdentifier: kMonospacedNumbersSelector]
    ]
    let desc = font.fontDescriptor.addingAttributes([.featureSettings: settings])
    if let tabular = NSFont(descriptor: desc, size: points) {
      font = tabular
    }
  }
  return font
}

/// Plain text measurement callback used by `#![no_std]` minimal core products (`apps/hello`).
func measurePlainTextMac(
  _ bytes: UnsafePointer<UInt8>?, _ count: Int, _ size: Float, _ width: Float,
  _ out: UnsafeMutablePointer<ExactSceneMetrics>?
) {
  guard let out else { return }
  let text =
    bytes.map { String(decoding: UnsafeBufferPointer(start: $0, count: count), as: UTF8.self) }
    ?? ""
  let font = NSFont.systemFont(ofSize: CGFloat(max(1, size)))
  out.pointee = measureAttributedMac(
    NSAttributedString(string: text, attributes: [.font: font]),
    font: font, width: width, lineHeight: nil, clamp: 0)
}

/// Precomputed single-character advances for non-kerning tabular-nums ASCII measurement.
final class MacAsciiGlyphTable {
  private let advances: [CGFloat]
  let lineHeight: CGFloat
  let ascender: CGFloat
  let descender: CGFloat

  init(_ font: NSFont) {
    let sample: [UInt8] = Array("0123456789.,+-:%$".utf8)
    let attrs: [NSAttributedString.Key: Any] = [.font: font]
    let base = ("0" as NSString).size(withAttributes: attrs).height
    lineHeight = base
    ascender = font.ascender
    descender = font.descender
    var adv = [CGFloat](repeating: .nan, count: 128)
    for b in sample {
      let s = (String(UnicodeScalar(b)) as NSString).size(withAttributes: attrs)
      if s.height == base { adv[Int(b)] = s.width }
    }
    advances = adv
  }

  func measureWidth(_ bytes: UnsafeBufferPointer<UInt8>, start: Int, count: Int) -> CGFloat? {
    guard count > 0, start >= 0, start + count <= bytes.count else { return nil }
    var sum: CGFloat = 0
    for i in start..<(start + count) {
      let b = bytes[i]
      guard b < 128 else { return nil }
      let a = advances[Int(b)]
      guard !a.isNaN else { return nil }
      sum += a
    }
    return sum
  }
}

/// Session-free CoreText measurement helper for `ExactStyledMeasure` (`LLP 1252` D4).
func measureStyledTextMac(
  _ runs: UnsafePointer<ExactSceneMeasureRun>?, _ count: Int,
  _ paragraph: UnsafePointer<ExactSceneMeasureParagraph>?, _ bytes: UnsafePointer<UInt8>?,
  _ byteCount: Int, _ width: Float, _ out: UnsafeMutablePointer<ExactSceneMetrics>?
) {
  guard let runs, let paragraph, let bytes, let out else { return }
  let runBuf = UnsafeBufferPointer(start: runs, count: count)
  let arena = UnsafeBufferPointer(start: bytes, count: byteCount)
  let p = paragraph.pointee
  let lineHeight: CGFloat? = p.strut.line_height_set == 0 ? nil : CGFloat(p.strut.line_height)
  let clamp = Int(p.clamp)
  let whitespace = p.whitespace
  let nowrap = macWhitespaceIsNowrap(whitespace)
  let effectiveWidth = nowrap ? Float.infinity : width

  if runBuf.count == 1 && runBuf[0].style.spacing == 0 {
    let run = runBuf[0]
    let font =
      resolveMacCustomFont(
        nil, run.style.family, CGFloat(run.style.size), run.style.weight, run.style.slant)
      ?? resolveMacFont(
        size: CGFloat(run.style.size), weight: run.style.weight,
        slant: run.style.slant, numeric: run.style.numeric, family: run.style.family)
    let text = sliceUTF8(arena, run.text_offset, run.text_count, whitespace: whitespace)
    if !text.contains("\n") && !text.contains("\t") {
      // Measure with CoreText (`CTLineGetTypographicBounds`) so measurement width matches
      // `SceneTextView`'s CoreText drawing width identically across all weights/sizes (`B5`).
      let line = CTLineCreateWithAttributedString(
        NSAttributedString(string: text, attributes: [.font: font]))
      var asc: CGFloat = 0
      var desc: CGFloat = 0
      var lead: CGFloat = 0
      let lineW = CGFloat(CTLineGetTypographicBounds(line, &asc, &desc, &lead))
      if !effectiveWidth.isFinite || ceil(lineW) <= CGFloat(effectiveWidth) {
        let h = ceil(lineHeight ?? (asc + desc + lead))
        let base = asc + (lineHeight.map { ($0 - asc - desc) / 2 } ?? 0)
        out.pointee = ExactSceneMetrics(
          width: Float(ceil(lineW)), height: Float(h),
          baseline: clampBaselineMac(base, height: Float(h)))
        return
      }
    }
  }

  let composed = NSMutableAttributedString()
  var leadFont = NSFont.systemFont(ofSize: CGFloat(max(1, p.strut.size)))
  for (idx, run) in runBuf.enumerated() {
    let font =
      resolveMacCustomFont(
        nil, run.style.family, CGFloat(run.style.size), run.style.weight, run.style.slant)
      ?? resolveMacFont(
        size: CGFloat(run.style.size), weight: run.style.weight,
        slant: run.style.slant, numeric: run.style.numeric, family: run.style.family)
    if idx == 0 { leadFont = font }
    let text = sliceUTF8(arena, run.text_offset, run.text_count, whitespace: whitespace)
    var attrs: [NSAttributedString.Key: Any] = [.font: font]
    if run.style.spacing != 0 {
      attrs[.kern] = CGFloat(run.style.spacing)
    }
    if let lh = lineHeight {
      let style = NSMutableParagraphStyle()
      style.minimumLineHeight = lh
      style.maximumLineHeight = lh
      attrs[.paragraphStyle] = style
    }
    composed.append(NSAttributedString(string: text, attributes: attrs))
  }
  out.pointee = measureAttributedMac(
    composed, font: leadFont, width: effectiveWidth, lineHeight: lineHeight,
    clamp: nowrap ? 1 : clamp)
}

private func sliceUTF8(
  _ arena: UnsafeBufferPointer<UInt8>, _ offset: UInt32, _ count: UInt32, whitespace: UInt32
) -> String {
  let start = Int(offset)
  let len = Int(count)
  guard len > 0, start >= 0, start + len <= arena.count else { return "" }
  let raw = String(
    decoding: UnsafeBufferPointer(rebasing: arena[start..<(start + len)]), as: UTF8.self)
  return normalizeMacWhitespace(raw, whitespace: whitespace)
}

func normalizeMacWhitespace(_ input: String, whitespace: UInt32) -> String {
  if macWhitespaceIsPre(whitespace) {
    return input.replacingOccurrences(of: "\r\n", with: "\n")
      .replacingOccurrences(of: "\r", with: "\n")
  }
  if macWhitespaceIsPreLine(whitespace) {
    return collapsePreLineWhitespace(input)
  }
  return collapseWhitespace(input)
}

func collapseWhitespace(_ input: String) -> String {
  var out = String()
  out.reserveCapacity(input.count)
  var lastSpace = true
  for ch in input {
    if ch == " " || ch == "\n" || ch == "\r" || ch == "\t" || ch == "\u{0C}" {
      if !lastSpace {
        out.append(" ")
        lastSpace = true
      }
    } else {
      out.append(ch)
      lastSpace = false
    }
  }
  if out.last == " " { out.removeLast() }
  return out
}

func collapsePreLineWhitespace(_ input: String) -> String {
  let normalized = input.replacingOccurrences(of: "\r\n", with: "\n")
    .replacingOccurrences(of: "\r", with: "\n")
  let segments = normalized.split(separator: "\n", omittingEmptySubsequences: false)
  return segments.map { segment -> String in
    var out = String()
    out.reserveCapacity(segment.count)
    var lastSpace = true
    for ch in segment {
      if ch == " " || ch == "\t" || ch == "\u{0C}" {
        if !lastSpace {
          out.append(" ")
          lastSpace = true
        }
      } else {
        out.append(ch)
        lastSpace = false
      }
    }
    if out.last == " " { out.removeLast() }
    return out
  }.joined(separator: "\n")
}

private func clampBaselineMac(_ value: CGFloat, height: Float) -> Float {
  Float(min(CGFloat(height), max(0, value)))
}

private func measureAttributedMac(
  _ attributed: NSAttributedString, font: NSFont, width: Float, lineHeight: CGFloat?, clamp: Int
) -> ExactSceneMetrics {
  guard attributed.length > 0 else {
    let h = Float(ceil(lineHeight ?? (font.ascender - font.descender + font.leading)))
    return ExactSceneMetrics(
      width: 0, height: h, baseline: clampBaselineMac(font.ascender, height: h))
  }
  let maxW: CGFloat = width.isFinite ? CGFloat(max(1, width)) : 1_000_000
  let framesetter = CTFramesetterCreateWithAttributedString(attributed)
  let path = CGPath(rect: CGRect(x: 0, y: 0, width: maxW, height: 1_000_000), transform: nil)
  let frame = CTFramesetterCreateFrame(framesetter, CFRange(location: 0, length: 0), path, nil)
  let lines = CTFrameGetLines(frame) as! [CTLine]
  if lines.isEmpty {
    let h = Float(ceil(lineHeight ?? (font.ascender - font.descender + font.leading)))
    return ExactSceneMetrics(
      width: 0, height: h, baseline: clampBaselineMac(font.ascender, height: h))
  }
  let count = clamp > 0 ? min(clamp, lines.count) : lines.count
  var maxLineW: CGFloat = 0
  var totalH: CGFloat = 0
  var firstBaseline: CGFloat = font.ascender
  for i in 0..<count {
    var asc: CGFloat = 0
    var desc: CGFloat = 0
    var lead: CGFloat = 0
    let w = CGFloat(CTLineGetTypographicBounds(lines[i], &asc, &desc, &lead))
    maxLineW = max(maxLineW, w)
    let lh = lineHeight ?? ceil(asc + desc + lead)
    if i == 0 {
      firstBaseline = asc + (lineHeight.map { ($0 - asc - desc) / 2 } ?? 0)
    }
    totalH += lh
  }
  let h = Float(ceil(totalH))
  return ExactSceneMetrics(
    width: Float(ceil(min(maxW, maxLineW))),
    height: h,
    baseline: clampBaselineMac(firstBaseline, height: h))
}

/// CoreText-rendered layer-backed text view. Never reads `Snapshot` FFI inside `draw(_:)`,
/// preserving responsive-scrolling thread safety (`LLP 1252` D3.4).
final class SceneTextView: NSView {
  private var attributed: NSAttributedString = NSAttributedString()
  private var plainText: String = ""
  private var clamp: Int = 0
  private var ellipsis: Bool = false
  private var lineHeight: CGFloat?
  private var alignment: NSTextAlignment = .natural
  private var lightInk: UInt32 = 0
  private var darkInk: UInt32 = 0
  private var hasAuthoredInk: Bool = false
  private var lastKey: String = ""

  private var lastTextFont: NSFont = NSFont.systemFont(ofSize: NSFont.systemFontSize)
  private var lastDecoration: UInt32 = 0
  private var lastSpacing: Float = 0
  var axHidden: Bool = false

  // Optional authored box paint directly on a `<text>` node (e.g. badge/pill with
  // `background-color` + `border-radius` + `border`; Wave 1 `B10`).
  private var boxPaint: ExactScenePaint?
  private var boxBgLayer: CALayer?
  private var lastFontHeight: CGFloat = 17

  private var cachedImage: CGImage?
  private var cachedImageKey: String = ""
  private var cachedScale: CGFloat = 0

  var intrinsicLineHeight: CGFloat { lastFontHeight }

  override init(frame: NSRect) {
    super.init(frame: frame)
    wantsLayer = true
    layerContentsRedrawPolicy = .onSetNeedsDisplay
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneTextView programmatically")
  }

  override var isFlipped: Bool { true }
  override var isOpaque: Bool { false }
  override var wantsUpdateLayer: Bool { true }

  func resetForRecycle() {
    lastKey = ""
    plainText = ""
    attributed = NSAttributedString()
    axHidden = false
    setAccessibilityIdentifier("")
    appearance = nil
    boxPaint = nil
    boxBgLayer?.removeFromSuperlayer()
    boxBgLayer = nil
    cachedImage = nil
    cachedImageKey = ""
    layer?.contents = nil
    layer?.backgroundColor = nil
    layer?.borderWidth = 0
    layer?.borderColor = nil
    layer?.cornerRadius = 0
  }

  func configure(
    text: String, font: NSFont, lightInk: UInt32, darkInk: UInt32, hasInk: Bool,
    alignment: NSTextAlignment, decoration: UInt32, spacing: Float, lineHeight: CGFloat?,
    clamp: Int, ellipsis: Bool, whitespace: UInt32, paint: ExactScenePaint? = nil
  ) {
    let displayed = normalizeMacWhitespace(text, whitespace: whitespace)
    let effectiveClamp = macWhitespaceIsNowrap(whitespace) ? 1 : clamp
    let pKey =
      paint.map {
        "\($0.background_light)|\($0.background_dark)|\($0.top_left_x)|\($0.top)|\($0.top_light)|\($0.top_dark)"
      } ?? ""
    let key =
      "\(displayed)|\(font.fontName)|\(font.pointSize)|\(lightInk)|\(darkInk)|\(hasInk)|\(alignment.rawValue)|\(decoration)|\(spacing)|\(lineHeight ?? -1)|\(effectiveClamp)|\(ellipsis)|\(pKey)"
    if key == lastKey { return }
    lastKey = key
    self.plainText = displayed
    self.clamp = effectiveClamp
    self.ellipsis = ellipsis
    self.lineHeight = lineHeight
    self.alignment = alignment
    self.lightInk = lightInk
    self.darkInk = darkInk
    self.hasAuthoredInk = hasInk
    self.boxPaint = paint
    self.lastTextFont = font
    self.lastDecoration = decoration
    self.lastSpacing = spacing
    self.lastFontHeight = lineHeight ?? ceil(font.ascender - font.descender + font.leading)
    rebuildAttributed(font: font, decoration: decoration, spacing: spacing)
    cachedImage = nil
    cachedImageKey = ""
    needsDisplay = true
  }

  func refreshAppearance(font: NSFont, decoration: UInt32, spacing: Float) {
    self.lastTextFont = font
    self.lastDecoration = decoration
    self.lastSpacing = spacing
    rebuildAttributed(font: font, decoration: decoration, spacing: spacing)
    cachedImage = nil
    cachedImageKey = ""
    needsDisplay = true
  }

  private var isDark: Bool {
    macViewIsDark(self)
  }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    rebuildAttributed(font: lastTextFont, decoration: lastDecoration, spacing: lastSpacing)
    cachedImage = nil
    cachedImageKey = ""
    needsDisplay = true
  }

  private func rebuildAttributed(font: NSFont, decoration: UInt32, spacing: Float) {
    let dark = isDark
    let color: NSColor =
      hasAuthoredInk ? packedNSColor(dark ? darkInk : lightInk) : NSColor.labelColor
    let style = NSMutableParagraphStyle()
    style.alignment = alignment
    // Apply explicit line-height on paragraph style only when multiline or needed, and position
    // lines inside CoreText vertically centered within their half-leading (`CSS line-height`).
    if let lh = lineHeight {
      style.minimumLineHeight = lh
      style.maximumLineHeight = lh
    }
    var attrs: [NSAttributedString.Key: Any] = [
      .font: font,
      .foregroundColor: color,
      .paragraphStyle: style,
    ]
    if spacing != 0 { attrs[.kern] = CGFloat(spacing) }
    if macosHasTypography && decoration != 0 {
      for (k, v) in macTextDecoration(decoration) { attrs[k] = v }
    }
    attributed = NSAttributedString(string: plainText, attributes: attrs)
  }

  override func viewDidMoveToWindow() {
    super.viewDidMoveToWindow()
    // Re-resolve authored `light-dark(...)` ink once attached to a window carrying an explicit
    // appearance (e.g. `--exact-appearance dark`), since `configure()` runs before `addSubview`.
    if hasAuthoredInk {
      rebuildAttributed(font: lastTextFont, decoration: lastDecoration, spacing: lastSpacing)
      cachedImage = nil
      cachedImageKey = ""
      needsDisplay = true
    }
  }

  override func viewDidChangeBackingProperties() {
    super.viewDidChangeBackingProperties()
    let scale = window?.backingScaleFactor ?? 2.0
    if scale != cachedScale {
      cachedScale = scale
      cachedImage = nil
      cachedImageKey = ""
      layer?.contentsScale = scale
      needsDisplay = true
    }
  }

  override func hitTest(_ point: NSPoint) -> NSView? {
    // Non-interactive static text passes pointer hits through to enclosing buttons/containers.
    nil
  }

  override func layout() {
    super.layout()
    let scale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2.0
    let pw = max(1, Int(ceil(bounds.width * scale)))
    let ph = max(1, Int(ceil(bounds.height * scale)))
    let sizeKey = "\(pw)x\(ph)"
    if !cachedImageKey.contains("|\(sizeKey)|") {
      needsDisplay = true
    }
  }

  /// Renders CoreText once into a cached `CGImage` assigned to `layer.contents` so moving a view or
  /// scrolling an enclosing clip view performs ZERO glyph redraws (`Exact2 #1762`, `#3603`, `Trap 30`).
  override func updateLayer() {
    guard let layer else { return }
    let dark = isDark
    if let p = boxPaint {
      let bg = dark ? p.background_dark : p.background_light
      layer.backgroundColor = (bg & 255) != 0 ? packedNSColor(bg).cgColor : nil
      let r = min(CGFloat(max(0, p.top_left_x)), min(bounds.width, bounds.height) * 0.5)
      layer.cornerRadius = r
      layer.cornerCurve = .continuous
      let bw = CGFloat(max(p.top, max(p.right, max(p.bottom, p.left))))
      layer.borderWidth = bw
      let bc = dark ? p.top_dark : p.top_light
      layer.borderColor = (bw > 0 && (bc & 255) != 0) ? packedNSColor(bc).cgColor : nil
    } else {
      layer.backgroundColor = nil
      layer.cornerRadius = 0
      layer.borderWidth = 0
      layer.borderColor = nil
    }
    guard attributed.length > 0, bounds.width > 0.5, bounds.height > 0.5 else {
      layer.contents = nil
      cachedImage = nil
      cachedImageKey = ""
      return
    }
    let scale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2.0
    let pw = max(1, Int(ceil(bounds.width * scale)))
    let ph = max(1, Int(ceil(bounds.height * scale)))
    let renderKey = "\(lastKey)|\(pw)x\(ph)|\(dark ? 1 : 0)"
    if renderKey == cachedImageKey, let img = cachedImage {
      if layer.contents == nil {
        layer.contentsScale = scale
        layer.contents = img
      }
      return
    }
    let colorSpace = CGColorSpaceCreateDeviceRGB()
    guard
      let ctx = CGContext(
        data: nil, width: pw, height: ph, bitsPerComponent: 8, bytesPerRow: 0, space: colorSpace,
        bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue
          | CGBitmapInfo.byteOrder32Little.rawValue)
    else { return }
    ctx.scaleBy(x: scale, y: scale)
    ctx.textMatrix = .identity

    // Resolve foreground colour for the live appearance on every render pass so `SceneTextView`
    // never draws stale light-arm ink when configured before mounting into a dark window (`Wave 4a B5` / `Wave 4c B3`).
    var resolvedAttr = attributed
    if hasAuthoredInk {
      let liveColor = packedNSColor(dark ? darkInk : lightInk).cgColor
      let mut = NSMutableAttributedString(attributedString: attributed)
      mut.addAttribute(
        .foregroundColor, value: liveColor,
        range: NSRange(location: 0, length: mut.length))
      resolvedAttr = mut
    } else {
      let ap =
        appearance
        ?? (dark ? NSAppearance(named: .darkAqua) : NSAppearance(named: .aqua))
        ?? effectiveAppearance
      ap.performAsCurrentDrawingAppearance {
        let mut = NSMutableAttributedString(attributedString: attributed)
        mut.addAttribute(
          .foregroundColor, value: NSColor.labelColor.cgColor,
          range: NSRange(location: 0, length: mut.length))
        resolvedAttr = mut
      }
    }

    let framesetter = CTFramesetterCreateWithAttributedString(resolvedAttr)
    // CRITICAL: CoreText omits lines whose ascent+descent+leading exceeds the path rect height by
    // even a subpixel when `bounds.height` is exact `ceil(height)`. Use a tall path and translate
    // line origins from the top so every measured line always paints!
    let tallHeight: CGFloat = 100_000
    let rect = CGRect(x: 0, y: 0, width: max(1, bounds.width), height: tallHeight)
    let path = CGPath(rect: rect, transform: nil)
    let frame = CTFramesetterCreateFrame(framesetter, CFRange(location: 0, length: 0), path, nil)
    let lines = CTFrameGetLines(frame) as! [CTLine]
    let limit = clamp > 0 ? min(clamp, lines.count) : lines.count
    var origins = [CGPoint](repeating: .zero, count: lines.count)
    CTFrameGetLineOrigins(frame, CFRange(location: 0, length: lines.count), &origins)

    // When a `<text>` node carries authored box paint (`background-color`/`border`/`border-radius`,
    // e.g. badges/pills with `padding`), the laid-out bounds include the padding while CoreText
    // draws starting at `(0,0)`. Center the drawn line block horizontally (when not explicitly
    // left/right aligned or when the painted pill is wider than the single line) and vertically
    // within `bounds` so pill text never jams into the top-left corner (`Wave 2 B3`).
    var padX: CGFloat = 0
    var padY: CGFloat = 0
    if boxPaint != nil && limit > 0 {
      var contentH: CGFloat = 0
      var maxLineW: CGFloat = 0
      for i in 0..<limit {
        var asc: CGFloat = 0
        var desc: CGFloat = 0
        var lead: CGFloat = 0
        let w = CGFloat(CTLineGetTypographicBounds(lines[i], &asc, &desc, &lead))
        maxLineW = max(maxLineW, w)
        contentH += lineHeight ?? ceil(asc + desc + lead)
      }
      if bounds.height > contentH + 0.5 {
        padY = floor((bounds.height - contentH) * 0.5)
      }
      if alignment == .natural || alignment == .left {
        if bounds.width > maxLineW + 1.0 {
          padX = floor((bounds.width - maxLineW) * 0.5)
        }
      }
    }

    for i in 0..<limit {
      var line = lines[i]
      if ellipsis && i == limit - 1
        && (limit < lines.count
          || CTLineGetTypographicBounds(line, nil, nil, nil) > Double(bounds.width))
      {
        // Truncate from the remaining substring starting at this line's range so the truncated
        // line fills the full available width before the trailing ellipsis (`CSS -webkit-line-clamp`).
        let range = CTLineGetStringRange(line)
        let remStart = max(0, range.location)
        let remLen = max(0, resolvedAttr.length - remStart)
        let sourceLine: CTLine
        if remLen > range.length {
          let sub = resolvedAttr.attributedSubstring(
            from: NSRange(location: remStart, length: remLen))
          sourceLine = CTLineCreateWithAttributedString(sub)
        } else {
          sourceLine = line
        }
        let truncAttrs = resolvedAttr.attributes(
          at: min(remStart, max(0, resolvedAttr.length - 1)), effectiveRange: nil)
        let token = CTLineCreateWithAttributedString(
          NSAttributedString(string: "\u{2026}", attributes: truncAttrs))
        if let truncated = CTLineCreateTruncatedLine(sourceLine, Double(bounds.width), .end, token)
        {
          line = truncated
        }
      }
      // Place each line baseline using CSS half-leading so explicit `line-height` (e.g. 1.5x)
      // centers glyphs cleanly inside the line box instead of pinning them to the bottom edge.
      let yFromTop: CGFloat
      if let lh = lineHeight {
        var asc: CGFloat = 0
        var desc: CGFloat = 0
        var lead: CGFloat = 0
        _ = CTLineGetTypographicBounds(line, &asc, &desc, &lead)
        let halfLeading = (lh - (asc + desc)) * 0.5
        yFromTop = padY + CGFloat(i) * lh + halfLeading + asc
      } else {
        yFromTop = padY + (tallHeight - origins[i].y)
      }
      ctx.textPosition = CGPoint(x: origins[i].x + padX, y: bounds.height - yFromTop)
      CTLineDraw(line, ctx)
    }
    if let img = ctx.makeImage() {
      cachedImage = img
      cachedImageKey = renderKey
      cachedScale = scale
      layer.contentsScale = scale
      // On flipped `NSView` (`layer.isGeometryFlipped == true`), `.bottomLeft` pins row 0 (top of
      // the upright `CGImage`) to the top-left of the view (`y = 0`).
      layer.contentsGravity = .bottomLeft
      layer.contents = img
    }
  }

  override func isAccessibilityElement() -> Bool { !axHidden }
  override func accessibilityRole() -> NSAccessibility.Role? { .staticText }
  override func accessibilityValue() -> Any? { plainText }
  override func accessibilityLabel() -> String? { plainText }
}

/// Interactive pressable text control (`text href="..."` or pressable `<text>`), wrapping a
/// `SceneTextView` so link clicks, keyboard activation, focus ring, cursor, and VoiceOver work.
final class SceneLinkTextView: SceneControlView {
  let textView = SceneTextView(frame: .zero)

  override init(nodeId: UInt32, frame: NSRect = .zero) {
    super.init(nodeId: nodeId, frame: frame)
    addSubview(textView)
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneLinkTextView programmatically")
  }

  override func layout() {
    super.layout()
    if textView.frame != bounds { textView.frame = bounds }
  }

  override func resetForRecycle(newId: UInt32) {
    super.resetForRecycle(newId: newId)
    textView.resetForRecycle()
  }
}

/// Resolves light/dark scheme for `view`, honoring any explicit `ColourScope` `appearance` on
/// `view` or an ancestor before falling back to the window/effective appearance.
func macViewIsDark(_ view: NSView) -> Bool {
  var cur: NSView? = view
  while let v = cur {
    if let explicit = v.appearance {
      return explicit.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
    }
    cur = v.superview
  }
  let ap = view.window?.appearance ?? view.effectiveAppearance
  return ap.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
}

func packedNSColor(_ rgba: UInt32) -> NSColor {
  NSColor(
    srgbRed: CGFloat((rgba >> 24) & 255) / 255.0,
    green: CGFloat((rgba >> 16) & 255) / 255.0,
    blue: CGFloat((rgba >> 8) & 255) / 255.0,
    alpha: CGFloat(rgba & 255) / 255.0)
}
