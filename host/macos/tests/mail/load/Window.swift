extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView else { preconditionFailure("missing inbox") }
    window.layoutIfNeeded()
    func find(_ name: String) -> UInt32? { host.testIds.first { $0.value == name }?.key }
    inboxWait("mailbox mount") { find("thread-0") != nil && find("status") != nil }
    let label = find("status")!
    let list = find("rows")!
    let scroll = host.views[list] as! SceneScrollView
    runInboxLoad(
      window: window, worker: macCoreOffMain,
      send: { host.keyDown(with: $0) },
      status: { host.snapshot?.text(label) ?? "" },
      follow: { index in
        let offset = max(0, Double((index + 1) * 36) - Double(scroll.contentSize.height))
        if offset > 0 { precondition(scriptAppScroll(host, list, offset)) }
      },
      covered: { find("thread-\($0)") != nil }
    )
  }
}
