import UIKit

#if !REPORTS
  extension SessionView: UIScrollViewDelegate {}
#endif
extension SessionView {
  func snapped(_ scroll: UIScrollView, _ proposed: CGPoint) -> CGPoint {
    let id = UInt32(clamping: scroll.tag)
    guard let s = snapshot, let port: ExactSceneSnapPort = s.row(id, .snapport) else {
      return proposed
    }
    let areas: [ExactSceneSnapArea] = s.all.compactMap { s.row($0, .snaparea) }.filter {
      $0.owner == id
    }
    func axis(_ vertical: Bool, _ projected: CGFloat) -> CGFloat {
      let bit: UInt32 = vertical ? 2 : 1
      guard port.axes & bit != 0 else { return projected }
      let inset = scroll.adjustedContentInset
      let low = -(vertical ? inset.top : inset.left)
      let maximum = max(
        low,
        vertical
          ? scroll.contentSize.height - scroll.bounds.height + inset.bottom
          : scroll.contentSize.width - scroll.bounds.width + inset.right)
      let positions = areas.filter { $0.axes & bit != 0 }.map { a -> CGFloat in
        let from = max(low, min(maximum, CGFloat(vertical ? a.y_from : a.x_from) + low))
        let to = max(from, min(maximum, CGFloat(vertical ? a.y_to : a.x_to) + low))
        return min(to, max(from, projected))
      }
      guard
        let nearest = positions.min(by: { a, b in
          abs(a - projected) == abs(b - projected) ? a < b : abs(a - projected) < abs(b - projected)
        })
      else { return projected }
      let length = CGFloat(vertical ? port.height : port.width)
      return port.mandatory != 0 || abs(nearest - projected) <= length / 3 ? nearest : projected
    }
    return CGPoint(x: axis(false, proposed.x), y: axis(true, proposed.y))
  }
  @objc func scrollViewWillEndDragging(
    _ scrollView: UIScrollView, withVelocity velocity: CGPoint,
    targetContentOffset: UnsafeMutablePointer<CGPoint>
  ) {
    targetContentOffset.pointee = snapped(scrollView, targetContentOffset.pointee)
  }
}
