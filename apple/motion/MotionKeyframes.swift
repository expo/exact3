import UIKit

final class MotionCompletionDelegate: NSObject, CAAnimationDelegate {
  weak var host: MotionHost?
  let nodeId: UInt32
  let specIndex: Int
  let runToken: UInt64

  init(host: MotionHost, nodeId: UInt32, specIndex: Int, runToken: UInt64) {
    self.host = host
    self.nodeId = nodeId
    self.specIndex = specIndex
    self.runToken = runToken
  }

  func animationDidStop(_ anim: CAAnimation, finished flag: Bool) {
    guard flag else { return }
    let finish: () -> Void = {
      MainActor.assumeIsolated {
        self.host?.handleEnterSpecCompleted(
          nodeId: self.nodeId,
          specIndex: self.specIndex,
          runToken: self.runToken
        )
      }
    }
    if Thread.isMainThread {
      finish()
    } else {
      DispatchQueue.main.async(execute: finish)
    }
  }
}

final class MotionExitDelayDelegate: NSObject, CAAnimationDelegate {
  weak var ghost: CALayer?
  let specIndex: Int
  let opacity: Float?
  let transform: CATransform3D?
  let hasBackground: Bool
  let background: CGColor?
  let overriddenPaths: Set<String>

  init(
    ghost: CALayer,
    specIndex: Int,
    opacity: Float?,
    transform: CATransform3D?,
    hasBackground: Bool,
    background: CGColor?,
    overriddenPaths: Set<String>
  ) {
    self.ghost = ghost
    self.specIndex = specIndex
    self.opacity = opacity
    self.transform = transform
    self.hasBackground = hasBackground
    self.background = background
    self.overriddenPaths = overriddenPaths
  }

  func animationDidStop(_ anim: CAAnimation, finished flag: Bool) {
    guard flag else { return }
    let finish: () -> Void = {
      MainActor.assumeIsolated {
        guard let ghost = self.ghost, ghost.superlayer != nil else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        let prefix = "exact.keyframe.\(self.specIndex)."
        for key in ghost.animationKeys() ?? [] where key.hasPrefix(prefix) {
          ghost.removeAnimation(forKey: key)
        }
        MotionHost.pruneGhostKeys(ghost, before: self.specIndex, keyPaths: self.overriddenPaths)
        if let op = self.opacity {
          ghost.opacity = op
        }
        if let t = self.transform {
          ghost.transform = t
        }
        if self.hasBackground {
          ghost.backgroundColor = self.background
        }
        CATransaction.commit()
      }
    }
    if Thread.isMainThread {
      finish()
    } else {
      DispatchQueue.main.async(execute: finish)
    }
  }
}

enum AttachSpecOutcome {
  case running([String])
  case delayedZeroActive([String])
  case completedImmediately
  case paused
  case none
}

struct MotionRestTransform: Equatable {
  var offset: CGPoint = .zero
  var depth: CGFloat = 0
  var scale: CGFloat = 1
  var angle: CGFloat = 0
  var axisX: CGFloat = 0
  var axisY: CGFloat = 0
  var axisZ: CGFloat = 1

  var zDegrees: CGFloat {
    guard axisX == 0, axisY == 0 else { return 0 }
    return axisZ < 0 ? -angle : angle
  }
}

struct MotionPose {
  var opacity: Float?
  var translate: (CGPoint, CGFloat)?
  var scale: CGFloat?
  var rotateDeg: CGFloat?
  var background: (UInt32, UInt32)?

  var hasTransform: Bool { translate != nil || scale != nil || rotateDeg != nil }
  var isEmpty: Bool { opacity == nil && !hasTransform && background == nil }

  mutating func merge(_ other: MotionPose) {
    if let o = other.opacity { opacity = o }
    if let t = other.translate { translate = t }
    if let s = other.scale { scale = s }
    if let r = other.rotateDeg { rotateDeg = r }
    if let b = other.background { background = b }
  }
}

extension MotionHost: AppleKeyframeTracks {
  static func animatedKeyPaths(of spec: MotionAnimSpec) -> Set<String> {
    var paths = Set<String>()
    for stop in spec.stops {
      if stop.opacity != nil { paths.insert("opacity") }
      if stop.translate != nil {
        paths.insert("transform.translation.x")
        paths.insert("transform.translation.y")
      }
      if stop.scale != nil { paths.insert("transform.scale") }
      if stop.rotate != nil { paths.insert("transform.rotation.z") }
      if stop.background != nil { paths.insert("backgroundColor") }
    }
    return paths
  }

  // UIKit can defer an animation added below a detached navigation page.
  // In that state neither animation(forKey:) nor removal sees it. Replace
  // the queued track before it can replay on the next occupant of the layer.
  func removeKeyframe(_ key: String, view: UIView?, paintLayer: CALayer?) {
    func cancel(_ layer: CALayer) {
      if view?.window == nil, layer.animation(forKey: key) == nil,
        let (_, path) = Self.parseKeyframeKey(key)
      {
        let reset = CABasicAnimation(keyPath: path == "delay" ? "zPosition" : path)
        reset.duration = 0.0001
        layer.add(reset, forKey: key)
      } else {
        layer.removeAnimation(forKey: key)
      }
    }
    if let view { cancel(view.layer) }
    if let paintLayer { cancel(paintLayer) }
  }

  // Removing a replacement before the transaction commits lets the deferred
  // animation replay. Only replacements use a basic animation in this namespace.
  func clearPaintAnimations(_ layer: CALayer?) {
    guard let layer else { return }
    let keys = layer.animationKeys() ?? []
    let live = keys.filter {
      !$0.hasPrefix("exact.keyframe.") || !(layer.animation(forKey: $0) is CABasicAnimation)
    }
    if live.count == keys.count {
      layer.removeAllAnimations()
    } else {
      for key in live { layer.removeAnimation(forKey: key) }
    }
  }

  static func parseKeyframeKey(_ key: String) -> (Int, String)? {
    let prefix = "exact.keyframe."
    guard key.hasPrefix(prefix) else { return nil }
    let rest = key.dropFirst(prefix.count)
    guard let dot = rest.firstIndex(of: "."), let idx = Int(rest[..<dot]) else { return nil }
    return (idx, String(rest[rest.index(after: dot)...]))
  }

  static func pruneGhostKeys(_ ghost: CALayer, before index: Int, keyPaths: Set<String>) {
    guard !keyPaths.isEmpty, let keys = ghost.animationKeys() else { return }
    for key in keys {
      if let (j, keyPath) = parseKeyframeKey(key), j < index, keyPaths.contains(keyPath) {
        ghost.removeAnimation(forKey: key)
      }
    }
  }

  func applyPose(
    _ pose: MotionPose,
    for id: UInt32,
    view: UIView?,
    paintLayer: CALayer?,
    size: CGSize,
    restTransform: MotionRestTransform,
    isDark: Bool,
    on session: SessionView
  ) {
    if let op = pose.opacity {
      let clamped = min(max(CGFloat(op), 0), 1)
      view?.alpha = clamped
      paintLayer?.opacity = Float(clamped)
    }
    if pose.hasTransform {
      let t = makeTransform(for: pose, restTransform: restTransform)
      view?.layer.transform = t
      paintLayer?.transform = t
      syncBoxShadowTransformHook(session, id, t)
    }
    if let bg = pose.background, let bgLayer = paintLayer ?? view?.layer {
      bgLayer.backgroundColor = packedCGColor(isDark ? bg.1 : bg.0)
    }
  }

  func applyPoseTransition(
    from oldPose: MotionPose,
    to newPose: MotionPose,
    for id: UInt32,
    view: UIView?,
    paintLayer: CALayer?,
    size: CGSize,
    restTransform: MotionRestTransform,
    isDark: Bool,
    on session: SessionView
  ) {
    if oldPose.opacity != nil && newPose.opacity == nil {
      let restAlpha = restingAlpha(for: id, on: session)
      view?.alpha = restAlpha
      paintLayer?.opacity = Float(restAlpha)
    }
    if oldPose.hasTransform && !newPose.hasTransform {
      let base = baseTransform(for: id, on: session)
      view?.layer.transform = base
      paintLayer?.transform = base
      syncBoxShadowTransformHook(session, id, base)
    }
    if oldPose.background != nil && newPose.background == nil,
      let bgLayer = paintLayer ?? view?.layer
    {
      bgLayer.backgroundColor = restingBackgroundColor(for: id, view: view, on: session)
    }
    if !newPose.isEmpty {
      applyPose(
        newPose,
        for: id,
        view: view,
        paintLayer: paintLayer,
        size: size,
        restTransform: restTransform,
        isDark: isDark,
        on: session
      )
    }
  }

  func applyPoseTransform(_ pose: MotionPose, for id: UInt32, on session: SessionView) {
    let view = session.views[id]
    let paintLayer = paintLayerFor(id, on: session)
    let size = targetBoundsSize(for: id, view: view, on: session)
    let restTransform = restingTransform(for: id, size: size, on: session)
    let t = makeTransform(for: pose, restTransform: restTransform)
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    view?.layer.transform = t
    paintLayer?.transform = t
    syncBoxShadowTransformHook(session, id, t)
    CATransaction.commit()
  }

  func makeTransform(
    for pose: MotionPose, restTransform: MotionRestTransform
  ) -> CATransform3D {
    let tr = pose.translate ?? (restTransform.offset, restTransform.depth)
    var t = CATransform3DMakeTranslation(tr.0.x, tr.0.y, tr.1)
    if let deg = pose.rotateDeg {
      t = CATransform3DRotate(t, deg * .pi / 180.0, 0, 0, 1)
    } else if restTransform.angle != 0 {
      t = CATransform3DRotate(
        t, restTransform.angle * .pi / 180, restTransform.axisX, restTransform.axisY,
        restTransform.axisZ)
    }
    let scale = pose.scale ?? restTransform.scale
    return CATransform3DScale(t, scale, scale, 1)
  }

  func sampleSpec(
    _ spec: MotionAnimSpec,
    atProgress p: Double,
    size: CGSize,
    restingAlpha: CGFloat,
    restTransform: MotionRestTransform,
    restingBgPair: (UInt32, UInt32)?
  ) -> MotionPose {
    var pose = MotionPose()
    if let op = sampleTrack(
      spec: spec,
      progress: p,
      resting: Float(restingAlpha),
      extract: { $0.opacity },
      lerp: { a, b, t in Float(Double(a) + (Double(b) - Double(a)) * t) }
    ) {
      pose.opacity = min(max(op, 0), 1)
    }
    if let pt = sampleTrack(
      spec: spec,
      progress: p,
      resting: restTransform.offset,
      extract: { stop -> CGPoint? in
        guard let t = stop.translate else { return nil }
        return CGPoint(
          x: CGFloat(t.0) + CGFloat(t.2) * 0.01 * size.width,
          y: CGFloat(t.1) + CGFloat(t.3) * 0.01 * size.height
        )
      },
      lerp: { a, b, t in
        CGPoint(x: a.x + (b.x - a.x) * CGFloat(t), y: a.y + (b.y - a.y) * CGFloat(t))
      }
    ) {
      pose.translate = (pt, restTransform.depth)
    }
    if let sc = sampleTrack(
      spec: spec,
      progress: p,
      resting: restTransform.scale,
      extract: { $0.scale.map { CGFloat($0) } },
      lerp: { a, b, t in a + (b - a) * CGFloat(t) }
    ) {
      pose.scale = sc
    }
    if let deg = sampleTrack(
      spec: spec,
      progress: p,
      resting: restTransform.zDegrees,
      extract: { $0.rotate.map { CGFloat($0) } },
      lerp: { a, b, t in a + (b - a) * CGFloat(t) }
    ) {
      pose.rotateDeg = deg
    }
    let fallbackBg = restingBgPair ?? (0, 0)
    if let bg = sampleTrack(
      spec: spec,
      progress: p,
      resting: fallbackBg,
      extract: { $0.background },
      lerp: { a, b, t in (Self.lerpPackedRGBA(a.0, b.0, t), Self.lerpPackedRGBA(a.1, b.1, t)) }
    ) {
      pose.background = bg
    }
    return pose
  }

  /// Premultiplied sRGB RGBA linear interpolation matching `motion/src/property.rs` (CSS Color 4).
  static func lerpPackedRGBA(_ a: UInt32, _ b: UInt32, _ t: Double) -> UInt32 {
    let aa = Double(a & 0xff) / 255.0
    let ar = Double((a >> 24) & 0xff) / 255.0 * aa
    let ag = Double((a >> 16) & 0xff) / 255.0 * aa
    let ab = Double((a >> 8) & 0xff) / 255.0 * aa

    let ba = Double(b & 0xff) / 255.0
    let br = Double((b >> 24) & 0xff) / 255.0 * ba
    let bg = Double((b >> 16) & 0xff) / 255.0 * ba
    let bb = Double((b >> 8) & 0xff) / 255.0 * ba

    let pa = min(max(aa + (ba - aa) * t, 0.0), 1.0)
    if pa <= 0.0 { return 0 }
    let pr = ar + (br - ar) * t
    let pg = ag + (bg - ag) * t
    let pb = ab + (bb - ab) * t
    func q(_ v: Double) -> UInt32 {
      UInt32(min(max(round(v * 255.0), 0.0), 255.0))
    }
    return (q(pr / pa) << 24) | (q(pg / pa) << 16) | (q(pb / pa) << 8) | q(pa)
  }

  func makeExitDelayDelegate(
    _ spec: MotionAnimSpec,
    index idx: Int,
    ghost: CALayer,
    size: CGSize,
    restingAlpha: CGFloat,
    restingTransform: CATransform3D,
    restTransform: MotionRestTransform,
    restingBg: CGColor?,
    restingBgPair: (UInt32, UInt32)?,
    isDark: Bool
  ) -> CAAnimationDelegate? {
    guard !spec.stops.isEmpty, !spec.paused else { return nil }
    let isZeroActive = spec.durationMs == 0 || (!spec.infinite && spec.iterations == 0)
    guard isZeroActive, spec.delayMs > 0 else { return nil }
    if spec.fillMode == 1 || spec.fillMode == 3 {
      let p = Self.finalDirectedProgress(
        direction: spec.direction, iterations: spec.iterations, infinite: spec.infinite
      )
      let afterPose = sampleSpec(
        spec,
        atProgress: p,
        size: size,
        restingAlpha: restingAlpha,
        restTransform: restTransform,
        restingBgPair: restingBgPair
      )
      guard !afterPose.isEmpty else { return nil }
      return MotionExitDelayDelegate(
        ghost: ghost,
        specIndex: idx,
        opacity: afterPose.opacity.map { Float(min(max(CGFloat($0), 0), 1)) },
        transform: afterPose.hasTransform
          ? makeTransform(for: afterPose, restTransform: restTransform) : nil,
        hasBackground: afterPose.background != nil,
        background: afterPose.background.map { packedCGColor(isDark ? $0.1 : $0.0) },
        overriddenPaths: Self.animatedKeyPaths(of: spec)
      )
    }
    if spec.fillMode == 2 {
      let forwards = (spec.direction == 0 || spec.direction == 2)
      let beforePose = sampleSpec(
        spec,
        atProgress: forwards ? 0.0 : 1.0,
        size: size,
        restingAlpha: restingAlpha,
        restTransform: restTransform,
        restingBgPair: restingBgPair
      )
      guard !beforePose.isEmpty else { return nil }
      return MotionExitDelayDelegate(
        ghost: ghost,
        specIndex: idx,
        opacity: beforePose.opacity != nil ? Float(restingAlpha) : nil,
        transform: beforePose.hasTransform ? restingTransform : nil,
        hasBackground: beforePose.background != nil,
        background: restingBg,
        overriddenPaths: []
      )
    }
    return nil
  }

  func attachSingleKeyframeSpec(
    _ spec: MotionAnimSpec,
    index idx: Int,
    initialLocalTime: Double,
    nodeId: UInt32,
    runToken: UInt64,
    layers: [CALayer],
    bgLayer: CALayer,
    size: CGSize,
    restingAlpha: CGFloat,
    restTransform: MotionRestTransform,
    restingBg: CGColor?,
    isDark: Bool,
    isExit: Bool,
    exitDelayDelegate: CAAnimationDelegate? = nil
  ) -> AttachSpecOutcome {
    if spec.stops.isEmpty { return .none }
    if spec.paused { return .paused }

    let dur = Double(spec.durationMs) / 1000.0
    let delay = Double(spec.delayMs) / 1000.0
    let effectiveDelay = delay - initialLocalTime
    let isZeroActive = dur == 0.0 || (!spec.infinite && spec.iterations == 0.0)
    let totalActive =
      isZeroActive ? 0.0 : (spec.infinite ? Double.infinity : dur * Double(spec.iterations))

    if isZeroActive {
      if effectiveDelay <= 0.0 {
        return .completedImmediately
      }
      let needsDelayedCompletion =
        isExit || spec.fillMode == 1 || spec.fillMode == 2 || spec.fillMode == 3
      guard needsDelayedCompletion, let target = layers.first else {
        return .none
      }
      var delayedKeys: [String] = []
      if spec.fillMode == 2 || spec.fillMode == 3 {
        let beforeProgress = (spec.direction == 0 || spec.direction == 2) ? 0.0 : 1.0
        let beforePose = sampleSpec(
          spec,
          atProgress: beforeProgress,
          size: size,
          restingAlpha: restingAlpha,
          restTransform: restTransform,
          restingBgPair: nil
        )
        let keepHold = (spec.fillMode == 3)
        func addHold(_ keyPath: String, value: Any, to layer: CALayer) {
          let hold = CAKeyframeAnimation(keyPath: keyPath)
          hold.keyTimes = [0, 1]
          hold.values = [value, value]
          hold.duration = effectiveDelay
          hold.fillMode = keepHold ? .forwards : .removed
          hold.isRemovedOnCompletion = !keepHold
          let holdKey = "exact.keyframe.\(idx).\(keyPath)"
          layer.add(hold, forKey: holdKey)
          if !delayedKeys.contains(holdKey) { delayedKeys.append(holdKey) }
        }
        if let op = beforePose.opacity {
          for layer in layers { addHold("opacity", value: op, to: layer) }
        }
        if let (pt, _) = beforePose.translate {
          for layer in layers {
            addHold("transform.translation.x", value: pt.x, to: layer)
            addHold("transform.translation.y", value: pt.y, to: layer)
          }
        }
        if let sc = beforePose.scale {
          for layer in layers { addHold("transform.scale", value: sc, to: layer) }
        }
        if let rot = beforePose.rotateDeg {
          let rad = CGFloat(rot) * .pi / 180.0
          for layer in layers { addHold("transform.rotation.z", value: rad, to: layer) }
        }
        if let bgPair = beforePose.background {
          addHold(
            "backgroundColor", value: packedCGColor(isDark ? bgPair.1 : bgPair.0), to: bgLayer)
        } else if spec.stops.contains(where: { $0.background != nil }) {
          addHold("backgroundColor", value: restingBg ?? UIColor.clear.cgColor, to: bgLayer)
        }
      }
      let anim = CAKeyframeAnimation(keyPath: "zPosition")
      anim.keyTimes = [0, 1]
      anim.values = [target.zPosition, target.zPosition]
      anim.duration = 0.0001
      anim.beginTime = target.convertTime(CACurrentMediaTime(), from: nil) + effectiveDelay
      anim.isRemovedOnCompletion = true
      if !isExit {
        anim.delegate = MotionCompletionDelegate(
          host: self, nodeId: nodeId, specIndex: idx, runToken: runToken
        )
      } else if let exitDelayDelegate {
        anim.delegate = exitDelayDelegate
      }
      let key = "exact.keyframe.\(idx).delay"
      target.add(anim, forKey: key)
      delayedKeys.append(key)
      return .delayedZeroActive(delayedKeys)
    }

    if !spec.infinite && effectiveDelay <= -totalActive {
      return .completedImmediately
    }

    let reverseStops = spec.direction == 1 || spec.direction == 3
    var addedKeys: [String] = []
    var attachedCompletionKeyPaths = Set<String>()
    func configure(
      _ keyPath: String,
      keyTimes: [NSNumber],
      values: [Any],
      timings: [CAMediaTimingFunction],
      target: CALayer
    ) {
      let (anim, needsCompletionCommit) = makeAppleKeyframe(
        spec, keyPath, keyTimes, values, timings, target, effectiveDelay, isExit)
      if needsCompletionCommit && attachedCompletionKeyPaths.insert(keyPath).inserted {
        anim.delegate = MotionCompletionDelegate(
          host: self, nodeId: nodeId, specIndex: idx, runToken: runToken
        )
      }
      let key = "exact.keyframe.\(idx).\(keyPath)"
      target.add(anim, forKey: key)
      if !addedKeys.contains(key) { addedKeys.append(key) }
    }

    if let track = buildTrack(
      spec: spec, reverse: reverseStops, resting: Float(restingAlpha),
      extract: { $0.opacity }
    ) {
      for layer in layers {
        configure(
          "opacity", keyTimes: track.times, values: track.values, timings: track.timings,
          target: layer
        )
      }
    }

    if let track = buildTrack(
      spec: spec, reverse: reverseStops,
      resting: restTransform.offset,
      extract: { stop -> CGPoint? in
        guard let t = stop.translate else { return nil }
        return CGPoint(
          x: CGFloat(t.0) + CGFloat(t.2) * 0.01 * size.width,
          y: CGFloat(t.1) + CGFloat(t.3) * 0.01 * size.height
        )
      }
    ) {
      let xs = track.values.map { $0.x }
      let ys = track.values.map { $0.y }
      let animX = xs.contains { $0 != restTransform.offset.x }
      let animY = ys.contains { $0 != restTransform.offset.y } || !animX
      for layer in layers {
        if animX {
          configure(
            "transform.translation.x", keyTimes: track.times, values: xs, timings: track.timings,
            target: layer
          )
        }
        if animY {
          configure(
            "transform.translation.y", keyTimes: track.times, values: ys, timings: track.timings,
            target: layer
          )
        }
      }
    }

    if let track = buildTrack(
      spec: spec, reverse: reverseStops, resting: restTransform.scale,
      extract: { $0.scale.map { CGFloat($0) } }
    ) {
      for layer in layers {
        configure(
          "transform.scale", keyTimes: track.times, values: track.values, timings: track.timings,
          target: layer
        )
      }
    }

    if let track = buildTrack(
      spec: spec, reverse: reverseStops, resting: restTransform.zDegrees * .pi / 180,
      extract: { $0.rotate.map { CGFloat($0) * .pi / 180.0 } }
    ) {
      for layer in layers {
        configure(
          "transform.rotation.z", keyTimes: track.times, values: track.values,
          timings: track.timings, target: layer
        )
      }
    }

    let fallbackBg = restingBg ?? UIColor.clear.cgColor
    if let track = buildTrack(
      spec: spec, reverse: reverseStops, resting: fallbackBg,
      extract: { $0.background.map { packedCGColor(isDark ? $0.1 : $0.0) } }
    ) {
      configure(
        "backgroundColor", keyTimes: track.times, values: track.values, timings: track.timings,
        target: bgLayer
      )
    }

    return addedKeys.isEmpty ? .none : .running(addedKeys)
  }

  // MARK: - Helpers

  func displayScale(for view: UIView?, on session: SessionView) -> CGFloat {
    let scale =
      view?.window?.windowScene?.screen.scale
      ?? session.window?.windowScene?.screen.scale
      ?? view?.traitCollection.displayScale
      ?? session.traitCollection.displayScale
    return scale > 0 ? scale : 1.0
  }

  func paintLayerFor(_ id: UInt32, on session: SessionView) -> CALayer? {
    #if APPEARANCE
      return session.layers[id]
    #else
      return nil
    #endif
  }

  func restingAlpha(for id: UInt32, on session: SessionView) -> CGFloat {
    guard let effect: ExactSceneEffect = session.snapshot?.row(id, .effect) else { return 1.0 }
    return min(max(CGFloat(effect.opacity), 0), 1)
  }

  func targetBoundsSize(for id: UInt32, view: UIView?, on session: SessionView) -> CGSize {
    if let view, view.bounds.size != .zero {
      return view.bounds.size
    }
    if let n = session.snapshot?.node(id) {
      return CGSize(width: CGFloat(n.width), height: CGFloat(n.height))
    }
    return .zero
  }

  func restingTransform(
    for id: UInt32, size: CGSize, on session: SessionView
  ) -> MotionRestTransform {
    guard let tr: ExactSceneTransform = session.snapshot?.row(id, .transform) else {
      return MotionRestTransform()
    }
    let dx = CGFloat(tr.tx) + CGFloat(tr.tx_pct) * 0.01 * size.width
    let dy = CGFloat(tr.ty) + CGFloat(tr.ty_pct) * 0.01 * size.height
    return MotionRestTransform(
      offset: CGPoint(x: dx, y: dy), depth: CGFloat(tr.tz), scale: CGFloat(tr.scale),
      angle: CGFloat(tr.angle), axisX: CGFloat(tr.axis_x), axisY: CGFloat(tr.axis_y),
      axisZ: CGFloat(tr.axis_z))
  }

  func baseTransform(for id: UInt32, on session: SessionView) -> CATransform3D {
    let size = targetBoundsSize(for: id, view: session.views[id], on: session)
    let rest = restingTransform(for: id, size: size, on: session)
    return makeTransform(for: MotionPose(), restTransform: rest)
  }

  func isDarkScheme(for view: UIView?, on session: SessionView) -> Bool {
    var cur = view
    while let v = cur, v !== session {
      if v.overrideUserInterfaceStyle != .unspecified {
        return v.overrideUserInterfaceStyle == .dark
      }
      cur = v.superview
    }
    if session.overrideUserInterfaceStyle != .unspecified {
      return session.overrideUserInterfaceStyle == .dark
    }
    return session.traitCollection.userInterfaceStyle == .dark
  }

  func packedCGColor(_ n: UInt32) -> CGColor {
    UIColor(
      red: CGFloat((n >> 24) & 255) / 255,
      green: CGFloat((n >> 16) & 255) / 255,
      blue: CGFloat((n >> 8) & 255) / 255,
      alpha: CGFloat(n & 255) / 255
    ).cgColor
  }

  func resolvePackedColor(
    _ light: UInt32, _ dark: UInt32, for view: UIView?, on session: SessionView
  ) -> UIColor {
    let n = isDarkScheme(for: view, on: session) ? dark : light
    return UIColor(
      red: CGFloat((n >> 24) & 255) / 255,
      green: CGFloat((n >> 16) & 255) / 255,
      blue: CGFloat((n >> 8) & 255) / 255,
      alpha: CGFloat(n & 255) / 255
    )
  }

  func restingBackgroundPair(for id: UInt32, on session: SessionView) -> (UInt32, UInt32)? {
    guard let p: ExactScenePaint = session.snapshot?.row(id, .paint) else { return nil }
    return (p.background_light, p.background_dark)
  }

  func restingBackgroundColor(
    for id: UInt32, view: UIView?, on session: SessionView
  ) -> CGColor? {
    guard let p: ExactScenePaint = session.snapshot?.row(id, .paint) else { return nil }
    return resolvePackedColor(p.background_light, p.background_dark, for: view, on: session).cgColor
  }
}
