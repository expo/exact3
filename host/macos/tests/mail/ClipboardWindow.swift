import ExactClipboardAdapter
import ExactModules

@MainActor private var active = true
@MainActor private var activityChecks = 0
@MainActor var fixtureAppActive: Bool {
  activityChecks += 1
  return active
}
let fixtureBoardName = "org.example.copy.\(ProcessInfo.processInfo.processIdentifier)"

extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    func fail(_ message: String) -> Never {
      FileHandle.standardError.write(Data((message + "\n").utf8))
      exit(1)
    }
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView, macCoreOffMain == expectsWorker else {
      fail("wrong session owner")
    }
    window.orderFront(nil)
    let board = NSPasteboard(name: .init(fixtureBoardName))
    defer { board.releaseGlobally() }
    func until(_ label: String, _ ready: () -> Bool) {
      let deadline = Date().addingTimeInterval(10)
      while !ready() {
        if Date() >= deadline {
          fail(
            "timed out: \(label), active=\(NSApp.isActive), visible=\(window.isVisible), ids=\(host.testIds.count), changes=\(board.changeCount), text=\(board.string(forType: .string) ?? "nil")"
          )
        }
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
      }
    }
    until("mounted window") { window.isVisible && !host.testIds.isEmpty }
    let initial = board.changeCount
    for (id, expected) in [("copy", "Saved Before"), ("repeat", "Again")] {
      guard let node = host.testIds.first(where: { $0.value == id })?.key else {
        fail("missing \(id)")
      }
      guard host.performAccessiblePress(node) else { fail("refused press \(id)") }
      until("pasteboard after \(id)") { board.string(forType: .string) == expected }
      if id == "copy" && board.changeCount < initial + 2 {
        fail("only one write reached the pasteboard")
      }
    }
    let version = board.changeCount
    let previousChecks = activityChecks
    active = false
    guard let copy = host.testIds.first(where: { $0.value == "copy" })?.key,
      host.performAccessiblePress(copy)
    else { fail("refused copy action") }
    until("inactive session check") { activityChecks > previousChecks }

    var refused = false
    Task {
      let adapter = ExactClipboardSession(sessionId: 1, pasteboardName: fixtureBoardName) { false }
      let context = CallContext(
        sessionId: 1, generation: 1, owner: 1, requestId: 1, origin: .app,
        userActivation: false, foreground: true)
      do {
        try await adapter.writeText(context: context, args: .init(text: "Retired"))
        fail("a retired session wrote to the pasteboard")
      } catch ModuleCallError.custom(let code, _) {
        guard code == "FOREGROUND_REQUIRED" else { fail(code) }
        refused = true
      } catch { fail("\(error)") }
    }
    until("foreground recheck") { refused }
    guard board.changeCount == version else { fail("retired adapter changed the pasteboard") }
  }
}
