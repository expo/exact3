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
  var lastOffset: [UInt32: Double] = [:]
  var skipped = Set<UInt32>(), scrollingToTop = Set<UInt32>(), settle = Set<UInt32>()
  var settleWork: [UInt32: DispatchWorkItem] = [:]
  #if OBSERVATION || ACCEPTANCE
    var posted = 0
  #endif
  func cancel() {
    observer.map(CFRunLoopObserverInvalidate)
    for work in settleWork.values { work.cancel() }
    (observer, pending, settleWork) = (nil, [:], [:])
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
    if active { setRowRasterScrollerActive(self, id, true) }
    checkRowRasterPendingScroll(self, scroll)
    rebalanceImagePriorities(self)
    enqueueScroll(
      scroll, allowQuiet: true, interactive: active || reports.scrollingToTop.contains(id))
  }
  func scrollViewDidEndScrollingAnimation(_ scroll: UIScrollView) {
    setRowRasterScrollerActive(self, UInt32(clamping: scroll.tag), false)
    flushSkipped(scroll)
  }
  func scrollViewShouldScrollToTop(_ scroll: UIScrollView) -> Bool {
    reports.scrollingToTop.insert(UInt32(clamping: scroll.tag))
    return true
  }
  func scrollViewDidScrollToTop(_ scroll: UIScrollView) {
    let id = UInt32(clamping: scroll.tag)
    reports.scrollingToTop.remove(id)
    setRowRasterScrollerActive(self, id, false)
    flushSkipped(scroll)
  }
  func scrollViewDidEndDragging(_ scroll: UIScrollView, willDecelerate decelerate: Bool) {
    if !decelerate {
      setRowRasterScrollerActive(self, UInt32(clamping: scroll.tag), false)
      flushSkipped(scroll)
    }
  }
  func scrollViewDidEndDecelerating(_ scroll: UIScrollView) {
    setRowRasterScrollerActive(self, UInt32(clamping: scroll.tag), false)
    flushSkipped(scroll)
  }
  private func flushSkipped(_ scroll: UIScrollView) {
    let id = UInt32(clamping: scroll.tag)
    reports.settleWork.removeValue(forKey: id)?.cancel()
    setRowRasterScrollerActive(self, id, false)
    if (reports.skipped.remove(id) != nil) || (reports.settle.remove(id) != nil) {
      enqueueScroll(scroll, allowQuiet: false, interactive: false)
    }
  }
  func enqueueReorderAutoScroll(_ scroll: UIScrollView, interactive: Bool) {
    enqueueScroll(scroll, allowQuiet: interactive, interactive: interactive)
  }
  private func scheduleProgrammaticSettle(_ id: UInt32, _ scroll: UIScrollView) {
    // Only schedule one settle timer per idle period; resetting on every 120 Hz scroll
    // tick allocates a DispatchWorkItem + GCD timer 120×/s (~2.7% main CPU).
    guard reports.settleWork[id] == nil else { return }
    let target = mainAxis(scroll).offset
    let item = DispatchWorkItem { [weak self, weak scroll] in
      guard let self, let scroll else { return }
      self.reports.settleWork.removeValue(forKey: id)
      if abs(mainAxis(scroll).offset - target) > 0.5 {
        self.scheduleProgrammaticSettle(id, scroll)
      } else {
        self.flushSkipped(scroll)
      }
    }
    reports.settleWork[id] = item
    DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(120), execute: item)
  }
  private func enqueueScroll(_ scroll: UIScrollView, allowQuiet: Bool, interactive: Bool) {
    let id = UInt32(clamping: scroll.tag)
    guard views[id] === scroll, let snapshot, let node = snapshot.node(id) else { return }
    let (header, axis) = (snapshot.header, mainAxis(scroll))
    let offset = axis.offset
    let port = Double(axis.across ? scroll.bounds.width : scroll.bounds.height)
    let delta = reports.lastOffset[id].map { offset - $0 } ?? 0
    if allowQuiet, let session {
      var q = reports.quiet[id]
      if q?.revision != header.revision || q?.bounds != scroll.bounds.size {
        var (lo, hi) = (0.0, 0.0)
        let ok = exact_session_scroll_quiet(session, id, &lo, &hi)
        q = (header.revision, scroll.bounds.size, ok ? lo : 1, ok ? hi : -1)
        reports.quiet[id] = q
      }
      let lead = abs(delta) > 40 ? delta * (abs(delta) > port * 0.25 ? 4.5 : 2.0) : 0
      let projected = offset + lead
      if let q, offset >= q.lo && offset <= q.hi && projected >= q.lo && projected <= q.hi {
        reports.lastOffset[id] = offset
        reports.pending.removeValue(forKey: id)
        reports.skipped.insert(id)
        if !interactive { scheduleProgrammaticSettle(id, scroll) }
        return
      }
    }
    reports.lastOffset[id] = offset
    let rawLead = abs(delta) > 120 && abs(delta) < port * 2.8 ? delta * 1.15 : 0
    let clampedLead = max(-port * 0.85, min(port * 0.85, rawLead))
    let reportOffset = allowQuiet ? max(0, min(axis.maximum, offset + clampedLead)) : offset
    reports.settleWork.removeValue(forKey: id)?.cancel()
    reports.skipped.remove(id)
    if interactive || abs(clampedLead) > 0.5 {
      reports.settle.insert(id)
      if !interactive { scheduleProgrammaticSettle(id, scroll) }
    } else {
      reports.settle.remove(id)
    }
    reports.pending[id] = ScrollReport(
      view: scroll, session: header.session, publicationGeneration: header.generation,
      target: ExactSceneTarget(revision: header.revision, node: id, generation: node.generation),
      offset: reportOffset, interactive: interactive)
    // Immediate worker dispatch on teleports OR active scrolling (> 60 pt/frame):
    // wakes the worker immediately instead of waiting for CFRunLoop beforeWaiting.
    if abs(delta) > 60 {
      flushReports()
      return
    }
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
      guard let scroll = report.view, views[id] === scroll else { continue }
      var target = report.target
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
      return exact_host_scrolled(session, identity, publicationGeneration, &target, offset)
    #elseif IMAGE_REPORTS
      return exact_images_scrolled(session, identity, &target, offset)
    #else
      return exact_session_scrolled(session, identity, publicationGeneration, &target, offset)
    #endif
  }
}
@inline(__always)
private func setRowRasterScrolling<T: UIView>(_: T, _: Bool) {}
@inline(__always)
private func setRowRasterScrollerActive<T: UIView>(_: T, _: UInt32, _: Bool) {}
@inline(__always)
private func checkRowRasterPendingScroll<T: UIView>(_: T, _: UIScrollView) {}
@inline(__always)
private func rebalanceImagePriorities<T: UIView>(_: T) {}
