private final class StripScroll: UIScrollView {
  var horizontalMoves: [CGFloat] = []
  override var contentOffset: CGPoint {
    didSet {
      if contentOffset.x != oldValue.x { horizontalMoves.append(contentOffset.x) }
    }
  }
  var simulateDrag = false
  override var isDragging: Bool { simulateDrag || super.isDragging }
}

extension FoldHostProbeMain {
  static func nestedStrip(_ parent: UIScrollView, controller: UIViewController) {
    let host = SessionView(frame: parent.bounds)
    host.snapshot?.header.revision = 9
    let width = parent.bounds.width
    let strip = StripScroll(frame: CGRect(x: 0, y: parent.bounds.minY, width: width, height: 48))
    parent.addSubview(strip)
    defer { strip.removeFromSuperview() }
    strip.contentSize = CGSize(width: width + 256, height: 48)
    host.views[11] = strip
    host.locateScrollInset(11, under: parent)
    let parentInset = parent.adjustedContentInset
    let band = parent.safeAreaInsets.right
    check(band >= 84 && parentInset.right == 0, "expected an unpaid right band")
    func sample(_ cover: Bool, _ right: CGFloat, _ reason: String) {
      host.applyScrollInsets(cover: cover, barChanges: [])
      strip.layoutIfNeeded()
      check(
        strip.adjustedContentInset.right == right,
        "\(reason): expected \(right), got \(strip.adjustedContentInset.right)")
      check(
        strip.contentInsetAdjustmentBehavior == (cover ? .never : .automatic),
        "\(reason): unexpected adjustment policy")
      check(parent.adjustedContentInset == parentInset, "nested strip changed its parent")
      check(
        strip.adjustedContentInset.top == 0 && strip.adjustedContentInset.bottom == 0,
        "the strip consumed a vertical inset")
      check(
        strip.contentInset == .zero && strip.verticalScrollIndicatorInsets == .zero,
        "the host wrote an extra inset")
      check(
        strip.automaticallyAdjustsScrollIndicatorInsets
          && strip.horizontalScrollIndicatorInsets == .zero,
        "nested strip changed the native indicator")
    }
    sample(false, band, "mounted strip")
    strip.frame.size.width = width - band
    sample(false, 0, "inside the safe area")
    strip.frame.size.width = width
    sample(false, band, "full width again")
    strip.setContentOffset(CGPoint(x: 90, y: 0), animated: false)
    sample(true, 0, "cover")
    sample(false, band, "return from cover")
    check(strip.contentOffset.x == 90, "returning to automatic adjustment moved the reader")
    strip.contentSize.width = width
    sample(false, 0, "exact fit")
    strip.contentSize.width += 256
    sample(false, band, "late overflow")
    strip.setContentOffset(CGPoint(x: 256 + band, y: 0), animated: false)
    sample(true, 0, "end to cover")
    check(strip.contentOffset.x == 256, "cover did not keep the last card visible")
    sample(false, band, "end from cover")
    check(strip.contentOffset.x == 256 + band, "the last card moved under the right band on return")
    host.terms.overlap.right = Float(band)
    host.applyScrollInsets(cover: true, barChanges: [])
    strip.layoutIfNeeded()
    check(
      strip.adjustedContentInset.right == band && strip.contentOffset.x == 256 + band,
      "cover lost the reported end clearance")
    strip.horizontalMoves.removeAll()
    sample(false, band, "return with reported clearance")
    check(
      strip.horizontalMoves.isEmpty,
      "reported clearance moved the reader through \(strip.horizontalMoves)")
    check(strip.contentOffset.x == 256 + band, "the same clearance was applied twice")
    strip.contentSize.width = width
    host.applyScrollInsets(cover: false, barChanges: [])
    strip.layoutIfNeeded()
    check(strip.adjustedContentInset.right == band, "exact fit lost reported clearance")
    strip.contentSize.width += 256
    sample(false, band, "overflow with reported clearance")
    host.terms.overlap.right = 0
    host.applyScrollInsets(cover: true, barChanges: [])
    strip.setContentOffset(CGPoint(x: 256, y: 0), animated: false)
    strip.simulateDrag = true
    sample(false, band, "return during a drag")
    check(strip.contentOffset.x == 256, "release of the safe area moved a live drag")
    strip.simulateDrag = false
    host.retireScrollInset(11, strip, keepingDisplay: false)
    host.views[12] = host.views.removeValue(forKey: 11)
    host.reportsTerms = false
    host.locateScrollInset(12, under: parent)
    sample(false, band, "reused without scroll reports")
    sample(true, 0, "cover before growth")
    strip.setContentOffset(CGPoint(x: 256, y: 0), animated: false)
    let previous = ViewportScrollInsets.Position(strip)
    strip.contentSize.width += 44
    host.applyScrollInsets(cover: false, barChanges: [], positions: [12: previous])
    strip.layoutIfNeeded()
    check(strip.contentOffset.x == 300 + band, "simultaneous growth lost the last card")
    sample(true, 0, "cover before shrink")
    strip.setContentOffset(CGPoint(x: 200, y: 0), animated: false)
    let interior = ViewportScrollInsets.Position(strip)
    strip.contentSize.width = width + 40
    strip.horizontalMoves.removeAll()
    host.applyScrollInsets(cover: false, barChanges: [], positions: [12: interior])
    strip.layoutIfNeeded()
    check(
      strip.contentOffset.x == 40 + band && strip.horizontalMoves.allSatisfy { $0 <= 40 + band },
      "shrink wrote beyond the new end: \(strip.horizontalMoves)")
    strip.contentSize.width = width + 300
    let old = controller.additionalSafeAreaInsets
    defer {
      controller.additionalSafeAreaInsets = old
      parent.window?.layoutIfNeeded()
    }
    controller.additionalSafeAreaInsets.left = 44
    parent.window?.layoutIfNeeded()
    strip.layoutIfNeeded()
    let left = strip.safeAreaInsets.left
    check(left >= 44 && strip.adjustedContentInset.left == left, "missing leading clearance")
    host.applyScrollInsets(cover: true, barChanges: [])
    strip.setContentOffset(CGPoint(x: 90, y: 0), animated: false)
    host.applyScrollInsets(cover: false, barChanges: [])
    strip.layoutIfNeeded()
    check(
      strip.adjustedContentInset.left == left && strip.contentOffset.x + left == 90,
      "return moved the reading position relative to the leading edge")
    host.reportsTerms = true
    host.terms.overlap.right = Float(band)
    host.applyScrollInsets(cover: true, barChanges: [])
    strip.setContentOffset(CGPoint(x: 90, y: 0), animated: false)
    strip.horizontalMoves.removeAll()
    sample(false, band, "both edges change")
    check(
      strip.horizontalMoves == [90 - left],
      "the reported right edge disturbed the leading origin: \(strip.horizontalMoves)")
  }
}

private final class MovingList: UIScrollView {
  var policyWrites = 0
  var originChanges = 0
  override var contentInsetAdjustmentBehavior: UIScrollView.ContentInsetAdjustmentBehavior {
    didSet { policyWrites += 1 }
  }
  override var contentOffset: CGPoint {
    didSet { if oldValue != contentOffset { originChanges += 1 } }
  }
}

extension SessionView {
  func chrome(_ route: UInt32) -> (bar: UInt8, mode: UInt8, scroll: UInt32)? {
    switch route {
    case 71: return (1, 2, 11)
    case 73: return (1, 0, 11)
    default: return nil
    }
  }
}

extension FoldHostProbeMain {
  static func movingScrollGroup() {
    let host = SessionView(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
    host.snapshot?.header.revision = 9
    host.terms.overlap.top = 64
    let clear = SceneContent(frame: host.bounds)
    let plain = SceneContent(frame: host.bounds)
    clear.tag = 71
    plain.tag = 72
    let opaque = SceneContent(frame: host.bounds)
    opaque.tag = 73
    host.addSubview(opaque)
    host.addSubview(clear)
    host.addSubview(plain)
    let group = UIView(frame: clear.bounds)
    let list = MovingList(frame: group.bounds)
    list.contentSize = CGSize(width: 390, height: 1800)
    group.addSubview(list)
    clear.addSubview(group)
    host.views[11] = list
    host.locateScrollInset(11, under: group)
    var distance: CGFloat = 0
    func inspect(_ owner: SceneContent?, _ label: String) {
      let overlay = owner === clear
      let route = owner.map { UInt32($0.tag) }
      print(
        "group route", label, host.scrollInsets.routes[11] as Any,
        list.contentInsetAdjustmentBehavior.rawValue, list.adjustedContentInset.top,
        list.contentOffset.y)
      check(
        list.contentOffset.y + list.adjustedContentInset.top == distance,
        label + " moved the reader relative to the leading edge")
      check(list.adjustedContentInset.top == (overlay ? 0 : 64), label + " used the wrong bar")
      check(
        list.contentInsetAdjustmentBehavior == (overlay || owner === opaque ? .automatic : .never),
        label + " kept the wrong adjustment policy")
      check(
        host.scrollInsets.routes[11] == .some(route)
          && host.scrollInsets.scrolls[route] == [11]
          && host.scrollInsets.scrolls.count == 1, label + " retained the old route")
    }
    host.applyScrollInsets(cover: true, barChanges: [])
    inspect(clear, "initial")
    distance = 135
    list.contentOffset.y = distance
    group.removeFromSuperview()
    host.applyScrollInsets(cover: true, barChanges: [])
    inspect(clear, "detached group")
    plain.addSubview(group)
    host.applyReportedInsets(within: plain)
    inspect(plain, "local move")
    check(host.scrollInsets.mounted[11] == nil, "scoped report left a pending move")
    clear.addSubview(group)
    host.applyScrollInsets(cover: true, barChanges: [])
    inspect(clear, "window move")
    distance = 30
    list.contentOffset.y = distance
    host.addSubview(group)
    host.applyScrollInsets(cover: true, barChanges: [])
    inspect(nil, "document")
    clear.addSubview(group)
    host.applyReportedInsets(within: clear)
    inspect(clear, "back from document")
    let writes = list.policyWrites
    opaque.addSubview(group)
    list.originChanges = 0
    host.applyReportedInsets(within: opaque)
    inspect(opaque, "same policy")
    check(list.policyWrites == writes && list.originChanges == 1, "redundant adjustment on move")
    clear.addSubview(group)
    host.applyReportedInsets(within: clear)
    inspect(clear, "same policy return")
    distance = 0
    list.contentOffset.y = 0
    plain.addSubview(group)
    host.applyReportedInsets(within: plain)
    inspect(plain, "top edge")
    list.originChanges = 0
    host.applyReportedInsets(within: plain)
    inspect(plain, "repeat")
    check(list.originChanges == 0 && list.policyWrites == writes + 1, "repeated adjustment")

    let window = UIWindow(frame: host.bounds)
    let root = UIViewController()
    root.view = host
    window.rootViewController = root
    root.additionalSafeAreaInsets.top = 32
    window.isHidden = false
    window.layoutIfNeeded()
    distance = 30
    list.contentOffset.y = distance - list.adjustedContentInset.top
    for pane in [clear, plain, clear, plain] {
      pane.addSubview(group)
      window.layoutIfNeeded()
      host.applyReportedInsets(within: pane)
      window.layoutIfNeeded()
      inspect(pane, "windowed move")
      check(list.safeAreaInsets.top >= 32, "missing native safe area")
      if pane === clear {
        check(
          list.adjustedContentInset.top - list.contentInset.top == list.safeAreaInsets.top,
          "transparent bar lost UIKit adjustment")
      }
    }
    window.isHidden = true

    // A scoped report may arrive before either list gets its first policy.
    host.retireScrollInset(11, list, keepingDisplay: false)
    clear.addSubview(group)
    list.contentInsetAdjustmentBehavior = .automatic
    host.locateScrollInset(11, under: group)
    let neighbor = UIScrollView(frame: clear.bounds)
    clear.addSubview(neighbor)
    host.views[12] = neighbor
    host.locateScrollInset(12, under: clear)
    plain.addSubview(group)
    host.queries.removeAll()
    host.applyReportedInsets(within: plain)
    check(
      list.contentInsetAdjustmentBehavior == .never && host.scrollInsets.mounted[11] == nil,
      "moved list missed its first adjustment")
    check(
      host.queries == [11] && host.scrollInsets.mounted[12] == true,
      "scoped move consumed a neighboring mount")
  }
}
