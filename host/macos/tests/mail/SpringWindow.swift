import AppKit

// AppKit supplies a stable sequence and window location across the route change.
@MainActor
private final class HeldDrag: NSObject, NSDraggingInfo {
  let draggingDestinationWindow: NSWindow?
  let draggingLocation: NSPoint
  let draggingPasteboard = NSPasteboard.withUniqueName()
  let draggingSequenceNumber = 7
  let draggingSourceOperationMask: NSDragOperation = .copy
  let springLoadingHighlight: NSSpringLoadingHighlight = .none
  var draggingSource: Any?
  let draggedImageLocation = NSPoint.zero
  let draggedImage: NSImage? = nil
  var draggingFormation: NSDraggingFormation = .default
  var animatesToDestination = false
  var numberOfValidItemsForDrop = 1
  private(set) var resets = 0

  init(_ window: NSWindow, at point: NSPoint) {
    draggingDestinationWindow = window
    draggingLocation = point
    super.init()
  }

  func resetSpringLoading() { resets += 1 }
  func slideDraggedImage(to screenPoint: NSPoint) {}
  func enumerateDraggingItems(
    options: NSDraggingItemEnumerationOptions = [], for view: NSView?,
    classes classArray: [AnyClass], searchOptions: [NSPasteboard.ReadingOptionKey: Any] = [:],
    using block: @escaping (NSDraggingItem, Int, UnsafeMutablePointer<ObjCBool>) -> Void
  ) {}
}

extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView, macCoreOffMain == expectsWorker else {
      fatalError("missing window or wrong owner")
    }
    func find(_ name: String) -> UInt32? { host.testIds.first { $0.value == name }?.key }
    func result() -> String? { find("result").flatMap { host.snapshot?.text($0) } }
    func until(_ label: String, _ ready: () -> Bool) {
      let deadline = Date().addingTimeInterval(20)
      while !ready() {
        if Date() > deadline { fatalError("waiting for \(label), got \(result() ?? "-")") }
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
      }
    }
    guard window.styleMask.contains(.fullSizeContentView), host.safeAreaInsets.top > 0 else {
      fatalError("the cover window opened without its safe area")
    }
    let openingTop = host.safeAreaInsets.top
    until("spring link") { find("link-0") != nil }
    let link = host.views[find("link-0")!] as! AppSceneControl
    let firstY = link.convert(link.bounds, to: host).minY
    guard abs(firstY - openingTop) <= 0.5 else {
      fatalError("first link at \(firstY), window safe edge at \(openingTop)")
    }
    if !window.isKeyWindow { window.becomeKey() }
    let drops = host.dragDropHostStorage as! MacDragDropHost
    func deliver(_ drag: HeldDrag, _ value: String) {
      let board = drag.draggingPasteboard
      defer { board.releaseGlobally() }
      if board.clearContents() > 0 {
        guard board.setString(value, forType: .string), host.draggingUpdated(drag) == .copy,
          host.performDragOperation(drag)
        else { fatalError("pasteboard drop failed for \(value)") }
      } else {
        // Background sessions can lack a pasteboard server. Supply the item locally.
        let item = NSPasteboardItem()
        guard item.setString(value, forType: .string),
          drops.insert(
            in: host, location: { drag.draggingLocation }, read: { item.string(forType: .string) })
        else { fatalError("local drop failed for \(value)") }
      }
    }
    func waitForSafeEdge(_ control: NSView) {
      until("window safe edge") {
        window.layoutIfNeeded()
        return host.safeAreaInsets.top > 0
          && abs(control.convert(control.bounds, to: host).minY - host.safeAreaInsets.top) <= 0.5
      }
    }
    let point = link.convert(NSPoint(x: link.bounds.midX, y: link.bounds.midY), to: nil)
    guard let lift = link.gestureRecognizers.first(where: { $0 is LinkDrag }) as? LinkDrag,
      let source = lift.source(at: point), source.localTransfer?.type == "x-exact/landmark",
      source.localTransfer?.data == "0", Set(source.item.types) == [.string, .html]
    else { fatalError("missing card offer at the opening safe edge") }
    guard let actions = source.lift else { fatalError("missing drag actions") }
    actions.begin()
    actions.begin()
    until("one drag start") { find("lift").flatMap { host.snapshot?.text($0) } == "0S" }
    let tile = host.views[find("tile")!]!
    let center = tile.convert(NSPoint(x: tile.bounds.midX, y: tile.bounds.midY), to: nil)
    let transfer = HeldDrag(window, at: center)
    transfer.draggingSource = source
    defer { transfer.draggingPasteboard.releaseGlobally() }
    guard host.contentHit(at: center)?.isDescendant(of: tile) != true,
      host.draggingUpdated(transfer) == .copy, host.performDragOperation(transfer),
      host.contentHit(at: center)?.isDescendant(of: tile) != true
    else { fatalError("a plain tile must take the drop and pass through ordinary clicks") }
    until("plain tile") { find("tile-id").flatMap { host.snapshot?.text($0) } == "0" }
    let nest = host.views[find("nest")!] as! NSScrollView
    let viewport = nest.convert(nest.bounds, to: host)
    let inner = HeldDrag(
      window, at: host.convert(NSPoint(x: viewport.midX, y: viewport.minY + 10), to: nil))
    inner.draggingSource = source
    defer { inner.draggingPasteboard.releaseGlobally() }
    guard host.draggingUpdated(inner) == .copy, host.performDragOperation(inner) else {
      fatalError("scroll receiver missed its item")
    }
    until("nested scroll receiver") {
      guard let text = find("nested").flatMap({ host.snapshot?.text($0) }),
        text.hasPrefix("0/"), let edge = Double(text.dropFirst(2))
      else { return false }
      return abs(edge - viewport.minY) <= 0.5
    }
    guard find("tile-id").flatMap({ host.snapshot?.text($0) }) == "0" else {
      fatalError("a drop on the inner scroll view reached the outer tile")
    }
    let local = HeldDrag(window, at: point)
    local.draggingSource = source
    defer { local.draggingPasteboard.releaseGlobally() }
    guard link.draggingEntered(local) == .copy, link.performDragOperation(local) else {
      fatalError("typed drop missed the opening safe edge")
    }
    until("one local item at the safe edge") {
      guard let text = find("bucket").flatMap({ host.snapshot?.text($0) }),
        text.hasPrefix("0/"), let edge = Double(text.dropFirst(2))
      else { return false }
      return abs(edge - openingTop) <= 0.5
    }
    guard link.draggingUpdated(local).isEmpty, !link.performDragOperation(local) else {
      fatalError("an existing member was admitted again")
    }
    let drag = HeldDrag(window, at: point)
    guard link.registeredDraggedTypes.contains(.string),
      link.springLoadingEntered(drag).contains(.enabled),
      link.springLoadingUpdated(drag).contains(.enabled), drag.resets == 1
    else { fatalError("spring loading did not start at the safe edge") }
    link.springLoadingActivated(true, draggingInfo: drag)
    link.springLoadingActivated(true, draggingInfo: drag)
    until("new route") { result() == "1/0/" }
    let field = host.views[find("destination")!] as! SceneTextField
    waitForSafeEdge(field)
    let rect = field.convert(field.bounds, to: host)
    guard rect.contains(host.convert(point, from: nil)) else {
      fatalError("destination missed the held point")
    }
    guard let text = source.item.string(forType: .string),
      source.item.data(forType: .html) == Data("<b>Landmark</b>".utf8)
    else { fatalError("source did not survive navigation") }
    deliver(drag, text)
    until("drop") { result() == "1/1/Landmark" }
    actions.finish()
    actions.finish()
    until("one drag end after navigation") {
      find("finished").flatMap { host.snapshot?.text($0) } == "0S0E"
    }
    guard field.activeEditor?.string == "Landmark", drops.dropCount == 1 else {
      fatalError("expected one insertion in the new editor")
    }

    // A new inset forces the worker to publish after the drop, before blur.
    // Neither publishing nor applying that frame may commit or erase the draft.
    let original = host.additionalSafeAreaInsets
    let top = host.safeAreaInsets.top
    func moveEdge(by extra: CGFloat) {
      var insets = original
      insets.top += extra
      host.additionalSafeAreaInsets = insets
      until("safe area update") {
        window.layoutIfNeeded()
        return host.safeAreaInsets.top == top + extra
          && abs(field.convert(field.bounds, to: host).minY - rect.minY - extra) <= 0.5
      }
    }
    for (i, name) in ["draft", "notes"].enumerated() {
      let control = host.views[find(name)!]!
      let position = control.convert(NSPoint(x: 12, y: 12), to: nil)
      // Rechecking the location can move focus without moving the hit control.
      // A shared field editor can even remain first responder for a different input.
      var movedFocus = false
      let dropped = drops.insert(
        in: host,
        location: {
          if let editor = window.firstResponder as? NSTextView, editor !== field.activeEditor {
            movedFocus = window.makeFirstResponder(field)
          }
          return position
        }, read: { "stale" })
      guard movedFocus, !dropped, drops.dropCount == i + 1,
        field.activeEditor?.string == (i == 0 ? "Landmark" : "draft")
      else { fatalError("drop followed focus away from \(name)") }
      deliver(HeldDrag(window, at: position), name)
      guard let editor = window.firstResponder as? NSTextView, editor.string == name else {
        fatalError("missing native \(name) draft")
      }
      moveEdge(by: i == 0 ? 24 : 0)
      let expected = i == 0 ? "1/1/Landmark" : "1/2/draft"
      guard editor.string == name, result() == expected else {
        fatalError(
          "drop committed before \(name) blur, got \(result() ?? "-"), editor \(editor.string)")
      }
      guard let history = editor.undoManager, history.canUndo else { fatalError("no undo") }
      history.undo()
      guard editor.string.isEmpty else { fatalError("drop did not undo as one edit") }
      history.redo()
      guard editor.string == name else { fatalError("lost draft after redo") }
      guard window.makeFirstResponder(host) else {
        fatalError("cannot leave draft editor")
      }
      until("commit \(name)") { result() == "1/\(i + 2)/\(name)" }
    }

    // Hold the window point still while the provider restores the toolbar.
    // AppKit can own the hit before the field has moved.
    guard let toolbar = window.toolbar else { fatalError("missing navigation toolbar") }
    window.toolbar = nil
    waitForSafeEdge(field)
    let held = field.convert(NSPoint(x: field.bounds.midX, y: 4), to: nil)
    var restored = false
    let obscured = drops.insert(in: host, location: { held }) {
      window.toolbar = toolbar
      restored = true
      return "covered"
    }
    guard restored, !window.contentLayoutRect.contains(held), !obscured,
      drops.dropCount == 3, result() == "1/3/notes"
    else { fatalError("drop passed through the toolbar") }
    _ = drops.insert(in: host, location: { held }) {
      fatalError("read a drop through the toolbar")
    }
    waitForSafeEdge(field)

    // The provider can run the event loop and move the target out from under the pointer.
    let edge = field.convert(NSPoint(x: 12, y: 8), to: nil)
    var supplied = false
    let accepted = drops.insert(in: host, location: { edge }) {
      supplied = true
      moveEdge(by: 24)
      return "stale"
    }
    guard supplied, !accepted, drops.dropCount == 3, result() == "1/3/notes" else {
      fatalError("accepted a stale drop")
    }
  }
}
