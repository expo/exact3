extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    guard macCoreOffMain == expectsWorker else { fatalError("wrong owner") }
    let reopen = FileManager.default.fileExists(atPath: "reopen")
    let initial = MacTransportHost.readKeptData()
    guard (initial != nil) == reopen else { fatalError("unexpected initial cache") }
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView else { fatalError("missing window") }
    func find(_ name: String) -> UInt32? { host.testIds.first { $0.value == name }?.key }
    func title(_ index: Int) -> String? {
      guard let id = find("title-\(index)") else { return nil }
      return host.snapshot?.text(id)
    }
    func until(_ label: String, _ ready: () -> Bool) {
      let deadline = Date().addingTimeInterval(12)
      while true {
        window.layoutIfNeeded()
        if ready() { return }
        if Date() > deadline {
          fatalError(
            "waiting for \(label), rows \(host.testIds.values.sorted()), first \(title(0) ?? "-")")
        }
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
      }
    }
    until("initial list") { title(0) == "First 0" }
    if reopen {
      try! Data().write(to: URL(fileURLWithPath: "seen-cache"))
      until("fresh response") { title(0) == "Second 0" }
    }
    until("all folder titles") {
      (0..<folderCount).allSatisfy { index in
        guard let id = find("folder-\(index)") else { return false }
        return host.snapshot?.text(id) == "Folder \(index)"
      }
    }
    let generation = reopen ? "Second" : "First"
    guard let rows = find("rows"), scriptAppScroll(host, rows, 1200),
      scriptAppScrollSettle(host, rows)
    else { fatalError("scroll refused") }
    until("scrolled list") { title(30) == "\(generation) 30" }
    until("updated cache") {
      guard let data = MacTransportHost.readKeptData() else { return false }
      return !data.isEmpty && data != initial
    }
    print("Checked \(generation) response, scrolling and saved answers")
  }
}
