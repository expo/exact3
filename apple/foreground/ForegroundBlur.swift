import CoreImage
import ObjectiveC.runtime
import UIKit

@MainActor private let blurContextKey = unsafeBitCast(
  BlurredTextLabel.self, to: UnsafeRawPointer.self)

extension SessionView {
  func blurLabelType(_ id: UInt32, _ base: UIView.Type) -> UIView.Type {
    guard base is UILabel.Type, let _: ExactSceneForegroundBlur = snapshot?.row(id, .foregroundblur)
    else { return base }
    return BlurredTextLabel.self
  }

  func configureBlurLabel(_ id: UInt32) {
    guard let label = views[id] as? BlurredTextLabel,
      let row: ExactSceneForegroundBlur = snapshot?.row(id, .foregroundblur)
    else { return }
    if row.radius > 0 && label.renderer == nil {
      if let existing = objc_getAssociatedObject(self, blurContextKey) as? CIContext {
        label.renderer = existing
      } else {
        let context = CIContext(options: [.cacheIntermediates: false])
        objc_setAssociatedObject(self, blurContextKey, context, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
        label.renderer = context
      }
    }
    label.updateRadius(CGFloat(row.radius))
  }
}

private final class BlurredTextLabel: PlatformLabel {
  var renderer: CIContext?
  private var radius: CGFloat = 0
  private let ink = CALayer()

  func updateRadius(_ value: CGFloat) {
    guard radius != value || (text?.isEmpty != false && ink.contents != nil) else { return }
    radius = value
    ink.contents = nil
    setNeedsDisplay()
  }

  override var bounds: CGRect {
    didSet {
      if bounds.size != oldValue.size {
        ink.contents = nil
        setNeedsDisplay()
      }
    }
  }

  override func drawText(in rect: CGRect) {
    guard radius > 0, let renderer, !bounds.isEmpty else {
      super.drawText(in: rect)
      return
    }
    let format = UIGraphicsImageRendererFormat(for: traitCollection)
    format.opaque = false
    let source = UIGraphicsImageRenderer(bounds: bounds, format: format).image { _ in
      super.drawText(in: rect)
    }
    guard let pixels = source.cgImage else {
      ink.contents = nil
      return
    }
    let scale = source.scale
    let blurred = CIImage(cgImage: pixels).applyingGaussianBlur(sigma: Double(radius * scale))
    let extent = blurred.extent.integral
    guard let image = renderer.createCGImage(blurred, from: extent) else {
      ink.contents = nil
      return
    }
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    clipsToBounds = false
    if ink.superlayer == nil { layer.addSublayer(ink) }
    ink.frame = CGRect(
      x: bounds.minX + extent.minX / scale,
      y: bounds.minY + (CGFloat(pixels.height) - extent.maxY) / scale,
      width: extent.width / scale, height: extent.height / scale)
    ink.contentsScale = scale
    ink.contents = image
    CATransaction.commit()
  }
}
