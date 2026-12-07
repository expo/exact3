import UIKit

// Each scroller reports its newest offset at most once per run-loop wait (LLP 1172.005 E6).
// The core posts the observation. The companion drains posted input and applies a current report directly.
// The engine decides the list window and edges. UIKit keeps scrolling, deceleration and rubber-banding.
struct ScrollReport {
  weak var view: UIScrollView?
  let session: UInt64, publicationGeneration: UInt32, target: ExactSceneTarget
  let offset: Double, interactive: Bool
}
final class ScrollReports {
  var pending: [UInt32: ScrollReport] = [:], observer: CFRunLoopObserver?
  var quiet: [UInt32: (revision: UInt64, bounds: CGSize, lo: Double, hi: Double)] = [:]
  var skipped = Set<UInt32>(), scrollingToTop = Set<UInt32>(), settle = Set<UInt32>()
  #if OBSERVATION || ACCEPTANCE
    var posted = 0
  #endif
  func cancel() {
    observer.map(CFRunLoopObserverInvalidate)
    (observer, pending) = (nil, [:])
  }
}
/// A scroll view's offset and largest offset along its main axis, insets included.
func mainAxis(_ s: UIScrollView) -> (offset: Double, maximum: Double, across: Bool) {
  let i = s.adjustedContentInset
  let across = s.contentSize.width > s.bounds.width && s.contentSize.height <= s.bounds.height
  let (offset, extent, port) =
    across
    ? (s.contentOffset.x + i.left, s.contentSize.width + i.left + i.right, s.bounds.width)
    : (s.contentOffset.y + i.top, s.contentSize.height + i.top + i.bottom, s.bounds.height)
  return (Double(offset), Double(max(0, extent - port)), across)
}
extension SessionView: UIScrollViewDelegate {
  func resetRecycledScroll(_ id: UInt32, _ view: UIView) {
    guard let scroll = view as? UIScrollView else { return }
    let delegate = scroll.delegate
    scroll.delegate = nil
    scroll.panGestureRecognizer.isEnabled = false
    if #available(iOS 17.4, *) { scroll.stopScrollingAndZooming() }
    scroll.setContentOffset(.zero, animated: false)
    scroll.panGestureRecognizer.isEnabled = true
    scroll.delegate = delegate
    reports.pending.removeValue(forKey: id)
  }
  func scrollViewDidScroll(_ scroll: UIScrollView) {
    let id = UInt32(clamping: scroll.tag)
    let active = scroll.isTracking || scroll.isDragging || scroll.isDecelerating
    enqueueScroll(scroll, allowQuiet: active || reports.scrollingToTop.contains(id))
  }
  func scrollViewShouldScrollToTop(_ scroll: UIScrollView) -> Bool {
    reports.scrollingToTop.insert(UInt32(clamping: scroll.tag))
    return true
  }
  func scrollViewDidScrollToTop(_ scroll: UIScrollView) {
    reports.scrollingToTop.remove(UInt32(clamping: scroll.tag))
    flushSkipped(scroll)
  }
  func scrollViewDidEndDragging(_ scroll: UIScrollView, willDecelerate decelerate: Bool) {
    if !decelerate { flushSkipped(scroll) }
  }
  func scrollViewDidEndDecelerating(_ scroll: UIScrollView) { flushSkipped(scroll) }
  private func flushSkipped(_ scroll: UIScrollView) {
    let id = UInt32(clamping: scroll.tag)
    if (reports.skipped.remove(id) != nil) || (reports.settle.remove(id) != nil) {
      enqueueScroll(scroll, allowQuiet: false)
    }
  }
  func enqueueReorderAutoScroll(_ scroll: UIScrollView, interactive: Bool) {
    enqueueScroll(scroll, allowQuiet: interactive)
  }
  private func enqueueScroll(_ scroll: UIScrollView, allowQuiet: Bool) {
    let id = UInt32(clamping: scroll.tag)
    guard views[id] === scroll, let snapshot, let node = snapshot.node(id) else { return }
    let (header, offset) = (snapshot.header, mainAxis(scroll).offset)
    if allowQuiet, let session {
      var q = reports.quiet[id]
      if q?.revision != header.revision || q?.bounds != scroll.bounds.size {
        var (lo, hi) = (0.0, 0.0)
        let ok = exact_session_scroll_quiet(session, id, &lo, &hi)
        q = (header.revision, scroll.bounds.size, ok ? lo : 1, ok ? hi : -1)
        reports.quiet[id] = q
      }
      if let q, offset >= q.lo && offset <= q.hi {
        reports.skipped.insert(id)
        return
      }
    }
    reports.skipped.remove(id)
    if allowQuiet { reports.settle.insert(id) } else { reports.settle.remove(id) }
    reports.pending[id] = ScrollReport(
      view: scroll, session: header.session, publicationGeneration: header.generation,
      target: ExactSceneTarget(revision: header.revision, node: id, generation: node.generation),
      offset: offset, interactive: allowQuiet)
    guard reports.observer == nil else { return }
    let observer = CFRunLoopObserverCreateWithHandler(
      nil, CFRunLoopActivity.beforeWaiting.rawValue, false, 1_000_000
    ) { [weak self] _, _ in self?.flushReports() }
    reports.observer = observer
    CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
  }
  func flushReports() {
    let pending = reports.pending
    reports.cancel()
    guard let session = session else { return }
    var sent = false
    // Reports go in the scene's order, which is every engine's. An id says which node
    // reported and never which reported first; one no longer shown follows the rest.
    let scene = pending.count < 2 ? nil : snapshot
    let placed = pending.map { (scene?.place($0.key) ?? Int.max, $0.key, $0.value) }
    for (_, id, report) in placed.sorted(by: { $0.0 < $1.0 }) {
      guard let scroll = report.view,
        views[id] === scroll || seeded("scroll-ignores-replaced-view")
      else { continue }
      var target = report.target
      #if DEVELOPMENT
        if seeded("scroll-restamps-target"), let snapshot = snapshot {
          target.revision = snapshot.header.revision
        }
        if seeded("reports-only-at-end"), report.offset < mainAxis(scroll).maximum - 0.5 {
          continue
        }
        if seeded("reports-reset-offset") {
          _ = postScroll(session, report.session, report.publicationGeneration, &target, 0)
        }
      #endif
      sent = true
      exact_session_scroll_interactive(session, report.interactive)
      if !postScroll(session, report.session, report.publicationGeneration, &target, report.offset)
      {
        refuse(sessionError())
      }
    }
    exact_session_scroll_interactive(session, false)
    if sent { take() }
  }
  func resetRenewedViews(_ touched: Set<UInt32>) {
    guard let session else { return }
    var ids: [UInt32] = []
    withUnsafeMutablePointer(to: &ids) { ptr in
      exact_session_take_renewed(session, ptr) {
        $0?.assumingMemoryBound(to: [UInt32].self).pointee.append($1)
      }
    }
    for id in ids {
      if let s = views[id] as? UIScrollView, s.contentOffset != .zero {
        (s.delegate, s.contentOffset) = (nil, .zero)
        s.delegate = self
      }
      #if IMAGES
        if touched.contains(id) { (views[id] as? SceneImageView)?.renewed = true }
      #endif
    }
  }
  private func postScroll(
    _ session: UnsafeMutableRawPointer, _ identity: UInt64, _ publicationGeneration: UInt32,
    _ target: inout ExactSceneTarget, _ offset: Double
  ) -> Bool {
    #if OBSERVATION || ACCEPTANCE
      reports.posted += 1
    #endif
    #if RESIDENT
      if argument("--host-seed") != "uses-core-scroll-target" {
        return exact_host_scrolled(session, identity, publicationGeneration, &target, offset)
      }
    #elseif IMAGE_REPORTS
      if !seeded("uses-core-scroll-target") {
        return exact_images_scrolled(session, identity, &target, offset)
      }
    #endif
    return exact_session_scrolled(session, identity, publicationGeneration, &target, offset)
  }
}
