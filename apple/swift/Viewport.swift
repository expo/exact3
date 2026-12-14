import UIKit

#if SCROLL && VIEWPORT
  // A search field in chrome or over a sibling list can move the safe
  // area before the keyboard frame arrives. UIKit clamps the list then.
  @MainActor
  struct SearchListOrigin {
    weak var scroll: UIScrollView?
    weak var field: UITextField?
    let size: CGSize
    let y: CGFloat

    init?(_ view: UIScrollView) {
      guard !view.isTracking, !view.isDragging, !view.isDecelerating,
        ViewportScrollInsets.Position(view).bottom
      else { return nil }
      scroll = view
      size = view.contentSize
      y = view.contentOffset.y
    }
  }

  struct ViewportScrollInsets {
    var cover = false
    // UIKit can clamp the offset as soon as the document shrinks. Record
    // edge attachment against the old extent, before assigning contentSize.
    struct Position {
      let offset: CGPoint
      let top, bottom, left, right: Bool
      @MainActor init(_ scroll: UIScrollView) {
        offset = scroll.contentOffset
        let inset = scroll.adjustedContentInset
        top = offset.y <= -inset.top + 0.5
        bottom =
          !top && offset.y >= scroll.contentSize.height + inset.bottom - scroll.bounds.height - 0.5
        left = offset.x <= -inset.left + 0.5
        right =
          !left && offset.x >= scroll.contentSize.width + inset.right - scroll.bounds.width - 0.5
      }
    }
    struct Contribution: Equatable {
      var content = UIEdgeInsets.zero
      var indicators = UIEdgeInsets.zero
      var padding = UIEdgeInsets.zero
      var reorder = ReorderClearance(edges: .zero)
      var keyboard = false

      @MainActor func replace(_ old: Contribution, on scroll: UIScrollView) {
        func changed(_ value: UIEdgeInsets, _ next: UIEdgeInsets, _ before: UIEdgeInsets)
          -> UIEdgeInsets
        {
          UIEdgeInsets(
            top: value.top + (next.top - before.top),
            left: value.left + (next.left - before.left),
            bottom: value.bottom + (next.bottom - before.bottom),
            right: value.right + (next.right - before.right))
        }
        if content != old.content {
          scroll.contentInset = changed(scroll.contentInset, content, old.content)
        }
        if indicators != old.indicators {
          scroll.verticalScrollIndicatorInsets = changed(
            scroll.verticalScrollIndicatorInsets, indicators, old.indicators)
          scroll.horizontalScrollIndicatorInsets = changed(
            scroll.horizontalScrollIndicatorInsets, indicators, old.indicators)
        }
      }
    }
    var applied: [UInt32: Contribution] = [:]
    var beforeWindowChange: [UInt32: Position] = [:]
    var floatingSearch: [UInt32: SearchListOrigin] = [:]
    // A nil route names scrolls directly in the window's viewport.
    var routes: [UInt32: UInt32?] = [:]
    var scrolls: [UInt32?: Set<UInt32>] = [:]
    var mounted: [UInt32: Bool] = [:]  // true for the first policy assignment
    mutating func locate(_ id: UInt32, route: UInt32?) {
      let previous = routes[id]
      guard previous != .some(route) else { return }
      floatingSearch[id] = nil
      routes[id] = .some(route)
      if let previous { unlink(id, from: previous) }
      scrolls[route, default: []].insert(id)
      if mounted[id] == nil { mounted[id] = previous == nil }
    }
    mutating func remove(_ id: UInt32) -> Contribution? {
      if let route = routes.removeValue(forKey: id) { unlink(id, from: route) }
      floatingSearch[id] = nil
      mounted.removeValue(forKey: id)
      beforeWindowChange.removeValue(forKey: id)
      return applied.removeValue(forKey: id)
    }
    private mutating func unlink(_ id: UInt32, from route: UInt32?) {
      scrolls[route]?.remove(id)
      if scrolls[route]?.isEmpty == true { scrolls.removeValue(forKey: route) }
    }
  }
  extension SessionView {
    func rememberFloatingSearch(_ field: UITextField) {
      scrollInsets.floatingSearch.removeAll(keepingCapacity: true)
      guard field.returnKeyType == .search,
        let ids = scrollInsets.scrolls[scrollRoute(field)]
      else { return }
      for id in ids {
        guard scrollInsets.applied[id]?.keyboard != true,
          let scroll = views[id] as? UIScrollView,
          overlays(field, scroll),
          var origin = SearchListOrigin(scroll)
        else { continue }
        origin.field = field
        scrollInsets.floatingSearch[id] = origin
      }
    }
    private func overlays(_ field: UITextField, _ scroll: UIScrollView) -> Bool {
      scroll.window === field.window && !scroll.isHidden && !field.isDescendant(of: scroll)
        && scroll.bounds.intersects(field.convert(field.bounds, to: scroll))
    }
    private func takeFloatingSearch(_ id: UInt32, _ scroll: UIScrollView) -> CGFloat? {
      guard let saved = scrollInsets.floatingSearch.removeValue(forKey: id),
        saved.scroll === scroll, saved.size == scroll.contentSize,
        let field = saved.field, field.isFirstResponder, field.returnKeyType == .search,
        let key = UInt32(exactly: field.tag), views[key] === field,
        scrollInsets.routes[id] == .some(scrollRoute(field)), overlays(field, scroll)
      else { return nil }
      return saved.y
    }
    func retireScrollInset(_ id: UInt32, _ view: UIView?, keepingDisplay: Bool) {
      let old = scrollInsets.remove(id)
      guard !keepingDisplay, let scroll = view as? UIScrollView else { return }
      if let old { ViewportScrollInsets.Contribution().replace(old, on: scroll) }
      setHeaderCredit(scroll, 0)
    }
    func locateScrollInset(_ id: UInt32, under parent: UIView) {
      if views[id] is UITextView { return }
      scrollInsets.locate(id, route: scrollRoute(parent))
    }
    #if NAV_CHROME
      private func scrollRoute(_ parent: UIView) -> UInt32? {
        var ancestor: UIView? = parent
        while let view = ancestor, view !== self {
          if let content = view as? SceneContent {
            return UInt32(exactly: content.tag)
          }
          ancestor = view.superview
        }
        return nil
      }
      private func hasScrollInsetBar(_ route: UInt32?) -> Bool {
        if let route, let bar = chrome(route) { return bar.bar != 2 }
        return false
      }
    #else
      private func scrollRoute(_ parent: UIView) -> UInt32? { nil }
      private func hasScrollInsetBar(_ route: UInt32?) -> Bool { false }
    #endif
    // Apply the change in our contribution, retaining the scroll view's own
    // content and indicator insets. Keep a scrolled reader on the same row.
    func applyReportedInsets(
      _ positions: [UInt32: ViewportScrollInsets.Position] = [:], within owner: UIView? = nil
    ) {
      guard let revision = snapshot?.header.revision, revision != 0 else { return }
      for id in scrollInsets.routes.keys {
        guard let scroll = views[id] as? UIScrollView, !(scroll is UITextView) else { continue }
        // A pane can move a mounted group without remounting its scroll views.
        if let owner, !scroll.isDescendant(of: owner) { continue }
        let reported = scrollTermsHook(self, revision, id)
        if usesScrollTerms(self) && reported == nil { continue }
        let terms = reported ?? ExactScrollTerms()
        let overlap = terms.overlap
        let bottom = max(overlap.bottom, terms.keyboard.bottom - terms.reach.bottom)
        let before = scroll.adjustedContentInset
        let own = scroll.contentInset
        let safe = scroll.safeAreaInsets
        // UIKit can reserve refresh space in addition to the safe area.
        // Only the safe portion pays down the controller's contribution.
        func remainder(_ top: CGFloat, _ left: CGFloat, _ low: CGFloat, _ right: CGFloat)
          -> UIEdgeInsets
        {
          UIEdgeInsets(
            top: max(0, CGFloat(overlap.top) - max(0, top)),
            left: max(0, CGFloat(overlap.left) - max(0, left)),
            bottom: max(0, CGFloat(bottom) - max(0, low)),
            right: max(0, CGFloat(overlap.right) - max(0, right)))
        }
        let native = UIEdgeInsets(
          top: min(safe.top, before.top - own.top), left: min(safe.left, before.left - own.left),
          bottom: min(safe.bottom, before.bottom - own.bottom),
          right: min(safe.right, before.right - own.right))
        var content = remainder(native.top, native.left, native.bottom, native.right)
        var padding = UIEdgeInsets.zero
        var deducted = UIEdgeInsets.zero
        if usesScrollPadding(self) {
          guard let measured = scrollPaddingHook(self, revision, id) else { continue }
          let paid = measured.credit
          padding = UIEdgeInsets(
            top: CGFloat(measured.padding.top), left: CGFloat(measured.padding.left),
            bottom: CGFloat(measured.padding.bottom), right: CGFloat(measured.padding.right))
          // Document padding already moves the rows. Credit it only against
          // the matching safe area, leaving indicators and refresh space intact.
          func credit(_ value: Float, _ overlap: Float, _ native: CGFloat) -> CGFloat {
            min(CGFloat(value), max(CGFloat(overlap), native))
          }
          deducted = UIEdgeInsets(
            top: credit(paid.top, overlap.top, native.top),
            left: credit(paid.left, overlap.left, native.left),
            bottom: credit(paid.bottom, bottom, native.bottom),
            right: credit(paid.right, overlap.right, native.right))
          content.top -= deducted.top
          content.left -= deducted.left
          content.bottom -= deducted.bottom
          content.right -= deducted.right
        }
        let indicators =
          scroll.automaticallyAdjustsScrollIndicatorInsets
          ? remainder(safe.top, safe.left, safe.bottom, safe.right)
          : remainder(0, 0, 0, 0)
        let next = ViewportScrollInsets.Contribution(
          content: content, indicators: indicators, padding: padding,
          reorder: ReorderClearance(edges: deducted), keyboard: bottom > overlap.bottom)
        // Padding can trade places with native clearance without changing
        // the applied contribution. The pin still needs the credited amount.
        defer { setHeaderCredit(scroll, deducted.top) }
        let old = scrollInsets.applied[id] ?? .init()
        guard old != next else { continue }
        let position =
          scrollInsets.beforeWindowChange.removeValue(forKey: id) ?? positions[id] ?? .init(scroll)
        let offset = position.offset
        scrollInsets.applied[id] = next == .init() ? nil : next
        next.replace(old, on: scroll)
        guard next.content != old.content || padding != old.padding else { continue }
        let floatingY = next.keyboard && !old.keyboard ? takeFloatingSearch(id, scroll) : nil
        let searchY =
          terms.keyboard.bottom > 0 && content.bottom > old.content.bottom
          ? takeSearchOrigin(self, id, scroll) ?? floatingY : nil
        // Leave a live pull or momentum with UIKit, including elastic offsets.
        guard !scroll.isTracking, !scroll.isDragging, !scroll.isDecelerating else { continue }
        let after = scroll.adjustedContentInset
        // Moving clearance into the document shifts every row. Keep the
        // reading position independent of that shift on both axes.
        func resolve(_ value: CGFloat, _ start: Bool, _ end: Bool, _ low: CGFloat, _ high: CGFloat)
          -> CGFloat
        {
          if start { return low }
          if end { return max(low, high) }
          return max(low, min(high, value))
        }
        let origin = position.bottom ? searchY : nil
        let restored = CGPoint(
          x: resolve(
            offset.x + (padding.left - old.padding.left), position.left, position.right,
            -after.left, scroll.contentSize.width + after.right - scroll.bounds.width),
          y: resolve(
            (origin ?? offset.y) + (padding.top - old.padding.top), position.top,
            position.bottom && origin == nil,
            -after.top, scroll.contentSize.height + after.bottom - scroll.bounds.height))
        if restored != scroll.contentOffset { scroll.contentOffset = restored }
      }
      if owner == nil { scrollInsets.mounted.removeAll(keepingCapacity: true) }
    }
    func applyScrollInsets(
      cover: Bool, barChanges: [UInt32], positions: [UInt32: ViewportScrollInsets.Position] = [:]
    ) {
      // A cover viewport owns safe-area placement even on hosts that also
      // report scroll terms. Avoid applying UIKit's automatic inset twice.
      if usesScrollTerms(self) && !cover && !scrollInsets.cover {
        applyReportedInsets(positions)
        return
      }
      var affected = Set(scrollInsets.mounted.keys)
      if cover != scrollInsets.cover {
        for (route, ids) in scrollInsets.scrolls where !hasScrollInsetBar(route) {
          affected.formUnion(ids)
        }
      }
      for route in barChanges where cover || scrollInsets.cover {
        if let ids = scrollInsets.scrolls[route] { affected.formUnion(ids) }
      }
      for id in affected {
        guard let scroll = views[id] as? UIScrollView, !(scroll is UITextView),
          let route = scrollInsets.routes[id]
        else {
          continue
        }
        let nestedHorizontal = isNestedHorizontalScroll(scroll)
        let never = nestedHorizontal || (cover && !hasScrollInsetBar(route))
        let policy: UIScrollView.ContentInsetAdjustmentBehavior = never ? .never : .automatic
        let created = scrollInsets.mounted[id] == true
        if created || scroll.contentInsetAdjustmentBehavior != policy {
          let previous = scroll.contentOffset
          scroll.contentInsetAdjustmentBehavior = policy
          if !created && policy == .automatic {
            // UIKit changes the inset basis while keeping the raw offset.
            let own = scroll.contentInset
            let adjusted = scroll.adjustedContentInset
            let offset = CGPoint(
              x: previous.x + own.left - adjusted.left,
              y: previous.y + own.top - adjusted.top)
            if scroll.contentOffset != offset {
              scroll.contentOffset = offset
              #if DEVELOPMENT
                operationWork["scroll-origin-writes", default: 0] += 1
              #endif
            }
          }
          #if DEVELOPMENT
            operationWork["scroll-inset-writes", default: 0] += 1
          #endif
        }
      }
      scrollInsets.mounted.removeAll(keepingCapacity: true)
      scrollInsets.cover = cover
      if usesScrollTerms(self)
        || (usesScrollPadding(self) && (cover || !scrollInsets.applied.isEmpty))
      {
        applyReportedInsets(positions)
      }
    }
    private func isNestedHorizontalScroll(_ scroll: UIScrollView) -> Bool {
      let horizontal =
        scroll.contentSize.width > scroll.bounds.width
        && scroll.contentSize.height <= scroll.bounds.height
      guard horizontal else { return false }
      var parent = scroll.superview
      while let view = parent, view !== self {
        if view is UIScrollView { return true }
        parent = view.superview
      }
      return false
    }
  }
#endif
extension SessionView {
  var viewportCover: Bool {
    session.map(exact_session_viewport_cover) ?? false
  }
  func fitViewport(cover: Bool) {
    var at: UIResponder? = self
    while let responder = at, !(responder is ScreenController) {
      at = responder.next
    }
    (at as? ScreenController)?.fitViewport(self, cover: cover)
  }

  func prepareOpeningViewport() -> String? {
    fitViewport(cover: viewportCover)
    prepareFoldHost(self)
    layoutIfNeeded()
    return reportViewport(publish: false)
  }

  func scheduleViewportUpdate() {
    #if SCROLL
      // UIKit can move an automatic scroll view before the settled window
      // sample arrives. Keep the first position of each padded document.
      if usesScrollPadding(self), !scrollInsets.applied.isEmpty,
        scrollInsets.beforeWindowChange.isEmpty, safeAreaInsets != viewportInsets
      {
        for (id, value) in scrollInsets.applied where value.padding != .zero {
          guard let scroll = views[id] as? UIScrollView,
            scroll.contentInsetAdjustmentBehavior == .automatic
          else { continue }
          scrollInsets.beforeWindowChange[id] = .init(scroll)
        }
      }
    #endif
    guard !viewportUpdatePending else { return }
    viewportUpdatePending = true
    DispatchQueue.main.async { [weak self] in
      guard let self else { return }
      self.window?.layoutIfNeeded()
      self.layoutIfNeeded()
      self.viewportUpdatePending = false
      #if SCROLL
        defer { self.scrollInsets.beforeWindowChange.removeAll(keepingCapacity: true) }
      #endif
      #if RESIDENT
        guard self.hostStarted, self.snapshot?.header.revision != 0 else { return }
      #endif
      if let error = self.reportViewport(publish: true) { self.refuse(error) }
    }
  }

  private func reportViewport(publish: Bool) -> String? {
    guard let session, window != nil else {
      return publish ? nil : "attach the session view to a window before opening"
    }
    // Flushing layout before reading view-local insets lets two rotations restore the held pair.
    let (size, insets) = (contentRect.size, safeAreaInsets)
    let font = Float(
      UIFont.preferredFont(forTextStyle: .body, compatibleWith: traitCollection).pointSize)
    guard size.width > 0, size.height > 0 else {
      return publish ? nil : "lay out a positive viewport before opening"
    }
    let scale = traitCollection.displayScale
    guard
      size != viewport || font != self.font || insets != viewportInsets || scale != viewportScale
        || foldSampleNeedsReport(self)
    else { return nil }
    let sample = ExactSafeAreaInsets(
      top: Float(insets.top), right: Float(insets.right),
      bottom: Float(insets.bottom), left: Float(insets.left))
    func send() -> Int32 {
      #if DEVELOPMENT
        operationWork["viewport-updates", default: 0] += 1
      #endif
      return sendViewportSample(self, session, size, font, sample)
    }
    let result = send()
    guard result >= 0 else { return sessionError() }
    viewport = size
    self.font = font
    viewportScale = scale
    viewportInsets = insets
    if publish && result > 0 { take() }
    if publish { refreshScrollTerms(self) }
    return nil
  }
}

// Default zero-cost viewport sample hooks when `FoldHost.swift` is not linked (`P9`).
// Plans that select fold/env/regions emit concrete `SessionView` overrides in `Links.swift`.
@inline(__always)
private func prepareFoldHost<T: UIView>(_: T) {}

@inline(__always)
private func foldSampleNeedsReport<T: UIView>(_: T) -> Bool { false }

@inline(__always)
private func sendViewportSample<T: UIView>(
  _ view: T,
  _ session: UnsafeMutableRawPointer,
  _ size: CGSize,
  _ font: Float,
  _ insets: ExactSafeAreaInsets
) -> Int32 {
  var sample = ExactViewportSample()
  sample.width = Float(size.width)
  sample.height = Float(size.height)
  sample.font = font
  sample.safe_area = insets
  sample.display_scale = Float(view.traitCollection.displayScale)
  sample.fold.cols = 1
  sample.fold.rows = 1
  return exact_session_resize_with_sample(session, &sample)
}

@inline(__always) func refreshScrollTerms<T: UIView>(_: T, within: UIView? = nil) {}
@inline(__always) private func usesScrollTerms<T: UIView>(_: T) -> Bool { false }
@inline(__always) private func scrollTermsHook<T: UIView>(
  _: T, _: UInt64, _: UInt32
) -> ExactScrollTerms? { nil }
@inline(__always) private func takeSearchOrigin<T: UIView>(
  _: T, _: UInt32, _: UIScrollView
) -> CGFloat? { nil }
@inline(__always) private func setHeaderCredit<T: UIScrollView>(_: T, _: CGFloat) {}
@inline(__always) func usesScrollPadding<T: UIView>(_: T) -> Bool { false }
@inline(__always) private func scrollPaddingHook<T: UIView>(
  _: T, _: UInt64, _: UInt32
) -> ExactScrollClearance? { nil }
