import UIKit

#if SCROLL && VIEWPORT
  struct ViewportScrollInsets {
    var cover = false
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
    mutating func remove(_ id: UInt32) {
      if let route = routes.removeValue(forKey: id) { unlink(id, from: route) }
      mounted.removeValue(forKey: id)
    }
    private mutating func unlink(_ id: UInt32, from route: UInt32?) {
      scrolls[route]?.remove(id)
      if scrolls[route]?.isEmpty == true { scrolls.removeValue(forKey: route) }
    }
  }
  extension SessionView {
    func locateScrollInset(_ id: UInt32, under parent: UIView) {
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
    func applyScrollInsets(cover: Bool, barChanges: [UInt32]) {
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
        guard let scroll = views[id] as? UIScrollView, let route = scrollInsets.routes[id] else {
          continue
        }
        let nestedHorizontal = isNestedHorizontalScroll(scroll)
        let never =
          nestedHorizontal
          || (cover && !hasScrollInsetBar(route)
            && !seeded("measure-caltrain-home-automatic-insets"))
          || seeded("viewport-never-insets")
        let policy: UIScrollView.ContentInsetAdjustmentBehavior = never ? .never : .automatic
        let created = scrollInsets.mounted[id] == true
        if created || scroll.contentInsetAdjustmentBehavior != policy {
          let previous = scroll.contentOffset
          scroll.contentInsetAdjustmentBehavior = policy
          if !created && policy == .automatic && !seeded("viewport-loses-scroll-origin") {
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
            if seeded("scroll-inset-extra-write") {
              scroll.contentInsetAdjustmentBehavior = policy
              operationWork["scroll-inset-writes", default: 0] += 1
            }
          #endif
        }
      }
      scrollInsets.mounted.removeAll(keepingCapacity: true)
      scrollInsets.cover = cover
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
    let cover = session.map(exact_session_viewport_cover) ?? false
    return seeded("viewport-cover") ? !cover : cover
  }
  func fitViewport(cover: Bool) {
    var at: UIResponder? = self
    while let responder = at, !(responder is ScreenController) {
      at = responder.next
    }
    (at as? ScreenController)?.fitViewport(self, cover: cover)
  }

  func prepareOpeningViewport() -> String? {
    if seeded("viewport-stale-open"), snapshot?.header.revision != 0 { return nil }
    fitViewport(cover: viewportCover)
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
    guard size != viewport || font != self.font || insets != viewportInsets else { return nil }
    var sent = seeded("safe-area-zero") ? UIEdgeInsets.zero : insets
    #if DEVELOPMENT
      if seeded("safe-area-invalid"), !publish { sent.top = -1 }
      if seeded("safe-area-mixed-rotation"), publish,
        (size.width > size.height) != (viewport.width > viewport.height)
      {
        sent = viewportInsets
      }
    #endif
    let sample = ExactSafeAreaInsets(
      top: Float(sent.top), right: Float(sent.right),
      bottom: Float(sent.bottom), left: Float(sent.left))
    func send() -> Int32 {
      #if DEVELOPMENT
        operationWork["viewport-updates", default: 0] += 1
      #endif
      return exact_session_resize_with_insets(
        session, Float(size.width), Float(size.height), font, sample
      )
    }
    let result = send()
    #if DEVELOPMENT
      if seeded("safe-area-duplicate") && result > 0 {
        _ = send()
      }
    #endif
    guard result >= 0 else { return sessionError() }
    viewport = size
    self.font = font
    viewportInsets = insets
    if publish && result > 0 { take() }
    return nil
  }
}
