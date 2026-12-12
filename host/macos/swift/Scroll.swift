import AppKit
import QuartzCore

/// Pure-function wheel router separated from AppKit side effects (`Exact2 Trap 3` — prevents stuck
/// rubber-banding on zero-delta `.began`/`.ended` and supports deterministic hostless testing).
enum MacWheelRouting: Equatable {
  case appKit
  case chain
  case drop
}

struct MacWheelState {
  var latchedToSelf = false
  var pendingBeganDecision = false
  var unsentBegan: NSEvent?
  var momentumChained = false
  var snapDropsMomentum = false
}

/// Flipped document view inside `SceneScrollView`.
final class FlippedDocumentView: NSView {
  weak var scrollOwner: SceneScrollView?
  fileprivate var pendingOrder: [NSView]?
  override var isFlipped: Bool { true }

  // Sorting subviews rebuilds the AppKit layer tree. Disjoint, inert rows
  // containing only static labels can keep their stacking order during motion.
  func deferOrder(_ desired: [NSView]) -> Bool {
    guard let scrollOwner, scrollOwner.isLiveScrolling, let host = scrollOwner.host,
      host.rowRecycleAllowed, !macosHasVisualEffects, !macosHasMaterial,
      desired.count == subviews.count
    else { return false }
    var bottom = -CGFloat.infinity
    for child in desired {
      guard type(of: child) == SceneBoxView.self, let row = child as? SceneBoxView,
        !row.isPressable, !row.isFocusableNode, !row.listensHover, !row.listensKey,
        row.layer?.zPosition == 0, row.layer?.shadowOpacity == 0,
        row.frame.minY >= bottom,
        row.subviews.allSatisfy({ $0 is SceneTextView && row.bounds.contains($0.frame) })
      else { return false }
      bottom = row.frame.maxY
    }
    pendingOrder = desired
    host.scrollReports.deferredDocuments[ObjectIdentifier(self)] = self
    return true
  }

  fileprivate func finishOrder() {
    guard let desired = pendingOrder else { return }
    pendingOrder = nil
    scrollOwner?.host?.scrollReports.deferredDocuments.removeValue(forKey: ObjectIdentifier(self))
    SessionView.sortMacSubviews(self, desired)
  }

  override func accessibilityChildren() -> [Any]? {
    finishOrder()
    return super.accessibilityChildren()
  }

  override func accessibilityVisibleChildren() -> [Any]? {
    finishOrder()
    return super.accessibilityVisibleChildren()
  }

  override func accessibilityChildrenInNavigationOrder() -> [NSAccessibilityElementProtocol]? {
    finishOrder()
    return super.accessibilityChildrenInNavigationOrder()
  }
}

extension NSClipView {
  // AppKit's native origin at rest includes the leading insets. Core and
  // snap targets measure distance from that resting position.
  var scrollRange: CGRect {
    let edges = contentInsets
    let doc = documentRect
    return CGRect(
      x: -edges.left, y: -edges.top,
      width: max(0, doc.width - bounds.width + edges.left + edges.right),
      height: max(0, doc.height - bounds.height + edges.top + edges.bottom))
  }

  var scrollPosition: CGPoint {
    CGPoint(x: bounds.minX + contentInsets.left, y: bounds.minY + contentInsets.top)
  }

  func scrollToPosition(_ point: CGPoint) {
    scroll(to: CGPoint(x: point.x - contentInsets.left, y: point.y - contentInsets.top))
  }
}

/// Clamp only subpixel drift at either native limit, preserving elastic overscroll.
final class RangeClipView: NSClipView {
  override func scroll(to newOrigin: NSPoint) {
    guard documentView != nil else {
      super.scroll(to: newOrigin)
      return
    }
    let scale = window?.backingScaleFactor ?? 2.0
    let eps = 1.0 / max(1.0, scale)
    let range = scrollRange
    var p = newOrigin
    if p.x < range.minX && p.x > range.minX - eps { p.x = range.minX }
    if p.x > range.maxX && p.x < range.maxX + eps { p.x = range.maxX }
    if p.y < range.minY && p.y > range.minY - eps { p.y = range.minY }
    if p.y > range.maxY && p.y < range.maxY + eps { p.y = range.maxY }
    super.scroll(to: p)
  }
}

/// Responsive `NSScrollView` for macOS with quiet-band caching, knob-drag mouse-up jump protection
/// (`Exact2 Trap 6`), padding-edge rounded clip masking (`Exact2 Trap 20`), and coalesced
/// run-loop scroll reporting (`LLP 1172.002` E1, `LLP 1252` Slice 1b).
final class SceneScrollView: NSScrollView {
  var nodeId: UInt32
  var incarnation: UInt64 = 1
  weak var host: SessionView?
  let flippedDoc = FlippedDocumentView(frame: .zero)
  var rowImages: MacRowImages?
  fileprivate var lastClipOffset = 0.0
  fileprivate var lastReportedOffset = 0.0
  var snapAxis: UInt32 = 0
  var isLiveScrolling = false {
    didSet { if !isLiveScrolling { flippedDoc.finishOrder() } }
  }
  var isKnobDragging = false
  var knobShownOrigin: NSPoint = .zero
  var knobShownAtEnd = false
  var wheelState = MacWheelState()
  private var measuredPort: CGSize = .zero
  private var roundedMask: CAShapeLayer?
  private var observers: [NSObjectProtocol] = []

  init(nodeId: UInt32, frame: NSRect = .zero) {
    self.nodeId = nodeId
    super.init(frame: frame)
    let clip = RangeClipView()
    clip.drawsBackground = false
    contentView = clip
    wantsLayer = true
    drawsBackground = false
    borderType = .noBorder
    hasVerticalScroller = true
    hasHorizontalScroller = true
    autohidesScrollers = true
    scrollerStyle = .overlay
    automaticallyAdjustsContentInsets = false
    flippedDoc.wantsLayer = true
    flippedDoc.scrollOwner = self
    documentView = flippedDoc
    contentView.postsBoundsChangedNotifications = true
    installScrollObservers()
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneScrollView programmatically")
  }

  deinit {
    for token in observers { NotificationCenter.default.removeObserver(token) }
  }

  override class var isCompatibleWithResponsiveScrolling: Bool { true }

  override func scrollWheel(with event: NSEvent) {
    // Pure wheel-gesture latching (`Exact2 Traps 2 & 3`):
    // - On zero-delta `.began`, defer latching until the first nonzero `.changed` delta arrives
    //   so we latch the scroller that can actually move in the gesture's real direction.
    // - Once chained to an enclosing scroller, keep chaining both `.changed` and subsequent
    //   momentum events until momentum ends or a new `.began` starts.
    // - On phase-less wheel mice (`.phase == [] && .momentumPhase == []`), check per event.
    let dx = event.scrollingDeltaX
    let dy = event.scrollingDeltaY
    let hasDelta = abs(dx) > 0.001 || abs(dy) > 0.001
    let canScroll = hasDelta && canConsumeWheel(dx: dx, dy: dy)

    if event.phase == .began {
      wheelState.momentumChained = false
      if !hasDelta {
        wheelState.latchedToSelf = false
        wheelState.pendingBeganDecision = true
        wheelState.unsentBegan = event
        return
      }
      wheelState.pendingBeganDecision = false
      wheelState.unsentBegan = nil
      wheelState.latchedToSelf = canScroll
      if !canScroll {
        wheelState.momentumChained = true
        forwardWheelToEnclosingScroller(event)
        return
      }
    } else if event.phase == .changed {
      if wheelState.pendingBeganDecision {
        guard hasDelta else { return }
        wheelState.pendingBeganDecision = false
        let heldBegan = wheelState.unsentBegan
        wheelState.unsentBegan = nil
        wheelState.latchedToSelf = canScroll
        if canScroll {
          if let heldBegan { super.scrollWheel(with: heldBegan) }
        } else {
          wheelState.momentumChained = true
          if let heldBegan { forwardWheelToEnclosingScroller(heldBegan) }
          forwardWheelToEnclosingScroller(event)
          return
        }
      } else if !wheelState.latchedToSelf {
        wheelState.momentumChained = true
        forwardWheelToEnclosingScroller(event)
        return
      }
    } else if event.phase == .ended || event.phase == .cancelled {
      if wheelState.pendingBeganDecision {
        wheelState.pendingBeganDecision = false
        wheelState.unsentBegan = nil
        wheelState.latchedToSelf = false
        wheelState.momentumChained = false
        return
      }
      let owned = wheelState.latchedToSelf
      wheelState.latchedToSelf = false
      if !owned {
        wheelState.momentumChained = true
        forwardWheelToEnclosingScroller(event)
        return
      }
      wheelState.momentumChained = false
    } else if event.momentumPhase != [] {
      let chained = wheelState.momentumChained
      if event.momentumPhase == .ended || event.momentumPhase == .cancelled {
        wheelState.momentumChained = false
      }
      if chained {
        forwardWheelToEnclosingScroller(event)
        return
      }
    } else if event.phase == [] && event.momentumPhase == [] {
      wheelState.pendingBeganDecision = false
      wheelState.unsentBegan = nil
      wheelState.momentumChained = false
      if !canScroll {
        forwardWheelToEnclosingScroller(event)
        return
      }
    } else if !wheelState.latchedToSelf {
      forwardWheelToEnclosingScroller(event)
      return
    }
    super.scrollWheel(with: event)
  }

  private func canConsumeWheel(dx: CGFloat, dy: CGFloat) -> Bool {
    let range = contentView.scrollRange
    let origin = contentView.scrollPosition
    let maxX = range.width
    let maxY = range.height
    let vertical = abs(dy) >= abs(dx)
    if vertical {
      guard maxY > 0.5 else { return false }
      if dy > 0 && origin.y <= 0.5 { return false }
      if dy < 0 && origin.y >= maxY - 0.5 { return false }
      return true
    } else {
      guard maxX > 0.5 else { return false }
      if dx > 0 && origin.x <= 0.5 { return false }
      if dx < 0 && origin.x >= maxX - 0.5 { return false }
      return true
    }
  }

  private func forwardWheelToEnclosingScroller(_ event: NSEvent) {
    var cur = superview
    while let v = cur {
      if let outer = v as? SceneScrollView {
        outer.scrollWheel(with: event)
        return
      }
      cur = v.superview
    }
    super.scrollWheel(with: event)
  }

  private var primary = false
  private var padding = NSEdgeInsets()
  // A revision places the document before publishing its navigation insets.
  // AppKit may clamp the clip origin between those two operations.
  private var beforeResize: (position: CGPoint, range: CGSize)?

  func setNavigationInsets(primary: Bool, padding: NSEdgeInsets) {
    let saved = beforeResize
    beforeResize = nil
    guard self.primary != primary || !NSEdgeInsetsEqual(self.padding, padding) else { return }
    let restore = self.primary && primary
    self.primary = primary
    self.padding = padding
    applyNavigationInsets()
    guard restore, let saved else { return }
    let range = contentView.scrollRange.size
    func resolve(_ offset: CGFloat, _ old: CGFloat, _ end: CGFloat) -> CGFloat {
      if offset <= 0.5 { return 0 }
      return offset >= old - 0.5 ? end : min(offset, end)
    }
    let point = CGPoint(
      x: resolve(saved.position.x, saved.range.width, range.width),
      y: resolve(saved.position.y, saved.range.height, range.height))
    if point != contentView.scrollPosition {
      contentView.scrollToPosition(point)
      reflectScrolledClipView(contentView)
    }
  }

  override func viewDidMoveToWindow() {
    super.viewDidMoveToWindow()
    // Moving into a window can reset AppKit's automatic adjustment policy.
    applyNavigationInsets()
  }

  override func layout() {
    super.layout()
    if primary && !automaticallyAdjustsContentInsets { applyNavigationInsets() }
  }

  private func applyNavigationInsets() {
    let automatic = primary && NSEdgeInsetsEqual(padding, NSEdgeInsets())
    if automaticallyAdjustsContentInsets != automatic {
      automaticallyAdjustsContentInsets = automatic
    }
    let safe = primary ? safeAreaInsets : NSEdgeInsets()
    let credit = NSEdgeInsets(
      top: min(padding.top, safe.top), left: min(padding.left, safe.left),
      bottom: min(padding.bottom, safe.bottom), right: min(padding.right, safe.right))
    if !automatic {
      let inset = NSEdgeInsets(
        top: safe.top - credit.top, left: safe.left - credit.left,
        bottom: safe.bottom - credit.bottom, right: safe.right - credit.right)
      if !NSEdgeInsetsEqual(contentInsets, inset) { contentInsets = inset }
    }
    // AppKit adds scrollerInsets to contentInsets. The indicator always
    // clears the full band, including the part paid by the document.
    if !NSEdgeInsetsEqual(scrollerInsets, credit) { scrollerInsets = credit }
  }

  private func installScrollObservers() {
    let nc = NotificationCenter.default
    observers.append(
      nc.addObserver(
        forName: NSView.boundsDidChangeNotification, object: contentView, queue: .main
      ) { [weak self] _ in
        self?.handleBoundsDidChange()
      })
    observers.append(
      nc.addObserver(
        forName: NSScrollView.willStartLiveScrollNotification, object: self, queue: .main
      ) { [weak self] _ in
        self?.handleWillStartLiveScroll()
      })
    observers.append(
      nc.addObserver(
        forName: NSScrollView.didEndLiveScrollNotification, object: self, queue: .main
      ) { [weak self] _ in
        self?.handleDidEndLiveScroll()
      })
  }

  private func handleWillStartLiveScroll() {
    isLiveScrolling = true
    if NSApp.currentEvent?.type == .leftMouseDown {
      isKnobDragging = true
      knobShownOrigin = contentView.bounds.origin
      let m = mainAxis()
      knobShownAtEnd = m.maximum > 0 && m.offset >= m.maximum - 1.0
    }
  }

  private func handleBoundsDidChange() {
    // Guard against AppKit's scrollbar thumb mouse-up offset jump when virtualized height shifts (`Trap 6`).
    if isKnobDragging {
      if NSApp.currentEvent?.type == .leftMouseUp {
        let m = mainAxis()
        let curDelta =
          m.across
          ? abs(contentView.bounds.origin.x - knobShownOrigin.x)
          : abs(contentView.bounds.origin.y - knobShownOrigin.y)
        if !knobShownAtEnd && curDelta > 2.0 {
          contentView.scroll(to: knobShownOrigin)
          reflectScrolledClipView(contentView)
          return
        }
        if knobShownAtEnd && m.maximum > 0 && m.offset < m.maximum - 1.0 {
          let target =
            m.across
            ? NSPoint(x: contentView.scrollRange.maxX, y: knobShownOrigin.y)
            : NSPoint(x: knobShownOrigin.x, y: contentView.scrollRange.maxY)
          contentView.scroll(to: target)
          reflectScrolledClipView(contentView)
          return
        }
      } else {
        knobShownOrigin = contentView.bounds.origin
        let m = mainAxis()
        knobShownAtEnd = m.maximum > 0 && m.offset >= m.maximum - 1.0
      }
    }
    host?.enqueueMacScroll(self, allowQuiet: isLiveScrolling, interactive: isLiveScrolling)
  }

  private func handleDidEndLiveScroll() {
    let wasKnob = isKnobDragging
    let restoreOrigin = knobShownOrigin
    let wasAtEnd = knobShownAtEnd
    isLiveScrolling = false
    isKnobDragging = false
    if wasKnob {
      let m = mainAxis()
      let target =
        wasAtEnd
        ? (m.across
          ? NSPoint(x: contentView.scrollRange.maxX, y: restoreOrigin.y)
          : NSPoint(x: restoreOrigin.x, y: contentView.scrollRange.maxY))
        : restoreOrigin
      if contentView.bounds.origin != target {
        contentView.scroll(to: target)
        reflectScrolledClipView(contentView)
      }
    }
    finishScrollSettle()
  }

  /// Apply CSS `scroll-snap-type` / `scroll-snap-align` alignment (matching iOS `Snap.swift`)
  /// and flush the final settled scroll position to `CoreEngine` (`Wave 5d Bug #5`).
  func finishScrollSettle() {
    isLiveScrolling = false
    if macosHasSnap && snapAxis != 0, let host {
      let cur = contentView.scrollPosition
      let snapped = snapMacScrollTarget(host, nodeId, self, cur)
      if abs(snapped.x - cur.x) > 0.5 || abs(snapped.y - cur.y) > 0.5 {
        contentView.scrollToPosition(snapped)
        reflectScrolledClipView(contentView)
        host.enqueueMacScroll(self, allowQuiet: false, interactive: false)
        host.flushMacScrollReports()
        return
      }
    }
    host?.flushMacScrollSettled(self)
  }

  func mainAxis() -> (offset: Double, maximum: Double, across: Bool) {
    let docSize = flippedDoc.frame.size
    let port = contentView.bounds.size
    let across = docSize.width > port.width + 0.5 && docSize.height <= port.height + 0.5
    let position = contentView.scrollPosition
    let range = contentView.scrollRange
    let raw = across ? position.x : position.y
    let maxVal = across ? range.width : range.height
    // Clamp rubber-band overscroll offsets before reporting to CoreEngine (`Trap 7`).
    let clamped = max(0, min(maxVal, raw))
    return (Double(clamped), Double(maxVal), across)
  }

  func updateExtent(_ size: CGSize) {
    let target = CGSize(
      width: max(bounds.width, size.width), height: max(bounds.height, size.height))
    let prev = flippedDoc.frame.size
    if prev != target {
      if primary {
        beforeResize = (contentView.scrollPosition, contentView.scrollRange.size)
      }
      flippedDoc.frame = CGRect(origin: .zero, size: target)
      // Let the clip view recompute the legal origins after an extent change.
      let cur = contentView.bounds.origin
      let clamped = contentView.constrainBoundsRect(contentView.bounds).origin
      let originClamped = abs(clamped.x - cur.x) > 0.5 || abs(clamped.y - cur.y) > 0.5
      if originClamped {
        contentView.scroll(to: clamped)
        reflectScrolledClipView(contentView)
      }
      if originClamped || (abs(prev.height - target.height) > 1.0 && cur.y > 0.5)
        || (abs(prev.width - target.width) > 1.0 && cur.x > 0.5)
      {
        host?.enqueueMacScroll(self, allowQuiet: false, interactive: false)
      }
    }
    // The initial row count is only an estimate. A stationary clip need not
    // post a bounds change when the first rows arrive or its viewport grows.
    let viewport = size.height > 0 ? bounds.size : .zero
    guard viewport != measuredPort else { return }
    measuredPort = viewport
    guard viewport.width > 0, viewport.height > 0, let host, let session = host.session else {
      return
    }
    var lo = 0.0
    var hi = 0.0
    if !queryAppScrollQuiet(session, nodeId, &lo, &hi) {
      host.enqueueMacScroll(self, allowQuiet: false, interactive: false)
      host.scrollReports.viewportPending = true
    }
  }

  /// Apply rounded corner clipping at the scroller's padding edge (`Exact2 #1442` / `Trap 20`).
  func applyRoundedClip(radius: CGFloat, border: NSEdgeInsets) {
    guard let layer else { return }
    if radius > 0 {
      let inset = CGRect(
        x: border.left, y: border.top,
        width: max(0, bounds.width - border.left - border.right),
        height: max(0, bounds.height - border.top - border.bottom))
      let r = max(0, radius - min(border.left, border.top))
      let mask = roundedMask ?? CAShapeLayer()
      mask.actions = ["position": NSNull(), "bounds": NSNull(), "path": NSNull()]
      mask.frame = bounds
      mask.path = CGPath(roundedRect: inset, cornerWidth: r, cornerHeight: r, transform: nil)
      if let scale = window?.backingScaleFactor { mask.contentsScale = scale }
      if layer.mask !== mask { layer.mask = mask }
      roundedMask = mask
    } else if roundedMask != nil {
      layer.mask = nil
      roundedMask = nil
    }
  }

  func resetForRecycle(oldId: UInt32, newId: UInt32, host: SessionView?) {
    host?.clearMacScrollReports(for: oldId)
    rowImages = nil
    lastClipOffset = 0
    lastReportedOffset = 0
    measuredPort = .zero
    nodeId = newId
    incarnation &+= 1
    snapAxis = 0
    isLiveScrolling = false
    isKnobDragging = false
    wheelState = MacWheelState()
    setAccessibilityIdentifier("")
    appearance = nil
    setNavigationInsets(primary: false, padding: NSEdgeInsets())
    if contentView.bounds.origin != .zero {
      contentView.scroll(to: .zero)
      reflectScrolledClipView(contentView)
    }
    applyRoundedClip(radius: 0, border: NSEdgeInsets())
  }
}

struct MacScrollReport {
  weak var view: SceneScrollView?
  let session: UInt64
  let publicationGeneration: UInt32
  let target: ExactSceneTarget
  let offset: Double
  let interactive: Bool
}

final class MacScrollReports {
  var deferredDocuments: [ObjectIdentifier: FlippedDocumentView] = [:]

  // Recheck the new geometry on every revision, even if only a label changed.
  @MainActor func revisitOrder(_ parents: inout [ObjectIdentifier: NSView]) {
    for (key, doc) in deferredDocuments {
      doc.pendingOrder = nil
      parents[key] = doc
    }
    deferredDocuments.removeAll(keepingCapacity: true)
  }

  var pending: [UInt32: MacScrollReport] = [:]
  var observer: CFRunLoopObserver?
  var viewportPending = false
  var measuringViewport = false
  var quiet: [UInt32: (revision: UInt64, bounds: CGSize, lo: Double, hi: Double)] = [:]
  var skipped = Set<UInt32>()
  var settle = Set<UInt32>()
  var quietHitCount = 0
  var postedCount = 0

  func cancel() {
    if let obs = observer { CFRunLoopObserverInvalidate(obs) }
    observer = nil
    viewportPending = false
    pending.removeAll(keepingCapacity: true)
  }

  func removeNode(_ id: UInt32) {
    pending.removeValue(forKey: id)
    quiet.removeValue(forKey: id)
    skipped.remove(id)
    settle.remove(id)
  }
}

extension SessionView {
  var scrollReports: MacScrollReports {
    if let existing = scrollReportsStorage as? MacScrollReports { return existing }
    let created = MacScrollReports()
    scrollReportsStorage = created
    return created
  }

  func clearMacScrollReports(for id: UInt32) {
    (scrollReportsStorage as? MacScrollReports)?.removeNode(id)
  }

  func enqueueMacScroll(_ scroll: SceneScrollView, allowQuiet: Bool, interactive: Bool) {
    let id = scroll.nodeId
    guard views[id] === scroll, let snapshot, let node = snapshot.node(id) else { return }
    // If the currently hovered node lives inside this scroll container, deliver `hover-leave`
    // before scrolling recycles/unmounts the row so app hover state never sticks (`Wave 5d Bug #6`).
    if let hov = hoveredNode, let hovView = views[hov], hovView.isDescendant(of: scroll),
      let session, let hNode = snapshot.node(hov),
      (hNode.flags & SceneFlag.nativeHover) != 0,
      (hNode.flags & SceneFlag.disabled) == 0, !snapshot.inert(hov)
    {
      hoveredNode = nil
      let hTarget = ExactSceneTarget(
        revision: snapshot.header.revision, node: hov, generation: hNode.generation)
      _ = postAppNativeEvent(session, hTarget, 8, "", snapshot)
    }
    let header = snapshot.header
    let axis = scroll.mainAxis()
    let offset = axis.offset
    let delta = offset - scroll.lastClipOffset
    scroll.lastClipOffset = offset
    if allowQuiet, let session {
      var q = scrollReports.quiet[id]
      if q?.revision != header.revision || q?.bounds != scroll.bounds.size {
        var lo: Double = 0
        var hi: Double = 0
        let ok = queryAppScrollQuiet(session, id, &lo, &hi)
        q = (header.revision, scroll.bounds.size, ok ? lo : 1, ok ? hi : -1)
        scrollReports.quiet[id] = q
      }
      if let q, offset >= q.lo && offset <= q.hi {
        // A jump widens the quiet interval. Waiting for its edge can turn
        // small steps into another jump. Stop looking ahead at document ends.
        let last = scroll.lastReportedOffset
        let next = min(axis.maximum, max(0, offset + delta))
        let refill =
          macCoreOffMain && interactive && !axis.across
          && abs(next - last) >= 0.45 * scroll.contentView.bounds.height
          && ((delta > 0 && offset >= last && q.hi < axis.maximum)
            || (delta < 0 && offset <= last && q.lo > 0))
        if !refill && scrollReports.pending[id] == nil {
          scrollReports.skipped.insert(id)
          scrollReports.quietHitCount += 1
          return
        }
      }
    }
    scrollReports.skipped.remove(id)
    if interactive { scrollReports.settle.insert(id) } else { scrollReports.settle.remove(id) }
    scrollReports.pending[id] = MacScrollReport(
      view: scroll, session: header.session, publicationGeneration: header.generation,
      target: ExactSceneTarget(revision: header.revision, node: id, generation: node.generation),
      offset: offset, interactive: interactive)
    guard scrollReports.observer == nil else { return }
    let obs = CFRunLoopObserverCreateWithHandler(
      nil, CFRunLoopActivity.beforeWaiting.rawValue, false, 1_000_000
    ) { [weak self] _, _ in
      self?.flushMacScrollReports()
    }
    scrollReports.observer = obs
    CFRunLoopAddObserver(CFRunLoopGetMain(), obs, .commonModes)
  }

  func flushMacScrollSettled(_ scroll: SceneScrollView) {
    let id = scroll.nodeId
    if scrollReports.skipped.remove(id) != nil || scrollReports.settle.remove(id) != nil {
      enqueueMacScroll(scroll, allowQuiet: false, interactive: false)
      flushMacScrollReports()
    }
    // Re-hit-test hover/cursor once scrolling rests under a stationary pointer (`Exact2 Trap 31`).
    if let window, window.isKeyWindow {
      updatePointerTarget(windowPoint: window.mouseLocationOutsideOfEventStream)
    }
  }

  func flushMacScrollReports() {
    let pending = scrollReports.pending
    scrollReports.cancel()
    guard let session, !pending.isEmpty else { return }
    var sent = false
    for (id, report) in pending {
      guard let scroll = report.view, views[id] === scroll else { continue }
      var target = report.target
      setAppScrollInteractive(session, report.interactive)
      if postAppScrolled(
        session, report.session, report.publicationGeneration, &target, report.offset)
      {
        sent = true
        scroll.lastReportedOffset = report.offset
        scrollReports.postedCount += 1
      }
    }
    setAppScrollInteractive(session, false)
    if sent { take() }
  }
}
