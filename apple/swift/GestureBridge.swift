import ObjectiveC.runtime
import UIKit
import UIKit.UIGestureRecognizerSubclass

// Measure travel from the adjusted top, even when a parent obscures it.
@MainActor
private func reorderViewport(
  _ v: UIView, in root: UIView, _ out: UnsafeMutablePointer<Double>, credit: UIEdgeInsets = .zero
)
  -> Bool
{
  let r = v.convert(v.bounds, to: root)
  let scroll = v as? UIScrollView
  let inset = scroll?.adjustedContentInset ?? .zero
  let offset = scroll?.contentOffset ?? .zero
  let height = r.height - inset.top - inset.bottom
  let extent = scroll?.contentSize.height ?? r.height
  guard height.isFinite, extent.isFinite else { return false }
  // Only the visible part can receive a drop or drive edge scrolling.
  // Parent scroll offsets are already included in the conversion to root.
  let top = r.minY + inset.top
  // Padding scrolls away. Restore its credit only at the visible edges.
  var left = r.minX + max(0, inset.left + credit.left)
  var right = r.maxX - max(0, inset.right + credit.right)
  var upper = max(r.minY, top + credit.top)
  var lower = r.maxY - max(0, inset.bottom + credit.bottom)
  guard inset.left.isFinite, inset.right.isFinite, !v.isHidden else { return false }
  var ancestor = v.superview
  while let parent = ancestor {
    if parent.isHidden { return false }
    if parent.clipsToBounds {
      let clip = parent.convert(parent.bounds, to: root)
      left = max(left, clip.minX)
      right = min(right, clip.maxX)
      upper = max(upper, clip.minY)
      lower = min(lower, clip.maxY)
    }
    if parent === root { break }
    ancestor = parent.superview
  }
  out[0] = Double(left)
  out[1] = Double(upper)
  out[2] = Double(max(0, right - left))
  out[3] = Double(max(0, lower - upper))
  out[4] = Double(offset.y + inset.top)
  out[5] = Double(max(0, extent - height))
  out[6] = Double(max(extent, r.height))
  out[7] = Double(r.minX - offset.x)
  out[8] = Double(upper - top)
  return true
}

@MainActor
private func resizeHeightDrag(_ layer: CALayer, to height: CGFloat, pinnedBottom: Bool) {
  guard layer.bounds.height != height else { return }
  func fixedEdge() -> CGPoint {
    let bounds = layer.bounds
    let point = CGPoint(x: bounds.midX, y: pinnedBottom ? bounds.maxY : bounds.minY)
    return layer.convert(point, to: layer.superlayer)
  }
  let before = fixedEdge()
  layer.bounds.size.height = height
  let after = fixedEdge()
  layer.position = CGPoint(
    x: layer.position.x + before.x - after.x, y: layer.position.y + before.y - after.y)
}

@MainActor
private func reorderLiftRect(_ layer: CALayer, in root: UIView, _ out: UnsafeMutablePointer<Double>)
  -> Bool
{
  let rect = layer.convert(layer.bounds, to: root.layer)
  out[0] = rect.minX
  out[1] = rect.minY
  out[2] = rect.width
  out[3] = rect.height
  return true
}

@MainActor
class ReorderGrip: UIGestureRecognizer {
  fileprivate var activeTouch: UITouch?

  func interruptReorder() {
    activeTouch = nil
    switch state {
    case .possible: state = .failed
    case .began, .changed: state = .cancelled
    default: break
    }
  }
}

// Each grip has its own recognizer, but a reorder session owns one contact.
@MainActor
struct ReorderContact {
  private weak var owner: ReorderGrip?
  private var id: UInt32 = 0
  var allowsAction: Bool { owner == nil }

  // Release before changing UIKit state, which can call reset.
  mutating func retireIfLost(_ live: Bool) -> ReorderGrip? {
    guard !live else { return nil }
    let grip = owner
    owner = nil
    return grip
  }

  mutating func pointer(for grip: ReorderGrip, begin: Bool) -> UInt32? {
    if begin {
      guard owner == nil else { return nil }
      owner = grip
      id &+= 1
    }
    return owner === grip ? id : nil
  }

  @discardableResult
  mutating func release(_ grip: ReorderGrip) -> Bool {
    guard owner === grip else { return false }
    owner = nil
    return true
  }
}

private func finishedReorderScroll(_ current: inout UInt32?, next: UInt32?) -> UInt32? {
  defer { current = next }
  return current == next ? nil : current
}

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
  var onCommit: ((UInt64, UInt32, String) -> Void)?
  weak var sessionView: SessionView?
  fileprivate var reorderContact = ReorderContact()
  private var reorderRecognizers: [UInt64: ExactReorderRecognizer] = [:]
  private var reorderDisplaced: Set<UInt32> = []
  private var hiddenRowId: UInt32?
  private var overlayOriginRow: UInt64 = 0
  private var overlayContainer: UIView?
  private var autoScrollListId: UInt32?
  private var lastTickTime: Double = 0
  private var initialScrollReported: Set<UInt32> = []
  private var feedback: HapticFeedback?

  init() {
    raw = exact_gesture_session_create()
  }

  static func forHost(_ host: AnyObject) -> GestureSessionHost {
    if let existing = objc_getAssociatedObject(host, gestureSessionAssocKey) as? GestureSessionHost
    {
      return existing
    }
    let created = GestureSessionHost()
    created.sessionView = host as? SessionView
    objc_setAssociatedObject(
      host, gestureSessionAssocKey, created, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    return created
  }

  static func closeHost(_ host: AnyObject) {
    if let h = objc_getAssociatedObject(host, gestureSessionAssocKey) as? GestureSessionHost {
      h.close()
      objc_setAssociatedObject(host, gestureSessionAssocKey, nil, .OBJC_ASSOCIATION_ASSIGN)
    }
  }

  func register(_ bridge: ExactGestureBridge) { bridges[bridge.nodeId] = bridge }

  func unregister(_ bridge: ExactGestureBridge) {
    if bridges[bridge.nodeId] === bridge { bridges.removeValue(forKey: bridge.nodeId) }
    if let raw { exact_gesture_detach_node(raw, bridge.nodeId) }
    if bridges.isEmpty && reorderRecognizers.isEmpty { setDisplayLink(false) }
  }
  func claimTouch(_ touch: UITouch, owner: ExactGestureBridge) -> UInt32? {
    let (key, ownerKey) = (ObjectIdentifier(touch), ObjectIdentifier(owner))
    if let existing = touchOwners[key] { return existing == ownerKey ? touchIds[key] : nil }
    let id = nextTouchId
    nextTouchId &+= 1
    (touchIds[key], touchOwners[key]) = (id, ownerKey)
    return id
  }
  func releaseTouch(_ touch: UITouch) {
    let key = ObjectIdentifier(touch)
    (touchIds[key], touchOwners[key]) = (nil, nil)
  }
  func releaseTouches(ownedBy owner: ExactGestureBridge, cancelAt now: Double) {
    let ownerKey = ObjectIdentifier(owner)
    for key in touchOwners.filter({ $0.value == ownerKey }).map(\.key) {
      if let raw, let id = touchIds[key] {
        _ = exact_gesture_step_pointer(raw, id, 3, 0, 0, now, .infinity, .infinity, nil, 0)
      }
      (touchIds[key], touchOwners[key]) = (nil, nil)
    }
  }
  func hasActiveTouches(for owner: ExactGestureBridge) -> Bool {
    touchOwners.values.contains(ObjectIdentifier(owner))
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
    if overlayContainer != nil {
      refreshReorder(now: link.timestamp)
      drainHaptics()
    }
    let dt = lastTickTime > 0 ? min(0.032, max(0, link.timestamp - lastTickTime)) : 0
    var anyActive = applyReorderVisuals(now: link.timestamp, frameDelta: dt)
    for bridge in bridges.values where bridge.sampleAndApply(now: link.timestamp) {
      anyActive = true
    }
    lastTickTime = anyActive ? link.timestamp : 0
    if !anyActive { setDisplayLink(false) }
  }

  func drainHaptics() {
    withUnsafeTemporaryAllocation(of: UInt32.self, capacity: 8) { kinds in
      while let raw {
        let count = exact_gesture_take_haptics(raw, kinds.baseAddress, kinds.count)
        guard count > 0 else { return }
        if let view = sessionView ?? bridges.values.first?.view {
          if feedback == nil {
            feedback = sessionView.map(HapticFeedback.forSession) ?? HapticFeedback()
          }
          for kind in kinds.prefix(count) {
            if let cue = HapticCue(gesture: kind) { feedback?.play(cue, in: view) }
          }
        }
        if count < kinds.count { return }
      }
    }
  }

  func drainCommits() {
    guard let raw, let onCommit else { return }
    var items: [(UInt64, UInt32, String)] = []
    withUnsafeMutablePointer(to: &items) { ptr in
      _ = exact_gesture_take_commits(raw, ptr) { ctx, node, wire, bytes, len in
        let s =
          len == 0
          ? "" : String(decoding: UnsafeBufferPointer(start: bytes, count: len), as: UTF8.self)
        ctx?.assumingMemoryBound(to: [(UInt64, UInt32, String)].self).pointee.append(
          (node, wire, s))
      }
    }
    for (node, wire, payload) in items { onCommit(node, wire, payload) }
  }

  func reconcilePhoto(_ node: UInt64) {
    guard let bridge = bridges[node], let id = UInt32(exactly: node),
      let generation = sessionView?.snapshot?.node(id)?.generation
    else { return }
    // Queue behind runPosted. A release can keep the same authored transform,
    // in which case the scene delta has no style change for this bridge.
    DispatchQueue.main.async { [weak self, weak bridge] in
      guard let self, let bridge, self.bridges[node] === bridge, let host = self.sessionView,
        let view = bridge.view, host.views[id] === view,
        host.snapshot?.node(id)?.generation == generation, !self.hasActiveTouches(for: bridge)
      else { return }
      if bridge.targetDepth == 0 {
        host.gestureFace(id)
      } else {
        bridge.syncPhoto(in: host)
      }
    }
  }

  func observeStyle(nodeId: UInt64, prop: UInt32, x: Double, y: Double, now: Double) {
    if let raw, exact_gesture_observe_style(raw, nodeId, prop, x, y, now) { setDisplayLink(true) }
  }

  func scheduleDeadline(now: Double) {
    deadlineTimer?.invalidate()
    deadlineTimer = nil
    guard let raw else { return }
    let deadline = exact_gesture_next_deadline(raw)
    guard deadline >= 0 else { return }
    deadlineTimer = Timer.scheduledTimer(
      withTimeInterval: max(0.001, deadline - now), repeats: false
    ) {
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
    var anyActive = applyReorderVisuals(now: target)
    for bridge in bridges.values where bridge.sampleAndApply(now: target) { anyActive = true }
    if anyActive { setDisplayLink(true) }
    scheduleDeadline(now: target)
  }

  fileprivate func noAnim(_ body: () -> Void) {
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    body()
    CATransaction.commit()
  }

  func rejectReorderHold() {
    guard let raw else { return }
    let now = CACurrentMediaTime()
    exact_gesture_reorder_reject_hold(raw, now)
    if applyReorderVisuals(now: now) { setDisplayLink(true) }
  }

  func resetRecycledRow(_ view: UIView) {
    let id = UInt32(clamping: view.tag)
    if hiddenRowId == id { hiddenRowId = nil }
    reorderDisplaced.remove(id)
    for g in (view.gestureRecognizers ?? []).compactMap({ $0 as? ExactReorderRecognizer }) {
      if reorderRecognizers[g.handleNode] === g {
        reorderRecognizers.removeValue(forKey: g.handleNode)
      }
      view.removeGestureRecognizer(g)
    }
    (view.transform, view.alpha, view.accessibilityCustomActions) = (.identity, 1, nil)
  }

  private struct SyncCtx {
    let sv: SessionView
    var reported: Set<UInt32>
    var activeLists: Set<UInt32> = []
    var handles: [(UInt32, Bool)] = []
  }

  func syncReorder(in sv: SessionView) {
    sessionView = sv
    for bridge in bridges.values where bridge.targetDepth != 0 { bridge.syncPhoto(in: sv) }
    guard let raw, let snap = sv.snapshot else { return }
    var ctx = SyncCtx(sv: sv, reported: initialScrollReported)
    let now = CACurrentMediaTime()
    let contactLive = exact_gesture_reorder_sync_snapshot(
      raw, snap.raw,
      { rawSnap, visitCtx, emit in exact_snapshot_visit_reorders(rawSnap, visitCtx, emit) },
      now, &ctx,
      { ptr, lid, out in
        guard let ptr, let out else { return false }
        let p = ptr.assumingMemoryBound(to: SyncCtx.self)
        return MainActor.assumeIsolated {
          guard let v = p.pointee.sv.views[lid] else { return false }
          p.pointee.activeLists.insert(lid)
          if let s = v as? UIScrollView, p.pointee.reported.insert(lid).inserted {
            p.pointee.sv.reorderEnqueueScroll(s, interactive: false)
          }
          let sv = p.pointee.sv
          return reorderViewport(v, in: sv, out, credit: reorderCredit(sv, lid))
        }
      },
      { ptr, hid, disabled in
        ptr?.assumingMemoryBound(to: SyncCtx.self).pointee.handles.append((hid, disabled))
      })
    reorderContact.retireIfLost(contactLive)?.interruptReorder()
    initialScrollReported = ctx.reported.intersection(ctx.activeLists)
    let seen = Set(ctx.handles.map { UInt64($0.0) })
    for (h64, rec) in reorderRecognizers where !seen.contains(h64) {
      rec.view?.accessibilityCustomActions = nil
      rec.view?.removeGestureRecognizer(rec)
      reorderRecognizers.removeValue(forKey: h64)
    }
    for (hid, disabled) in ctx.handles {
      guard let view = sv.views[hid] else { continue }
      let h64 = UInt64(hid)
      let rec = reorderRecognizers[h64] ?? ExactReorderRecognizer(handleNode: h64, host: self)
      if rec.view !== view {
        rec.view?.removeGestureRecognizer(rec)
        view.addGestureRecognizer(rec)
      }
      rec.isEnabled = !disabled
      reorderRecognizers[h64] = rec
      updateHandleActions(view: view, handleNode: h64, disabled: disabled)
    }
    if !ctx.handles.isEmpty || contactLive || overlayContainer != nil || !reorderDisplaced.isEmpty {
      drainHaptics()
      drainCommits()
      if applyReorderVisuals(now: now) || contactLive { setDisplayLink(true) }
      scheduleDeadline(now: now)
    }
  }

  private func updateHandleActions(view: UIView, handleNode: UInt64, disabled: Bool) {
    guard let raw, !disabled else {
      view.accessibilityCustomActions = nil
      return
    }
    var targets: [(UInt64, String)] = []
    let bits = withUnsafeMutablePointer(to: &targets) { ptr in
      exact_gesture_reorder_available_actions(raw, handleNode, ptr) { ctx, lid, bytes, len in
        let name = String(decoding: UnsafeBufferPointer(start: bytes, count: len), as: UTF8.self)
        ctx?.assumingMemoryBound(to: [(UInt64, String)].self).pointee.append((lid, name))
      }
    }
    func make(_ title: String, _ kind: UInt32, _ lid: UInt64, _ msg: String)
      -> UIAccessibilityCustomAction
    {
      UIAccessibilityCustomAction(name: title) { [weak self] _ in
        let now = CACurrentMediaTime()
        guard let self, let raw = self.raw, self.reorderContact.allowsAction,
          self.refreshReorder(now: now, inputHandle: handleNode),
          exact_gesture_reorder_step_action(raw, handleNode, kind, lid, now)
        else { return false }
        self.drainCommits()
        UIAccessibility.post(notification: .announcement, argument: msg)
        return true
      }
    }
    var actions: [UIAccessibilityCustomAction] = []
    if bits & 1 != 0 { actions.append(make("Move up", 0, 0, "Moved up")) }
    if bits & 2 != 0 { actions.append(make("Move down", 1, 0, "Moved down")) }
    for (lid, id) in targets { actions.append(make("Move to \(id)", 2, lid, "Moved to \(id)")) }
    view.accessibilityCustomActions = actions.isEmpty ? nil : actions
  }

  @discardableResult
  fileprivate func refreshReorder(now: Double, inputHandle: UInt64 = .max) -> Bool {
    guard let raw, let sv = sessionView else { return false }
    let ctx = Unmanaged.passUnretained(sv).toOpaque()
    let valid = exact_gesture_reorder_refresh(raw, now, inputHandle, ctx) { ptr, lid, out in
      guard let ptr, let out else { return false }
      return MainActor.assumeIsolated {
        let sv = Unmanaged<SessionView>.fromOpaque(ptr).takeUnretainedValue()
        guard let list = sv.views[lid] else { return false }
        return reorderViewport(list, in: sv, out, credit: reorderCredit(sv, lid))
      }
    }
    reorderContact.retireIfLost(valid)?.interruptReorder()
    return valid
  }

  @discardableResult
  fileprivate func applyReorderVisuals(now: Double, frameDelta: Double = 0) -> Bool {
    guard let raw, let sv = sessionView else { return false }
    var (autoList, autoAxis, autoVel) = (UInt64(0), UInt32(0), 0.0)
    var scrolling: UInt32?
    if exact_gesture_reorder_autoscroll(raw, &autoList, &autoAxis, &autoVel), abs(autoVel) > 0.5,
      let s = sv.views[UInt32(autoList)] as? UIScrollView
    {
      let inset = s.adjustedContentInset
      let top = -inset.top
      let maxOff = max(top, s.contentSize.height + inset.bottom - s.bounds.height)
      let nextY = min(maxOff, max(top, s.contentOffset.y + CGFloat(autoVel * frameDelta)))
      if frameDelta > 0 && abs(nextY - s.contentOffset.y) > 0.05 {
        s.contentOffset = CGPoint(x: s.contentOffset.x, y: nextY)
        // UIKit may adjust the requested position as the bar collapses.
        refreshReorder(now: now)
        drainHaptics()
        sv.reorderEnqueueScroll(s, interactive: true)
      }
      scrolling = UInt32(autoList)
    }
    if let prev = finishedReorderScroll(&autoScrollListId, next: scrolling) {
      if let s = sv.views[prev] as? UIScrollView { sv.reorderEnqueueScroll(s, interactive: false) }
    }

    var nodes = [UInt64](repeating: 0, count: 4)
    var vals = [Double](repeating: 0, count: 9)
    let lifted = exact_gesture_reorder_lifted(raw, now, &nodes, &vals)
    if lifted {
      if overlayContainer == nil || overlayOriginRow != nodes[0] {
        mountOverlay(
          originRow: UInt32(nodes[0]), size: CGSize(width: vals[2], height: vals[3]), in: sv)
        overlayOriginRow = nodes[0]
      }
      updateHiddenRow(nodes[2] != 0 ? UInt32(nodes[2]) : nil, in: sv)
      if let box = overlayContainer {
        let rect = CGRect(x: vals[0], y: vals[1], width: vals[2], height: vals[3])
        noAnim {
          (box.bounds, box.center) = (
            CGRect(origin: .zero, size: rect.size), CGPoint(x: rect.midX, y: rect.midY)
          )
          box.transform = CGAffineTransform(translationX: CGFloat(vals[4]), y: CGFloat(vals[5]))
            .scaledBy(x: CGFloat(vals[6]), y: CGFloat(vals[6]))
          box.alpha = CGFloat(min(1.0, max(0.0, vals[8])))
          box.layer.shadowOpacity = Float(0.22 * vals[7])
          box.layer.shadowRadius = CGFloat(12.0 * vals[7])
          box.layer.shadowPath = UIBezierPath(rect: box.bounds).cgPath
        }
      }
    } else {
      clearOverlay(in: sv)
    }

    var offsets: [UInt32: Double] = [:]
    let siblingActive = withUnsafeMutablePointer(to: &offsets) { ptr in
      exact_gesture_reorder_sibling_offsets(raw, now, ptr) { ctx, row, dy in
        ctx?.assumingMemoryBound(to: [UInt32: Double].self).pointee[UInt32(row)] = dy
      }
    }
    var nextDisplaced = Set<UInt32>()
    noAnim {
      for oldId in reorderDisplaced where offsets[oldId] == nil {
        setRowDisplacement(oldId, dy: 0, in: sv)
      }
      for (rowId, dy) in offsets {
        setRowDisplacement(rowId, dy: dy, in: sv)
        if abs(dy) > 1e-4 { nextDisplaced.insert(rowId) }
      }
    }
    reorderDisplaced = nextDisplaced
    return lifted || siblingActive || autoScrollListId != nil
  }

  private func setRowDisplacement(_ rowId: UInt32, dy: Double, in sv: SessionView) {
    if let bridge = bridges[UInt64(rowId)] {
      bridge.reorderOffsetY = dy
      return
    }
    let tr = abs(dy) > 1e-4 ? CGAffineTransform(translationX: 0, y: CGFloat(dy)) : .identity
    sv.views[rowId]?.transform = tr
    sv.reorderPaintLayer(rowId)?.setAffineTransform(tr)
  }

  private func setRowOpacity(_ id: UInt32, _ alpha: CGFloat, in sv: SessionView) {
    sv.views[id]?.alpha = alpha
    sv.reorderPaintLayer(id)?.opacity = Float(alpha)
  }

  private func updateHiddenRow(_ want: UInt32?, in sv: SessionView) {
    guard hiddenRowId != want else { return }
    noAnim {
      if let prev = hiddenRowId { setRowOpacity(prev, 1, in: sv) }
      hiddenRowId = want
      if let next = want { setRowOpacity(next, 0, in: sv) }
    }
  }

  private func mountOverlay(originRow: UInt32, size: CGSize, in sv: SessionView) {
    overlayContainer?.removeFromSuperview()
    guard size.width > 0, size.height > 0 else { return }
    let img = UIGraphicsImageRenderer(size: size).image { ctx in
      for layer in [sv.reorderPaintLayer(originRow), sv.views[originRow]?.layer].compactMap({ $0 })
      {
        let saved = layer.opacity
        layer.opacity = 1
        layer.render(in: ctx.cgContext)
        layer.opacity = saved
      }
    }
    let box = UIView(frame: CGRect(origin: .zero, size: size))
    box.isUserInteractionEnabled = false
    box.layer.contents = img.cgImage
    box.layer.contentsScale = img.scale
    (box.layer.zPosition, box.layer.shadowColor, box.layer.shadowOffset) = (
      10_000, UIColor.black.cgColor, CGSize(width: 0, height: 6)
    )
    sv.addSubview(box)
    overlayContainer = box
  }

  private func clearOverlay(in sv: SessionView) {
    overlayContainer?.removeFromSuperview()
    (overlayContainer, overlayOriginRow) = (nil, 0)
    updateHiddenRow(nil, in: sv)
  }

  func close() {
    if sessionView == nil { feedback?.stop() }
    feedback = nil
    deadlineTimer?.invalidate()
    deadlineTimer = nil
    setDisplayLink(false)
    if let sv = sessionView {
      clearOverlay(in: sv)
      for id in reorderDisplaced { setRowDisplacement(id, dy: 0, in: sv) }
    }
    reorderRecognizers.values.forEach { $0.view?.removeGestureRecognizer($0) }
    reorderRecognizers.removeAll()
    reorderDisplaced.removeAll()
    bridges.removeAll()
    touchIds.removeAll()
    touchOwners.removeAll()
    if let ptr = raw {
      raw = nil
      exact_gesture_session_free(ptr)
    }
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
  fileprivate var reorderOffsetY: Double = 0
  fileprivate var targetDepth: UInt32 = 0
  private weak var photo: UIView?
  private var geometry: [Double]?
  private var visual: UIView? { targetDepth == 0 ? view : photo }

  fileprivate func syncPhoto(in host: SessionView) {
    guard let snap = host.snapshot, let id = dragTarget(host, nodeId, targetDepth),
      let target = host.views[id], let image = snap.node(id),
      let parent = UInt32(exactly: snap.parent(id)), let clip = snap.node(parent),
      let handle = snap.node(UInt32(nodeId))
    else { return }
    if photo !== target { geometry = nil }
    photo = target
    paintLayer = host.reorderPaintLayer(id)
    let transform: ExactSceneTransform? = snap.row(id, .transform)
    applyAuthoredStyle(
      mask: 3, tx: Double(transform?.tx ?? 0), ty: Double(transform?.ty ?? 0),
      scale: Double(transform?.scale ?? 1), rotate: 0, opacity: 1, height: 0, immediate: false)
    let size = [Double(clip.width), Double(clip.height), Double(image.width), Double(image.height)]
    guard size != geometry else { return }
    geometry = size
    // Applying a revision cannot re-enter the input path. Coalesce resizes
    // and reject callbacks from recycled handles before delivering the fact.
    let generation = handle.generation
    DispatchQueue.main.async { [weak self, weak host] in
      guard let self, let host, self.geometry == size, self.view != nil,
        host.views[UInt32(self.nodeId)] === self.view,
        host.snapshot?.node(UInt32(self.nodeId))?.generation == generation
      else { return }
      self.hostSession.onCommit?(
        self.nodeId, SceneNativeEvent.transformgeometry.rawValue,
        size.map { String($0) }.joined(separator: ","))
    }
  }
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
    paintLayer: CALayer? = nil, onCommit: ((UInt64, UInt32, String) -> Void)? = nil,
    styleMask: UInt32 = 0, tx: Double = 0, ty: Double = 0, scale: Double = 1,
    rotate: Double = 0, opacity: Double = 1, height: Double = 0, targetDepth: UInt32 = 0
  ) {
    if let host, let onCommit {
      GestureSessionHost.forHost(host).onCommit = onCommit
    }
    let sheet = targetDepth != 0 && dsl == ""
    for pan in (view.gestureRecognizers ?? []).compactMap({ $0 as? ExactHeightDrag }) {
      if sheet && pan.node == nodeId && pan.depth == targetDepth { return }
      pan.cancelHold()
      view.removeGestureRecognizer(pan)
    }
    if sheet, let host {
      detach(view)
      view.addGestureRecognizer(
        ExactHeightDrag(GestureSessionHost.forHost(host), nodeId, targetDepth))
      return
    }
    let existing = (view.gestureRecognizers ?? []).compactMap { $0 as? ExactGestureBridge }
    if let dsl, existing.count == 1, existing[0].nodeId == nodeId, existing[0].dsl == dsl,
      existing[0].targetDepth == targetDepth
    {
      if targetDepth != 0 { return }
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
      bridge.targetDepth = targetDepth
      view.addGestureRecognizer(bridge)
      if targetDepth != 0 { return }
      bridge.paintLayer = paintLayer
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
    let props: [(UInt32, UInt32, Double, Double)] = [
      (1, 0, tx, ty), (2, 1, scale, 0), (4, 2, rotate, 0), (8, 3, opacity, 0), (16, 4, height, 0),
    ]
    for (bit, p, x, y) in props where mask & bit != 0 {
      hostSession.observeStyle(nodeId: nodeId, prop: p, x: x, y: y, now: now)
    }
    if immediate || (mask & 16 != 0) { sampleAndApply(now: now) }
  }

  static func detach(_ view: UIView) {
    for pan in (view.gestureRecognizers ?? []).compactMap({ $0 as? ExactHeightDrag }) {
      pan.cancelHold()
      view.removeGestureRecognizer(pan)
    }
    for bridge in (view.gestureRecognizers ?? []).compactMap({ $0 as? ExactGestureBridge }) {
      bridge.close()
      view.removeGestureRecognizer(bridge)
    }
  }

  static func syncReorder(in host: SessionView, onCommit: ((UInt64, UInt32, String) -> Void)? = nil)
  {
    let sh = GestureSessionHost.forHost(host)
    if let onCommit { sh.onCommit = onCommit }
    sh.syncReorder(in: host)
  }
  static func rejectReorderHold(in host: AnyObject) {
    GestureSessionHost.forHost(host).rejectReorderHold()
  }
  static func resetRecycled(_ view: UIView, in host: AnyObject) {
    detach(view)
    GestureSessionHost.forHost(host).resetRecycledRow(view)
  }
  static func closeSession(_ host: AnyObject) { GestureSessionHost.closeHost(host) }

  private func setVisual(_ transform: CGAffineTransform, alpha: CGFloat) {
    hostSession.noAnim {
      visual?.transform = transform
      paintLayer?.setAffineTransform(transform)
      guard targetDepth == 0 else { return }
      if let view, abs(view.alpha - alpha) > 1e-4 { view.alpha = alpha }
      paintLayer?.opacity = Float(alpha)
    }
  }

  func close() {
    (handoffScroll, dragOriginCenter) = (nil, nil)
    setVisual(.identity, alpha: 1.0)
    hostSession.releaseTouches(ownedBy: self, cancelAt: max(lastTime, CACurrentMediaTime()))
    hostSession.unregister(self)
    if ownsSession { hostSession.close() }
  }

  @discardableResult
  fileprivate func sampleAndApply(now: Double) -> Bool {
    guard let raw = hostSession.raw, view != nil else { return false }
    var vals = [Double](repeating: 0.0, count: 6)
    let active = exact_gesture_sample_transform(raw, nodeId, now, &vals)
    currentTy = vals[1]
    let transform = CGAffineTransform(
      translationX: CGFloat(vals[0]), y: CGFloat(vals[1] + reorderOffsetY)
    )
    .rotated(by: CGFloat(vals[3] * .pi / 180.0))
    .scaledBy(x: CGFloat(vals[2]), y: CGFloat(vals[2]))
    setVisual(transform, alpha: CGFloat(min(1.0, max(0.0, vals[4]))))
    if let view, vals[5].isFinite, vals[5] >= 0 {
      let h = CGFloat(vals[5])
      let dh = h - view.bounds.size.height
      if dh != 0 {
        hostSession.noAnim {
          view.bounds.size.height = h
          view.center.y += dh * 0.5
          paintLayer?.bounds.size.height = h
          paintLayer?.position.y += dh * 0.5
        }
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
    let hit = phase == 0 ? ancestorHitChain() : []
    var latestTime = CACurrentMediaTime()
    var steppedAny = false
    for touch in touches {
      guard let id = hostSession.claimTouch(touch, owner: self) else { continue }
      steppedAny = true
      let winPt = touch.location(in: window)
      let rawPt: CGPoint
      if handoffBounds == nil, let view = visual, let parent = view.superview {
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
          if let scroll = sheetScroll(at: touch.view, within: view) {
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
    let axes = gestureScrollAxes(scroll)
    return axes == 0 ? 0 : exact_gesture_scroll_arbitration(raw, primaryGestureId, axes)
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

@MainActor
final class ExactReorderRecognizer: ReorderGrip, UIGestureRecognizerDelegate {
  let handleNode: UInt64
  private unowned let hostSession: GestureSessionHost

  init(handleNode: UInt64, host: GestureSessionHost) {
    (self.handleNode, self.hostSession) = (handleNode, host)
    super.init(target: nil, action: nil)
    (delegate, cancelsTouchesInView) = (self, true)
  }

  private func feed(_ touches: Set<UITouch>, phase: UInt32) {
    guard let raw = hostSession.raw, let sv = hostSession.sessionView else { return }
    guard let touch = phase == 0 ? (activeTouch == nil ? touches.first : nil) : activeTouch,
      touches.contains(touch)
    else { return }
    guard let pointerId = hostSession.reorderContact.pointer(for: self, begin: phase == 0) else {
      state = .failed
      return
    }
    if !hostSession.refreshReorder(now: touch.timestamp, inputHandle: handleNode) {
      if hostSession.applyReorderVisuals(now: touch.timestamp) { hostSession.setDisplayLink(true) }
      return
    }
    if phase == 0 { activeTouch = touch }
    let pt = touch.location(in: sv)
    var hit = handleNode
    let bits = exact_gesture_reorder_step_pointer(
      raw, pointerId, phase, Double(pt.x), Double(pt.y), touch.timestamp, &hit, phase == 0 ? 1 : 0,
      Unmanaged.passUnretained(sv).toOpaque()
    ) { ptr, row, out in
      guard let ptr, let out else { return false }
      return MainActor.assumeIsolated {
        let sv = Unmanaged<SessionView>.fromOpaque(ptr).takeUnretainedValue()
        guard let layer = sv.views[row]?.layer ?? sv.reorderPaintLayer(row) else { return false }
        return reorderLiftRect(layer, in: sv, out)
      }
    }
    if phase >= 2 {
      activeTouch = nil
      hostSession.reorderContact.release(self)
    }
    let (active, dragging) = ((bits & 2) != 0, (bits & 4) != 0)
    if dragging {
      state =
        state == .possible ? .began : (state == .began || state == .changed ? .changed : state)
    } else if phase >= 2 {
      state = (state == .began || state == .changed) ? (phase == 2 ? .ended : .cancelled) : .failed
    } else if !active {
      hostSession.reorderContact.release(self)
      interruptReorder()
    }
    hostSession.drainHaptics()
    hostSession.drainCommits()
    if hostSession.applyReorderVisuals(now: touch.timestamp) || active {
      hostSession.setDisplayLink(true)
    }
    hostSession.scheduleDeadline(now: touch.timestamp)
  }

  override func touchesBegan(_ t: Set<UITouch>, with e: UIEvent) { feed(t, phase: 0) }
  override func touchesMoved(_ t: Set<UITouch>, with e: UIEvent) { feed(t, phase: 1) }
  override func touchesEnded(_ t: Set<UITouch>, with e: UIEvent) { feed(t, phase: 2) }
  override func touchesCancelled(_ t: Set<UITouch>, with e: UIEvent) { feed(t, phase: 3) }

  override func reset() {
    if activeTouch != nil {
      activeTouch = nil
      if hostSession.reorderContact.release(self), let raw = hostSession.raw {
        let now = CACurrentMediaTime()
        if hostSession.refreshReorder(now: now, inputHandle: handleNode) {
          exact_gesture_reorder_cancel(raw, now)
        }
      }
    }
    super.reset()
  }

  func gestureRecognizer(
    _ g: UIGestureRecognizer, shouldBeRequiredToFailBy other: UIGestureRecognizer
  ) -> Bool { (other.view as? UIScrollView)?.panGestureRecognizer === other }
}

// The handle owns delivery. Every lookup walks the mounted scene, so two
// keyed sheets with the same authored id cannot move each other's contents.
@MainActor
private func dragTarget(_ host: SessionView, _ id: UInt64, _ depth: UInt32) -> UInt32? {
  guard let snap = host.snapshot, depth > 0 else { return nil }
  var node = UInt32(id)
  for _ in 0..<depth {
    guard let next = UInt32(exactly: snap.parent(node)) else { return nil }
    node = next
  }
  return node
}

@MainActor
final class ExactHeightDrag: UIPanGestureRecognizer, UIGestureRecognizerDelegate {
  weak var session: GestureSessionHost?
  let node: UInt64
  let depth: UInt32
  private weak var touchedView: UIView?
  private weak var sheet: UIView?
  private weak var paint: CALayer?
  private var pinnedBottom = false
  private var start: CGFloat = 0

  init(_ session: GestureSessionHost, _ node: UInt64, _ depth: UInt32) {
    self.session = session
    self.node = node
    self.depth = depth
    super.init(target: nil, action: nil)
    maximumNumberOfTouches = 1
    delegate = self
    addTarget(self, action: #selector(step))
  }

  func gestureRecognizer(_ recognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
    touchedView = touch.view
    return true
  }

  func gestureRecognizerShouldBegin(_ recognizer: UIGestureRecognizer) -> Bool {
    sheetCanBegin(velocity(in: view?.window), at: touchedView, within: view)
  }

  func gestureRecognizer(
    _ gestureRecognizer: UIGestureRecognizer, shouldBeRequiredToFailBy other: UIGestureRecognizer
  ) -> Bool { (other.view as? UIScrollView)?.panGestureRecognizer === other }

  private func display(_ height: CGFloat) {
    guard let sheet else { return }
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    resizeHeightDrag(sheet.layer, to: height, pinnedBottom: pinnedBottom)
    if let paint, paint !== sheet.layer {
      resizeHeightDrag(paint, to: height, pinnedBottom: pinnedBottom)
    }
    CATransaction.commit()
  }

  func cancelHold() {
    if sheet != nil { display(start) }
    sheet = nil
    paint = nil
  }

  @objc private func step() {
    guard let host = session?.sessionView, host.views[UInt32(node)] === view,
      let id = dragTarget(host, node, depth), let target = host.views[id]
    else {
      cancelHold()
      return
    }
    switch state {
    case .began:
      guard let row = host.snapshot?.node(id) else { return }
      pinnedBottom = row.flags & SceneFlag.heightDragPinnedBottom != 0
      sheet = target
      paint = host.reorderPaintLayer(id)
      start = target.bounds.height
      display(max(0, start - translation(in: target.window).y))
    case .changed:
      guard target === sheet else {
        cancelHold()
        return
      }
      display(max(0, start - translation(in: target.window).y))
    case .ended:
      guard target === sheet else {
        cancelHold()
        return
      }
      let height = max(0, start - translation(in: target.window).y)
      let payload = "\(Double(height)),\(Double(-velocity(in: target.window).y))"
      cancelHold()
      session?.onCommit?(node, SceneNativeEvent.heightrelease.rawValue, payload)
    case .cancelled, .failed: cancelHold()
    default: break
    }
  }
}
