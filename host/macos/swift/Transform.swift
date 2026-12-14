extension ExactSceneTransform {
  fileprivate func offsetX(_ width: CGFloat) -> CGFloat {
    CGFloat(tx) + width * (CGFloat(tx_pct) * 0.01 + (1 - CGFloat(scale)) / 2)
  }
}

func macRouteTransform(_ snapshot: Snapshot, _ id: UInt32, _ width: CGFloat) -> (
  hidden: Bool, x: CGFloat
) {
  guard let row: ExactSceneTransform = snapshot.row(id, .transform) else { return (false, 0) }
  return (row.scale == 0, row.offsetX(width))
}

// Consult the old snapshot before replacing it. Only a collapsed subtree
// needs to regain visibility when a transform disappears.
@MainActor func restoreMacScaleVisibility(
  _ host: SessionView, _ snapshot: Snapshot, _ revision: Revision
) {
  func restore(_ id: UInt32) {
    if let view = host.views[id], view.isHidden,
      let row: ExactSceneTransform = snapshot.row(id, .transform), row.scale == 0
    {
      view.isHidden = false
    }
  }
  if revision.header.whole != 0 {
    for id in host.views.keys { restore(id) }
  } else {
    for row in revision.transforms where row.scale != 0 { restore(row.node) }
    for removal in revision.removals where removal.table == SceneTable.transform.rawValue {
      restore(UInt32(truncatingIfNeeded: removal.key))
    }
  }
}

@MainActor func placeMacView(
  _ view: NSView, _ layout: CGRect, _ id: UInt32, _ snapshot: Snapshot
) -> Bool {
  var frame = layout
  var angle: CGFloat = 0
  if let row: ExactSceneTransform = snapshot.row(id, .transform) {
    let scale = CGFloat(row.scale)
    let dy = CGFloat(row.ty) + CGFloat(row.ty_pct) * 0.01 * layout.height
    // Core folds the authored pivot into the centre-relative translation.
    if scale == 0 {
      // A singular bounds transform would leave stale input coordinates.
      guard !view.isHidden else { return false }
      view.isHidden = true
      return true
    }
    angle = scale < 0 ? 180 : 0
    frame.origin.x += row.offsetX(layout.width)
    frame.origin.y += dy + layout.height * (1 - scale) / 2
    frame.size.width *= abs(scale)
    frame.size.height *= abs(scale)
  }
  // AppKit converts drawing, input and accessibility through the same bounds.
  // Restore the logical size when a transform disappears or a row is recycled.
  guard view.frameRotation != angle || view.frame != frame || view.bounds.size != layout.size else {
    return false
  }
  if view.frameRotation != angle { view.frameRotation = angle }
  if view.frame != frame { view.frame = frame }
  if view.bounds.size != layout.size { view.setBoundsSize(layout.size) }
  return true
}
