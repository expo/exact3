import ObjectiveC.runtime
import UIKit
import UIKit.UIGestureRecognizerSubclass

private let gestureSessionAssocKey = UnsafeRawPointer(bitPattern: 0x6578_6773)!

@MainActor
private final class GestureDisplayLinkProxy: NSObject {
  weak var owner: GestureSessionHost?
  init(_ owner: GestureSessionHost) { self.owner = owner }
  @objc func step(_ link: CADisplayLink) { owner?.tickDisplayLink(link) }
}

/// Session-scoped native gesture host shared by all gesture views in one `SessionView` (`LLP 1215.002` D2, P12).
@MainActor
final class GestureSessionHost {
  private(set) var raw: UnsafeMutableRawPointer?
  private var bridges: [UInt64: ExactGestureBridge] = [:]
  private var touchIds: [ObjectIdentifier: UInt32] = [:]
  private var touchOwners: [ObjectIdentifier: ObjectIdentifier] = [:]
  private var nextTouchId: UInt32 = 1
  private var displayLink: CADisplayLink?
  private var deadlineTimer: Timer?
  var onCommit: ((UInt64, UInt32, [Double]) -> Void)?
  private let selectionHaptic = UISelectionFeedbackGenerator()
  private let impactHaptics = [
    UIImpactFeedbackGenerator(style: .light),
    UIImpactFeedbackGenerator(style: .medium),
    UIImpactFeedbackGenerator(style: .rigid),
  ]

  init() {
    raw = exact_gesture_session_create()
  }

  static func forHost(_ host: AnyObject) -> GestureSessionHost {
    if let existing = objc_getAssociatedObject(host, gestureSessionAssocKey) as? GestureSessionHost
    {
      return existing
    }
    let created = GestureSessionHost()
    objc_setAssociatedObject(
      host, gestureSessionAssocKey, created, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    return created
  }

  static func closeHost(_ host: AnyObject) {
    if let existing = objc_getAssociatedObject(host, gestureSessionAssocKey) as? GestureSessionHost
    {
      existing.close()
      objc_setAssociatedObject(host, gestureSessionAssocKey, nil, .OBJC_ASSOCIATION_ASSIGN)
    }
  }

  func register(_ bridge: ExactGestureBridge) {
    bridges[bridge.nodeId] = bridge
  }

  func unregister(_ bridge: ExactGestureBridge) {
    if bridges[bridge.nodeId] === bridge { bridges.removeValue(forKey: bridge.nodeId) }
    if let raw { exact_gesture_detach_node(raw, bridge.nodeId) }
    if bridges.isEmpty { setDisplayLink(false) }
  }

  func claimTouch(_ touch: UITouch, owner: ExactGestureBridge) -> UInt32? {
    let key = ObjectIdentifier(touch)
    let ownerKey = ObjectIdentifier(owner)
    if let existingOwner = touchOwners[key] {
      guard existingOwner == ownerKey else { return nil }
      return touchIds[key]
    }
    let id = nextTouchId
    nextTouchId &+= 1
    touchIds[key] = id
    touchOwners[key] = ownerKey
    return id
  }

  func releaseTouch(_ touch: UITouch) {
    let key = ObjectIdentifier(touch)
    touchIds.removeValue(forKey: key)
    touchOwners.removeValue(forKey: key)
  }

  func releaseTouches(ownedBy owner: ExactGestureBridge, cancelAt now: Double) {
    let ownerKey = ObjectIdentifier(owner)
    let owned = touchOwners.filter { $0.value == ownerKey }.map(\.key)
    for key in owned {
      if let raw, let id = touchIds[key] {
        _ = exact_gesture_step_pointer(raw, id, 3, 0, 0, now, .infinity, .infinity, nil, 0)
      }
      touchIds.removeValue(forKey: key)
      touchOwners.removeValue(forKey: key)
    }
  }

  func hasActiveTouches(for owner: ExactGestureBridge) -> Bool {
    let ownerKey = ObjectIdentifier(owner)
    return touchOwners.values.contains(ownerKey)
  }

  func setDisplayLink(_ active: Bool) {
    if active {
      guard displayLink == nil else { return }
      let link = CADisplayLink(
        target: GestureDisplayLinkProxy(self), selector: #selector(GestureDisplayLinkProxy.step(_:))
      )
      if #available(iOS 15.0, *) {
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
      }
      link.add(to: .main, forMode: .common)
      displayLink = link
    } else {
      displayLink?.invalidate()
      displayLink = nil
    }
  }

  fileprivate func tickDisplayLink(_ link: CADisplayLink) {
    guard raw != nil else {
      setDisplayLink(false)
      return
    }
    var anyActive = false
    for bridge in bridges.values {
      if bridge.sampleAndApply(now: link.timestamp) { anyActive = true }
    }
    if !anyActive { setDisplayLink(false) }
  }

  func drainHaptics() {
    guard let raw else { return }
    var kinds = [UInt32](repeating: 0, count: 8)
    let count = kinds.withUnsafeMutableBufferPointer {
      exact_gesture_take_haptics(raw, $0.baseAddress, $0.count)
    }
    for i in 0..<count {
      if kinds[i] == 0 {
        selectionHaptic.selectionChanged()
      } else {
        impactHaptics[min(Int(kinds[i]) - 1, 2)].impactOccurred()
      }
    }
  }

  func drainCommits() {
    guard let raw, let onCommit else { return }
    let cap = 8
    var nodes = [UInt64](repeating: 0, count: cap)
    var kinds = [UInt32](repeating: 0, count: cap)
    var vals = [Double](repeating: 0, count: cap * 6)
    let count = nodes.withUnsafeMutableBufferPointer { nb in
      kinds.withUnsafeMutableBufferPointer { kb in
        vals.withUnsafeMutableBufferPointer { vb in
          exact_gesture_take_commits(raw, nb.baseAddress, kb.baseAddress, vb.baseAddress, cap)
        }
      }
    }
    for i in 0..<count {
      let base = i * 6
      onCommit(nodes[i], kinds[i], Array(vals[base..<(base + 6)]))
    }
  }

  func observeStyle(nodeId: UInt64, prop: UInt32, x: Double, y: Double, now: Double) {
    guard let raw else { return }
    if exact_gesture_observe_style(raw, nodeId, prop, x, y, now) {
      setDisplayLink(true)
    }
  }

  func scheduleDeadline(now: Double) {
    deadlineTimer?.invalidate()
    deadlineTimer = nil
    guard let raw else { return }
    let deadline = exact_gesture_next_deadline(raw)
    guard deadline >= 0 else { return }
    let delay = max(0.001, deadline - now)
    deadlineTimer = Timer.scheduledTimer(withTimeInterval: delay, repeats: false) {
      [weak self] _ in
      MainActor.assumeIsolated { self?.fireDeadline(at: deadline) }
    }
  }

  private func fireDeadline(at target: Double) {
    deadlineTimer = nil
    guard let raw else { return }
    _ = exact_gesture_advance(raw, target)
    drainHaptics()
    drainCommits()
    var anyActive = false
    for bridge in bridges.values {
      if bridge.sampleAndApply(now: target) { anyActive = true }
    }
    if anyActive { setDisplayLink(true) }
    scheduleDeadline(now: target)
  }

  func close() {
    deadlineTimer?.invalidate()
    deadlineTimer = nil
    setDisplayLink(false)
    bridges.removeAll()
    touchIds.removeAll()
    touchOwners.removeAll()
    guard let ptr = raw else { return }
    raw = nil
    exact_gesture_session_free(ptr)
  }

  deinit {
    deadlineTimer?.invalidate()
    displayLink?.invalidate()
    if let ptr = raw { exact_gesture_session_free(ptr) }
  }
}

/// Hybrid UIKit shell over session-scoped Rust `AppleGestureSession` (`LLP 1215.002` D2, P9, P12).
@MainActor
final class ExactGestureBridge: UIGestureRecognizer, UIGestureRecognizerDelegate {
  private let hostSession: GestureSessionHost
  private let ownsSession: Bool
  let nodeId: UInt64
  let dsl: String
  private var primaryGestureId: UInt32 = 1
  private var lastTime: Double = 0
  private var currentTy: Double = 0
  private var dragOriginCenter: CGPoint?
  private var handoffBounds: (Double, Double)?
  private weak var handoffScroll: UIScrollView?
  private var handoffLastY: Double = 0
  private var handoffConsumedY: Double = 0
  private var handoffLockedOffset: CGFloat = 0
  private var handoffSheetOwns: Bool = false
  weak var paintLayer: CALayer?

  init(nodeId: UInt64, dsl: String, sessionHost: GestureSessionHost? = nil) {
    self.nodeId = nodeId
    self.dsl = dsl
    if let sessionHost {
      self.hostSession = sessionHost
      self.ownsSession = false
    } else {
      self.hostSession = GestureSessionHost()
      self.ownsSession = true
    }
    super.init(target: nil, action: nil)
    if let raw = hostSession.raw {
      var copy = dsl
      let gid = copy.withUTF8 { exact_gesture_register_dsl(raw, nodeId, $0.baseAddress, $0.count) }
      if gid > 0 { primaryGestureId = gid }
      var lo = 0.0
      var hi = 0.0
      if exact_gesture_handoff_bounds(raw, nodeId, &lo, &hi) {
        handoffBounds = (lo, hi)
      }
    }
    hostSession.register(self)
    delegate = self
    cancelsTouchesInView = false
  }

  static func sync(
    _ view: UIView, in host: AnyObject? = nil, nodeId: UInt64, dsl: String?,
    paintLayer: CALayer? = nil, onCommit: ((UInt64, UInt32, [Double]) -> Void)? = nil,
    styleMask: UInt32 = 0, tx: Double = 0, ty: Double = 0, scale: Double = 1,
    rotate: Double = 0, opacity: Double = 1, height: Double = 0
  ) {
    if let host, let onCommit {
      GestureSessionHost.forHost(host).onCommit = onCommit
    }
    let existing = (view.gestureRecognizers ?? []).compactMap { $0 as? ExactGestureBridge }
    if let dsl, existing.count == 1, existing[0].nodeId == nodeId, existing[0].dsl == dsl {
      existing[0].paintLayer = paintLayer
      existing[0].applyAuthoredStyle(
        mask: styleMask, tx: tx, ty: ty, scale: scale, rotate: rotate, opacity: opacity,
        height: height, immediate: false)
      return
    }
    detach(view)
    if let dsl {
      view.isMultipleTouchEnabled = true
      let sessionHost = host.map(GestureSessionHost.forHost)
      if let onCommit { sessionHost?.onCommit = onCommit }
      let bridge = ExactGestureBridge(nodeId: nodeId, dsl: dsl, sessionHost: sessionHost)
      bridge.paintLayer = paintLayer
      view.addGestureRecognizer(bridge)
      bridge.applyAuthoredStyle(
        mask: styleMask, tx: tx, ty: ty, scale: scale, rotate: rotate, opacity: opacity,
        height: height, immediate: true)
    }
  }

  private func applyAuthoredStyle(
    mask: UInt32, tx: Double, ty: Double, scale: Double, rotate: Double, opacity: Double,
    height: Double, immediate: Bool
  ) {
    guard mask != 0 else { return }
    let now = max(lastTime, CACurrentMediaTime())
    if mask & 1 != 0 { hostSession.observeStyle(nodeId: nodeId, prop: 0, x: tx, y: ty, now: now) }
    if mask & 2 != 0 { hostSession.observeStyle(nodeId: nodeId, prop: 1, x: scale, y: 0, now: now) }
    if mask & 4 != 0 {
      hostSession.observeStyle(nodeId: nodeId, prop: 2, x: rotate, y: 0, now: now)
    }
    if mask & 8 != 0 {
      hostSession.observeStyle(nodeId: nodeId, prop: 3, x: opacity, y: 0, now: now)
    }
    if mask & 16 != 0 {
      hostSession.observeStyle(nodeId: nodeId, prop: 4, x: height, y: 0, now: now)
    }
    if immediate || (mask & 16 != 0) { sampleAndApply(now: now) }
  }

  static func detach(_ view: UIView) {
    for bridge in (view.gestureRecognizers ?? []).compactMap({ $0 as? ExactGestureBridge }) {
      bridge.close()
      view.removeGestureRecognizer(bridge)
    }
  }

  static func closeSession(_ host: AnyObject) {
    GestureSessionHost.closeHost(host)
  }

  private func setVisual(_ transform: CGAffineTransform, alpha: CGFloat) {
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    view?.transform = transform
    paintLayer?.setAffineTransform(transform)
    if let view, abs(view.alpha - alpha) > 1e-4 { view.alpha = alpha }
    paintLayer?.opacity = Float(alpha)
    CATransaction.commit()
  }

  func close() {
    handoffScroll = nil
    dragOriginCenter = nil
    setVisual(.identity, alpha: 1.0)
    hostSession.releaseTouches(ownedBy: self, cancelAt: max(lastTime, CACurrentMediaTime()))
    hostSession.unregister(self)
    if ownsSession { hostSession.close() }
  }

  @discardableResult
  fileprivate func sampleAndApply(now: Double) -> Bool {
    guard let raw = hostSession.raw, view != nil else { return false }
    var vals = [Double](repeating: 0.0, count: 6)
    let active = vals.withUnsafeMutableBufferPointer {
      exact_gesture_sample_transform(raw, nodeId, now, $0.baseAddress)
    }
    currentTy = vals[1]
    let transform = CGAffineTransform(translationX: CGFloat(vals[0]), y: CGFloat(vals[1]))
      .rotated(by: CGFloat(vals[3] * .pi / 180.0))
      .scaledBy(x: CGFloat(vals[2]), y: CGFloat(vals[2]))
    setVisual(transform, alpha: CGFloat(min(1.0, max(0.0, vals[4]))))
    if let view, vals[5].isFinite, vals[5] > 0 {
      let h = CGFloat(vals[5])
      let dh = h - view.bounds.size.height
      if abs(dh) > 0.05 {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        view.bounds.size.height = h
        view.center.y += dh * 0.5
        if let paintLayer {
          paintLayer.bounds.size.height = h
          paintLayer.position.y += dh * 0.5
        }
        CATransaction.commit()
      }
    }
    return active
  }

  private func ancestorHitChain() -> [UInt64] {
    var chain: [UInt64] = [nodeId]
    var cur = view?.superview
    while let v = cur {
      for g in v.gestureRecognizers ?? [] {
        if let bridge = g as? ExactGestureBridge { chain.append(bridge.nodeId) }
      }
      cur = v.superview
    }
    return chain
  }

  private func descendantScroll(for touch: UITouch) -> UIScrollView? {
    guard let root = view else { return nil }
    var cur = touch.view
    while let v = cur, v !== root {
      if let scroll = v as? UIScrollView,
        scroll.contentSize.height > scroll.bounds.height + 0.5
      {
        return scroll
      }
      cur = v.superview
    }
    return nil
  }

  private func edgeDistances(for point: CGPoint) -> (Double, Double) {
    guard let window = view?.window else { return (.infinity, .infinity) }
    let left = max(0.0, Double(point.x))
    let right = max(0.0, Double(window.bounds.width) - Double(point.x))
    return view?.effectiveUserInterfaceLayoutDirection == .rightToLeft
      ? (right, left) : (left, right)
  }

  private func feed(_ touches: Set<UITouch>, phase: UInt32) {
    guard let raw = hostSession.raw else { return }
    let window = view?.window
    var hit = phase == 0 ? ancestorHitChain() : []
    var latestTime = CACurrentMediaTime()
    var steppedAny = false
    for touch in touches {
      guard let id = hostSession.claimTouch(touch, owner: self) else { continue }
      steppedAny = true
      let winPt = touch.location(in: window)
      let rawPt: CGPoint
      if let view, let parent = view.superview {
        if phase == 0 && dragOriginCenter == nil { dragOriginCenter = view.center }
        let anchor = dragOriginCenter ?? view.center
        let p = touch.location(in: parent)
        rawPt = CGPoint(x: p.x - anchor.x, y: p.y - anchor.y)
      } else {
        rawPt = winPt
      }
      latestTime = touch.timestamp
      lastTime = max(lastTime, touch.timestamp)
      var feedY = Double(rawPt.y)
      var skipStep = false
      if let (minDetent, _) = handoffBounds {
        if phase == 0 {
          if let scroll = descendantScroll(for: touch) {
            handoffScroll = scroll
            handoffLastY = feedY
            handoffConsumedY = 0
            handoffLockedOffset = max(scroll.contentOffset.y, -scroll.adjustedContentInset.top)
            handoffSheetOwns = currentTy > minDetent + 0.5
          } else {
            handoffScroll = nil
            handoffSheetOwns = false
          }
        } else if let scroll = handoffScroll {
          let dy = feedY - handoffLastY
          handoffLastY = feedY
          let topY = -scroll.adjustedContentInset.top
          let atTop = scroll.contentOffset.y <= topY + 0.5
          let expanded = currentTy <= minDetent + 0.5
          if phase == 1 {
            let sheetOwns = !expanded || (atTop && dy > 0)
            handoffSheetOwns = sheetOwns
            if sheetOwns {
              let lockY = atTop ? topY : handoffLockedOffset
              handoffLockedOffset = lockY
              scroll.contentOffset = CGPoint(x: scroll.contentOffset.x, y: lockY)
              scroll.panGestureRecognizer.setTranslation(.zero, in: scroll)
              feedY -= handoffConsumedY
            } else {
              handoffConsumedY += dy
              handoffLockedOffset = max(scroll.contentOffset.y, topY)
              skipStep = true
            }
          } else if phase == 2 {
            if handoffSheetOwns {
              scroll.setContentOffset(
                CGPoint(x: scroll.contentOffset.x, y: handoffLockedOffset), animated: false)
            }
            feedY -= handoffConsumedY
            handoffScroll = nil
          } else {
            handoffScroll = nil
          }
        }
      }
      if phase >= 2 { hostSession.releaseTouch(touch) }
      if skipStep { continue }
      let (leading, trailing) = phase == 0 ? edgeDistances(for: winPt) : (.infinity, .infinity)
      let nextState = hit.withUnsafeBufferPointer {
        exact_gesture_step_pointer(
          raw, id, phase, Double(rawPt.x), feedY, touch.timestamp, leading, trailing,
          phase == 0 ? $0.baseAddress : nil, phase == 0 ? $0.count : 0)
      }
      applyState(nextState, phase: phase)
    }
    guard steppedAny else { return }
    if phase >= 2 && !hostSession.hasActiveTouches(for: self) {
      dragOriginCenter = nil
      if state == .possible { state = .failed }
    }
    if state != .possible && state != .failed {
      if sampleAndApply(now: latestTime) { hostSession.setDisplayLink(true) }
      hostSession.drainHaptics()
    }
    hostSession.drainCommits()
    hostSession.scheduleDeadline(now: latestTime)
  }

  private func applyState(_ code: UInt32, phase: UInt32) {
    switch code {
    case 1 where state == .possible: state = .began
    case 2 where state == .began || state == .changed: state = .changed
    case 3, 4:
      guard !hostSession.hasActiveTouches(for: self) || phase == 3 else { break }
      if state == .began || state == .changed {
        state = code == 3 ? .ended : .cancelled
      } else if state == .possible {
        state = .failed
      }
    default: break
    }
  }

  override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
    feed(touches, phase: 0)
  }
  override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) {
    feed(touches, phase: 1)
  }
  override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) {
    feed(touches, phase: 2)
  }
  override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) {
    feed(touches, phase: 3)
  }
  override func reset() {
    handoffScroll = nil
    dragOriginCenter = nil
    hostSession.releaseTouches(ownedBy: self, cancelAt: max(lastTime, CACurrentMediaTime()))
    super.reset()
  }

  private func scrollMask(_ other: UIGestureRecognizer) -> UInt32 {
    guard let raw = hostSession.raw, let scroll = other.view as? UIScrollView,
      scroll.panGestureRecognizer === other
    else { return 0 }
    let h: UInt32 = scroll.contentSize.width > scroll.bounds.width + 0.5 ? 1 : 0
    let v: UInt32 = scroll.contentSize.height > scroll.bounds.height + 0.5 ? 2 : 0
    return (h | v) == 0 ? 0 : exact_gesture_scroll_arbitration(raw, primaryGestureId, h | v)
  }

  func gestureRecognizer(
    _ gestureRecognizer: UIGestureRecognizer,
    shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer
  ) -> Bool { (scrollMask(other) & 1) != 0 }

  func gestureRecognizer(
    _ gestureRecognizer: UIGestureRecognizer,
    shouldRequireFailureOf other: UIGestureRecognizer
  ) -> Bool { (scrollMask(other) & 2) != 0 }

  func gestureRecognizer(
    _ gestureRecognizer: UIGestureRecognizer,
    shouldBeRequiredToFailBy other: UIGestureRecognizer
  ) -> Bool { (scrollMask(other) & 4) != 0 }
}
