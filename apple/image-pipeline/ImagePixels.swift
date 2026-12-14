import CoreGraphics
import Foundation
import ImageIO

enum ImagePixels {
  // ImageIO limits the longest edge. For a crop the short edge must
  // still cover the box. The requested size already includes display scale.
  static func longestEdge(_ natural: CGSize, pixels: CGSize, fit: UInt32) -> CGFloat {
    let longest = max(natural.width, natural.height)
    if fit == 4 { return longest }
    let x = pixels.width / natural.width
    let y = pixels.height / natural.height
    let factor = fit == 2 || fit == 5 ? min(x, y) : max(x, y)
    return max(1, ceil(longest * min(1, factor)))
  }

  static func decode(
    _ data: Data, pixels: CGSize, fit: UInt32, allowFullImage: Bool = false
  ) throws -> (CGImage, CGSize) {
    let source = CGImageSourceCreateWithData(
      data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary)
    return try decode(source, allowFullImage: allowFullImage) {
      longestEdge($0, pixels: pixels, fit: fit)
    }
  }

  static func decode(
    _ source: CGImageSource?, allowFullImage: Bool = false, limit: (CGSize) -> CGFloat
  ) throws -> (CGImage, CGSize) {
    guard let source,
      let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
      let width = props[kCGImagePropertyPixelWidth] as? CGFloat,
      let height = props[kCGImagePropertyPixelHeight] as? CGFloat, width > 0, height > 0
    else {
      throw NSError(domain: "image header cannot be decoded", code: 1)
    }
    let orientation = (props[kCGImagePropertyOrientation] as? Int) ?? 1
    let natural =
      orientation >= 5 ? CGSize(width: height, height: width) : CGSize(width: width, height: height)
    guard
      let cg = CGImageSourceCreateThumbnailAtIndex(
        source, 0,
        [
          kCGImageSourceCreateThumbnailFromImageAlways: true,
          kCGImageSourceCreateThumbnailWithTransform: true,
          kCGImageSourceShouldCacheImmediately: true,
          kCGImageSourceThumbnailMaxPixelSize: limit(natural),
        ] as CFDictionary)
        ?? (allowFullImage ? CGImageSourceCreateImageAtIndex(source, 0, nil) : nil)
    else {
      throw NSError(domain: "image pixels cannot be decoded", code: 1)
    }
    return (cg, natural)
  }
}
