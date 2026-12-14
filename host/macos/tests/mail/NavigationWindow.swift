extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView else { fatalError("missing window") }
    func find(_ name: String) -> UInt32? { host.testIds.first { $0.value == name }?.key }
    func until(_ label: String, _ ready: () -> Bool) {
      let deadline = Date().addingTimeInterval(10)
      while true {
        window.layoutIfNeeded()
        if ready() { return }
        if Date() > deadline {
          let entries =
            host.snapshot?.entries.map { "\($0.node):\(host.testIds[$0.node] ?? "-")" } ?? []
          fatalError(
            "waiting for \(label), entries \(entries), nodes \(host.testIds.values.sorted())")
        }
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
      }
    }
    until("inbox") { find("open-0") != nil }
    guard let session = host.session, let rows = find("rows"),
      let list = host.views[rows] as? SceneScrollView
    else { fatalError("inbox missing list") }
    guard macCoreOffMain == expectsWorker else { fatalError("wrong session owner") }
    func clearance(_ rev: UInt64, _ id: UInt32) -> ExactScrollClearance? {
      var value = ExactScrollClearance()
      return exact_session_scroll_clearance(session, rev, id, &value) ? value : nil
    }
    let first = host.snapshot!.header.revision
    guard clearance(first, rows) != nil else { fatalError("missing primary list clearance") }
    guard host.performAccessiblePress(find("cover")!) else { fatalError("cover refused") }
    until("window cover") { window.styleMask.contains(.fullSizeContentView) }
    guard clearance(first, rows) == nil else { fatalError("stale clearance") }
    guard scriptAppScroll(host, rows, 1200), scriptAppScrollSettle(host, rows) else {
      fatalError("scroll refused")
    }
    until("message row") { find("open-30") != nil }
    func backToInbox(from child: String) {
      let back = NSEvent.keyEvent(
        with: .keyDown, location: .zero, modifierFlags: .command,
        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
        context: nil, characters: "[", charactersIgnoringModifiers: "[", isARepeat: false,
        keyCode: 33)!
      guard host.performKeyEquivalent(with: back) else { fatalError("Back refused") }
      until("back to inbox") { find(child) == nil && !list.isHiddenOrHasHiddenAncestor }
      guard host.views[rows] === list, find("open-30") != nil,
        abs(list.mainAxis().offset - 1200) < 1
      else { fatalError("lost list position \(list.mainAxis().offset)") }
    }
    for visit in 0..<2 {
      guard host.performAccessiblePress(find("open-30")!) else { fatalError("link refused") }
      until("conversation") {
        guard let body = find("body") else { return false }
        return host.snapshot?.text(body) == "Message body" && list.isHiddenOrHasHiddenAncestor
      }
      let size = host.bounds.size
      let detail = find("contents")!
      let safe = ExactSafeAreaInsets(top: 32, right: 0, bottom: 0, left: 0)
      guard
        exact_session_resize_with_insets(
          session, Float(size.width), Float(size.height),
          Float(NSFont.systemFontSize), safe) >= 0
      else { fatalError("resize refused") }
      host.take()
      until("toolbar clearance") {
        guard let measured = clearance(host.snapshot!.header.revision, detail) else { return false }
        return measured.credit.top == 32 && measured.padding.top == 32
      }
      guard let pane = host.views[detail] as? SceneScrollView,
        !pane.automaticallyAdjustsContentInsets
      else { fatalError("missing padding") }
      pane.contentView.scroll(to: NSPoint(x: 0, y: 120))
      pane.reflectScrolledClipView(pane.contentView)
      window.layoutIfNeeded()
      let position = pane.flippedDoc.convert(NSPoint.zero, to: nil).y
      guard abs(pane.contentView.bounds.minY - 120) <= 0.5 else {
        fatalError("detail did not scroll")
      }
      let rev = host.snapshot!.header.revision
      for fixed in [true, false] {
        guard host.performAccessiblePress(find("toggle")!) else { fatalError("toggle refused") }
        until("change padding source") {
          pane.automaticallyAdjustsContentInsets == fixed
        }
        guard host.snapshot!.header.revision == rev, host.views[detail] === pane,
          let reading = clearance(rev, detail), reading.padding.top == 32,
          reading.credit.top == (fixed ? 0 : 32),
          abs(pane.flippedDoc.convert(NSPoint.zero, to: nil).y - position) <= 0.5
        else { fatalError("padding change replaced the scene, scroll view or row position") }
      }
      if visit == 1 {
        guard host.performAccessiblePress(find("hold")!) else { fatalError("minimum refused") }
        until("minimum padding") {
          clearance(host.snapshot!.header.revision, detail)?.padding.top == 140
        }
        let fixedRev = host.snapshot!.header.revision
        let original = host.additionalSafeAreaInsets
        let initial = host.safeAreaInsets.top
        let anchor = pane.flippedDoc.convert(NSPoint.zero, to: nil).y
        for depth: CGFloat in [16, 32, 0] {
          var extra = original
          extra.top += depth
          host.additionalSafeAreaInsets = extra
          until("window clearance at +\(depth)") {
            guard let measured = clearance(fixedRev, detail) else { return false }
            return host.safeAreaInsets.top == initial + depth
              && pane.safeAreaInsets.top == host.safeAreaInsets.top
              && measured.credit.top == Float(host.safeAreaInsets.top)
              && pane.scrollerInsets.top == pane.safeAreaInsets.top && pane.contentInsets.top == 0
          }
          let y = pane.flippedDoc.convert(NSPoint.zero, to: nil).y
          guard host.snapshot!.header.revision == fixedRev, host.views[detail] === pane,
            abs(y - anchor) <= 0.5
          else { fatalError("window inset moved row from \(anchor) to \(y) at +\(depth)") }
        }
      }
      guard let previous = find("previous"), let edit = find("edit"),
        let item = window.toolbar?.items.first(where: {
          $0.itemIdentifier.rawValue == "exact.nav.back"
        }), item.isEnabled
      else { fatalError("missing native Back") }
      let origin = pane.flippedDoc.convert(NSPoint.zero, to: nil).y
      guard let pause = find("pause"), let header = find("detail-header")
      else { fatalError("missing header") }
      for (control, target, flag) in [
        (edit, previous, SceneFlag.disabled), (pause, header, SceneFlag.authoredInert),
      ] {
        for disabled in [true, false] {
          guard host.performAccessiblePress(control) else { fatalError("change refused") }
          until("authored Back state") {
            guard let node = host.snapshot?.node(target) else { return false }
            return (node.flags & flag != 0) == disabled
          }
          window.toolbar?.validateVisibleItems()
          guard item.isEnabled != disabled else {
            fatalError(
              "Back did not follow disabled=\(disabled) \(String(describing: appToolbarBack(host)))"
            )
          }
          guard window.toolbar?.items.contains(where: { $0 === item }) == true
          else { fatalError("replaced native Back on edit") }
          let movement = pane.flippedDoc.convert(NSPoint.zero, to: nil).y - origin
          guard abs(movement) <= 0.5 else { fatalError("Back moved the viewport by \(movement)") }
          if disabled {
            guard !host.performAccessiblePress(previous), !host.performNavigationBack()
            else { fatalError("disabled Back left editor") }
          }
        }
      }
      if visit == 0 {
        guard let draft = (host.views[find("draft")!] as? SceneTextAreaScroll)?.textArea,
          window.makeFirstResponder(draft)
        else { fatalError("cannot focus draft") }
        draft.setMarkedText(
          "海", selectedRange: NSRange(location: 1, length: 0),
          replacementRange: NSRange(location: 0, length: 0))
        precondition(draft.hasMarkedText())
        _ = host.performAccessiblePress(previous)
        guard !draft.hasMarkedText() else { fatalError("Back skipped composition") }
        guard !host.performNavigationBack() else { fatalError("Back overtook the edit") }
        guard window.makeFirstResponder(host), !host.performNavigationBack()
        else { fatalError("Back overtook the edit after blur") }
        until("commit blocked Back") { find("done") != nil && !item.isEnabled }
        guard host.performAccessiblePress(edit)
        else { fatalError("finish editing") }
        until("enable Back after editing") { find("done") == nil && item.isEnabled }
        guard host.performAccessiblePress(previous) else { fatalError("authored Back refused") }
        until("authored Back") { find("body") == nil && !list.isHiddenOrHasHiddenAncestor }
      } else {
        backToInbox(from: "body")
      }
    }
    guard host.performAccessiblePress(find("open-map")!) else { fatalError("map refused") }
    until("map") { find("badge") != nil && list.isHiddenOrHasHiddenAncestor }
    func mounted(_ name: String) -> NSView? { find(name).flatMap { host.views[$0] } }
    guard let surface = mounted("map") as? SceneControlView, let safe = mounted("safe"),
      let hero = mounted("hero"), let badge = mounted("badge") as? SceneControlView
    else { fatalError("missing map controls") }
    func frame(_ view: NSView) -> NSRect { view.convert(view.bounds, to: host) }
    let size = host.bounds.size
    let original = host.additionalSafeAreaInsets
    let openingSafe = host.safeAreaInsets
    var taps = ""
    func click(_ control: SceneControlView, _ name: String, at point: NSPoint) {
      let location = host.convert(point, to: nil)
      guard host.contentHit(at: location) === control else {
        fatalError("wrong hit for \(name) at \(point), badge \(frame(badge))")
      }
      func mouse(_ type: NSEvent.EventType) -> NSEvent {
        NSEvent.mouseEvent(
          with: type, location: location, modifierFlags: [], timestamp: 0,
          windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1,
          pressure: 1)!
      }
      control.mouseDown(with: mouse(.leftMouseDown))
      control.mouseUp(with: mouse(.leftMouseUp))
      taps += name
      until("map taps \(taps)") { find("taps").flatMap { host.snapshot?.text($0) } == taps }
    }
    var previous: NSPoint?
    for extra in [
      NSEdgeInsets(top: 0, left: 0, bottom: 0, right: 84),
      NSEdgeInsets(top: 0, left: 0, bottom: 34, right: 84),
      NSEdgeInsets(top: 16, left: 0, bottom: 34, right: 84),
      NSEdgeInsets(top: 16, left: 84, bottom: 34, right: 84),
      NSEdgeInsets(top: 16, left: 84, bottom: 34, right: 0),
      NSEdgeInsets(top: 16, left: 84, bottom: 96, right: 0),
      original,
    ] {
      host.additionalSafeAreaInsets = extra
      until("overlay inside \(extra)") {
        let rect = host.safeAreaRect
        return host.safeAreaInsets.right == extra.right && host.safeAreaInsets.left == extra.left
          && host.safeAreaInsets.bottom == extra.bottom
          && host.safeAreaInsets.top == openingSafe.top + extra.top - original.top
          && frame(safe) == rect
          && frame(badge) == NSRect(x: rect.maxX - 77, y: rect.maxY - 62, width: 48, height: 46)
          && abs(frame(hero).height - (size.height - host.safeAreaInsets.top) / 2) <= 0.5
      }
      guard host.bounds.size == size, frame(surface) == host.bounds,
        mounted("map") === surface, mounted("badge") === badge,
        surface.isAccessibilityElement(), surface.accessibilityLabel() == "Map",
        badge.isAccessibilityElement(), badge.accessibilityLabel() == "Badges"
      else { fatalError("map moved or lost its controls at \(extra)") }
      let current = NSPoint(x: frame(badge).midX, y: frame(badge).midY)
      let center = NSPoint(x: size.width / 2, y: size.height / 2)
      click(surface, "M", at: previous == current ? center : previous ?? center)
      click(badge, "B", at: current)
      previous = current
    }
    backToInbox(from: "badge")
    print("Checked list navigation, window cover, toolbar clearance, overlay hits and Back")
  }
}
