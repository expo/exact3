extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView, let scene = host.snapshot else {
      fatalError("missing product window")
    }
    window.layoutIfNeeded()
    func choice(_ title: String) -> SceneControlView {
      let id = scene.order.first { scene.name($0) == title && host.views[$0] is SceneControlView }!
      return host.views[id] as! SceneControlView
    }
    let all = choice("All")
    let open = choice("Open")
    let sort = choice("Sort by price")
    func checkChoice(_ view: SceneControlView, _ expected: Bool) {
      guard (view.accessibilityValue() as? NSNumber)?.boolValue == expected,
        view.isAccessibilitySelected() == expected
      else { fatalError("missing choice state for \(view.axLabel) when \(expected)") }
    }
    checkChoice(all, true)
    checkChoice(open, false)
    precondition(open.accessibilityPerformPress())
    checkChoice(all, false)
    checkChoice(open, true)
    precondition(sort.accessibilityPerformPress())
    checkChoice(sort, true)
    precondition(choice("Reload").accessibilityValue() == nil)
    let bar = scene.order.first { scene.role($0) == .tablist }!
    let ids = scene.children(bar)
    func segments(in view: NSView) -> [NSSegmentedControl] {
      if let control = view as? NSSegmentedControl { return [control] }
      return view.subviews.flatMap { segments(in: $0) }
    }
    let found = segments(in: host)
    guard found.count == 1, let control = found.first, control.segmentCount == 3 else {
      fatalError("expected one native segmented control for Sections")
    }
    precondition((0..<3).map { control.label(forSegment: $0) } == ["Details", "Reviews", "Stock"])
    precondition(control.selectedSegment == 0 && control.accessibilityLabel() == "Sections")
    precondition(window.makeFirstResponder(control))
    host.rebuildKeyViewLoopIfNeeded()
    precondition(host.nextKeyView === control && control.nextKeyView !== control)
    control.selectedSegment = 1
    precondition(control.sendAction(control.action, to: control.target))
    precondition(
      host.snapshot!.order.contains { host.snapshot!.text($0) == "4.8 from 210 reviews." })
    precondition(segments(in: host).first === control && window.firstResponder === control)
    precondition(host.performAccessiblePress(ids[2]) && control.selectedSegment == 2)
    RunLoop.main.run(until: Date().addingTimeInterval(0.1))
    window.layoutIfNeeded()
    let frame = host.convert(control.bounds, from: control)
    let point = host.convert(NSPoint(x: frame.midX, y: frame.midY), to: host.superview)
    guard frame.width > 0 && frame.height > 0, !control.isHiddenOrHasHiddenAncestor,
      let hit = host.hitTest(point), hit === control || hit.isDescendant(of: control)
    else { fatalError("unhittable tab strip: \(String(describing:host.hitTest(point))), \(frame)") }
    host.layer?.backgroundColor = NSColor.windowBackgroundColor.cgColor
    // AppKit can defer updates for a window that was never ordered front.
    for button in [all, open, sort, choice("Reload")] { button.updateLayer() }
    guard open.layer?.borderWidth == 2, all.layer?.borderWidth == 1,
      sort.layer?.borderWidth == 2, choice("Reload").layer?.borderWidth == 1
    else { fatalError("selection did not follow the active controls") }
    let bitmap = host.bitmapImageRepForCachingDisplay(in: host.bounds)!
    host.cacheDisplay(in: host.bounds, to: bitmap)
    try! bitmap.representation(using: .png, properties: [:])!.write(
      to: URL(fileURLWithPath: "tabs.png"))
    precondition(sort.accessibilityPerformPress())
    precondition(!sort.isAccessibilitySelected())
    sort.updateLayer()
    precondition(sort.layer?.borderWidth == 1)
    checkChoice(open, true)
    func arrow(left: Bool) {
      let key = left ? "\u{f702}" : "\u{f703}"
      let event = NSEvent.keyEvent(
        with: .keyDown, location: .zero,
        modifierFlags: [.numericPad, .function], timestamp: ProcessInfo.processInfo.systemUptime,
        windowNumber: window.windowNumber, context: nil, characters: key,
        charactersIgnoringModifiers: key,
        isARepeat: false, keyCode: left ? 123 : 124)!
      control.keyDown(with: event)
    }
    arrow(left: true)
    guard control.selectedSegment == 1,
      scene.order.contains(where: { scene.text($0) == "4.8 from 210 reviews." })
    else { fatalError("left arrow did not select Reviews") }
    arrow(left: false)
    precondition(control.selectedSegment == 2 && window.firstResponder === control)
    arrow(left: false)
    precondition(control.selectedSegment == 0)
    control.setEnabled(false, forSegment: 1)
    arrow(left: false)
    precondition(control.selectedSegment == 2)
    host.focusMacNodeById(ids[2], notifyEngine: false)
    precondition(window.firstResponder === control)
    guard host.activeFocusedMacNodeId() == ids[2] else {
      fatalError("focus belongs to the selected tab")
    }
    // A custom layout taking over the row must expose all original controls.
    let original = host.views[ids[0]]!.frame
    host.views[ids[0]]!.frame.origin.y += 8
    syncMacTabs(host, scene, [ids[0]])
    precondition(segments(in: host).isEmpty && ids.allSatisfy { !host.views[$0]!.isHidden })
    host.views[ids[0]]!.frame = original
    syncMacTabs(host, scene, [ids[0]])
    precondition(segments(in: host).first?.selectedSegment == 2)
    let rejected = host.views[ids[1]] as! SceneControlView
    rejected.isDisabled = true
    syncMacTabs(host, scene, [ids[1]])
    let replacement = segments(in: host)[0]
    precondition(!replacement.isEnabled(forSegment: 1))
    replacement.selectedSegment = 1
    precondition(replacement.sendAction(replacement.action, to: replacement.target))
    precondition(replacement.selectedSegment == 2)
    precondition(control !== replacement)
    control.selectedSegment = 0
    precondition(control.sendAction(control.action, to: control.target))
    precondition(replacement.selectedSegment == 2)
  }
}
