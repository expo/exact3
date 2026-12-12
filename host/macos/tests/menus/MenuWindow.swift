extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView, let bar = NSApp.mainMenu else {
      fatalError("missing command window")
    }
    let standard = bar.items
    let app = standard.first!.submenu!
    let edit = standard.first { $0.submenu?.title == "Edit" }!.submenu!
    let windows = NSApp.windowsMenu!
    let builtIns = [app, edit, windows].map { $0.items }
    func contains(_ menu: NSMenu, _ title: String) -> Bool {
      menu.items.contains { $0.title == title }
    }
    window.becomeKey()
    guard contains(app, "Mailboxes"), contains(edit, "Mark read"), contains(windows, "Next message")
    else {
      fatalError(
        "commands missed their standard menus: \(bar.items.map { $0.submenu?.title ?? "" })")
    }
    let menus = bar.items.compactMap(\.submenu)
    precondition(menus.dropFirst().map(\.title) == ["File", "Edit", "View", "Window", "Help"])
    precondition(contains(menus[1], "Export") && contains(menus[5], "Commands"))
    let mark = edit.items.first { $0.title == "Mark read" }!
    guard mark.keyEquivalent == "\r" && mark.keyEquivalentModifierMask == .command else {
      fatalError("wrong menu shortcut: \(mark.keyEquivalent)")
    }
    let next = windows.items.first { $0.title == "Next message" }!
    let down = String(UnicodeScalar(NSDownArrowFunctionKey)!)
    let f12 = String(UnicodeScalar(NSF12FunctionKey)!)
    guard next.keyEquivalent == down && next.keyEquivalentModifierMask == .option else {
      fatalError("wrong arrow shortcut: \(next.keyEquivalent)")
    }
    let handler = host.menuHostStorage as! MacMenuHost
    let functionKey = NSEvent.keyEvent(
      with: .keyDown, location: .zero, modifierFlags: .function, timestamp: 0,
      windowNumber: window.windowNumber, context: nil, characters: f12,
      charactersIgnoringModifiers: f12, isARepeat: false, keyCode: 111)!
    precondition(MacKeyChord.parse("Meta++") == MacKeyChord.parse("Meta+Plus"))
    precondition(MacKeyChord.parse("Meta+F36") == nil)
    precondition(NSApp.sendAction(mark.action!, to: mark.target, from: mark))
    precondition(host.snapshot!.order.contains { host.snapshot!.text($0) == "Flagged" })
    let view = bar.items.first { $0.submenu?.title == "View" }!.submenu!
    precondition(view.items.first { $0.title == "Show unread" }?.state == .on)
    precondition(handler.dispatchKeyEquivalent(functionKey))
    precondition(host.snapshot!.order.contains { host.snapshot!.text($0) == "Unflagged" })
    window.resignKey()
    precondition(bar.items.elementsEqual(standard, by: ===))
    for (menu, original) in zip([app, edit, windows], builtIns) {
      precondition(menu.items.elementsEqual(original, by: ===))
    }
  }
}
