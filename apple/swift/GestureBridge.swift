import UIKit
import UIKit.UIGestureRecognizerSubclass

@MainActor
private final class GestureDisplayLinkProxy: NSObject {
  weak var owner: ExactGestureBridge?
  init(_ owner: ExactGestureBridge) { self.owner = owner }
  @objc func step(_ link: CADisplayLink) { owner?.applyTransform(now: link.timestamp) }
}

/// Hybrid UIKit shell over session-scoped Rust `AppleGestureSession` (`LLP 1215.002` D2, P9, P12).
@MainActor
final class ExactGestureBridge: UIGestureRecognizer, UIGestureRecognizerDelegate {
  private var session: UnsafeMutableRawPointer?
  private let nodeId: UInt64
  let dsl: String
  private var primaryGestureId: UInt32 = 1
  private var touchIds: [ObjectIdentifier: UInt32] = [:]
  private var nextTouchId: UInt32 = 1
  private var displayLink: CADisplayLink?
  private let selectionHaptic = UISelectionFeedbackGenerator()
  private let impactHaptics = [
    UIImpactFeedbackGenerator(style: .light),
    UIImpactFeedbackGenerator(style: .medium),
    UIImpactFeedbackGenerator(style: .rigid),
  ]

  init(nodeId: UInt64, dsl: String) {
    self.nodeId = nodeId
    self.dsl = dsl
    super.init(target: nil, action: nil)
    self.session = exact_gesture_session_create()
    if let raw = session {
      var copy = dsl
      let pid = copy.withUTF8 { exact_gesture_register_dsl(raw, nodeId, $0.baseAddress, $0.count) }
      if pid > 0 { primaryGestureId = pid }
    }
    delegate = self
    cancelsTouchesInView = false
  }

  static func sync(_ view: UIView, nodeId: UInt64, dsl: String?) {
    let existing = (view.gestureRecognizers ?? []).compactMap { $0 as? ExactGestureBridge }
    if let dsl, existing.count == 1, existing[0].nodeId == nodeId, existing[0].dsl == dsl {
      return
    }
    detach(view)
    if let dsl {
      view.isMultipleTouchEnabled = true
      view.addGestureRecognizer(ExactGestureBridge(nodeId: nodeId, dsl: dsl))
    }
  }

  static func detach(_ view: UIView) {
    for bridge in (view.gestureRecognizers ?? []).compactMap({ $0 as? ExactGestureBridge }) {
      bridge.close()
      view.removeGestureRecognizer(bridge)
    }
  }

  func close() {
    setDisplayLink(false)
    view?.transform = .identity
    view?.alpha = 1.0
    guard let raw = session else { return }
    session = nil
    exact_gesture_detach_node(raw, nodeId)
    exact_gesture_session_free(raw)
  }

  deinit {
    displayLink?.invalidate()
    if let raw = session { exact_gesture_session_free(raw) }
  }

  private func setDisplayLink(_ active: Bool) {
    if active {
      guard displayLink == nil else { return }
      let link = CADisplayLink(
        target: GestureDisplayLinkProxy(self), selector: #selector(GestureDisplayLinkProxy.step(_:))
      )
      link.add(to: .main, forMode: .common)
      displayLink = link
    } else {
      displayLink?.invalidate()
      displayLink = nil
    }
  }

  fileprivate func applyTransform(now: Double) {
    guard let raw = session, let view else {
      setDisplayLink(false)
      return
    }
    var vals = [Double](repeating: 0.0, count: 5)
    let active = vals.withUnsafeMutableBufferPointer {
      exact_gesture_sample_transform(raw, nodeId, now, $0.baseAddress)
    }
    view.transform = CGAffineTransform(translationX: CGFloat(vals[0]), y: CGFloat(vals[1]))
      .rotated(by: CGFloat(vals[3] * .pi / 180.0))
      .scaledBy(x: CGFloat(vals[2]), y: CGFloat(vals[2]))
    let alpha = CGFloat(min(1.0, max(0.0, vals[4])))
    if abs(view.alpha - alpha) > 1e-4 { view.alpha = alpha }
    setDisplayLink(active)
  }

  private func touchId(for touch: UITouch) -> UInt32 {
    let key = ObjectIdentifier(touch)
    if let existing = touchIds[key] { return existing }
    let id = nextTouchId
    nextTouchId &+= 1
    touchIds[key] = id
    return id
  }

  private func edgeDistances(for point: CGPoint) -> (Double, Double) {
    guard let window = view?.window else { return (.infinity, .infinity) }
    let left = max(0.0, Double(point.x))
    let right = max(0.0, Double(window.bounds.width) - Double(point.x))
    return view?.effectiveUserInterfaceLayoutDirection == .rightToLeft
      ? (right, left) : (left, right)
  }

  private func feed(_ touches: Set<UITouch>, phase: UInt32) {
    guard let raw = session else { return }
    let window = view?.window
    var hit: [UInt64] = [nodeId]
    var latestTime = CACurrentMediaTime()
    for touch in touches {
      let id = touchId(for: touch)
      let pt = touch.location(in: window)
      latestTime = touch.timestamp
      let (leading, trailing) = phase == 0 ? edgeDistances(for: pt) : (.infinity, .infinity)
      let nextState = hit.withUnsafeBufferPointer {
        exact_gesture_step_pointer(
          raw, id, phase, Double(pt.x), Double(pt.y), touch.timestamp, leading, trailing,
          phase == 0 ? $0.baseAddress : nil, phase == 0 ? $0.count : 0)
      }
      applyState(nextState)
      if phase >= 2 { touchIds.removeValue(forKey: ObjectIdentifier(touch)) }
    }
    if phase >= 2 && touchIds.isEmpty && state == .possible { state = .failed }
    applyTransform(now: latestTime)
    drainHaptics(raw)
  }

  private func applyState(_ code: UInt32) {
    switch code {
    case 1 where state == .possible: state = .began
    case 2 where state == .began || state == .changed: state = .changed
    case 3, 4:
      if state == .began || state == .changed {
        state = code == 3 ? .ended : .cancelled
      } else if state == .possible {
        state = .failed
      }
    default: break
    }
  }

  private func drainHaptics(_ raw: UnsafeMutableRawPointer) {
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
    touchIds.removeAll(keepingCapacity: true)
    super.reset()
  }

  private func scrollMask(_ other: UIGestureRecognizer) -> UInt32 {
    guard let raw = session, let scroll = other.view as? UIScrollView,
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
