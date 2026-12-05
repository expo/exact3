import UIKit

private func cssPolicy(_ view: UIView) -> (SessionView, UInt32)? {
  var at: UIView? = view
  var candidates: [UIView] = []
  while let v = at {
    if v.tag > 0 { candidates.append(v) }
    var host = v as? SessionView
    if let box = v as? SceneBox { host = box.host }
    if let scroll = v as? SceneScroll { host = scroll.host }
    #if NAVIGATION || ALERTS
      if let content = v as? SceneContent { host = content.host }
    #endif
    #if BUTTON
      if let button = v as? SceneButton { host = button.host }
    #endif
    if let host = host,
      let source = candidates.first(where: { host.views[UInt32(clamping: $0.tag)] === $0 })
    {
      return (host, UInt32(source.tag))
    }
    at = v.superview
  }
  return nil
}
func cssCanTraverse(_ view: UIView) -> Bool {
  guard !view.isHidden else { return false }
  guard let (host, id) = cssPolicy(view), let s = host.snapshot else {
    return view.isUserInteractionEnabled && view.alpha > 0.01
  }
  if view.isUserInteractionEnabled { return true }
  let effect: ExactSceneEffect? = s.row(id, .effect)
  return effect?.interactive == 0 && !s.inert(id) && s.node(id)!.flags & SceneFlag.disabled == 0
}
func cssCanReceive(_ view: UIView) -> Bool {
  guard let (host, id) = cssPolicy(view), let s = host.snapshot else { return true }
  let effect: ExactSceneEffect? = s.row(id, .effect)
  return effect?.interactive != 0 && !s.inert(id) && s.node(id)!.flags & SceneFlag.disabled == 0
}
extension SessionView {
  func applyNativeAppearances(_ touched: Set<UInt32>, _ gates: Set<UInt32>) {
    for id in touched.union(gates) { applyNativeAppearance(id) }
  }

  func applyNativeAppearance(_ id: UInt32) {
    guard let s = snapshot, let n = s.node(id) else { return }
    let r: ExactSceneEffect? = s.row(id, .effect)
    let alpha = CGFloat(r?.opacity ?? 1)
    if let view = views[id] {
      view.alpha = alpha
      let interactive = r?.interactive != 0
      #if HOVER
        view.isUserInteractionEnabled =
          interactive && !s.inert(id) && n.flags & SceneFlag.disabled == 0
          && acceptsPointerInput(view, n)
      #else
        view.isUserInteractionEnabled =
          interactive && !s.inert(id) && n.flags & SceneFlag.disabled == 0 && !(view is UILabel)
      #endif
      #if BUTTON
        if let button = view as? SceneButton {
          let styled = r?.disabled_styled == 1
          button.adjustsImageWhenDisabled = !styled
          button.tintAdjustmentMode = styled ? .normal : .automatic
          button.setTitleColor(
            styled ? button.titleColor(for: .normal) ?? button.tintColor : nil, for: .disabled)
        }
      #endif
    }
    layers[id]?.opacity = Float(alpha)
  }
}
