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
      covered: { index in
        guard let id = find("thread-\(index)"), let row = host.views[id] else { return false }
        let frame = scroll.flippedDoc.convert(row.bounds, from: row)
        let clip = scroll.contentView.documentVisibleRect
        return frame.height == 36 && frame.minY >= clip.minY && frame.maxY <= clip.maxY
      }
    )
  }
}
