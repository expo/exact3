import AppKit
import QuartzCore

struct MacWheelState {
  var unsentBegan: NSEvent?
  var pendingBeganDecision: Bool { unsentBegan != nil }
  var dragging = false
  weak var parent: SceneScrollView?
  // A retired parent must not hand its remaining events to a different list.
  var parentIncarnation: UInt64?
  var momentumChained: Bool { parentIncarnation != nil }
}

/// Flipped document view inside `SceneScrollView`.
final class FlippedDocumentView: NSView {
  weak var scrollOwner: SceneScrollView?
  fileprivate var pendingOrder: [NSView]?
  override var isFlipped: Bool { true }

  override func hitTest(_ point: NSPoint) -> NSView? {
    guard let rows = pendingOrder else { return super.hitTest(point) }
    // deferOrder proved that no two rows can take the same vertical point.
    // Keep AppKit's clip coordinates and let the row decide the actual hit.
    let local = convert(point, from: superview)
    guard !isHidden, bounds.contains(local) else { return nil }
    var lo = 0
    var hi = rows.count
    while lo < hi {
      let mid = (lo + hi) / 2
      let row = rows[mid]
      let frame = row.frame
      if local.y < frame.minY {
        hi = mid
      } else if local.y >= frame.maxY {
        lo = mid + 1
      } else {
        return row.hitTest(local) ?? self
      }
    }
    return self
  }

  // Sorting rebuilds the layer tree. Hover waits for settlement, and a context
  // click has only one possible owner when row hit areas are disjoint.
  func deferOrder(_ desired: [NSView]) -> Bool {
    guard let scrollOwner, scrollOwner.isLiveScrolling, let host = scrollOwner.host,
      host.rowRecycleAllowed, !macosHasVisualEffects,
      desired.count == subviews.count
    else { return false }
    var bottom = -CGFloat.infinity
    for child in desired {
      guard type(of: child) == SceneBoxView.self, let row = child as? SceneBoxView,
        !row.headerFace.pinned, !row.isPressable, !row.isFocusableNode, !row.listensKey,
        !row.pointerTarget.listens,
        row.hitSlop.top <= 0, row.hitSlop.bottom <= 0,
        row.layer?.zPosition == 0, row.layer?.shadowOpacity == 0,
        row.frame.minY >= bottom,
        row.subviews.allSatisfy({
          ($0 is SceneTextView || macClippedRowImage($0)) && row.bounds.contains($0.frame)
        })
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
  var scrollRange: CGRect { measuredScrollRange.range }

  fileprivate var measuredScrollRange: (range: CGRect, valid: Bool) {
    let edges = contentInsets
    let doc = documentRect
    let width = doc.width - bounds.width + edges.left + edges.right
    let height = doc.height - bounds.height + edges.top + edges.bottom
    let range = CGRect(
      x: -edges.left, y: -edges.top, width: max(0, width), height: max(0, height))
    return (range, width.isFinite && height.isFinite)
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
  var sectionHeaders = MacSectionHeaders()
  fileprivate var lastClipOffset = CGPoint.zero
  fileprivate var movedGeneration: UInt32?
  fileprivate var adjustingGeometry = false
  fileprivate var lastReportedOffset = 0.0
  var snapAxis: UInt32 = 0
  var isLiveScrolling = false {
    didSet { if !isLiveScrolling { flippedDoc.finishOrder() } }
  }
  var isKnobDragging = false
  var knobShownOrigin: NSPoint = .zero
  var knobShownAtEnd = false
  var wheelState = MacWheelState()
  private var revealing = false
  private var revealTimer: Timer?
  private var measuredPort: CGSize = .zero
  private var pendingEndGeneration: UInt32?
  fileprivate var listRowCount = 0
  private var roundedClip: (mask: CAShapeLayer, radius: CGFloat, border: NSEdgeInsets)?
  private var observers: [NSObjectProtocol] = []
  private var axHidden = false
  private var axLabel = ""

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

  func syncAccessibility(label: String, identifier: String, hidden: Bool) {
    if axHidden != hidden {
      axHidden = hidden
      setAccessibilityElement(!hidden)
    }
    if !axLabel.utf8.elementsEqual(label.utf8) {
      axLabel = label
      setAccessibilityLabel(label.isEmpty ? nil : label)
    }
    setAccessibilityIdentifier(identifier)
  }

  // An ignored scroll area can still expose its document and native scrollers.
  override func accessibilityChildren() -> [Any]? {
    axHidden ? [] : super.accessibilityChildren()
  }

  override func accessibilityVisibleChildren() -> [Any]? {
    axHidden ? [] : super.accessibilityVisibleChildren()
  }

  override func accessibilityChildrenInNavigationOrder() -> [NSAccessibilityElementProtocol]? {
    axHidden ? [] : super.accessibilityChildrenInNavigationOrder()
  }

  override func accessibilityContents() -> [Any]? {
    axHidden ? [] : super.accessibilityContents()
  }

  override func accessibilityHorizontalScrollBar() -> Any? {
    axHidden ? nil : super.accessibilityHorizontalScrollBar()
  }

  override func accessibilityVerticalScrollBar() -> Any? {
    axHidden ? nil : super.accessibilityVerticalScrollBar()
  }

  func setIndicators(hidden: Bool, thin: Bool) {
    if hasVerticalScroller == hidden { hasVerticalScroller = !hidden }
    if hasHorizontalScroller == hidden { hasHorizontalScroller = !hidden }
    guard !hidden else { return }
    let size: NSControl.ControlSize = thin ? .small : .regular
    if verticalScroller?.controlSize != size { verticalScroller?.controlSize = size }
    if horizontalScroller?.controlSize != size { horizontalScroller?.controlSize = size }
  }

  override func scrollWheel(with event: NSEvent) {
    let phase = event.phase
    let momentum = event.momentumPhase
    if phase.isEmpty && momentum.isEmpty {
      // A mouse wheel has no gesture lifetime and can interleave with a trackpad.
      let target = wheelParent(dx: event.scrollingDeltaX, dy: event.scrollingDeltaY)
      deliverWheel(event, to: target)
      return
    }
    // After release only momentum can still use the saved parent.
    if !wheelState.dragging && momentum.isEmpty && wheelState.momentumChained {
      wheelState = MacWheelState()
    }
    // A zero-delta start carries no direction. The first movement can also
    // reach this view without a start, for example after a hierarchy change.
    let firstMove = phase == .changed && !wheelState.dragging
    if phase == .began || firstMove {
      let began = firstMove ? wheelState.unsentBegan : nil
      let dx = event.scrollingDeltaX
      let dy = event.scrollingDeltaY
      guard abs(dx) > 0.001 || abs(dy) > 0.001 else {
        if phase == .began { wheelState = MacWheelState(unsentBegan: event) }
        return
      }
      let target = wheelParent(dx: dx, dy: dy)
      wheelState = MacWheelState(
        dragging: true, parent: target, parentIncarnation: target?.incarnation)
      if let began { deliverWheel(began, to: target) }
    } else if wheelState.pendingBeganDecision {
      if phase == .ended || phase == .cancelled { wheelState = MacWheelState() }
      return
    }
    if phase == .ended || phase == .cancelled || !momentum.isEmpty {
      wheelState.dragging = false
    }
    if let incarnation = wheelState.parentIncarnation {
      let target = wheelState.parent
      if phase == .cancelled || momentum == .ended || momentum == .cancelled {
        wheelState = MacWheelState()
      }
      guard let target, target.incarnation == incarnation, target.window === window else { return }
      target.scrollWheel(with: event)
      return
    }
    super.scrollWheel(with: event)
  }

  private func deliverWheel(_ event: NSEvent, to target: SceneScrollView?) {
    if let target {
      target.scrollWheel(with: event)
    } else {
      super.scrollWheel(with: event)
    }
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

  private func wheelParent(dx: CGFloat, dy: CGFloat) -> SceneScrollView? {
    guard !canConsumeWheel(dx: dx, dy: dy) else { return nil }
    var ancestor = superview
    while let view = ancestor {
      if let outer = view as? SceneScrollView { return outer }
      ancestor = view.superview
    }
    return nil
  }

  private var primary = false
  private var creditLimit = NSEdgeInsets()
  private var documentPadding = NSEdgeInsets()

  // AppKit can lay out a resized document before its new padding arrives.
  // Keep the original clip coordinates independent of intermediate insets.
  private struct ClipPosition {
    let origin: CGPoint
    let left, right, top, bottom: Bool

    @MainActor init(_ clip: NSClipView) {
      origin = clip.bounds.origin
      let range = clip.scrollRange
      left = origin.x <= range.minX + 0.5
      right = origin.x >= range.maxX - 0.5
      top = origin.y <= range.minY + 0.5
      bottom = origin.y >= range.maxY - 0.5
    }
  }
  private var beforeResize: ClipPosition?

  func setNavigationInsets(
    primary: Bool, creditLimit: NSEdgeInsets, padding: NSEdgeInsets = NSEdgeInsets()
  ) {
    let adjusting = adjustingGeometry
    adjustingGeometry = true
    defer { adjustingGeometry = adjusting }
    defer { beforeResize = nil }
    guard
      self.primary != primary || !NSEdgeInsetsEqual(self.creditLimit, creditLimit)
        || !NSEdgeInsetsEqual(documentPadding, padding)
    else { return }
    let previous = self.primary && primary ? documentPadding : nil
    self.primary = primary
    self.creditLimit = creditLimit
    documentPadding = padding
    applyNavigationInsets(previous: previous)
  }

  override func viewDidMoveToWindow() {
    let adjusting = adjustingGeometry
    adjustingGeometry = true
    defer { adjustingGeometry = adjusting }
    super.viewDidMoveToWindow()
    fitRoundedClip()
    // Moving into a window can reset AppKit's automatic adjustment policy.
    applyNavigationInsets()
  }

  override func viewDidChangeBackingProperties() {
    super.viewDidChangeBackingProperties()
    fitRoundedClip()
  }

  override func layout() {
    let adjusting = adjustingGeometry
    adjustingGeometry = true
    defer { adjustingGeometry = adjusting }
    super.layout()
    fitRoundedClip()
    if primary && !automaticallyAdjustsContentInsets {
      applyNavigationInsets(previous: documentPadding)
    } else {
      sectionHeaders.position(self)
    }
  }

  private func applyNavigationInsets(previous: NSEdgeInsets? = nil) {
    defer { sectionHeaders.position(self) }
    let automatic = primary && NSEdgeInsetsEqual(creditLimit, NSEdgeInsets())
    let safe = primary ? safeAreaInsets : NSEdgeInsets()
    let credit = NSEdgeInsets(
      top: min(creditLimit.top, safe.top), left: min(creditLimit.left, safe.left),
      bottom: min(creditLimit.bottom, safe.bottom), right: min(creditLimit.right, safe.right))
    let inset = NSEdgeInsets(
      top: safe.top - credit.top, left: safe.left - credit.left,
      bottom: safe.bottom - credit.bottom, right: safe.right - credit.right)
    let update = !automatic && !NSEdgeInsetsEqual(contentInsets, inset)
    let policy = automaticallyAdjustsContentInsets != automatic
    // AppKit adds scrollerInsets to contentInsets. Moving the indicator
    // alone must leave the clip view's elastic position alone.
    if !NSEdgeInsetsEqual(scrollerInsets, credit) { scrollerInsets = credit }
    if beforeResize == nil && !update && !policy, let previous,
      NSEdgeInsetsEqual(previous, documentPadding)
    {
      return
    }
    let saved = beforeResize ?? ClipPosition(contentView)
    if policy { automaticallyAdjustsContentInsets = automatic }
    if update { contentInsets = inset }
    guard let previous, !isLiveScrolling else { return }
    let range = contentView.scrollRange
    func resolve(_ value: CGFloat, _ start: Bool, _ end: Bool, _ low: CGFloat, _ high: CGFloat)
      -> CGFloat
    {
      if start { return low }
      if end { return high }
      return min(max(low, value), high)
    }
    let point = CGPoint(
      x: resolve(
        saved.origin.x + (documentPadding.left - previous.left),
        saved.left, saved.right, range.minX, range.maxX),
      y: resolve(
        saved.origin.y + (documentPadding.top - previous.top),
        saved.top, saved.bottom, range.minY, range.maxY))
    if point != contentView.bounds.origin {
      contentView.scroll(to: point)
      reflectScrolledClipView(contentView)
    }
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
    guard host?.views[nodeId] === self else { return }
    movedGeneration = nil
    if host?.scrollReports.pending[nodeId]?.completed == true {
      host?.flushMacScrollReports(finishedOnly: true)
      guard host?.views[nodeId] === self else { return }
    }
    revealTimer?.invalidate()
    isLiveScrolling = true
    if NSApp.currentEvent?.type == .leftMouseDown {
      isKnobDragging = true
      knobShownOrigin = contentView.bounds.origin
      let m = mainAxis()
      knobShownAtEnd = m.maximum > 0 && m.offset >= m.maximum - 1.0
    }
  }

  // Key repeat moves the clip in small steps without a live-scroll end notification.
  func revealPosition(_ point: CGPoint) {
    revealing = true
    contentView.scrollToPosition(point)
    reflectScrolledClipView(contentView)
    revealing = false
    guard !isLiveScrolling, let host, host.scrollReports.skipped.contains(nodeId) else { return }
    let due = Date().addingTimeInterval(0.1)
    if let revealTimer, revealTimer.isValid {
      revealTimer.fireDate = due
      return
    }
    let timer = Timer(fire: due, interval: 0, repeats: false) { [weak self] _ in
      MainActor.assumeIsolated {
        guard let self, !self.isLiveScrolling, let host = self.host,
          host.views[self.nodeId] === self, host.scrollReports.skipped.contains(self.nodeId)
        else { return }
        host.flushMacScrollSettled(self)
      }
    }
    revealTimer = timer
    RunLoop.main.add(timer, forMode: .common)
  }

  private func handleBoundsDidChange() {
    sectionHeaders.position(self)
    if !adjustingGeometry { pendingEndGeneration = nil }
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
    host?.enqueueMacScroll(
      self, allowQuiet: isLiveScrolling || revealing, interactive: isLiveScrolling)
  }

  private func handleDidEndLiveScroll() {
    guard isLiveScrolling else { return }
    let ownsView = host?.views[nodeId] === self
    if !ownsView
      || (movedGeneration != nil && movedGeneration != host?.snapshot?.node(nodeId)?.generation)
    {
      isLiveScrolling = false
      isKnobDragging = false
      self.movedGeneration = nil
      if ownsView { host?.clearMacScrollReports(for: nodeId) }
      return
    }
    let wasKnob = isKnobDragging
    let restoreOrigin = knobShownOrigin
    let wasAtEnd = knobShownAtEnd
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
    if movedGeneration != nil {
      finishScrollSettle()
    } else {
      isLiveScrolling = false
      host?.flushMacScrollSettled(self)
    }
  }

  /// Apply CSS `scroll-snap-type` / `scroll-snap-align` alignment (matching iOS `Snap.swift`)
  /// and flush the final settled scroll position to `CoreEngine` (`Wave 5d Bug #5`).
  func finishScrollSettle() {
    if let generation = pendingEndGeneration {
      pendingEndGeneration = nil
      if let host, host.snapshot?.node(nodeId)?.generation == generation,
        let session = host.session, appListRowCount(session, nodeId) == listRowCount
      {
        moveToMeasuredEnd()
      }
    }
    if macosHasSnap && snapAxis != 0, let host {
      let cur = contentView.scrollPosition
      let snapped = snapMacScrollTarget(host, nodeId, self, cur)
      if abs(snapped.x - cur.x) > 0.5 || abs(snapped.y - cur.y) > 0.5 {
        contentView.scrollToPosition(snapped)
        reflectScrolledClipView(contentView)
        host.enqueueMacScroll(self, allowQuiet: false, interactive: true)
      }
    }
    isLiveScrolling = false
    host?.flushMacScrollSettled(self)
  }

  func mainAxis() -> (offset: Double, maximum: Double, across: Bool, position: CGPoint, valid: Bool)
  {
    let docSize = flippedDoc.frame.size
    let port = contentView.bounds.size
    let across = docSize.width > port.width + 0.5 && docSize.height <= port.height + 0.5
    let position = contentView.scrollPosition
    let (range, valid) = contentView.measuredScrollRange
    let maxVal = across ? range.width : range.height
    // Clamp rubber-band overscroll offsets before reporting to CoreEngine (`Trap 7`).
    let clamped = CGPoint(
      x: max(0, min(range.width, position.x)), y: max(0, min(range.height, position.y)))
    return (
      Double(across ? clamped.x : clamped.y), Double(maxVal), across, clamped,
      valid && position.x.isFinite && position.y.isFinite
    )
  }

  private func moveToMeasuredEnd() {
    contentView.scroll(to: CGPoint(x: contentView.bounds.minX, y: contentView.scrollRange.maxY))
    reflectScrolledClipView(contentView)
  }

  func updateExtent(_ size: CGSize) {
    let adjusting = adjustingGeometry
    adjustingGeometry = true
    defer { adjustingGeometry = adjusting }
    let target = CGSize(
      width: max(bounds.width, size.width), height: max(bounds.height, size.height))
    let prev = flippedDoc.frame.size
    // A replacement can have the same estimated height with a different row count.
    let rows = host?.session.map { appListRowCount($0, nodeId) } ?? 0
    let sameList = rows > 0 && rows == listRowCount
    listRowCount = rows
    if !sameList { pendingEndGeneration = nil }
    if prev != target {
      if primary { beforeResize = ClipPosition(contentView) }
      let end = contentView.scrollRange
      let reached = end.height > 0 && contentView.bounds.minY >= end.maxY - 1e-7
      flippedDoc.frame = CGRect(origin: .zero, size: target)
      if target.height > prev.height, sameList, reached, let host {
        if isLiveScrolling {
          pendingEndGeneration = host.snapshot?.node(nodeId)?.generation
        } else {
          moveToMeasuredEnd()
        }
      }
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
      host.scrollReports.needsFlushAfterDrain = true
    }
  }

  /// Apply rounded corner clipping at the scroller's padding edge (`Exact2 #1442` / `Trap 20`).
  func applyRoundedClip(radius: CGFloat, border: NSEdgeInsets) {
    guard radius > 0 else {
      if roundedClip != nil {
        layer?.mask = nil
        roundedClip = nil
      }
      return
    }
    if let clip = roundedClip, clip.radius == radius, NSEdgeInsetsEqual(clip.border, border) {
      return
    }
    let mask = roundedClip?.mask ?? CAShapeLayer()
    if roundedClip == nil {
      mask.actions = ["position": NSNull(), "bounds": NSNull(), "path": NSNull()]
    }
    roundedClip = (mask, radius, border)
    fitRoundedClip(styleChanged: true)
  }

  // Configuration can precede the first placement or describe the previous row's size.
  private func fitRoundedClip(styleChanged: Bool = false) {
    guard let (mask, radius, border) = roundedClip else { return }
    if let layer, layer.mask !== mask { layer.mask = mask }
    if let scale = window?.backingScaleFactor, mask.contentsScale != scale {
      mask.contentsScale = scale
    }
    guard styleChanged || mask.frame != bounds else { return }
    let inset = CGRect(
      x: border.left, y: border.top,
      width: max(0, bounds.width - border.left - border.right),
      height: max(0, bounds.height - border.top - border.bottom))
    let r = max(0, radius - min(border.left, border.top))
    mask.frame = bounds
    mask.path = CGPath(roundedRect: inset, cornerWidth: r, cornerHeight: r, transform: nil)
  }

  override func hitTest(_ point: NSPoint) -> NSView? {
    if let path = roundedClip?.mask.path {
      let local = convert(point, from: superview)
      let inMask = CGPoint(x: local.x - bounds.minX, y: local.y - bounds.minY)
      guard path.contains(inMask) else { return nil }
    }
    return super.hitTest(point)
  }

  func resetForRecycle(oldId: UInt32, newId: UInt32, host: SessionView?) {
    revealTimer?.invalidate()
    host?.clearMacScrollReports(for: oldId)
    rowImages = nil
    sectionHeaders = MacSectionHeaders()
    movedGeneration = nil
    lastClipOffset = .zero
    lastReportedOffset = 0
    measuredPort = .zero
    listRowCount = 0
    pendingEndGeneration = nil
    nodeId = newId
    incarnation &+= 1
    snapAxis = 0
    isLiveScrolling = false
    isKnobDragging = false
    wheelState = MacWheelState()
    syncAccessibility(label: "", identifier: "", hidden: false)
    appearance = nil
    setNavigationInsets(primary: false, creditLimit: NSEdgeInsets())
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
  let offset: Double, maximum: Double
  let interactive: Bool, completed: Bool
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
  var needsFlushAfterDrain = false
  var flushingAfterDrain = false
  var quiet: [UInt32: (revision: UInt64, bounds: CGSize, lo: Double, hi: Double)] = [:]
  var skipped = Set<UInt32>()
  var settle = Set<UInt32>()
  var quietHitCount = 0
  var postedCount = 0

  func cancel() {
    if let obs = observer { CFRunLoopObserverInvalidate(obs) }
    observer = nil
    needsFlushAfterDrain = false
    pending.removeAll(keepingCapacity: true)
  }

  func removeNode(_ id: UInt32) {
    pending.removeValue(forKey: id)
    quiet.removeValue(forKey: id)
    skipped.remove(id)
    settle.remove(id)
  }
}

func flushAppScrollReports(_ host: SessionView) {
  guard let reports = host.scrollReportsStorage as? MacScrollReports,
    reports.needsFlushAfterDrain, !reports.flushingAfterDrain
  else { return }
  reports.flushingAfterDrain = true
  defer { reports.flushingAfterDrain = false }
  host.flushMacScrollReports()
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
    if interactive { editorIdle.activity() }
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
    guard axis.valid else { return }
    let offset = axis.offset
    let previous = scroll.lastClipOffset
    // A larger clip can bring the end closer without any scroll motion.
    let delta = offset - min(axis.maximum, Double(axis.across ? previous.x : previous.y))
    scroll.lastClipOffset = axis.position
    // Clip scaling can leave subpixel roundoff at the constrained edge.
    if abs(delta) > 1e-7 && !scroll.adjustingGeometry && scroll.movedGeneration == nil {
      scroll.movedGeneration = node.generation
    }
    var completed = false
    if !interactive && !scroll.isLiveScrolling {
      let listEnd = scroll.listRowCount > 0 && axis.maximum > 0 && offset == axis.maximum
      if node.flags & SceneFlag.scrollCompletion != 0 || listEnd {
        completed = scroll.movedGeneration == node.generation
        if let pending = scrollReports.pending[id], pending.completed,
          pending.view === scroll, pending.session == header.session,
          pending.publicationGeneration == header.generation,
          pending.target.revision == header.revision, pending.target.generation == node.generation
        {
          completed = true
        }
      }
      scroll.movedGeneration = nil
    }
    if allowQuiet && !completed, let session {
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
        // When the trailing edge is still mounted, the next batch needs new
        // views. Start it before the projected step leaves the quiet band.
        let leavingEdge =
          (q.lo <= 0 && next > q.hi) || (q.hi >= axis.maximum && next < q.lo)
        let refill =
          macCoreOffMain && interactive && !axis.across
          && (leavingEdge || abs(next - last) >= 0.45 * scroll.contentView.bounds.height)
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
      offset: offset, maximum: axis.maximum, interactive: interactive, completed: completed)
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
    if scrollReports.skipped.contains(id) || scrollReports.settle.contains(id)
      || scroll.movedGeneration != nil
    {
      enqueueMacScroll(scroll, allowQuiet: false, interactive: false)
      flushMacScrollReports(finishedOnly: true)
    }
    // Re-hit-test hover/cursor once scrolling rests under a stationary pointer (`Exact2 Trap 31`).
    if let window, window.isKeyWindow {
      updatePointerTarget(windowPoint: window.mouseLocationOutsideOfEventStream)
    }
  }

  func flushMacScrollReports(finishedOnly: Bool = false) {
    let pending: [UInt32: MacScrollReport]
    // Finish jumps against the same scene before take can acknowledge
    // a replacement. Other live positions can still coalesce.
    if finishedOnly && scrollReports.pending.count > 1 {
      pending = scrollReports.pending.filter { !$0.value.interactive }
      for key in pending.keys { scrollReports.pending.removeValue(forKey: key) }
    } else {
      pending = scrollReports.pending
      scrollReports.pending.removeAll(keepingCapacity: true)
    }
    if scrollReports.pending.isEmpty { scrollReports.cancel() }
    guard let session, !pending.isEmpty else { return }
    var sent = false
    let scene = pending.count < 2 ? nil : snapshot
    let placed = pending.map { (scene?.place($0.key) ?? Int.max, $0.key, $0.value) }
    for (_, id, report) in placed.sorted(by: { $0.0 < $1.0 }) {
      guard let scroll = report.view, views[id] === scroll, let snapshot,
        snapshot.header.session == report.session,
        snapshot.header.generation == report.publicationGeneration,
        snapshot.node(id)?.generation == report.target.generation
      else { continue }
      var target = report.target
      var offset = report.offset
      var maximum = report.maximum
      // An adjacent completion may already have advanced the scene.
      // Sample live motion again only on the surviving native view.
      if snapshot.header.revision != target.revision {
        guard report.interactive else { continue }
        target = ExactSceneTarget(
          revision: snapshot.header.revision, node: id, generation: target.generation)
        let axis = scroll.mainAxis()
        guard axis.valid else { continue }
        offset = axis.offset
        maximum = axis.maximum
      }
      setAppScrollInteractive(session, report.interactive)
      if postAppScrolled(
        session, report.session, report.publicationGeneration, &target, offset, maximum,
        report.completed)
      {
        sent = true
        scroll.lastReportedOffset = offset
        scrollReports.postedCount += 1
      } else if macCoreOffMain && !report.completed {
        // The worker wakes us when space returns. Newer positions can replace this one.
        scrollReports.pending[id] = report
        scrollReports.needsFlushAfterDrain = true
      }
    }
    setAppScrollInteractive(session, false)
    if sent { take() }
  }
}
