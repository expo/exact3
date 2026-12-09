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

/// Draw item inside an immutable `RowRasterSnapshot`.
public enum RowRasterDrawItem: Sendable {
  case box(
    rect: CGRect,
    fill: RowRasterRGBA?,
    borderColor: RowRasterRGBA?,
    borderWidth: CGFloat,
    cornerRadius: CGFloat
  )
  case text(
    rect: CGRect,
    text: String,
    fontSize: CGFloat,
    bold: Bool,
    color: RowRasterRGBA
  )
  case image(
    rect: CGRect,
    cgImage: CGImage,
    cornerRadius: CGFloat,
    contentMode: RowRasterImageContentMode
  )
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

/// Pure off-main CoreGraphics + CoreText tile painter (zero UIKit calls, LLP 1238.000 D2).
public enum RowRasterPainter {
  public static func render(_ snapshot: RowRasterSnapshot) -> CGImage? {
    let widthPx = Int(snapshot.key.widthPx)
    let heightPx = Int(snapshot.key.heightPx)
    guard widthPx > 0, heightPx > 0, snapshot.scale > 0, snapshot.key.alignedByteCount != nil else {
      return nil
    }
    let bytesPerRow = ((widthPx * 4) + 15) & ~15
    let colorSpace = CGColorSpaceCreateDeviceRGB()
    let bitmapInfo = CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue)
    guard
      let context = CGContext(
        data: nil,
        width: widthPx,
        height: heightPx,
        bitsPerComponent: 8,
        bytesPerRow: bytesPerRow,
        space: colorSpace,
        bitmapInfo: bitmapInfo.rawValue
      )
    else {
      return nil
    }
    context.clear(CGRect(x: 0, y: 0, width: widthPx, height: heightPx))
    // Flip into top-left point coordinates for boxes.
    context.saveGState()
    context.translateBy(x: 0, y: CGFloat(heightPx))
    context.scaleBy(x: snapshot.scale, y: -snapshot.scale)

    for item in snapshot.items {
      switch item {
      case .box(let rect, let fill, let borderColor, let borderWidth, let cornerRadius):
        let clampedRadius = min(cornerRadius, min(rect.width, rect.height) * 0.5)
        let path: CGPath
        if clampedRadius > 0 {
          path = CGPath(
            roundedRect: rect, cornerWidth: clampedRadius, cornerHeight: clampedRadius,
            transform: nil)
        } else {
          path = CGPath(rect: rect, transform: nil)
        }
        if let fill, fill.a > 0 {
          context.setFillColor(red: fill.r, green: fill.g, blue: fill.b, alpha: fill.a)
          context.addPath(path)
          context.fillPath()
        }
        if let borderColor, borderColor.a > 0, borderWidth > 0 {
          context.setStrokeColor(
            red: borderColor.r, green: borderColor.g, blue: borderColor.b, alpha: borderColor.a)
          context.setLineWidth(borderWidth)
          context.addPath(path)
          context.strokePath()
        }
      case .text(let rect, let text, let fontSize, let bold, let color):
        guard !text.isEmpty, rect.width > 0, rect.height > 0, fontSize > 0 else { continue }
        drawText(
          in: context,
          rect: rect,
          text: text,
          fontSize: fontSize,
          bold: bold,
          color: color,
          colorSpace: colorSpace
        )
      case .image(let rect, let cgImage, let cornerRadius, let contentMode):
        guard rect.width > 0, rect.height > 0, cgImage.width > 0, cgImage.height > 0 else {
          continue
        }
        drawImage(
          in: context,
          rect: rect,
          cgImage: cgImage,
          cornerRadius: cornerRadius,
          contentMode: contentMode
        )
      }
    }
    context.restoreGState()
    return context.makeImage()
  }

  private static func drawText(
    in context: CGContext,
    rect: CGRect,
    text: String,
    fontSize: CGFloat,
    bold: Bool,
    color: RowRasterRGBA,
    colorSpace: CGColorSpace
  ) {
    let uiFontType: CTFontUIFontType = bold ? .emphasizedSystem : .system
    guard let font = CTFontCreateUIFontForLanguage(uiFontType, fontSize, nil) else { return }
    let cgColor = CGColor(
      colorSpace: colorSpace, components: [color.r, color.g, color.b, color.a])
    var attributes: [CFString: Any] = [kCTFontAttributeName: font]
    if let cgColor {
      attributes[kCTForegroundColorAttributeName] = cgColor
    }
    let attributed = CFAttributedStringCreate(
      kCFAllocatorDefault, text as CFString, attributes as CFDictionary)
    guard let attributed else { return }
    let framesetter = CTFramesetterCreateWithAttributedString(attributed)
    // CoreText expects an unflipped (bottom-left) text coordinate space.
    context.saveGState()
    context.translateBy(x: rect.minX, y: rect.maxY)
    context.scaleBy(x: 1, y: -1)
    let framePath = CGPath(
      rect: CGRect(x: 0, y: 0, width: rect.width, height: rect.height), transform: nil)
    let frame = CTFramesetterCreateFrame(
      framesetter, CFRange(location: 0, length: 0), framePath, nil)
    CTFrameDraw(frame, context)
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
    context.interpolationQuality = .high
    context.draw(cgImage, in: dest)
    context.restoreGState()
  }
}
