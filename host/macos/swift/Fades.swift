/// Keep animation time on the layer. A retained row can move or receive
/// different exit instructions without restarting its entrance.
@MainActor final class MacFades: AppleKeyframeTracks {
  private struct Clock {
    let start: CFTimeInterval
    let pause: CFTimeInterval?
  }

  private struct State {
    weak var layer: CALayer?
    let generation: UInt32
    let wire: String
    let enter: [MotionAnimSpec]
    let exit: [MotionAnimSpec]
    let clocks: [Clock]
    let resting: Float
    let reduced: Bool

    func clear() {
      for i in enter.indices { layer?.removeAnimation(forKey: "exact.keyframe.\(i).opacity") }
    }
  }

  private var states: [UInt32: State] = [:]

  func retire(
    _ host: SessionView, _ snapshot: Snapshot, _ removed: [UInt32], _ whole: Bool,
    _ recycled: (UInt32) -> Bool
  ) {
    guard !states.isEmpty else { return }
    let gone = whole ? host.views.keys.filter { snapshot.node($0) == nil } : removed
    guard !gone.isEmpty else { return }
    let retiring = Set(gone.compactMap { host.views[$0].map(ObjectIdentifier.init) })
    for id in gone {
      guard let old = states.removeValue(forKey: id) else { continue }
      defer { old.clear() }
      guard !old.exit.isEmpty, !recycled(id),
        !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion,
        let view = host.views[id], view.window != nil, !view.isHiddenOrHasHiddenAncestor,
        let layer = old.layer, layer === view.layer
      else { continue }
      var parent = view.superview
      while let item = parent, !retiring.contains(ObjectIdentifier(item)) {
        parent = item.superview
      }
      if parent == nil { depart(layer, old.exit, scale: host.textScale) }
    }
  }

  func apply(_ host: SessionView, _ snapshot: Snapshot, _ updates: [UInt32]) {
    for id in updates {
      guard let layer = host.views[id]?.layer,
        let node = snapshot.node(id),
        snapshot.row(id, .keyframeanim) as ExactSceneKeyframeAnim? != nil
      else {
        states.removeValue(forKey: id)?.clear()
        continue
      }
      let wire = stringBytes {
        exact_snapshot_side_text(snapshot.raw, SceneTable.keyframeanim.rawValue, UInt64(id), $0)
      }
      let reduced = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
      var old = states[id]
      if old?.layer !== layer || old?.generation != node.generation {
        old?.clear()
        old = nil
      }
      if let old, old.wire == wire, old.reduced == reduced, old.resting == layer.opacity {
        continue
      }
      guard let decoded = MotionWire.decode(wire) else {
        states.removeValue(forKey: id)?.clear()
        continue
      }
      // Newly mounted layers can still be waiting for AppKit to attach
      // their ancestors. Start them on the window's existing clock.
      let now = (host.layer ?? layer).convertTime(CACurrentMediaTime(), from: nil)
      var clocks: [Clock] = []
      for (i, spec) in decoded.enter.enumerated() {
        let previous = old.flatMap { state -> Clock? in
          guard state.enter.indices.contains(i),
            Self.sameSpecIgnoringPaused(state.enter[i], spec)
          else { return nil }
          return state.clocks[i]
        }
        let elapsed = previous.map { $0.pause ?? (now - $0.start) } ?? 0
        clocks.append(Clock(start: now - elapsed, pause: spec.paused ? elapsed : nil))
        if let old, previous != nil, old.enter[i] == spec, old.reduced == reduced,
          old.resting == layer.opacity
        {
          continue
        }
        let key = "exact.keyframe.\(i).opacity"
        layer.removeAnimation(forKey: key)
        play(spec, layer, key, elapsed, reduced, false, now)
      }
      if let old {
        for i in old.enter.indices.dropFirst(decoded.enter.count) {
          layer.removeAnimation(forKey: "exact.keyframe.\(i).opacity")
        }
      }
      states[id] = State(
        layer: layer, generation: node.generation, wire: wire, enter: decoded.enter,
        exit: decoded.exit, clocks: clocks, resting: layer.opacity, reduced: reduced)
    }
  }

  func play(
    _ spec: MotionAnimSpec, _ layer: CALayer, _ key: String, _ elapsed: Double,
    _ reduced: Bool, _ exit: Bool, _ now: Double
  ) {
    let resting = layer.opacity
    let delay = Double(spec.delayMs) / 1000 - elapsed
    let duration = Double(spec.durationMs) / 1000
    let active =
      duration == 0 ? 0 : (spec.infinite ? Double.infinity : duration * Double(spec.iterations))
    func sample(_ progress: Double) -> Float {
      sampleTrack(
        spec: spec, progress: progress, resting: resting, extract: { $0.opacity },
        lerp: { $0 + ($1 - $0) * Float($2) }) ?? resting
    }

    if spec.paused || reduced || active == 0 || delay + active <= 0 {
      let forward = spec.fillMode == 1 || spec.fillMode == 3
      let final = Self.finalDirectedProgress(
        direction: spec.direction, iterations: spec.iterations, infinite: spec.infinite)
      let held = CABasicAnimation(keyPath: "opacity")
      if spec.paused {
        guard let p = Self.directedProgress(spec, atLocalTime: elapsed) else { return }
        held.fromValue = sample(p)
      } else if !reduced && active == 0 && delay > 0 {
        let backwards = spec.fillMode == 2 || spec.fillMode == 3
        let before =
          backwards ? sample(spec.direction == 1 || spec.direction == 3 ? 1 : 0) : resting
        let after = forward ? sample(final) : resting
        let step = CAKeyframeAnimation(keyPath: "opacity")
        step.calculationMode = .discrete
        step.keyTimes = [0, 1]
        step.values = [before, after]
        step.duration = delay
        step.beginTime = now
        step.fillMode = .forwards
        step.isRemovedOnCompletion = !forward
        layer.add(step, forKey: key)
        return
      } else {
        guard forward && active.isFinite else { return }
        let value = sample(final)
        guard value != resting else { return }
        held.fromValue = value
      }
      held.toValue = held.fromValue
      held.duration = 0.0001
      held.fillMode = .both
      held.isRemovedOnCompletion = false
      layer.add(held, forKey: key)
      return
    }
    guard
      let track = buildTrack(
        spec: spec, reverse: spec.direction == 1 || spec.direction == 3, resting: resting,
        extract: { $0.opacity })
    else { return }
    let (anim, _) = makeAppleKeyframe(
      spec, "opacity", track.times, track.values, track.timings, layer, delay, exit, now: now)
    if delay == 0 { anim.beginTime = now }
    layer.add(anim, forKey: key)
  }

  // Only the image outlives the view. An exiting card neither receives
  // events nor remains in AppKit's accessibility tree.
  private func depart(_ source: CALayer, _ specs: [MotionAnimSpec], scale: CGFloat) {
    let end =
      specs.map { (Double($0.durationMs) * Double($0.iterations) + Double($0.delayMs)) / 1000 }
      .max() ?? 0
    let live = source.presentation() ?? source
    let bounds = source.bounds
    guard end > 0, let parent = source.superlayer, !bounds.isEmpty else { return }
    let factor = min(scale, 2048 / max(bounds.width, bounds.height))
    guard
      let context = CGContext(
        data: nil, width: Int(ceil(bounds.width * factor)),
        height: Int(ceil(bounds.height * factor)),
        bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
    else { return }
    let ghost = CALayer()
    ghost.name = "exact.exit"
    ghost.position = live.position
    ghost.anchorPoint = live.anchorPoint
    ghost.bounds = live.bounds
    ghost.transform = live.transform
    ghost.zPosition = live.zPosition
    ghost.opacity = live.opacity
    ghost.contentsScale = factor
    // AppKit can flip an ancestor alone. Match the source's effective
    // coordinates when drawing into the bottom-up bitmap context.
    if source.contentsAreFlipped() {
      context.translateBy(x: 0, y: CGFloat(context.height))
      context.scaleBy(x: factor, y: -factor)
    } else {
      context.scaleBy(x: factor, y: factor)
    }
    context.translateBy(x: -bounds.origin.x, y: -bounds.origin.y)
    let alpha = source.opacity
    source.opacity = 1
    source.render(in: context)
    source.opacity = alpha
    guard let image = context.makeImage() else { return }
    ghost.contents = image
    parent.insertSublayer(ghost, above: source)
    CATransaction.begin()
    CATransaction.setCompletionBlock { [weak ghost] in ghost?.removeFromSuperlayer() }
    let now = parent.convertTime(CACurrentMediaTime(), from: nil)
    for (index, spec) in specs.enumerated() {
      play(spec, ghost, "exact.exit.\(index).opacity", 0, false, true, now)
    }
    CATransaction.commit()
  }
}
