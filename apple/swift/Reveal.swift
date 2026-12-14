import UIKit

extension SessionView {
  // Resolve relative movement against UIKit's live offset, including any
  // earlier commands in this batch. Insets extend the reachable range.
  private func scrollElement(_ batch: ArraySlice<(UInt32, UInt32)>) {
    guard batch.count == 3, let (tag, id) = batch.first, tag == 54,
      let (xTag, x) = batch.dropFirst().first, xTag == 55, let (yTag, y) = batch.last, yTag == 56,
      let snapshot, let target = snapshot.node(id), target.flags & SceneFlag.scrolls != 0,
      !snapshot.inert(id), let scroll = views[id] as? UIScrollView, !scroll.isHidden,
      scroll.window != nil
    else { return }
    let dx = CGFloat(Float(bitPattern: x))
    let dy = CGFloat(Float(bitPattern: y))
    guard dx.isFinite, dy.isFinite else { return }
    let current = scroll.contentOffset
    let inset = scroll.adjustedContentInset
    let width = scroll.contentSize.width - scroll.bounds.width
    let height = scroll.contentSize.height - scroll.bounds.height
    let next = CGPoint(
      x: max(-inset.left, min(current.x + dx, width + inset.right)),
      y: max(-inset.top, min(current.y + dy, height + inset.bottom)))
    if next != current { scroll.setContentOffset(next, animated: false) }
  }

  // Insets precede their reveal in the acknowledged batch. Looking up the scene
  // parents also supports a target that UIKit paints without a separate view.
  func revealElement(_ batch: ArraySlice<(UInt32, UInt32)>) {
    if batch.last?.0 == 56 { return scrollElement(batch) }
    guard let (kind, id) = batch.last, let snapshot, let target = snapshot.node(id),
      !snapshot.inert(id)
    else { return }
    var owner: UInt32 = 0
    var edges: [UInt32: UIEdgeInsets] = [:]
    for (tag, bits) in batch.dropLast() {
      let value = CGFloat(Int32(bitPattern: bits)) / 64
      switch tag {
      case 48: owner = bits
      case 49: edges[owner, default: .zero].top = value
      case 50: edges[owner, default: .zero].right = value
      case 51: edges[owner, default: .zero].bottom = value
      case 52: edges[owner, default: .zero].left = value
      default: return
      }
    }
    var rect = target.frame
    if let margin = edges[id] {
      rect.origin.x -= margin.left
      rect.origin.y -= margin.top
      rect.size.width = max(0, rect.width + margin.left + margin.right)
      rect.size.height = max(0, rect.height + margin.top + margin.bottom)
    }

    let animated = kind >= 32 && !UIAccessibility.isReduceMotionEnabled
    var parent = snapshot.parent(id)
    while let key = UInt32(exactly: parent) {
      guard self.snapshot === snapshot, let ancestor = snapshot.node(key) else { return }
      if ancestor.flags & SceneFlag.scrolls != 0 {
        guard let scroll = views[key] as? UIScrollView, !scroll.isHidden,
          scroll.window != nil
        else { return }
        let padding = edges[key] ?? .zero
        let inset = scroll.adjustedContentInset
        // Padding can pay part of a safe edge. It obscures the row but does
        // not increase the scroll view's native content range.
        let credit = reorderCredit(self, key)
        let x = revealOffset(
          scroll.contentOffset.x, scroll.bounds.width, scroll.contentSize.width,
          inset.left, inset.right, credit.left, credit.right, padding.left, padding.right,
          rect.minX, rect.maxX, (kind >> 2) & 3)
        let y = revealOffset(
          scroll.contentOffset.y, scroll.bounds.height, scroll.contentSize.height,
          inset.top, inset.bottom, credit.top, credit.bottom, padding.top, padding.bottom,
          rect.minY, rect.maxY, kind & 3)
        let next = CGPoint(x: x, y: y)
        if next != scroll.contentOffset {
          scroll.setContentOffset(next, animated: animated)
        }
        // For nested views the outer target is where the inner scroll will finish.
        rect = rect.offsetBy(dx: -x, dy: -y)
      }
      rect = rect.offsetBy(dx: CGFloat(ancestor.x), dy: CGFloat(ancestor.y))
      parent = snapshot.parent(key)
    }
  }
}

private func revealOffset(
  _ current: CGFloat, _ size: CGFloat, _ extent: CGFloat, _ low: CGFloat, _ high: CGFloat,
  _ leadingCredit: CGFloat, _ trailingCredit: CGFloat, _ start: CGFloat, _ end: CGFloat,
  _ minEdge: CGFloat, _ maxEdge: CGFloat, _ alignment: UInt32
) -> CGFloat {
  let inset = low + leadingCredit
  let port = max(0, size - inset - high - trailingCredit)
  let spare = max(0, port - (maxEdge - minEdge))
  let scale = start + end > spare ? spare / (start + end) : 1
  let lo = minEdge - start * scale - inset
  let hi = maxEdge + end * scale - inset
  let next: CGFloat
  switch alignment {
  case 0: next = lo
  case 1: next = (lo + hi - port) / 2
  case 2: next = hi - port
  default:
    let before = lo < current
    let after = hi > current + port
    if before == after { return current }
    next = before == (hi - lo <= port) ? lo : hi - port
  }
  return max(-low, min(next, extent + high - size))
}
