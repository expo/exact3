import CoreImage
import ObjectiveC.runtime
import UIKit

@MainActor private let blurContextKey = unsafeBitCast(
  BlurredTextLabel.self, to: UnsafeRawPointer.self)

extension SessionView {
  func blurLabelType(_ id: UInt32, _ base: UIView.Type) -> UIView.Type {
    guard let _: ExactSceneForegroundBlur = snapshot?.row(id, .foregroundblur) else { return base }
    return base is UILabel.Type ? BlurredTextLabel.self : foregroundGlyphType(base)
  }

  func configureBlurLabel(_ id: UInt32) {
    guard let view = views[id] as? ForegroundBlurSurface,
      let row: ExactSceneForegroundBlur = snapshot?.row(id, .foregroundblur)
    else { return }
    let ink = view.foregroundInk
    if row.radius > 0 && ink.renderer == nil {
      if let existing = objc_getAssociatedObject(self, blurContextKey) as? CIContext {
        ink.renderer = existing
      } else {
        let context = CIContext(options: [.cacheIntermediates: false])
        objc_setAssociatedObject(self, blurContextKey, context, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
        ink.renderer = context
      }
    }
    ink.updateRadius(CGFloat(row.radius), in: view)
  }
}

@MainActor protocol ForegroundBlurSurface: UIView {
  var foregroundInk: ForegroundBlurInk { get }
  var hasBlurText: Bool { get }
}

@MainActor final class ForegroundBlurInk {
  var renderer: CIContext?
  private var radius: CGFloat = 0
  private let layer = CALayer()

  func updateRadius(_ value: CGFloat, in view: ForegroundBlurSurface) {
    guard radius != value || (!view.hasBlurText && layer.contents != nil) else { return }
    radius = value
    invalidate(view)
  }

  func invalidate(_ view: UIView) {
    layer.contents = nil
    view.setNeedsDisplay()
  }

  func draw(in view: UIView, text: () -> Void) {
    let bounds = view.bounds
    guard radius > 0, let renderer, !bounds.isEmpty else {
      text()
      return
    }
    let format = UIGraphicsImageRendererFormat(for: view.traitCollection)
    format.opaque = false
    let source = UIGraphicsImageRenderer(bounds: bounds, format: format).image { _ in text() }
    guard let pixels = source.cgImage else {
      layer.contents = nil
      return
    }
    let scale = source.scale
    let blurred = CIImage(cgImage: pixels).applyingGaussianBlur(sigma: Double(radius * scale))
    let extent = blurred.extent.integral
    guard let image = renderer.createCGImage(blurred, from: extent) else {
      layer.contents = nil
      return
    }
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    view.clipsToBounds = false
    if layer.superlayer == nil { view.layer.addSublayer(layer) }
    layer.frame = CGRect(
      x: bounds.minX + extent.minX / scale,
      y: bounds.minY + (CGFloat(pixels.height) - extent.maxY) / scale,
      width: extent.width / scale, height: extent.height / scale)
    layer.contentsScale = scale
    layer.contents = image
    CATransaction.commit()
  }
}

private final class BlurredTextLabel: PlatformLabel, ForegroundBlurSurface {
  let foregroundInk = ForegroundBlurInk()
  var hasBlurText: Bool { text?.isEmpty == false }

  override var bounds: CGRect {
    didSet {
      if bounds.size != oldValue.size { foregroundInk.invalidate(self) }
    }
  }

  override func drawText(in rect: CGRect) {
    foregroundInk.draw(in: self) { super.drawText(in: rect) }
  }
}
