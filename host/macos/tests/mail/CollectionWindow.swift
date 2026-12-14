extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView, macCoreOffMain == expectsWorker else {
      fatalError("missing collection window or wrong engine")
    }
    func view(_ name: String) -> NSView? {
      host.testIds.first { $0.value == name }.flatMap { host.views[$0.key] }
    }
    func wait(_ name: @autoclosure () -> String, _ ready: () -> Bool) {
      let deadline = Date().addingTimeInterval(8)
      while true {
        window.layoutIfNeeded()
        if ready() { return }
        if Date() > deadline { fatalError("waiting for " + name()) }
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
      }
    }
    window.setContentSize(NSSize(width: 636, height: 520))
    wait("cards") { view("third") != nil }
    guard let port = view("port") as? SceneScrollView,
      let first = view("first"), let third = view("third")
    else { fatalError("missing cards") }
    func frame(_ item: NSView) -> CGRect { item.convert(item.bounds, to: host) }
    let clip = port.contentView
    let original = host.additionalSafeAreaInsets
    var offset: CGFloat = 0
    for (left, right) in [(0, 0), (0, 62), (84, 0), (30, 62), (0, 0)] {
      var extra = original
      extra.left = CGFloat(left)
      extra.right = CGFloat(right)
      host.additionalSafeAreaInsets = extra
      let room = CGFloat(636 - left - right - 52)
      let count = floor((room + 14) / 174)
      let width = (room + 14) / count - 14
      func describe() -> String {
        "safe \(host.safeAreaInsets) port \(frame(port)) \(port.safeAreaInsets) first \(frame(first)) third \(frame(third)) clip \(clip.bounds) range \(clip.scrollRange) insets \(port.contentInsets) scroller \(port.scrollerInsets)"
      }
      wait(describe()) {
        abs(frame(first).width - width) <= 0.5 && abs(frame(first).minX - extra.left - 26) <= 0.5
      }
      let safe = host.safeAreaInsets
      guard safe.left == extra.left, safe.right == extra.right, safe.top > 0,
        port.automaticallyAdjustsContentInsets == (left == 0 && right == 0),
        port.contentInsets.left == 0, port.contentInsets.right == 0,
        port.scrollerInsets.left == safe.left, port.scrollerInsets.right == safe.right,
        abs(frame(first).minY + offset - safe.top) <= 0.5,
        abs(clip.scrollPosition.y - offset) <= 0.5,
        clip.scrollRange.width <= 0.5, abs(clip.scrollPosition.x) <= 0.5,
        abs(frame(first).height - width) <= 0.5,
        (abs(frame(third).minY - frame(first).minY) <= 0.5) == (count == 3),
        view("first") === first, view("port") === port
      else { fatalError(describe()) }
      if offset == 0 {
        offset = 103
        clip.scrollToPosition(NSPoint(x: 0, y: offset))
        port.reflectScrolledClipView(clip)
        window.layoutIfNeeded()
        precondition(abs(clip.scrollPosition.y - offset) <= 0.5)
      }
    }
  }
}
