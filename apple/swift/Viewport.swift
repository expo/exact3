import UIKit

#if SCROLL && VIEWPORT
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
      var leadingCredit = CGPoint.zero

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
    // A nil route names scrolls directly in the window's viewport.
    var routes: [UInt32: UInt32?] = [:]
    var scrolls: [UInt32?: Set<UInt32>] = [:]
    var mounted: [UInt32: Bool] = [:]  // true for the first policy assignment
    mutating func locate(_ id: UInt32, route: UInt32?) {
      let previous = routes[id]
      guard previous != .some(route) else { return }
      routes[id] = .some(route)
      if let previous { unlink(id, from: previous) }
      scrolls[route, default: []].insert(id)
      if mounted[id] == nil { mounted[id] = previous == nil }
    }
    mutating func remove(_ id: UInt32) -> Contribution? {
      if let route = routes.removeValue(forKey: id) { unlink(id, from: route) }
      mounted.removeValue(forKey: id)
      return applied.removeValue(forKey: id)
    }
    private mutating func unlink(_ id: UInt32, from route: UInt32?) {
      scrolls[route]?.remove(id)
      if scrolls[route]?.isEmpty == true { scrolls.removeValue(forKey: route) }
    }
  }
  extension SessionView {
    func retireScrollInset(_ id: UInt32, _ view: UIView?, keepingDisplay: Bool) {
      if let old = scrollInsets.remove(id), !keepingDisplay, let scroll = view as? UIScrollView {
        ViewportScrollInsets.Contribution().replace(old, on: scroll)
      }
    }
    func locateScrollInset(_ id: UInt32, under parent: UIView) {
      if views[id] is UITextView { return }
      var route: UInt32?
      #if NAV_CHROME
        var ancestor: UIView? = parent
        while let view = ancestor, view !== self {
          if let content = view as? SceneContent {
            route = UInt32(exactly: content.tag)
            break
          }
          ancestor = view.superview
        }
      #endif
      scrollInsets.locate(id, route: route)
    }
    private func hasScrollInsetBar(_ route: UInt32?) -> Bool {
      #if NAV_CHROME
        if let route, let bar = chrome(route) { return bar.bar != 2 }
      #endif
      return false
    }
    // Apply the change in our contribution, retaining the scroll view's own
    // content and indicator insets. Keep a scrolled reader on the same row.
    func applyReportedInsets(_ positions: [UInt32: ViewportScrollInsets.Position] = [:]) {
      guard let revision = snapshot?.header.revision, revision != 0 else { return }
      // The keyboard guide is measured in the host. An auto-fit session may
      // already end above the host bottom before Core clears the port.
      let hostGap = Float(max(0, (superview?.bounds.maxY ?? frame.maxY) - frame.maxY))
      for id in scrollInsets.routes.keys {
        guard let scroll = views[id] as? UIScrollView, !(scroll is UITextView) else { continue }
        let reported = scrollTermsHook(self, revision, id)
        if usesScrollTerms(self) && reported == nil { continue }
        let terms = reported ?? ExactScrollTerms()
        let overlap = terms.overlap
        let bottom = max(overlap.bottom, terms.keyboard.bottom - hostGap - terms.reach.bottom)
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
        var leading = CGPoint.zero
        if usesScrollPadding(self) {
          guard let paid = scrollPaddingHook(self, revision, id) else { continue }
          // Document padding already moves the rows. Credit it only against
          // the matching safe area, leaving indicators and refresh space intact.
          func credit(_ value: Float, _ overlap: Float, _ native: CGFloat) -> CGFloat {
            min(CGFloat(value), max(CGFloat(overlap), native))
          }
          leading.y = credit(paid.top, overlap.top, native.top)
          leading.x = credit(paid.left, overlap.left, native.left)
          content.top -= leading.y
          content.left -= leading.x
          content.bottom -= credit(paid.bottom, overlap.bottom, native.bottom)
          content.right -= credit(paid.right, overlap.right, native.right)
        }
        let indicators =
          scroll.automaticallyAdjustsScrollIndicatorInsets
          ? remainder(safe.top, safe.left, safe.bottom, safe.right)
          : remainder(0, 0, 0, 0)
        let next = ViewportScrollInsets.Contribution(
          content: content, indicators: indicators, leadingCredit: leading)
        let old = scrollInsets.applied[id] ?? .init()
        guard old != next else { continue }
        let position = positions[id] ?? .init(scroll)
        let offset = position.offset
        scrollInsets.applied[id] = next == .init() ? nil : next
        next.replace(old, on: scroll)
        guard next.content != old.content || leading != old.leadingCredit else { continue }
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
        let restored = CGPoint(
          x: resolve(
            offset.x + (leading.x - old.leadingCredit.x), position.left, position.right,
            -after.left, scroll.contentSize.width + after.right - scroll.bounds.width),
          y: resolve(
            offset.y + (leading.y - old.leadingCredit.y), position.top, position.bottom,
            -after.top, scroll.contentSize.height + after.bottom - scroll.bounds.height))
        if restored != scroll.contentOffset { scroll.contentOffset = restored }
      }
      scrollInsets.mounted.removeAll(keepingCapacity: true)
    }
    func applyScrollInsets(
      cover: Bool, barChanges: [UInt32], positions: [UInt32: ViewportScrollInsets.Position] = [:]
    ) {
      if usesScrollTerms(self) {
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
      if usesScrollPadding(self) && (cover || !scrollInsets.applied.isEmpty) {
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
    guard !viewportUpdatePending else { return }
    viewportUpdatePending = true
    DispatchQueue.main.async { [weak self] in
      guard let self else { return }
      self.window?.layoutIfNeeded()
      self.layoutIfNeeded()
      self.viewportUpdatePending = false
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
    if size == viewport && font == self.font && insets == viewportInsets
      && foldSampleNeedsReport(self)
    {
      // Force the exact seed_patches anchor below to run when fold/region state changed at fixed size.
      return reportFoldSample(
        session: session, size: size, font: font, insets: insets, publish: publish)
    }
    guard size != viewport || font != self.font || insets != viewportInsets else { return nil }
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
    viewportInsets = insets
    if publish && result > 0 { take() }
    if publish { refreshScrollTerms(self) }
    return nil
  }

  private func reportFoldSample(
    session: UnsafeMutableRawPointer,
    size: CGSize,
    font: Float,
    insets: UIEdgeInsets,
    publish: Bool
  ) -> String? {
    let sample = ExactSafeAreaInsets(
      top: Float(insets.top), right: Float(insets.right),
      bottom: Float(insets.bottom), left: Float(insets.left))
    let result = sendViewportSample(self, session, size, font, sample)
    guard result >= 0 else { return sessionError() }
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
  _: T,
  _ session: UnsafeMutableRawPointer,
  _ size: CGSize,
  _ font: Float,
  _ insets: ExactSafeAreaInsets
) -> Int32 {
  exact_session_resize_with_insets(session, Float(size.width), Float(size.height), font, insets)
}

@inline(__always) func refreshScrollTerms<T: UIView>(_: T) {}
@inline(__always) private func usesScrollTerms<T: UIView>(_: T) -> Bool { false }
@inline(__always) private func scrollTermsHook<T: UIView>(
  _: T, _: UInt64, _: UInt32
) -> ExactScrollTerms? { nil }
@inline(__always) func usesScrollPadding<T: UIView>(_: T) -> Bool { false }
@inline(__always) private func scrollPaddingHook<T: UIView>(
  _: T, _: UInt64, _: UInt32
) -> ExactSafeAreaInsets? { nil }
