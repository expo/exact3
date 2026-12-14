import UIKit

/// Observe touch-down before a scrolling ancestor decides whether to take the drag.
private final class PressFeedbackTouch: UIGestureRecognizer {
  weak var host: SessionView?

  override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
    defer { state = .failed }
    guard let touch = touches.first, let owner = view, let host,
      touch.type != .indirectPointer || event.buttonMask.contains(.primary)
    else { return }
    var hit = touch.view
    while let child = hit, child !== owner {
      if child is UIControl || child is UITextView,
        host.views[UInt32(clamping: child.tag)] === child
      {
        return
      }
      hit = child.superview
    }
    guard hit === owner, (owner as? UIControl)?.isEnabled != false else { return }
    let id = UInt32(clamping: owner.tag)
    guard host.views[id] === owner, let snapshot = host.snapshot, let node = snapshot.node(id),
      node.flags & SceneFlag.disabled == 0, !snapshot.inert(id),
      let row: ExactScenePressCue = snapshot.row(id, .presscue), row.cue > 0,
      let raw = UInt8(exactly: row.cue - 1), let cue = HapticCue(rawValue: raw)
    else { return }
    HapticFeedback.forSession(host).play(cue, in: owner)
  }

  override func canPrevent(_ other: UIGestureRecognizer) -> Bool { false }
  override func canBePrevented(by other: UIGestureRecognizer) -> Bool { false }
}

extension SessionView {
  func syncPressFeedback(_ id: UInt32) {
    guard let child = views[id], child is UIControl || child is UITextView else { return }
    let existing = child.gestureRecognizers?.first { $0 is PressFeedbackTouch }
    guard let snapshot, let _: ExactScenePressCue = snapshot.row(id, .presscue) else {
      if let existing { child.removeGestureRecognizer(existing) }
      return
    }
    if existing == nil {
      let observer = PressFeedbackTouch(target: nil, action: nil)
      observer.host = self
      observer.cancelsTouchesInView = false
      observer.delaysTouchesEnded = false
      child.addGestureRecognizer(observer)
    }
  }
}
