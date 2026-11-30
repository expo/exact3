import UIKit

final class SceneScroll: UIScrollView {
  weak var host: SessionView?
  override var bounds: CGRect { didSet { host?.clip(UInt32(tag), self) } }
  override func layoutSubviews() {
    super.layoutSubviews()
    host?.clip(UInt32(tag), self)
  }
  override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
    sceneHit(self, point, event)
  }
}
final class SceneControl: UIControl {
  override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
    sceneHit(self, point, event)
  }
  var slop = UIEdgeInsets.zero
  override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
    bounds.inset(by: slop).contains(point)
  }
}
final class SceneBox: UIView {
  weak var host: SessionView?
  override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
    sceneHit(self, point, event)
  }
}
func sceneHit(_ view: UIView, _ point: CGPoint, _ event: UIEvent?) -> UIView? {
  #if VISUAL_STYLE
    guard cssCanTraverse(view) else { return nil }
  #else
    guard view.isUserInteractionEnabled, !view.isHidden, view.alpha > 0.01 else { return nil }
  #endif
  let inside = view.point(inside: point, with: event)
  if !inside && view.clipsToBounds { return nil }
  var mask = view.layer.mask as? CAShapeLayer
  #if DEVELOPMENT
    var host = view.superview
    while let at = host, !(at is SessionView) { host = at.superview }
    if (host as? SessionView)?.seeded("hit-ignores-clip") == true { mask = nil }
  #endif
  let clipped =
    mask.flatMap { m in m.path.map { !$0.contains(view.layer.convert(point, to: m)) } } ?? false
  var scrollSurface: UIView?
  for child in clipped ? [] : view.subviews.reversed() {
    let p = child.convert(point, from: view)
    if let hit =
      child is SceneControl || child is SessionView || (child.tag != 0 && !(child is UIScrollView))
      ? sceneHit(child, p, event) : child.hitTest(p, with: event)
    {
      #if VISUAL_STYLE
        guard cssCanReceive(hit) else { continue }
      #endif
      let panSurface = (event?.type ?? .touches) == .touches && isSceneScrollSurface(hit)
      if (!panSurface && scrollSurface == nil)
        || sequence(first: hit, next: \.superview).prefix(while: { $0 !== view }).contains(where: {
          $0 is UIControl
        })
      {
        return hit
      }
      if panSurface {
        // Keep the front scroll surface for a pan when no control takes the hit.
        scrollSurface = scrollSurface ?? hit
      }
    }
  }
  if let scrollSurface { return scrollSurface }
  #if HOVER
    if let hover = view.gestureRecognizers?.first(where: { $0 is SceneHover }) as? SceneHover,
      let host = hover.host, let node = host.snapshot?.node(UInt32(clamping: view.tag))
    {
      if event?.type == .hover {
        #if VISUAL_STYLE
          return inside && cssCanReceive(view) ? view : nil
        #else
          return inside ? view : nil
        #endif
      }
      if view is SceneBox || view is UILabel,
        node.flags & (SceneFlag.pressable | SceneFlag.editable) == 0
      {
        return nil
      }
    }
  #endif
  if let box = view as? SceneBox, let host = box.host, let n = host.snapshot?.node(UInt32(box.tag)),
    n.flags & (SceneFlag.pressable | SceneFlag.editable) == 0 && !host.seeded("box-swallows-press")
  {
    return nil
  }
  #if VISUAL_STYLE
    return inside && cssCanReceive(view) ? view : nil
  #else
    return inside ? view : nil
  #endif
}
extension SessionView {
  #if HOVER
    func acceptsPointerInput(_ view: UIView, _ node: ExactSceneNode) -> Bool {
      if view is UILabel {
        if node.flags & SceneFlag.nativeHover != 0 && !seeded("style-drops-hover-label") {
          return true
        }
        return seeded("touching-labels")
      }
      #if FIELD
        if view is UITextField { return node.flags & SceneFlag.editable != 0 }
      #endif
      return true
    }
  #endif
  func packedColour(_ light: UInt32, _ dark: UInt32) -> UIColor {
    let n = traitCollection.userInterfaceStyle == .dark ? dark : light
    return UIColor(
      red: CGFloat(n >> 24 & 255) / 255, green: CGFloat(n >> 16 & 255) / 255,
      blue: CGFloat(n >> 8 & 255) / 255, alpha: CGFloat(n & 255) / 255)
  }
  func clip(_ id: UInt32, _ view: UIView) {
    let r: ExactSceneClipRect? = snapshot?.row(id, .cliprect)
    if view is SceneScroll { view.clipsToBounds = r != nil }
    guard let r = r else {
      view.layer.mask = nil
      return
    }
    #if BOX_PAINT
      if view is SceneScroll && view.clipsToBounds && r.x == 0 && r.y == 0
        && CGFloat(r.width) == view.bounds.width && CGFloat(r.height) == view.bounds.height
        && !seeded("moves-scroll-clip") && !seeded("always-masks-paint")
      {
        view.layer.mask = nil
        return
      }
    #endif
    let mask = (view.layer.mask as? CAShapeLayer) ?? CAShapeLayer()
    mask.frame =
      seeded("moves-scroll-clip") ? CGRect(origin: .zero, size: view.bounds.size) : view.bounds
    mask.path = CGPath(
      rect: CGRect(
        x: CGFloat(r.x), y: CGFloat(r.y), width: CGFloat(r.width), height: CGFloat(r.height)),
      transform: nil)
    view.layer.mask = mask
  }
  func style(_ id: UInt32) {
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    defer { CATransaction.commit() }
    guard let snapshot = snapshot, let n = snapshot.node(id) else { return }
    let rank: ExactScenePaintOrder? = snapshot.row(id, .paintorder)
    if let view = views[id] {
      view.layer.zPosition = CGFloat(rank?.rank ?? 0)
      clip(id, view)
      let slop: ExactSceneSlop? = snapshot.row(id, .slop)
      (view as? SceneControl)?.slop =
        seeded("drops-slop")
        ? .zero
        : slop.map {
          UIEdgeInsets(
            top: -CGFloat($0.top), left: -CGFloat($0.left), bottom: -CGFloat($0.bottom),
            right: -CGFloat($0.right))
        } ?? .zero
      #if !COLOUR_SCOPES
        if let label = view as? UILabel {
          let c: ExactSceneTextColour? = snapshot.row(id, .textcolour)
          if !seeded("ignores-ink-row") {
            label.textColor = c.map { packedColour($0.light, $0.dark) } ?? .label
          }
        }
      #endif
    }
    #if COLOUR_SCOPES
      if let label = views[id] as? UILabel, !seeded("ignores-ink-row") {
        let ink: ExactSceneTextColour? = snapshot.row(id, .textcolour)
        label.textColor = ink.map { packedControlColour($0.light, $0.dark) } ?? .label
      }
    #endif
    guard let p: ExactScenePaint = snapshot.row(id, .paint) else {
      layers.removeValue(forKey: id)?.removeFromSuperlayer()
      return
    }
    #if COLOUR_SCOPES
      let layer = (layers[id] as? ScopedPaintLayer) ?? ScopedPaintLayer()
      layer.traitOwner = views[id] ?? placement(id)?.0 ?? self
    #else
      let layer = layers[id] ?? CALayer()
    #endif
    layers[id] = layer
    layer.frame = views[id]?.frame ?? placement(id)?.1 ?? n.frame
    layer.contentsScale = window?.screen.scale ?? UIScreen.main.scale
    layer.zPosition = CGFloat(rank?.rank ?? 0)
    if let view = views[id] { view.layer.superlayer?.insertSublayer(layer, below: view.layer) }
    paint(p, n.frame.size, on: layer)
  }
  func mountOrder(_ roots: [UInt32]) -> [UInt32] {
    guard let snapshot = snapshot else { return [] }
    var seen = Set<UInt32>()
    var result: [UInt32] = []
    let scope = Set(roots)
    var stack = Array(
      roots.filter { snapshot.parent($0) < 0 || !scope.contains(UInt32(snapshot.parent($0))) }
        .reversed())
    while let id = stack.popLast() {
      guard seen.insert(id).inserted else { continue }
      result.append(id)
      let children = snapshot.children(id).enumerated().sorted { a, b in
        let x: ExactScenePaintOrder? = snapshot.row(a.element, .paintorder)
        let y: ExactScenePaintOrder? = snapshot.row(b.element, .paintorder)
        return (x?.rank ?? 0) == (y?.rank ?? 0)
          ? a.offset < b.offset : (x?.rank ?? 0) < (y?.rank ?? 0)
      }.map { $0.element }
      stack.append(contentsOf: children.reversed())
    }
    return result
  }
  func refreshAppearance() { for id in Set(views.keys).union(layers.keys) { style(id) } }
  func paint(_ p: ExactScenePaint, _ size: CGSize, on layer: CALayer) {
    #if COLOUR_SCOPES
      let scoped = layer as? ScopedPaintLayer
      let traits = scoped?.traitOwner?.traitCollection ?? traitCollection
      scoped?.paintedScheme = traits.userInterfaceStyle
      let colour: (UInt32, UInt32) -> UIColor = { light, dark in
        self.packedControlColour(light, dark).resolvedColor(with: traits)
      }
    #else
      let colour = packedColour
    #endif
    let w = size.width
    let h = size.height
    let widths = [p.top, p.right, p.bottom, p.left].map { CGFloat(max(0, $0)) }
    let radii = [
      (p.top_left_x, p.top_left_y), (p.top_right_x, p.top_right_y),
      (p.bottom_right_x, p.bottom_right_y), (p.bottom_left_x, p.bottom_left_y),
    ].map { (CGFloat(max(0, $0.0)), CGFloat(max(0, $0.1))) }
    #if BOX_PAINT
      let t = widths[0]
      let r = widths[1]
      let b = widths[2]
      let l = widths[3]
      let halfShortest = min(w, h) / 2
      let scale = { (r: [(CGFloat, CGFloat)], w: CGFloat, h: CGFloat) in
        min(
          1, w / max(0.001, r[0].0 + r[1].0, r[3].0 + r[2].0),
          h / max(0.001, r[0].1 + r[3].1, r[1].1 + r[2].1))
      }
      let colours = [
        (p.top_light, p.top_dark), (p.right_light, p.right_dark), (p.bottom_light, p.bottom_dark),
        (p.left_light, p.left_dark),
      ]
      let sides = widths.indices.filter { widths[$0] > 0 }
      let first = sides.first ?? 0
      let radius = radii.map { $0.0 }.max()!
      let factor = scale(radii, w, h)
      let scaled = radius * factor
      let native =
        !seeded("always-masks-paint") && !seeded("flattens-corners")
        && scaled <= (seeded("rejects-rounded-pill") ? halfShortest : halfShortest.nextUp)
        && (radius > 0 || ((t + b <= h || l + r == 0) && (l + r <= w || t + b == 0)))
        && (factor == 1 || widths.allSatisfy { $0 == t } || seeded("unmasks-scaled-ring"))
        && sides.allSatisfy { colours[$0] == colours[first] }
        && radii.allSatisfy { $0.0 == $0.1 && ($0.0 == 0 || $0.0 == radius) }
      let uniform = native && widths.allSatisfy { $0 == t } && t <= halfShortest
      let ink = sides.isEmpty ? nil : colour(colours[first].0, colours[first].1).cgColor
      layer.cornerRadius = native ? min(scaled, halfShortest) : 0
      if native {
        layer.cornerCurve = .circular
        layer.mask = nil
        layer.backgroundColor = colour(p.background_light, p.background_dark).cgColor
      }
      layer.borderWidth = uniform ? t : 0
      layer.borderColor = uniform ? ink : nil
      let corners: [CACornerMask] = [
        .layerMinXMinYCorner, .layerMaxXMinYCorner, .layerMaxXMaxYCorner, .layerMinXMaxYCorner,
      ]
      layer.maskedCorners = corners.indices.reduce(into: []) {
        if radii[$1].0 > 0 { $0.formUnion(corners[$1]) }
      }
      let old = layer.sublayers ?? []
      func place(_ parts: [CALayer]) { if old != parts { layer.sublayers = parts } }
      if uniform {
        place([])
        return
      }
      if native && radius == 0 {
        let top = min(t, max(0, h - (seeded("overlaps-opposite-border") ? 0 : b)))
        let bottom = min(b, max(0, h - t))
        let left = min(l, max(0, w - r))
        let right = min(r, max(0, w - l))
        let middle = h - top - bottom
        let rects = [
          CGRect(x: 0, y: 0, width: w, height: top),
          CGRect(x: w - right, y: top, width: right, height: middle),
          CGRect(x: 0, y: h - bottom, width: w, height: bottom),
          CGRect(x: 0, y: top, width: left, height: middle),
        ]
        place(
          sides.enumerated().map { index, side in
            let edge = index < old.count && !(old[index] is CAShapeLayer) ? old[index] : CALayer()
            edge.frame = rects[side]
            edge.backgroundColor = ink
            return edge
          })
        return
      }
    #endif
    func path(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat, _ r: [(CGFloat, CGFloat)])
      -> CGPath
    {
      if seeded("flattens-corners") {
        return CGPath(rect: CGRect(x: x, y: y, width: w, height: h), transform: nil)
      }
      let s = min(
        1, w / max(0.001, max(r[0].0 + r[1].0, r[3].0 + r[2].0)),
        h / max(0.001, max(r[0].1 + r[3].1, r[1].1 + r[2].1)))
      let r = r.map { ($0.0 * s, $0.1 * s) }
      let b = UIBezierPath()
      let k: CGFloat = 0.552284749831
      b.move(to: CGPoint(x: x + r[0].0, y: y))
      b.addLine(to: CGPoint(x: x + w - r[1].0, y: y))
      b.addCurve(
        to: CGPoint(x: x + w, y: y + r[1].1),
        controlPoint1: CGPoint(x: x + w - r[1].0 * (1 - k), y: y),
        controlPoint2: CGPoint(x: x + w, y: y + r[1].1 * (1 - k)))
      b.addLine(to: CGPoint(x: x + w, y: y + h - r[2].1))
      b.addCurve(
        to: CGPoint(x: x + w - r[2].0, y: y + h),
        controlPoint1: CGPoint(x: x + w, y: y + h - r[2].1 * (1 - k)),
        controlPoint2: CGPoint(x: x + w - r[2].0 * (1 - k), y: y + h))
      b.addLine(to: CGPoint(x: x + r[3].0, y: y + h))
      b.addCurve(
        to: CGPoint(x: x, y: y + h - r[3].1),
        controlPoint1: CGPoint(x: x + r[3].0 * (1 - k), y: y + h),
        controlPoint2: CGPoint(x: x, y: y + h - r[3].1 * (1 - k)))
      b.addLine(to: CGPoint(x: x, y: y + r[0].1))
      b.addCurve(
        to: CGPoint(x: x + r[0].0, y: y), controlPoint1: CGPoint(x: x, y: y + r[0].1 * (1 - k)),
        controlPoint2: CGPoint(x: x + r[0].0 * (1 - k), y: y))
      b.close()
      return b.cgPath
    }
    #if BOX_PAINT
      if !native {
        let outer = path(0, 0, w, h, radii)
        let mask = CAShapeLayer()
        mask.frame = layer.bounds
        mask.contentsScale = layer.contentsScale
        mask.path = outer
        layer.mask = mask
        layer.backgroundColor = colour(p.background_light, p.background_dark).cgColor
        layer.sublayers?.forEach { $0.removeFromSuperlayer() }
      }
    #else
      let outer = path(0, 0, w, h, radii)
      let mask = CAShapeLayer()
      mask.frame = layer.bounds
      mask.contentsScale = layer.contentsScale
      mask.path = outer
      layer.mask = mask
      layer.backgroundColor = colour(p.background_light, p.background_dark).cgColor
      layer.sublayers?.forEach { $0.removeFromSuperlayer() }
      let t = widths[0]
      let r = widths[1]
      let b = widths[2]
      let l = widths[3]
    #endif
    let innerRadii = [
      (max(0, radii[0].0 - l), max(0, radii[0].1 - t)),
      (max(0, radii[1].0 - r), max(0, radii[1].1 - t)),
      (max(0, radii[2].0 - r), max(0, radii[2].1 - b)),
      (max(0, radii[3].0 - l), max(0, radii[3].1 - b)),
    ]
    let ring = CGMutablePath()
    #if BOX_PAINT
      if native {
        ring.addPath(path(0, 0, w, h, radii))
      } else {
        ring.addRect(CGRect(origin: .zero, size: size))
      }
    #else
      ring.addRect(CGRect(origin: .zero, size: size))
    #endif
    if w > l + r && h > t + b { ring.addPath(path(l, t, w - l - r, h - t - b, innerRadii)) }
    #if BOX_PAINT
      if native {
        let edge = (old.first?.mask == nil ? old.first as? CAShapeLayer : nil) ?? CAShapeLayer()
        edge.frame = layer.bounds
        edge.contentsScale = layer.contentsScale
        edge.path = ring
        edge.fillRule = .evenOdd
        edge.fillColor = ink
        place([edge])
        return
      }
    #endif
    let oldQuads = [
      [CGPoint(x: 0, y: 0), CGPoint(x: w, y: 0), CGPoint(x: w - r, y: t), CGPoint(x: l, y: t)],
      [
        CGPoint(x: w, y: 0), CGPoint(x: w, y: h), CGPoint(x: w - r, y: h - b),
        CGPoint(x: w - r, y: t),
      ],
      [
        CGPoint(x: w, y: h), CGPoint(x: 0, y: h), CGPoint(x: l, y: h - b),
        CGPoint(x: w - r, y: h - b),
      ], [CGPoint(x: 0, y: h), CGPoint(x: 0, y: 0), CGPoint(x: l, y: t), CGPoint(x: l, y: h - b)],
    ]
    let across = max(0.001, l + r)
    let down = max(0.001, t + b)
    let rectangle = [CGPoint.zero, CGPoint(x: w, y: 0), CGPoint(x: w, y: h), CGPoint(x: 0, y: h)]
    let wedges = [
      l + r == 0
        ? rectangle
        : [CGPoint.zero, CGPoint(x: w, y: 0), CGPoint(x: l * w / across, y: t * w / across)],
      t + b == 0
        ? rectangle
        : [
          CGPoint(x: w, y: 0), CGPoint(x: w, y: h), CGPoint(x: w - r * h / down, y: t * h / down),
        ],
      l + r == 0
        ? rectangle
        : [
          CGPoint(x: w, y: h), CGPoint(x: 0, y: h),
          CGPoint(x: l * w / across, y: h - b * w / across),
        ],
      t + b == 0
        ? rectangle
        : [CGPoint(x: 0, y: h), CGPoint.zero, CGPoint(x: l * h / down, y: t * h / down)],
    ]
    let quads = seeded("cuts-curved-border") ? oldQuads : wedges
    #if !BOX_PAINT
      let colours = [
        (p.top_light, p.top_dark), (p.right_light, p.right_dark), (p.bottom_light, p.bottom_dark),
        (p.left_light, p.left_dark),
      ]
    #endif
    // A wedge reaches past the box's middle when it is wider than tall; each side stops at the opposite band.
    let own =
      seeded("overlaps-opposite-border")
      ? Array(repeating: CGRect(origin: .zero, size: size), count: 4)
      : [
        CGRect(x: 0, y: 0, width: w, height: max(0, h - b)),
        CGRect(x: min(l, w), y: 0, width: max(0, w - l), height: h),
        CGRect(x: 0, y: min(t, h), width: w, height: max(0, h - t)),
        CGRect(x: 0, y: 0, width: max(0, w - r), height: h),
      ]
    for i in 0..<4 where widths[i] > 0 {
      let edge = CAShapeLayer()
      let cut = CAShapeLayer()
      let polygon = CGMutablePath()
      polygon.addLines(between: quads[i])
      polygon.closeSubpath()
      for part in [edge, cut] {
        part.frame = own[i]
        part.bounds = own[i]
        part.contentsScale = layer.contentsScale
      }
      edge.masksToBounds = true
      edge.path = ring
      edge.fillRule = .evenOdd
      edge.fillColor = colour(colours[i].0, colours[i].1).cgColor
      cut.path = polygon
      edge.mask = cut
      layer.addSublayer(edge)
    }
  }
}
