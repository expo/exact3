import UIKit

// Each scroller reports its newest offset at most once per run-loop wait (LLP 1172.005 E6).
// The core posts the observation. The companion drains posted input and applies a current report directly.
// The engine decides the list window and edges. UIKit keeps scrolling, deceleration and rubber-banding.
struct ScrollReport {
  weak var view: UIScrollView?
  let session: UInt64
  let publicationGeneration: UInt32
  let target: ExactSceneTarget
  let offset: Double
}

final class ScrollReports {
  var pending: [UInt32: ScrollReport] = [:]
  var observer: CFRunLoopObserver?
  #if OBSERVATION || ACCEPTANCE
    var posted = 0
  #endif

  func cancel() {
    if let observer = observer { CFRunLoopObserverInvalidate(observer) }
    observer = nil
    pending.removeAll()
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
    guard views[id] === scroll, let snapshot = snapshot, let node = snapshot.node(id) else {
      return
    }
    let header = snapshot.header
    let target = ExactSceneTarget(revision: header.revision, node: id, generation: node.generation)
    reports.pending[id] = ScrollReport(
      view: scroll, session: header.session, publicationGeneration: header.generation,
      target: target,
      offset: mainAxis(scroll).offset)
    guard reports.observer == nil else { return }
    let observer = CFRunLoopObserverCreateWithHandler(
      nil, CFRunLoopActivity.beforeWaiting.rawValue, false, CFIndex.max - 2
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
      let offset = report.offset
      sent = true
      if !postScroll(session, report.session, report.publicationGeneration, &target, offset) {
        refuse(sessionError())
      }
    }
    if sent { take() }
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
