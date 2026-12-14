import UIKit

// UIKit adds the bottom safe area to the custom detent. Continue a solid
// sheet surface through this band without changing the measured height.
@MainActor
func applyFitSheetGround(_ content: UIView, _ frame: CGRect, _ layer: CALayer?) {
  var ground: UIColor = .systemBackground
  if frame.minX == 0, frame.minY == 0, frame.width >= content.bounds.width,
    let layer, !layer.isHidden, layer.opacity == 1, layer.mask == nil, layer.cornerRadius == 0,
    let fill = layer.backgroundColor, fill.alpha == 1
  {
    ground = UIColor(cgColor: fill)
  }
  if content.backgroundColor != ground { content.backgroundColor = ground }
}
