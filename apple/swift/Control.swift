import UIKit

// Control descendants remain inspectable; only UIKit draws the control's label.
final class ControlLabel: UILabel {
  override func didMoveToSuperview() {
    super.didMoveToSuperview()
    setNeedsDisplay()
  }
  override func drawText(in rect: CGRect) {
    var at = superview
    while let view = at {
      if view is UIButton { return }
      #if FIELD
        if view is UITextField { return }
      #endif
      at = view.superview
    }
    super.drawText(in: rect)
  }
}
extension SessionView {
  func packedControlColour(_ light: UInt32, _ dark: UInt32) -> UIColor {
    UIColor { traits in
      let n = traits.userInterfaceStyle == .dark ? dark : light
      return UIColor(
        red: CGFloat(n >> 24 & 255) / 255, green: CGFloat(n >> 16 & 255) / 255,
        blue: CGFloat(n >> 8 & 255) / 255, alpha: CGFloat(n & 255) / 255)
    }
  }
}
