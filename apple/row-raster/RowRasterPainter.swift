import CoreGraphics
import CoreText
import Foundation

/// Premultiplied sRGB color record for pure off-main painting (zero UIKit types).
public struct RowRasterRGBA: Equatable, Sendable {
  public let r: CGFloat
  public let g: CGFloat
  public let b: CGFloat
  public let a: CGFloat

  public init(r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat = 1) {
    self.r = r
    self.g = g
    self.b = b
    self.a = a
  }
}

/// Content scaling mode for pre-decoded `.image` items inside `RowRasterSnapshot`.
public enum RowRasterImageContentMode: Int, Equatable, Sendable {
  case fill = 0
  case aspectFit = 1
  case aspectFill = 2
}

/// Per-side CSS border specification (`LLP 1250.002` D1).
public struct RowRasterBorderSide: Equatable, Sendable {
  public let width: CGFloat
  public let color: RowRasterRGBA?

  public init(width: CGFloat = 0, color: RowRasterRGBA? = nil) {
    self.width = width
    self.color = color
  }
}

/// Styled typography attributes captured from `Table::TextStyle` (`LLP 1250.002` D1).
public struct RowRasterTextStyle: Equatable, Sendable {
  public let weight: UInt32
  public let italic: Bool
  public let alignment: UInt8
  public let clamp: UInt32
  public let ellipsis: Bool
  public let tabularNums: Bool
  public let lineHeight: CGFloat?
  public let rtl: Bool
  public let monospace: Bool
  /// CSS `WhiteSpace` enum ordinal matching `kernel/tables/schema.json`:
  /// `0 = normal`, `1 = pre-wrap`, `2 = nowrap`, `3 = pre-line`, `4 = pre`.
  public let whiteSpace: UInt8

  public init(
    weight: UInt32 = 0,
    italic: Bool = false,
    alignment: UInt8 = 0,
    clamp: UInt32 = 0,
    ellipsis: Bool = false,
    tabularNums: Bool = false,
    lineHeight: CGFloat? = nil,
    rtl: Bool = false,
    monospace: Bool = false,
    whiteSpace: UInt8 = 0
  ) {
    self.weight = weight
    self.italic = italic
    self.alignment = alignment
    self.clamp = clamp
    self.ellipsis = ellipsis
    self.tabularNums = tabularNums
    self.lineHeight = lineHeight
    self.rtl = rtl
    self.monospace = monospace
    self.whiteSpace = whiteSpace
  }
}

/// Draw item inside an immutable `RowRasterSnapshot`.
public enum RowRasterDrawItem: Sendable {
  case box(
    rect: CGRect,
    fill: RowRasterRGBA?,
    borderColor: RowRasterRGBA?,
    borderWidth: CGFloat,
    cornerRadius: CGFloat
  )
  case styledBox(
    rect: CGRect,
    fill: RowRasterRGBA?,
    top: RowRasterBorderSide,
    right: RowRasterBorderSide,
    bottom: RowRasterBorderSide,
    left: RowRasterBorderSide,
    cornerRadius: CGFloat
  )
  case text(
    rect: CGRect,
    text: String,
    fontSize: CGFloat,
    bold: Bool,
    color: RowRasterRGBA
  )
  case styledText(
    rect: CGRect,
    text: String,
    fontSize: CGFloat,
    style: RowRasterTextStyle,
    color: RowRasterRGBA
  )
  case image(
    rect: CGRect,
    cgImage: CGImage,
    cornerRadius: CGFloat,
    contentMode: RowRasterImageContentMode
  )
  case pushClip(rect: CGRect, cornerRadius: CGFloat)
  case popClip
}

/// Immutable, `Sendable` snapshot captured on main from committed scene data (LLP 1238.000 D1).
public struct RowRasterSnapshot: Sendable {
  public let key: RowRasterKey
  public let sizePt: CGSize
  public let scale: CGFloat
  public let isOpaque: Bool
  public let items: [RowRasterDrawItem]

  public init(
    key: RowRasterKey,
    sizePt: CGSize,
    scale: CGFloat,
    isOpaque: Bool,
    items: [RowRasterDrawItem]
  ) {
    self.key = key
    self.sizePt = sizePt
    self.scale = scale
    self.isOpaque = isOpaque
    self.items = items
  }
}

/// Session-owned, thread-safe CoreText font & CGColorSpace cache (`P12`: zero global mutable state).
public final class RowRasterRenderCache: @unchecked Sendable {
  private struct FontKey: Hashable {
    let sizeBits: UInt
    let weight: UInt32
    let flags: UInt8
  }

  public let colorSpace: CGColorSpace =
    CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB()
  private let lock = NSLock()
  private var fonts: [FontKey: CTFont] = [:]

  public init() {}

  public func font(size: CGFloat, style: RowRasterTextStyle) -> CTFont? {
    let flags: UInt8 =
      (style.italic ? 1 : 0) | (style.tabularNums ? 2 : 0) | (style.monospace ? 4 : 0)
    let key = FontKey(sizeBits: size.bitPattern, weight: style.weight, flags: flags)
    lock.lock()
    if let hit = fonts[key] {
      lock.unlock()
      return hit
    }
    lock.unlock()

    guard let built = RowRasterPainter.buildCTFont(size: size, style: style) else { return nil }
    lock.lock()
    if fonts.count >= 256 { fonts.removeAll(keepingCapacity: true) }
    fonts[key] = built
    lock.unlock()
    return built
  }

  public func clear() {
    lock.lock()
    fonts.removeAll(keepingCapacity: false)
    lock.unlock()
  }
}

/// Pure off-main CoreGraphics + CoreText tile painter (zero UIKit calls, LLP 1238.000 D2, LLP 1250.002 D1).
public enum RowRasterPainter {
  public static func render(_ snapshot: RowRasterSnapshot, cache: RowRasterRenderCache? = nil)
    -> CGImage?
  {
    let widthPx = Int(snapshot.key.widthPx)
    let heightPx = Int(snapshot.key.heightPx)
    guard widthPx > 0, heightPx > 0, snapshot.scale > 0, snapshot.key.alignedByteCount != nil else {
      return nil
    }
    let bytesPerRow = ((widthPx * 4) + 15) & ~15
    let colorSpace =
      cache?.colorSpace ?? CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB()
    // Native Apple GPU BGRA8 / BGRX8 format (zero CoreAnimation swizzle copy on upload, LLP 1250.002 D1).
    let alphaInfo: CGImageAlphaInfo = snapshot.isOpaque ? .noneSkipFirst : .premultipliedFirst
    let bitmapInfo = CGBitmapInfo.byteOrder32Little.rawValue | alphaInfo.rawValue
    guard
      let context = CGContext(
        data: nil,
        width: widthPx,
        height: heightPx,
        bitsPerComponent: 8,
        bytesPerRow: bytesPerRow,
        space: colorSpace,
        bitmapInfo: bitmapInfo
      )
    else {
      return nil
    }
    if !snapshot.isOpaque {
      context.clear(CGRect(x: 0, y: 0, width: widthPx, height: heightPx))
    }
    // Flip into top-left point coordinates for boxes.
    context.saveGState()
    context.translateBy(x: 0, y: CGFloat(heightPx))
    context.scaleBy(x: snapshot.scale, y: -snapshot.scale)

    var clipDepth = 0
    for item in snapshot.items {
      switch item {
      case .box(let rect, let fill, let borderColor, let borderWidth, let cornerRadius):
        let side = RowRasterBorderSide(width: borderWidth, color: borderColor)
        drawStyledBox(
          in: context, rect: rect, fill: fill, top: side, right: side, bottom: side, left: side,
          cornerRadius: cornerRadius)
      case .styledBox(let rect, let fill, let top, let right, let bottom, let left, let radius):
        drawStyledBox(
          in: context, rect: rect, fill: fill, top: top, right: right, bottom: bottom, left: left,
          cornerRadius: radius)
      case .text(let rect, let text, let fontSize, let bold, let color):
        guard !text.isEmpty, rect.width > 0, rect.height > 0, fontSize > 0 else { continue }
        let style = RowRasterTextStyle(weight: bold ? 600 : 0)
        drawStyledText(
          in: context, rect: rect, text: text, fontSize: fontSize, style: style, color: color,
          colorSpace: colorSpace, cache: cache)
      case .styledText(let rect, let text, let fontSize, let style, let color):
        guard !text.isEmpty, rect.width > 0, rect.height > 0, fontSize > 0 else { continue }
        drawStyledText(
          in: context, rect: rect, text: text, fontSize: fontSize, style: style, color: color,
          colorSpace: colorSpace, cache: cache)
      case .image(let rect, let cgImage, let cornerRadius, let contentMode):
        guard rect.width > 0, rect.height > 0, cgImage.width > 0, cgImage.height > 0 else {
          continue
        }
        drawImage(
          in: context, rect: rect, cgImage: cgImage, cornerRadius: cornerRadius,
          contentMode: contentMode)
      case .pushClip(let rect, let cornerRadius):
        context.saveGState()
        clipDepth += 1
        let r = min(max(0, cornerRadius), min(max(0, rect.width), max(0, rect.height)) * 0.5)
        if r > 0 {
          context.addPath(
            CGPath(roundedRect: rect, cornerWidth: r, cornerHeight: r, transform: nil))
          context.clip()
        } else {
          context.clip(to: rect)
        }
      case .popClip:
        if clipDepth > 0 {
          context.restoreGState()
          clipDepth -= 1
        }
      }
    }
    while clipDepth > 0 {
      context.restoreGState()
      clipDepth -= 1
    }
    context.restoreGState()
    return context.makeImage()
  }

  private static func drawStyledBox(
    in context: CGContext,
    rect: CGRect,
    fill: RowRasterRGBA?,
    top: RowRasterBorderSide,
    right: RowRasterBorderSide,
    bottom: RowRasterBorderSide,
    left: RowRasterBorderSide,
    cornerRadius: CGFloat
  ) {
    guard rect.width > 0, rect.height > 0 else { return }
    let r = min(max(0, cornerRadius), min(rect.width, rect.height) * 0.5)
    let uniform =
      top == right && top == bottom && top == left
    if let fill, fill.a > 0 {
      context.setFillColor(red: fill.r, green: fill.g, blue: fill.b, alpha: fill.a)
      if r > 0 {
        context.addPath(CGPath(roundedRect: rect, cornerWidth: r, cornerHeight: r, transform: nil))
        context.fillPath()
      } else {
        context.fill(rect)
      }
    }
    if uniform {
      if let bc = top.color, bc.a > 0, top.width > 0 {
        let bw = min(top.width, min(rect.width, rect.height) * 0.5)
        let inset = rect.insetBy(dx: bw * 0.5, dy: bw * 0.5)
        let ir = max(0, r - bw * 0.5)
        context.setStrokeColor(red: bc.r, green: bc.g, blue: bc.b, alpha: bc.a)
        context.setLineWidth(bw)
        if ir > 0 {
          context.addPath(
            CGPath(roundedRect: inset, cornerWidth: ir, cornerHeight: ir, transform: nil))
        } else {
          context.addPath(CGPath(rect: inset, transform: nil))
        }
        context.strokePath()
      }
      return
    }
    // Non-uniform per-side borders: clip to rounded rect if needed, then draw filled inner strips.
    let needsClip = r > 0
    if needsClip {
      context.saveGState()
      context.addPath(CGPath(roundedRect: rect, cornerWidth: r, cornerHeight: r, transform: nil))
      context.clip()
    }
    if let bc = top.color, bc.a > 0, top.width > 0 {
      context.setFillColor(red: bc.r, green: bc.g, blue: bc.b, alpha: bc.a)
      context.fill(CGRect(x: rect.minX, y: rect.minY, width: rect.width, height: top.width))
    }
    if let bc = bottom.color, bc.a > 0, bottom.width > 0 {
      context.setFillColor(red: bc.r, green: bc.g, blue: bc.b, alpha: bc.a)
      context.fill(
        CGRect(
          x: rect.minX, y: rect.maxY - bottom.width, width: rect.width, height: bottom.width))
    }
    if let bc = left.color, bc.a > 0, left.width > 0 {
      context.setFillColor(red: bc.r, green: bc.g, blue: bc.b, alpha: bc.a)
      context.fill(CGRect(x: rect.minX, y: rect.minY, width: left.width, height: rect.height))
    }
    if let bc = right.color, bc.a > 0, right.width > 0 {
      context.setFillColor(red: bc.r, green: bc.g, blue: bc.b, alpha: bc.a)
      context.fill(
        CGRect(
          x: rect.maxX - right.width, y: rect.minY, width: right.width, height: rect.height))
    }
    if needsClip { context.restoreGState() }
  }

  fileprivate static func buildCTFont(size: CGFloat, style: RowRasterTextStyle) -> CTFont? {
    // Map CSS weight (100..900) to CoreText kCTFontWeightTrait (-0.8..0.62) matching Apple SF Pro.
    let weightTrait: CGFloat
    if style.weight == 0 || style.weight == 400 {
      weightTrait = 0.0
    } else {
      let stops: [CGFloat] = [-0.8, -0.6, -0.4, 0.0, 0.23, 0.3, 0.4, 0.56, 0.62]
      let p = min(8.0, max(0.0, CGFloat(style.weight) / 100.0 - 1.0))
      let lo = Int(p)
      let hi = min(8, lo + 1)
      weightTrait = stops[lo] + (stops[hi] - stops[lo]) * (p - CGFloat(lo))
    }
    let base: CTFont?
    if style.monospace {
      base =
        CTFontCreateUIFontForLanguage(.userFixedPitch, size, nil)
        ?? CTFontCreateUIFontForLanguage(.system, size, nil)
    } else {
      base = CTFontCreateUIFontForLanguage(.system, size, nil)
    }
    guard let base else { return nil }
    if weightTrait == 0 && !style.italic && !style.tabularNums {
      return base
    }
    var traits: [CFString: Any] = [:]
    if weightTrait != 0 {
      traits[kCTFontWeightTrait] = weightTrait
    }
    if style.italic {
      traits[kCTFontSymbolicTrait] = CTFontSymbolicTraits.traitItalic.rawValue
    }
    var attrs: [CFString: Any] = [:]
    if !traits.isEmpty {
      attrs[kCTFontTraitsAttribute] = traits
    }
    if style.tabularNums {
      let feat: [[CFString: Any]] = [
        [kCTFontFeatureTypeIdentifierKey: 6, kCTFontFeatureSelectorIdentifierKey: 0]
      ]
      attrs[kCTFontFeatureSettingsAttribute] = feat
    }
    let desc = CTFontDescriptorCreateWithAttributes(attrs as CFDictionary)
    return CTFontCreateCopyWithAttributes(base, size, nil, desc)
  }

  /// CSS `WhiteSpace` normalization matching `Typography.swift::paragraphText` and
  /// `CoreTextMeasure.swift::normalizeWhitespace` (`kernel/tables/schema.json`:
  /// `0 = normal`, `1 = pre-wrap`, `2 = nowrap`, `3 = pre-line`, `4 = pre`).
  private static func normalizeWhitespace(_ raw: String, whiteSpace: UInt8) -> String {
    guard !raw.isEmpty else { return raw }
    if whiteSpace == 1 || whiteSpace == 4 {
      guard raw.utf16.contains(0x0D) else { return raw }
      var out = ""
      out.reserveCapacity(raw.utf8.count)
      var prevWasCR = false
      for scalar in raw.unicodeScalars {
        if scalar == "\r" {
          out.append("\n")
          prevWasCR = true
        } else if scalar == "\n" {
          if prevWasCR {
            prevWasCR = false
          } else {
            out.append("\n")
          }
        } else {
          prevWasCR = false
          out.unicodeScalars.append(scalar)
        }
      }
      return out
    }
    let isPreLine = whiteSpace == 3
    var needsCollapse = false
    var prevSpace = true
    for u in raw.utf16 {
      if u == 0x20 {
        if prevSpace {
          needsCollapse = true
          break
        }
        prevSpace = true
      } else if u == 0x0A {
        if !isPreLine || prevSpace {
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
    if !needsCollapse && !prevSpace { return raw }
    // Normalize CRLF/CR and collapse whitespace using Unicode scalars so Swift does not fuse
    // "\r\n" into a single grapheme cluster Character.
    var out = ""
    out.reserveCapacity(raw.utf8.count)
    var inSpace = false
    var prevWasCR = false
    for scalar in raw.unicodeScalars {
      if scalar == "\r" {
        if isPreLine {
          if out.last == " " { out.removeLast() }
          out.append("\n")
          inSpace = true
        } else if !inSpace && !out.isEmpty {
          out.append(" ")
          inSpace = true
        }
        prevWasCR = true
        continue
      }
      if scalar == "\n" {
        if prevWasCR {
          prevWasCR = false
          continue
        }
        if isPreLine {
          if out.last == " " { out.removeLast() }
          out.append("\n")
          inSpace = true
        } else if !inSpace && !out.isEmpty {
          out.append(" ")
          inSpace = true
        }
      } else if scalar == " " || scalar == "\t" || scalar == "\u{0C}" {
        prevWasCR = false
        if !inSpace && !out.isEmpty {
          out.append(" ")
          inSpace = true
        }
      } else {
        prevWasCR = false
        out.unicodeScalars.append(scalar)
        inSpace = false
      }
    }
    if out.last == " " { out.removeLast() }
    return out
  }

  private static func drawStyledText(
    in context: CGContext,
    rect: CGRect,
    text rawText: String,
    fontSize: CGFloat,
    style: RowRasterTextStyle,
    color: RowRasterRGBA,
    colorSpace: CGColorSpace,
    cache: RowRasterRenderCache?
  ) {
    let text = normalizeWhitespace(rawText, whiteSpace: style.whiteSpace)
    guard !text.isEmpty,
      let font = cache?.font(size: fontSize, style: style)
        ?? buildCTFont(size: fontSize, style: style)
    else { return }
    let cgColor = CGColor(
      colorSpace: colorSpace, components: [color.r, color.g, color.b, color.a])
    let ascent = CTFontGetAscent(font)
    let descent = CTFontGetDescent(font)
    let leading = CTFontGetLeading(font)
    let naturalLineH = ceil(ascent + descent + leading)
    let isPre = style.whiteSpace == 4
    let isSingleLine =
      !text.contains("\n") && (style.clamp == 1 || isPre || rect.height <= naturalLineH * 1.45)

    // Fast single-line CTLineDraw path (zero CTFramesetter allocation, LLP 1250.002 D1).
    if isSingleLine {
      var attributes: [CFString: Any] = [kCTFontAttributeName: font]
      if let cgColor { attributes[kCTForegroundColorAttributeName] = cgColor }
      guard
        let attributed = CFAttributedStringCreate(
          kCFAllocatorDefault, text as CFString, attributes as CFDictionary)
      else { return }
      var line = CTLineCreateWithAttributedString(attributed)
      var lineWidth = CTLineGetTypographicBounds(line, nil, nil, nil)
      if style.ellipsis && lineWidth > rect.width + 0.5 {
        if let truncAttr = CFAttributedStringCreate(
          kCFAllocatorDefault, "…" as CFString, attributes as CFDictionary)
        {
          let token = CTLineCreateWithAttributedString(truncAttr)
          if let truncated = CTLineCreateTruncatedLine(line, Double(rect.width), .end, token) {
            line = truncated
            lineWidth = CTLineGetTypographicBounds(line, nil, nil, nil)
          }
        }
      }
      let dx: CGFloat
      switch style.alignment {
      case 1: dx = max(0, (rect.width - CGFloat(lineWidth)) * 0.5)
      case 2: dx = max(0, rect.width - CGFloat(lineWidth))
      case 4: dx = 0
      default: dx = style.rtl ? max(0, rect.width - CGFloat(lineWidth)) : 0
      }
      let extraLeading = style.lineHeight.map { ($0 - ascent - descent) * 0.5 } ?? 0
      let baselineY = rect.minY + ascent + extraLeading
      context.saveGState()
      context.clip(to: rect)
      context.textMatrix = .identity
      // Context is Y-flipped (top-left origin); flip locally around baseline for upright glyphs.
      context.translateBy(x: rect.minX + dx, y: baselineY)
      context.scaleBy(x: 1, y: -1)
      context.textPosition = .zero
      CTLineDraw(line, context)
      context.restoreGState()
      return
    }

    // Multi-line `white-space: pre` (no soft wrapping; explicit `\n` breaks only, clipped to `rect`).
    if isPre {
      let stepH = style.lineHeight ?? naturalLineH
      let extraLeading = style.lineHeight.map { ($0 - ascent - descent) * 0.5 } ?? 0
      var attributes: [CFString: Any] = [kCTFontAttributeName: font]
      if let cgColor { attributes[kCTForegroundColorAttributeName] = cgColor }
      let rawLines = text.split(separator: "\n", omittingEmptySubsequences: false)
      let maxLines = style.clamp > 0 ? min(Int(style.clamp), rawLines.count) : rawLines.count
      context.saveGState()
      context.clip(to: rect)
      context.textMatrix = .identity
      for i in 0..<maxLines {
        let segment = String(rawLines[i])
        let hidesMoreLines =
          style.ellipsis && style.clamp > 0 && i == maxLines - 1 && rawLines.count > maxLines
        if segment.isEmpty && !hidesMoreLines { continue }
        guard
          let attributed = CFAttributedStringCreate(
            kCFAllocatorDefault, (segment.isEmpty ? "…" : segment) as CFString,
            attributes as CFDictionary)
        else { continue }
        var line = CTLineCreateWithAttributedString(attributed)
        var lineWidth = CTLineGetTypographicBounds(line, nil, nil, nil)
        let truncatesWidth =
          style.ellipsis && style.clamp > 0 && i == maxLines - 1 && lineWidth > rect.width + 0.5
        if hidesMoreLines && !segment.isEmpty {
          let withEllipsis = segment + "…"
          if let ellipAttr = CFAttributedStringCreate(
            kCFAllocatorDefault, withEllipsis as CFString, attributes as CFDictionary)
          {
            let ellipLine = CTLineCreateWithAttributedString(ellipAttr)
            let ellipWidth = CTLineGetTypographicBounds(ellipLine, nil, nil, nil)
            if ellipWidth <= rect.width + 0.5 {
              line = ellipLine
              lineWidth = ellipWidth
            } else if let truncAttr = CFAttributedStringCreate(
              kCFAllocatorDefault, "…" as CFString, attributes as CFDictionary)
            {
              let token = CTLineCreateWithAttributedString(truncAttr)
              if let truncated = CTLineCreateTruncatedLine(
                ellipLine, Double(rect.width), .end, token)
              {
                line = truncated
                lineWidth = CTLineGetTypographicBounds(line, nil, nil, nil)
              }
            }
          }
        } else if truncatesWidth {
          if let truncAttr = CFAttributedStringCreate(
            kCFAllocatorDefault, "…" as CFString, attributes as CFDictionary)
          {
            let token = CTLineCreateWithAttributedString(truncAttr)
            if let truncated = CTLineCreateTruncatedLine(line, Double(rect.width), .end, token) {
              line = truncated
              lineWidth = CTLineGetTypographicBounds(line, nil, nil, nil)
            }
          }
        }
        let dx: CGFloat
        switch style.alignment {
        case 1: dx = max(0, (rect.width - CGFloat(lineWidth)) * 0.5)
        case 2: dx = max(0, rect.width - CGFloat(lineWidth))
        case 4: dx = 0
        default: dx = style.rtl ? max(0, rect.width - CGFloat(lineWidth)) : 0
        }
        let baselineY = rect.minY + CGFloat(i) * stepH + ascent + extraLeading
        context.saveGState()
        context.translateBy(x: rect.minX + dx, y: baselineY)
        context.scaleBy(x: 1, y: -1)
        context.textPosition = .zero
        CTLineDraw(line, context)
        context.restoreGState()
      }
      context.restoreGState()
      return
    }

    // Multi-line path with alignment, writing direction, optional line-clamp, and +4 pt height pad.
    var ctAlign: CTTextAlignment
    switch style.alignment {
    case 1: ctAlign = .center
    case 2: ctAlign = .right
    case 3: ctAlign = .justified
    case 4: ctAlign = .left
    default: ctAlign = .natural
    }
    var alignCopy = ctAlign
    var baseDir: CTWritingDirection = style.rtl ? .rightToLeft : .natural
    var minLH: CGFloat = style.lineHeight ?? 0
    var maxLH: CGFloat = style.lineHeight ?? 0
    let hasLineHeight = style.lineHeight != nil
    let para: CTParagraphStyle = withUnsafePointer(to: &alignCopy) { alignPtr in
      withUnsafePointer(to: &baseDir) { dirPtr in
        withUnsafePointer(to: &minLH) { minPtr in
          withUnsafePointer(to: &maxLH) { maxPtr in
            var settings: [CTParagraphStyleSetting] = [
              CTParagraphStyleSetting(
                spec: .alignment, valueSize: MemoryLayout<CTTextAlignment>.size, value: alignPtr),
              CTParagraphStyleSetting(
                spec: .baseWritingDirection, valueSize: MemoryLayout<CTWritingDirection>.size,
                value: dirPtr),
            ]
            if hasLineHeight {
              settings.append(
                CTParagraphStyleSetting(
                  spec: .minimumLineHeight, valueSize: MemoryLayout<CGFloat>.size, value: minPtr))
              settings.append(
                CTParagraphStyleSetting(
                  spec: .maximumLineHeight, valueSize: MemoryLayout<CGFloat>.size, value: maxPtr))
            }
            return CTParagraphStyleCreate(settings, settings.count)
          }
        }
      }
    }
    var attributes: [CFString: Any] = [
      kCTFontAttributeName: font,
      kCTParagraphStyleAttributeName: para,
    ]
    if let cgColor { attributes[kCTForegroundColorAttributeName] = cgColor }
    guard
      let attributed = CFAttributedStringCreate(
        kCFAllocatorDefault, text as CFString, attributes as CFDictionary)
    else { return }
    let framesetter = CTFramesetterCreateWithAttributedString(attributed)
    let pad: CGFloat = 4.0
    let frameH = rect.height + pad
    let framePath = CGPath(
      rect: CGRect(x: 0, y: 0, width: rect.width, height: frameH), transform: nil)
    let frame = CTFramesetterCreateFrame(
      framesetter, CFRange(location: 0, length: 0), framePath, nil)
    context.saveGState()
    context.clip(to: rect)
    // CoreText frame space is bottom-left; align frame top (y=frameH) with rect.minY.
    context.translateBy(x: rect.minX, y: rect.minY + frameH)
    context.scaleBy(x: 1, y: -1)
    let lines = CTFrameGetLines(frame) as! [CTLine]
    let maxLines = style.clamp > 0 ? min(Int(style.clamp), lines.count) : lines.count
    if maxLines > 0 {
      var origins = [CGPoint](repeating: .zero, count: lines.count)
      CTFrameGetLineOrigins(frame, CFRange(location: 0, length: lines.count), &origins)
      for i in 0..<maxLines {
        var line = lines[i]
        if style.ellipsis && style.clamp > 0 && i == maxLines - 1 && lines.count > maxLines {
          let range = CTLineGetStringRange(line)
          let restRange = CFRange(
            location: range.location,
            length: CFAttributedStringGetLength(attributed) - range.location
          )
          if let tailAttr = CFAttributedStringCreateWithSubstring(
            kCFAllocatorDefault, attributed, restRange),
            let truncAttr = CFAttributedStringCreate(
              kCFAllocatorDefault, "…" as CFString, attributes as CFDictionary)
          {
            let fullTail = CTLineCreateWithAttributedString(tailAttr)
            let token = CTLineCreateWithAttributedString(truncAttr)
            if let truncated = CTLineCreateTruncatedLine(fullTail, Double(rect.width), .end, token)
            {
              line = truncated
            }
          }
        }
        context.textPosition = origins[i]
        CTLineDraw(line, context)
      }
    }
    context.restoreGState()
  }

  private static func drawImage(
    in context: CGContext,
    rect: CGRect,
    cgImage: CGImage,
    cornerRadius: CGFloat,
    contentMode: RowRasterImageContentMode
  ) {
    let clampedRadius = min(max(0, cornerRadius), min(rect.width, rect.height) * 0.5)
    let clipPath =
      clampedRadius > 0
      ? CGPath(
        roundedRect: rect, cornerWidth: clampedRadius, cornerHeight: clampedRadius, transform: nil)
      : CGPath(rect: rect, transform: nil)
    let srcW = CGFloat(cgImage.width)
    let srcH = CGFloat(cgImage.height)
    let dest: CGRect
    switch contentMode {
    case .fill:
      dest = rect
    case .aspectFit:
      let scale = min(rect.width / srcW, rect.height / srcH)
      let w = srcW * scale
      let h = srcH * scale
      dest = CGRect(
        x: rect.minX + (rect.width - w) * 0.5,
        y: rect.minY + (rect.height - h) * 0.5,
        width: w,
        height: h
      )
    case .aspectFill:
      let scale = max(rect.width / srcW, rect.height / srcH)
      let w = srcW * scale
      let h = srcH * scale
      dest = CGRect(
        x: rect.minX + (rect.width - w) * 0.5,
        y: rect.minY + (rect.height - h) * 0.5,
        width: w,
        height: h
      )
    }
    context.saveGState()
    context.addPath(clipPath)
    context.clip()
    // Flip locally back into upright CoreGraphics image space inside the top-left flipped context.
    context.translateBy(x: 0, y: dest.minY + dest.maxY)
    context.scaleBy(x: 1, y: -1)
    context.interpolationQuality = .low
    context.draw(cgImage, in: dest)
    context.restoreGState()
  }
}
