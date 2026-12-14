extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView, macCoreOffMain == expectsWorker
    else { fatalError("missing window or wrong owner") }
    func find(_ name: String) -> UInt32? { host.testIds.first { $0.value == name }?.key }
    func text(_ name: String) -> String { find(name).flatMap { host.snapshot?.text($0) } ?? "" }
    func until(_ condition: () -> Bool) {
      let deadline = Date().addingTimeInterval(5)
      while !condition() {
        if Date() > deadline {
          fatalError("field \(text("keys")), query \(text("query")), list \(text("log"))")
        }
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
      }
    }
    func type(_ value: String, _ code: UInt16) {
      window.sendEvent(
        NSEvent.keyEvent(
          with: .keyDown, location: .zero, modifierFlags: [],
          timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
          context: nil, characters: value, charactersIgnoringModifiers: value, isARepeat: false,
          keyCode: code)!)
    }
    until { find("field") != nil }
    if !window.isKeyWindow { window.becomeKey() }
    guard let field = host.views[find("field")!], window.makeFirstResponder(field)
    else { fatalError("cannot focus search") }
    type("i", 34)
    type("\u{1b}", 53)
    type("j", 38)
    type("k", 40)
    until { find("field") == nil && text("log") == "jk" }
    precondition(text("keys") == "iEscape" && text("query") == "i")
    type("p", 35)
    type("j", 38)
    type("k", 40)
    until { text("log") == "jkPjk" }
  }
}
