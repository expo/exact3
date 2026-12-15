import UIKit

@MainActor func foregroundGlyphType(_ base: UIView.Type) -> UIView.Type {
  base == GlyphTextView.self ? BlurredGlyphTextView.self : base
}

private final class BlurredGlyphTextView: GlyphTextView, ForegroundBlurSurface {
  let foregroundInk = ForegroundBlurInk()
  var hasBlurText: Bool { !decodedLines.isEmpty }

  override var bounds: CGRect {
    didSet {
      if bounds.size != oldValue.size { foregroundInk.invalidate(self) }
    }
  }

  override func draw(_ rect: CGRect) {
    foregroundInk.draw(in: self) { super.draw(rect) }
  }
}
