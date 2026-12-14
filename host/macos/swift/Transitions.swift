// AppKit may coalesce several scene commits before updateLayer.
// Set the policy here and observe only the fill it actually paints.
@MainActor struct MacBackground {
  private var transition: BackgroundTransition?
  private var generation: UInt32?

  mutating func configure(_ snapshot: Snapshot, _ node: ExactSceneNode) {
    guard let row: ExactSceneTransform = snapshot.row(node.node, .transform),
      row.transitions & 64 != 0
    else {
      reset()
      return
    }
    if generation != node.generation {
      reset()
      generation = node.generation
      transition = BackgroundTransition()
    }
    transition?.configure(row.background_timing)
  }

  mutating func reset() {
    transition?.cancel()
    transition = nil
    generation = nil
  }

  func detach() { transition?.detach() }
  var active: Bool { transition != nil }

  func painted(_ layer: CALayer) {
    transition?.painted(layer, reduced: NSWorkspace.shared.accessibilityDisplayShouldReduceMotion)
  }
}

/// Keep the old model only through the current commit. AppKit owns the
/// destination and Core Animation owns any intermediate value.
@MainActor struct MacTransitions {
  private struct Before {
    let view: NSView
    let generation: UInt32
    let row: ExactSceneTransform
    let opacity: CGFloat
    let size: CGSize
    let position: CGPoint
    let parent: NSView?
    let correction: CGPoint
  }
  private let viewportChanged: Bool
  private var introduced = Set<UInt32>()
  private var prior: [UInt32: Before] = [:]

  init(_ host: SessionView, _ snapshot: Snapshot, _ revision: Revision) {
    viewportChanged = host.layoutViewport.changed(host)
    if revision.header.whole != 0 {
      for id in host.views.keys { capture(host, snapshot, id) }
    } else {
      for row in revision.transforms {
        capture(host, snapshot, row.node)
        // A new transform can arrive on an already attached recycled row.
        if MacLayoutViewport.enabled, row.transitions & 16 != 0, prior[row.node] == nil {
          introduced.insert(row.node)
        }
      }
      for row in revision.effects { capture(host, snapshot, row.node) }
      for removal in revision.removals
      where removal.table == SceneTable.transform.rawValue
        || removal.table == SceneTable.effect.rawValue
      {
        capture(host, snapshot, UInt32(truncatingIfNeeded: removal.key))
      }
    }
  }

  // Placement includes descendants carried by a layout-only parent.
  // The transform row is unchanged unless we handled it before the commit.
  mutating func placing(_ host: SessionView, _ snapshot: Snapshot, _ id: UInt32) {
    guard MacLayoutViewport.enabled, !introduced.contains(id), host.views[id]?.superview != nil
    else { return }
    capture(host, snapshot, id, layoutOnly: true)
  }

  private mutating func capture(
    _ host: SessionView, _ snapshot: Snapshot, _ id: UInt32, layoutOnly: Bool = false
  ) {
    guard prior[id] == nil, let view = host.views[id],
      let node = snapshot.node(id),
      let row: ExactSceneTransform = snapshot.row(id, .transform), row.transitions != 0
    else { return }
    if layoutOnly && row.transitions & 16 == 0 { return }
    var correction = CGPoint.zero
    // A layout spring and a centred scale both add to position. Recover
    // the scale part from its own clock before replacing either animation.
    if row.transitions & 17 == 17, let layer = view.layer,
      layer.animation(forKey: "exact.transform.scale.x") != nil, let live = layer.presentation()
    {
      let matrix = live.affineTransform()
      let delta = CGFloat(row.scale) - hypot(matrix.a, matrix.b)
      let half = row.rotatedHalf(view.bounds.size)
      correction = CGPoint(x: half.x * delta, y: half.y * delta)
    }
    prior[id] = Before(
      view: view, generation: node.generation, row: row, opacity: view.alphaValue,
      size: view.bounds.size, position: view.layer?.position ?? .zero,
      parent: view.superview, correction: correction)
  }

  // The old correction is expressed in the old box. Settle both channels
  // together before placing the new bounds. Other property clocks continue.
  static func settleScale(_ view: NSView) {
    guard let layer = view.layer, layer.animation(forKey: "exact.transform.scale.x") != nil else {
      return
    }
    for key in ["transform.scale.x", "transform.scale.y", "position.x", "position.y"] {
      layer.removeAnimation(forKey: "exact." + key)
    }
  }

  static func clearLayout(_ layer: CALayer?) {
    guard MacLayoutViewport.enabled else { return }
    for key in ["position.x", "position.y", "bounds.size.width", "bounds.size.height"] {
      layer?.removeAnimation(forKey: "exact.layout." + key)
    }
  }

  static func reset(_ view: NSView) {
    clearLayout(view.layer)
    settleScale(view)
    for key in ["transform.translation.x", "transform.translation.y", "opacity"] {
      view.layer?.removeAnimation(forKey: "exact." + key)
    }
  }

  func apply(_ host: SessionView, _ snapshot: Snapshot) {
    guard !prior.isEmpty else { return }
    let reduced = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
    let time = CACurrentMediaTime()
    for (id, old) in prior {
      let view = old.view
      guard !reduced, host.views[id] === view, let layer = view.layer,
        snapshot.node(id)?.generation == old.generation,
        let row: ExactSceneTransform = snapshot.row(id, .transform),
        row.transitions == old.row.transitions, row.scale > 0, old.row.scale > 0
      else {
        Self.reset(view)
        continue
      }
      let now = layer.convertTime(time, from: nil)
      func update(
        _ key: String, _ from: CGFloat, _ to: CGFloat, _ timing: ExactSceneTransitionTiming,
        relativeTo base: CGFloat? = nil, layout: Bool = false, correction: CGFloat? = nil
      ) {
        let name = (layout ? "exact.layout." : "exact.") + key
        if timing.duration + timing.delay <= 0 {
          layer.removeAnimation(forKey: name)
          return
        }
        guard from != to else { return }
        var start = from
        if layer.animation(forKey: name) != nil,
          let live = layer.presentation()?.value(forKeyPath: key) as? NSNumber
        {
          let displayed = CGFloat(live.doubleValue)
          if let correction {
            start = from + correction
          } else {
            start = base.map { from + displayed - $0 } ?? displayed
          }
        }
        let animation = timing.animation(key, from: start, to: to, now: now)
        animation.isAdditive = base != nil
        layer.add(animation, forKey: name)
      }
      if row.transitions & 2 != 0 {
        update("opacity", old.opacity, view.alphaValue, row.opacity_timing)
      }
      // Keep the scale correction and authored translation on separate
      // channels. Both add offsets to the new model, so the window or split
      // may move without the presentation fighting its layout.
      let size = view.bounds.size
      let layout = MacLayoutViewport.enabled && row.transitions & 16 != 0
      let timing = row.layout_timing
      let movingBox =
        layout && !viewportChanged && view.superview === old.parent
        && timing.duration + timing.delay > 0
      if layout {
        if !movingBox {
          Self.clearLayout(layer)
        } else {
          // Layout is the box before the authored transform. Moving an
          // ancestor changes neither these local coordinates nor their clock.
          let before = old.row.offset(old.size)
          let after = row.offset(old.size)
          let x = old.position.x - layer.position.x - before.x + after.x
          let y = old.position.y - layer.position.y - before.y + after.y
          update(
            "position.x", x, 0, timing, relativeTo: old.position.x + old.correction.x, layout: true)
          update(
            "position.y", y, 0, timing, relativeTo: old.position.y + old.correction.y, layout: true)
          update("bounds.size.width", old.size.width, size.width, timing, layout: true)
          update("bounds.size.height", old.size.height, size.height, timing, layout: true)
        }
      }
      if row.transitions & 1 != 0, size == old.size {
        update("transform.scale.x", CGFloat(old.row.scale), CGFloat(row.scale), row.scale_timing)
        update("transform.scale.y", CGFloat(old.row.scale), CGFloat(row.scale), row.scale_timing)
        let timing = row.scale_timing
        if old.row.scale != row.scale || timing.duration + timing.delay <= 0 {
          let delta = CGFloat(row.scale - old.row.scale)
          let half = row.rotatedHalf(size)
          let pivot = row.transitions & 32 != 0
          let x =
            pivot
            ? old.row.offset(old.size).x - row.offset(old.size).x : half.x * delta
          let y =
            pivot
            ? old.row.offset(old.size).y - row.offset(old.size).y : half.y * delta
          update(
            "position.x", x, 0, timing, relativeTo: old.position.x,
            correction: layout ? old.correction.x : nil)
          update(
            "position.y", y, 0, timing, relativeTo: old.position.y,
            correction: layout ? old.correction.y : nil)
        }
      }
      if row.transitions & 4 != 0 {
        // The box clock already accounts for the new percentage applied
        // to the change in size. Only the percentage itself changes here.
        let reference = movingBox ? old.size : size
        let x =
          CGFloat(old.row.tx - row.tx) + CGFloat(old.row.tx_pct - row.tx_pct) * 0.01
          * reference.width
        let y =
          CGFloat(old.row.ty - row.ty) + CGFloat(old.row.ty_pct - row.ty_pct) * 0.01
          * reference.height
        update("transform.translation.x", x, 0, row.translate_timing, relativeTo: 0)
        update("transform.translation.y", y, 0, row.translate_timing, relativeTo: 0)
      }
    }
  }
}
