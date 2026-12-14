import AppKit

extension NSView {
  fileprivate func windowHit(at point: NSPoint) -> NSView? {
    guard var root = window?.contentView else { return nil }
    // The toolbar can cover a control before the next scene moves it.
    // hitTest takes a point in the receiver's parent, here the window.
    while let parent = root.superview { root = parent }
    return root.hitTest(point)
  }
}

extension SessionView {
  func contentHit(at point: NSPoint) -> NSView? {
    guard bounds.contains(convert(point, from: nil)), let hit = windowHit(at: point),
      hit.isDescendant(of: self)
    else { return nil }
    return hit
  }
}

extension SceneBoxView {
  func acceptsPointerPress(at point: NSPoint) -> Bool {
    guard !isDisabled, !pointerEventsNone, expandedHitBounds.contains(convert(point, from: nil))
    else { return false }
    var hit = windowHit(at: point)
    while let child = hit, child !== self {
      if child is SceneControlView || child is NSControl { return false }
      hit = child.superview
    }
    return hit === self
  }
}
