import UIKit

@MainActor
func gestureScrollAxes(_ scroll: UIScrollView) -> UInt32 {
  guard scroll.isScrollEnabled else { return 0 }
  let inset = scroll.adjustedContentInset
  let horizontal = scroll.contentSize.width + inset.left + inset.right > scroll.bounds.width + 0.5
  let vertical = scroll.contentSize.height + inset.top + inset.bottom > scroll.bounds.height + 0.5
  let h: UInt32 = horizontal || (scroll.bounces && scroll.alwaysBounceHorizontal) ? 1 : 0
  let v: UInt32 = vertical || (scroll.bounces && scroll.alwaysBounceVertical) ? 2 : 0
  return h | v
}

@MainActor
func sheetScroll(
  at touched: UIView?, within root: UIView?, axis: UInt32 = 2,
  where ownsPan: (UIScrollView) -> Bool = { _ in true }
) -> UIScrollView? {
  guard let root else { return nil }
  var current = touched
  while let view = current {
    if let scroll = view as? UIScrollView, gestureScrollAxes(scroll) & axis != 0, ownsPan(scroll) {
      return scroll
    }
    if view === root { break }
    current = view.superview
  }
  return nil
}

@MainActor
func layoutPanCanBegin(_ direction: CGPoint, at touched: UIView?, within handle: UIView?) -> Bool {
  guard let touched, let handle, touched.isDescendant(of: handle), direction != .zero else {
    return false
  }
  if abs(direction.x) >= abs(direction.y) {
    return sheetScroll(at: touched, within: handle, axis: 1) == nil
  }
  return sheetScroll(at: touched, within: handle) { scroll in
    direction.y < 0 || scroll.contentOffset.y > -scroll.adjustedContentInset.top + 0.5
  } == nil
}

@MainActor
func sheetCanBegin(_ direction: CGPoint, at touched: UIView?, within handle: UIView?) -> Bool {
  abs(direction.y) > abs(direction.x) && layoutPanCanBegin(direction, at: touched, within: handle)
}
