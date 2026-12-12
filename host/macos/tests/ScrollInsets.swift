let macosHasSnap = true

let macosHasVisualEffects = false
let macosHasMaterial = false
final class MacRowImages {}
final class SceneTextView: NSView {}
final class SceneBoxView: NSView {
  let isPressable = false, isFocusableNode = false, listensHover = false, listensKey = false
}
final class Reports {
  var deferredDocuments: [ObjectIdentifier: FlippedDocumentView] = [:]
  var viewportPending = false
}
func queryAppScrollQuiet(
  _ raw: UnsafeMutableRawPointer, _ id: UInt32, _ lo: inout Double, _ hi: inout Double
) -> Bool { true }

final class SessionView {
  let rowRecycleAllowed = false, scrollReports = Reports()
  var session: UnsafeMutableRawPointer?
  static func sortMacSubviews(_ parent: NSView, _ desired: [NSView]) {}
  func enqueueMacScroll(_ scroll: SceneScrollView, allowQuiet: Bool, interactive: Bool) {}
  func flushMacScrollReports() {}
  func flushMacScrollSettled(_ scroll: SceneScrollView) {}
  func clearMacScrollReports(for id: UInt32) {}
}

func snapMacScrollTarget(_ host: SessionView, _ id: UInt32, _ view: NSView, _ point: CGPoint)
  -> CGPoint
{
  CGPoint(x: 0, y: 100)
}

MainActor.assumeIsolated {
  NSApplication.shared.setActivationPolicy(.accessory)
  let frame = NSMakeRect(100, 100, 600, 400)
  let window = NSWindow(
    contentRect: frame, styleMask: [.titled, .resizable, .fullSizeContentView],
    backing: .buffered, defer: false)
  let root = NSView(frame: frame)
  window.contentView = root
  window.setFrame(window.frameRect(forContentRect: frame), display: false)
  let scroll = SceneScrollView(nodeId: 3, frame: root.bounds)
  let host = SessionView()
  scroll.host = host
  root.addSubview(scroll)
  scroll.updateExtent(CGSize(width: 600, height: 1000))
  root.layoutSubtreeIfNeeded()
  precondition(scroll.contentInsets.top == 0)
  scroll.setNavigationInsets(primary: true, padding: NSEdgeInsets())
  root.layoutSubtreeIfNeeded()
  let title = root.safeAreaInsets.top
  precondition(title > 0 && scroll.automaticallyAdjustsContentInsets)
  precondition(scroll.contentView.bounds.minY == -title)
  precondition(scroll.mainAxis().offset == 0)
  window.toolbar = NSToolbar(identifier: "test")
  root.layoutSubtreeIfNeeded()
  let bar = root.safeAreaInsets.top
  precondition(bar > title && scroll.contentView.bounds.minY == -bar)
  scroll.updateExtent(CGSize(width: 600, height: 1200))
  scroll.setNavigationInsets(primary: true, padding: NSEdgeInsets())
  precondition(scroll.contentView.bounds.minY == -bar)
  scroll.contentView.scroll(to: CGPoint(x: 0, y: 180 - bar))
  precondition(scroll.mainAxis().offset == 180)
  window.toolbar = nil
  root.layoutSubtreeIfNeeded()
  precondition(scroll.mainAxis().offset == 180)
  scroll.snapAxis = 2
  scroll.finishScrollSettle()
  precondition(scroll.contentView.bounds.minY == 100 - title)
  scroll.setNavigationInsets(
    primary: true, padding: NSEdgeInsets(top: 12, left: 0, bottom: 0, right: 0))
  root.layoutSubtreeIfNeeded()
  precondition(scroll.contentInsets.top == title - 12 && scroll.scrollerInsets.top == 12)
  precondition(scroll.contentView.bounds.minY == 100 - title + 12)
  window.toolbar = NSToolbar(identifier: "again")
  root.layoutSubtreeIfNeeded()
  precondition(scroll.contentInsets.top == bar - 12)
  scroll.setNavigationInsets(primary: true, padding: NSEdgeInsets())
  for distance: CGFloat in [20, 0] {
    let unpadded = CGSize(width: 600, height: 1200)
    let padded = CGSize(width: 600, height: 1232)
    scroll.updateExtent(padded)
    scroll.setNavigationInsets(
      primary: true, padding: NSEdgeInsets(top: 32, left: 0, bottom: 0, right: 0))
    root.layoutSubtreeIfNeeded()
    let position = scroll.mainAxis().maximum - distance
    scroll.contentView.scrollToPosition(CGPoint(x: 0, y: position))
    scroll.updateExtent(unpadded)
    scroll.setNavigationInsets(primary: true, padding: NSEdgeInsets())
    root.layoutSubtreeIfNeeded()
    precondition(scroll.mainAxis().offset == position, "removal lost distance to end")
    scroll.updateExtent(padded)
    scroll.setNavigationInsets(
      primary: true, padding: NSEdgeInsets(top: 32, left: 0, bottom: 0, right: 0))
    root.layoutSubtreeIfNeeded()
    precondition(scroll.mainAxis().offset == position, "restoring padding moved the reader")
    scroll.updateExtent(unpadded)
    scroll.setNavigationInsets(primary: true, padding: NSEdgeInsets())
  }
  root.additionalSafeAreaInsets = NSEdgeInsets(top: 0, left: 12, bottom: 28, right: 16)
  root.layoutSubtreeIfNeeded()
  precondition(scroll.mainAxis().maximum == 800 + bar + 28)
  scroll.contentView.scroll(to: CGPoint(x: -12, y: 828))
  scroll.updateExtent(CGSize(width: 600, height: 800))
  precondition(scroll.contentView.bounds.origin == CGPoint(x: -12, y: 428))
  scroll.resetForRecycle(oldId: 3, newId: 4, host: host)
  precondition(
    !scroll.automaticallyAdjustsContentInsets && scroll.contentView.bounds.origin == .zero)
  precondition(scroll.contentInsets.top == 0 && scroll.scrollerInsets.top == 0)
}
