extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView, macCoreOffMain == expectsWorker else {
      fatalError("missing pointer window or wrong engine")
    }
    func find(_ name: String) -> UInt32? { host.testIds.first { $0.value == name }?.key }
    func text(_ name: String) -> String { find(name).flatMap { host.snapshot?.text($0) } ?? "" }
    func until(_ label: String, _ ready: () -> Bool) {
      let deadline = Date().addingTimeInterval(15)
      while !ready() {
        if Date() > deadline {
          fatalError(
            "waiting for \(label), got \(text("sample")) and \(text("counts")) and \(text("edges"))"
          )
        }
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
      }
    }
    until("divider") { find("divider") != nil }
    if !window.isKeyWindow { window.becomeKey() }
    guard let strip = host.views[find("divider")!] else { fatalError("divider has no hit surface") }
    func point(_ x: CGFloat, _ y: CGFloat = 25) -> NSPoint {
      host.convert(NSPoint(x: x, y: y), to: nil)
    }
    func send(
      _ type: NSEvent.EventType, _ x: CGFloat, _ flags: NSEvent.ModifierFlags = [], y: CGFloat = 25
    ) {
      window.sendEvent(
        NSEvent.mouseEvent(
          with: type, location: point(x, y), modifierFlags: flags,
          timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
          context: nil, eventNumber: 1, clickCount: 1, pressure: type == .leftMouseUp ? 0 : 0.5)!)
    }
    host.updatePointerTarget(windowPoint: point(283))
    guard host.currentCursor == .resizeLeftRight else { fatalError("missing divider cursor") }
    until("divider hover") { text("hover") == "in/0" }
    let motion = NSEvent.mouseEvent(
      with: .mouseMoved, location: point(283), modifierFlags: [],
      timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
      context: nil, eventNumber: 2, clickCount: 0, pressure: 0)!
    NSCursor.crosshair.push()
    window.resignKey()
    host.mouseMoved(with: motion)
    host.cursorUpdate(with: motion)
    precondition(host.hoveredNode == nil && NSCursor.current == .crosshair)
    host.mouseExited(with: motion)
    guard host.hoveredNode == nil, host.currentCursor == .arrow, NSCursor.current == .crosshair
    else { fatalError("inactive window kept hover or set another window's cursor") }
    NSCursor.pop()
    until("divider exit on window change") { text("hover") == "out/1" }
    window.becomeKey()
    host.mouseMoved(with: motion)
    until("reenter after activation") { text("hover") == "in/1" }
    send(.leftMouseDown, 283)
    until("down") { text("sample") == "mouse/0/1/3" }
    send(.leftMouseDragged, 403, .shift)
    until("pane at 400") {
      strip.convert(.zero as NSPoint, to: host).x == 400 && text("sample") == "123/25/shift"
    }
    send(.leftMouseDragged, 390)
    send(.leftMouseDragged, 353)
    send(.leftMouseUp, 353)
    until("last move before up") {
      strip.convert(.zero as NSPoint, to: host).x == 350 && text("counts") == "1/2/1"
    }
    send(.leftMouseDown, 353)
    window.resignKey()
    send(.leftMouseUp, 482)
    until("one release on cancellation") { text("counts") == "2/2/2" }
    window.becomeKey()
    guard let button = host.views[find("drag")!] else { fatalError("missing drag button") }
    let center = button.convert(NSPoint(x: button.bounds.midX, y: button.bounds.midY), to: host)
    send(.leftMouseDown, center.x, y: center.y)
    send(.leftMouseUp, center.x, y: center.y)
    until("press after up") { text("edges") == "DU/1" }
    send(.leftMouseDown, center.x, y: center.y)
    send(.leftMouseDragged, center.x + 15, y: center.y)
    send(.leftMouseUp, center.x + 15, y: center.y)
    until("drag without press") { text("edges") == "DUDMU/1" }
    send(.leftMouseDown, center.x, y: center.y)
    until("down before replacement") { text("edges") == "DUDMUD/1" }
    _ = host.performAccessiblePress(find("replace")!)
    until("replacement") { find("other") != nil }
    send(.leftMouseUp, center.x, y: center.y)
    _ = host.performAccessiblePress(find("other")!)
    until("only the explicit press") { text("edges") == "DUDMUD/2" }

    // The toolbar can take the hit between mouse down and mouse up.
    window.styleMask.insert(.fullSizeContentView)
    window.layoutIfNeeded()
    let y = host.safeAreaInsets.top + 4
    let divider = point(353, y)
    host.updatePointerTarget(windowPoint: divider)
    guard host.currentCursor == .resizeLeftRight else { fatalError("missing exposed cursor") }
    send(.leftMouseDown, 70, y: y)
    until("capture before toolbar") { text("edges") == "DUDMUDB/2" }
    window.toolbar = NSToolbar(identifier: "navigation")
    window.layoutIfNeeded()
    guard !window.contentLayoutRect.contains(divider),
      host.hitTest(host.superview!.convert(divider, from: nil)) === strip
    else { fatalError("toolbar did not cover the divider") }
    send(.leftMouseUp, 70, y: y)
    until("release under toolbar") { text("edges").hasPrefix("DUDMUDBE") }
    _ = host.performAccessiblePress(find("other")!)
    until("press after toolbar") { text("edges").hasSuffix("/3") }
    NSCursor.crosshair.push()
    defer { NSCursor.pop() }
    host.updatePointerTarget(windowPoint: divider)
    let cursor = host.currentCursor == .resizeLeftRight || NSCursor.current != .crosshair
    let down = NSEvent.mouseEvent(
      with: .leftMouseDown, location: divider, modifierFlags: [],
      timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
      context: nil, eventNumber: 1, clickCount: 1, pressure: 0.5)!
    let captured = host.pointerInput.route(host, down)
    guard !cursor, !captured, text("edges") == "DUDMUDBE/3" else {
      fatalError(
        "toolbar hit reached content, cursor=\(cursor) capture=\(captured) \(text("edges"))")
    }
  }
}
