extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let host = sessionView, let menus = host.menuHostStorage as? MacMenuHost,
      let status = menus.statusStorage as? MacStatusItems,
      let shape = host.testIds.first(where: { $0.value == "shape" })?.key,
      let photo = host.testIds.first(where: { $0.value == "photo" })?.key,
      let button = status.items[shape]?.button
    else { fatalError("missing status icons") }
    let deadline = Date(timeIntervalSinceNow: 3)
    while macImagesPending(host), Date() < deadline {
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
    }
    func checkIcon(_ button: NSStatusBarButton?, _ label: String) {
      guard let button, button.title.isEmpty, button.toolTip == label, let image = button.image,
        image.isTemplate, let data = image.tiffRepresentation,
        let rep = NSBitmapImageRep(data: data),
        let center = rep.colorAt(x: rep.pixelsWide / 2, y: rep.pixelsHigh / 2),
        center.alphaComponent > 0
      else { fatalError("missing \(label) pixels") }
    }
    checkIcon(button, "Shape")
    checkIcon(status.items[photo]?.button, "Photo")
    button.performClick(nil)
    guard status.items[photo] == nil else { fatalError("hidden icon remains") }
    button.performClick(nil)
    checkIcon(status.items[photo]?.button, "Photo")
  }
}
