extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView,
      let registry = windowRegistryStorage as? MacWindowRegistry
    else { fatalError("missing link window") }
    host.externalLinks.open = { _ in fatalError("internal route reached the system opener") }
    func click(_ name: String) {
      guard let id = host.testIds.first(where: { $0.value == name })?.key,
        let view = host.views[id]
      else { fatalError("missing link \(name)") }
      precondition(view.accessibilityURL() == nil)
      let center = view.convert(NSPoint(x: view.bounds.midX, y: view.bounds.midY), to: nil)
      func mouse(_ type: NSEvent.EventType) -> NSEvent {
        NSEvent.mouseEvent(
          with: type, location: center, modifierFlags: [], timestamp: 0,
          windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1,
          pressure: 1)!
      }
      let location = host.superview?.convert(center, from: nil) ?? center
      guard let hit = host.hitTest(location), hit === view else {
        fatalError("link was not the hit target at its center")
      }
      hit.mouseDown(with: mouse(.leftMouseDown))
      hit.mouseUp(with: mouse(.leftMouseUp))
    }
    window.becomeKey()
    let windows = NSApp.windowsMenu!
    let close = windows.items.first { $0.action == #selector(NSWindow.performClose(_:)) }!
    func checkStandardItems() {
      guard close.keyEquivalent.isEmpty,
        !windows.items.contains(where: { $0.action == #selector(NSWindow.performMiniaturize(_:)) })
      else { fatalError("window retained the disabled system shortcuts") }
    }
    checkStandardItems()
    let app = NSApp.mainMenu!.items.first!.submenu!
    let back = NSEvent.keyEvent(
      with: .keyDown, location: .zero, modifierFlags: .command, timestamp: 0,
      windowNumber: window.windowNumber, context: nil, characters: "[",
      charactersIgnoringModifiers: "[", isARepeat: false, keyCode: 33)!
    guard !host.performKeyEquivalent(with: back) else {
      fatalError("removed Back took its shortcut")
    }
    func preferences(_ id: UInt64) -> ExactWindow {
      guard registry.liveCount == 2,
        let win = registry.findWindow(sessionId: id, targetId: nil),
        let panel = win.sessionView?.snapshot,
        panel.order.contains(where: { panel.text($0) == "Preferences panel" })
      else { fatalError("expected one preferences window for session \(id)") }
      return win
    }
    func dockPin() -> NSMenuItem {
      guard let dock = NSApp.delegate?.applicationDockMenu?(NSApp),
        dock.items.count == 1, dock.items[0].title == "Pin"
      else { fatalError("missing the main window's Dock command") }
      return dock.items[0]
    }
    func choose(_ item: NSMenuItem, pinned: Bool) {
      guard let target = item.target, let action = item.action else {
        fatalError("missing Dock target")
      }
      precondition(NSApp.sendAction(action, to: target, from: item))
      let expected = pinned ? "Pinned" : "Unpinned"
      precondition(host.snapshot!.order.contains { host.snapshot!.text($0) == expected })
    }
    let initialPin = dockPin()
    click("preferences")
    let second = preferences(2)
    window.resignKey()
    precondition(close.keyEquivalent == "w")
    second.becomeKey()
    checkStandardItems()
    precondition(NSApp.delegate?.applicationDockMenu?(NSApp) == nil)
    choose(initialPin, pinned: false)
    second.resignKey()
    precondition(close.keyEquivalent == "w" && close.keyEquivalentModifierMask == .command)
    window.becomeKey()
    checkStandardItems()
    choose(initialPin, pinned: false)
    choose(dockPin(), pinned: true)
    let key = NSEvent.keyEvent(
      with: .keyDown, location: .zero, modifierFlags: .command, timestamp: 0,
      windowNumber: window.windowNumber, context: nil, characters: ",",
      charactersIgnoringModifiers: ",", isARepeat: false, keyCode: 43)!
    precondition(host.performKeyEquivalent(with: key))
    precondition(preferences(2) === second)
    window.resignKey()
    second.becomeKey()
    precondition(!app.items.contains { $0.keyEquivalent == "," })
    precondition(!host.performKeyEquivalent(with: key))
    second.resignKey()
    window.becomeKey()
    second.close()
    precondition(registry.liveCount == 1)
    precondition(host.performKeyEquivalent(with: key))
    let fromKey = preferences(3)
    fromKey.close()
    guard let item = app.items.first(where: { $0.keyEquivalent == "," }) else {
      fatalError("no Settings command on the main window")
    }
    precondition(NSApp.sendAction(item.action!, to: item.target, from: item))
    let fromMenu = preferences(4)
    click("preferences")
    precondition(preferences(4) === fromMenu)
    click("fresh")
    precondition(registry.liveCount == 3)
    let beforeClose = dockPin()
    window.resignKey()
    window.close()
    precondition(host.retired)
    precondition(NSApp.delegate?.applicationDockMenu?(NSApp) == nil)
    choose(beforeClose, pinned: true)
  }
}
