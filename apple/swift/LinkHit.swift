import UIKit

extension SessionView {
  // A stationary finger can outlive the link beneath it during scrolling or reuse.
  func linkAtPoint(_ candidate: UIView?, _ point: CGPoint, _ id: UInt32, _ generation: UInt32)
    -> UIControl?
  {
    guard let view = candidate as? UIControl, views[id] === view,
      let window = view.window, view.isEnabled, view.isUserInteractionEnabled,
      view.point(inside: view.convert(point, from: window), with: nil), let scene = snapshot,
      scene.acceptsTarget(id, generation: generation), !scene.inert(id),
      let node = scene.node(id), node.flags & SceneFlag.disabled == 0
    else { return nil }
    var hit = window.hitTest(point, with: nil)
    while let child = hit, child !== view {
      if child is UIControl { return nil }
      hit = child.superview
    }
    return hit === view ? view : nil
  }
}
