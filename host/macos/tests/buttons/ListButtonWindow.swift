extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView, macCoreOffMain else { fatalError("missing worker") }
    func check(_ title: String) -> SceneControlView {
      let deadline = Date().addingTimeInterval(10)
      repeat {
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
        window.layoutIfNeeded()
        if let id = host.testIds.first(where: { $0.value == "button-0" })?.key,
          let button = host.views[id] as? SceneControlView,
          let face = button.subviews.compactMap({ $0 as? MacButtonFace }).first,
          face.cell.title == title, button.accessibilityLabel() == title, face.cell.image != nil,
          face.cell.font?.pointSize == (title == "Trail" ? 14 : 16),
          button.bounds.width == ceil(face.cell.cellSize.width), !macImagesPending(host)
        {
          return button
        }
      } while Date() < deadline
      fatalError("worker did not fit \(title) \(host.sessionError())")
    }
    let first = check("Trail")
    let id = host.testIds.first(where: { $0.value == "rows" })!.key
    let list = host.views[id] as! SceneScrollView
    precondition(list.verticalScroller?.controlSize == .small)
    precondition(first.accessibilityPerformPress())
    precondition(check("Clear trail") === first)
    precondition(
      host.views[id] === list && !list.hasVerticalScroller && !list.hasHorizontalScroller)
    precondition(first.accessibilityPerformPress())
    precondition(check("Trail") === first)
    precondition(host.views[id] === list && list.hasVerticalScroller && list.hasHorizontalScroller)
    precondition(list.verticalScroller?.controlSize == .small)
    let label = host.testIds.first(where: { $0.value == "report" })!.key
    func expect(_ value: String) {
      let deadline = Date().addingTimeInterval(4)
      repeat {
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
        if host.snapshot?.text(label) == value { return }
      } while Date() < deadline
      fatalError(
        "expected \(value), saw \(host.snapshot?.text(label) ?? "missing") \(host.sessionError())")
    }
    expect("0:0:0")
    let center = NotificationCenter.default
    center.post(name: NSScrollView.willStartLiveScrollNotification, object: list)
    list.contentView.scrollToPosition(CGPoint(x: 0, y: 44))
    expect("44:0:0")
    list.contentView.scrollToPosition(CGPoint(x: 0, y: 121))
    center.post(name: NSScrollView.didEndLiveScrollNotification, object: list)
    center.post(name: NSScrollView.didEndLiveScrollNotification, object: list)
    expect("121:121:7")
    center.post(name: NSScrollView.willStartLiveScrollNotification, object: list)
    list.contentView.scrollToPosition(.zero)
    center.post(name: NSScrollView.didEndLiveScrollNotification, object: list)
    expect("0:0:14")
    let otherID = host.testIds.first(where: { $0.value == "other" })!.key
    let other = host.views[otherID] as! SceneScrollView
    let revision = host.snapshot!.header.revision
    list.contentView.scrollToPosition(CGPoint(x: 0, y: 75))
    other.contentView.scrollToPosition(CGPoint(x: 0, y: 50))
    center.post(name: NSScrollView.willStartLiveScrollNotification, object: other)
    precondition(host.scrollReports.pending[id]?.completed != true, "first jump stranded")
    center.post(name: NSScrollView.didEndLiveScrollNotification, object: other)
    expect("75:75:32")
    precondition(host.snapshot!.header.revision > revision)
  }
}
