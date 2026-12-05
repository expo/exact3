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
  if host.seeded("css-alpha-hit") && view.alpha <= 0.01 { return false }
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
    for id in touched.union(gates) { applyNativeAppearance(id, gated: gates.contains(id)) }
  }

  func applyNativeAppearance(_ id: UInt32, gated: Bool = false) {
    guard let s = snapshot, let n = s.node(id) else { return }
    let r: ExactSceneEffect? = s.row(id, .effect)
    let alpha = seeded("css-alpha") ? CGFloat(1) : CGFloat(r?.opacity ?? 1)
    if let view = views[id] {
      if view.alpha != alpha { view.alpha = alpha }
      let (cssPtr, cssAuto) = (seeded("css-pointer"), seeded("css-pointer-auto"))
      if !(gated && r == nil && !cssPtr && !cssAuto) {
        let interactive = cssPtr || (!(cssAuto && r?.interactive == 1) && r?.interactive != 0)
        #if HOVER
          let enabled =
            interactive && !s.inert(id) && n.flags & SceneFlag.disabled == 0
            && acceptsPointerInput(view, n)
        #else
          let enabled =
            interactive && !s.inert(id) && n.flags & SceneFlag.disabled == 0 && !(view is UILabel)
        #endif
        if view.isUserInteractionEnabled != enabled { view.isUserInteractionEnabled = enabled }
      }
      #if BUTTON
        if let button = view as? SceneButton {
          let styled = r?.disabled_styled == 1 && !seeded("css-disabled-dims")
          (button.adjustsImageWhenDisabled, button.tintAdjustmentMode) = (
            !styled, styled ? .normal : .automatic
          )
          button.setTitleColor(
            styled ? button.titleColor(for: .normal) ?? button.tintColor : nil, for: .disabled)
        }
      #endif
    }
    if let layer = layers[id], layer.opacity != Float(alpha) { layer.opacity = Float(alpha) }
  }
}
