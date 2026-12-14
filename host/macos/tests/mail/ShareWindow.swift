// Shadow the picker in this executable only. No service receives the items.
final class NSSharingServicePicker: AppKit.NSSharingServicePicker {
  let items: [Any]
  weak var source: NSView?
  var rect = NSRect.zero

  override init(items: [Any]) {
    precondition(items.first as? String != "Partial")
    self.items = items
    super.init(items: items)
  }

  override func show(relativeTo rect: NSRect, of view: NSView, preferredEdge: NSRectEdge) {
    precondition(source == nil)
    source = view
    self.rect = rect
  }
}

extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView, macCoreOffMain == expectsWorker else {
      fatalError("wrong session owner")
    }
    func find(_ name: String) -> UInt32? { host.testIds.first { $0.value == name }?.key }
    func until(_ label: String, _ ready: () -> Bool) {
      let deadline = Date().addingTimeInterval(10)
      while true {
        window.layoutIfNeeded()
        if ready() { return }
        if Date() > deadline { fatalError("waiting for \(label)") }
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
      }
    }
    until("picture") {
      guard let node = find("hero"), let view = host.views[node] as? SceneImageView else {
        return false
      }
      return view.currentImage != nil && view.window === window
    }
    func press(_ name: String) -> NSSharingServicePicker {
      let node = find(name)!
      precondition(host.performAccessiblePress(node))
      until(name) { host.sharing.picker != nil }
      let picker = host.sharing.picker!
      precondition(picker.source === host.views[node] && picker.source?.window === window)
      precondition(!picker.rect.isEmpty && picker.rect == picker.source!.visibleRect)
      host.sharing.sharingServicePicker(picker, didChoose: nil)
      return picker
    }
    let first = press("send").items
    precondition(first.count == 3 && first[0] as? String == "Look 🏔")
    precondition((first[1] as? URL)?.absoluteString == "https://example.org/")
    let image = first[2] as! NSImage
    let pixels = image.representations.first as! NSBitmapImageRep
    precondition(
      image.accessibilityDescription == "山" && image.size == NSSize(width: 40, height: 20))
    precondition(pixels.pixelsWide == Int(40 * window.backingScaleFactor))
    precondition(
      pixels.colorAt(x: pixels.pixelsWide / 2, y: pixels.pixelsHigh / 2)!.alphaComponent > 0)
    let second = press("resize").items
    precondition(second.count == 1 && (second[0] as? NSImage)?.size.width == 80)
    let last = press("invalid").items
    precondition(last as? [String] == ["After"])
  }
}
