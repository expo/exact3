import AppKit
import Foundation

/// Single-root pointer tracking (`hoverenter`/`hoverleave` + `NSCursor`), lazy Tab-only
/// key-view-loop reconstruction, synchronous owed-`focusout` flushing, and canonical W3C
/// keyboard payload delivery (`LLP 1252` D3, `Exact2 Traps 11, 16, 17, 19, 31`).
extension SessionView {
  /// Rebuilds the closed `nextKeyView` cycle strictly when AppKit requests sequential focus
  /// traversal (`selectKeyView(following:/preceding:)`, `selectNextKeyView`, `selectPreviousKeyView`).
  /// Never runs during ordinary non-Tab key turns (`W10`: 0 visits on non-Tab keys).
  func rebuildKeyViewLoopIfNeeded() {
    guard keyViewLoopDirty, let snapshot, let window else { return }
    keyViewLoopDirty = false
    keyLoopRebuildCount += 1
    var focusables: [NSView] = []
    for id in snapshot.order {
      guard let view = workspaceKeyView(self, id) ?? macTabKeyView(views[id]) ?? views[id],
        !view.isHiddenOrHasHiddenAncestor,
        view.acceptsFirstResponder,
        let node = snapshot.node(id), node.width > 0, node.height > 0,
        node.flags & SceneFlag.disabled == 0
      else { continue }
      if snapshot.inert(id) { continue }
      focusables.append(view)
    }
    if focusables.isEmpty {
      self.nextKeyView = nil
      return
    }
    // Link `self.nextKeyView` BEFORE closing the ring so `focusables[0].previousKeyView`
    // stays `focusables.last` for Shift-Tab wraparound (`Exact2 Trap 16`).
    self.nextKeyView = focusables[0]
    for i in 0..<focusables.count {
      focusables[i].nextKeyView = focusables[(i + 1) % focusables.count]
    }
    if window.firstResponder === window {
      window.makeFirstResponder(self)
    }
  }

  /// Synchronously enqueue any owed `blur` / `focusout` event before processing the next key,
  /// mouse, IME, or Edit-menu command so rapid blur -> keystroke sequences never drop keys (`D3.3`).
  func flushPendingFocusOut() {
    guard let pending = pendingFocusOutNode else { return }
    pendingFocusOutNode = nil
    guard let session, let snapshot, let node = snapshot.node(pending), !snapshot.inert(pending),
      (node.flags & SceneFlag.disabled) == 0
    else { return }
    if (node.flags & SceneFlag.fieldPolicy) != 0 && (node.flags & SceneFlag.fieldBlur) == 0 {
      return
    }
    let target = ExactSceneTarget(
      revision: snapshot.header.revision, node: pending, generation: node.generation)
    // Native event wire: blur = 5.
    if postAppNativeEvent(session, target, 5, "", snapshot) {
      take()
    }
  }

  /// Resolves hover (`hover-enter = 7`, `hover-leave = 8`) and cursor from one root pointer
  /// coordinate without per-node `NSTrackingArea`s or `resetCursorRects()` overrides (`D3.2`).
  func updatePointerTarget(windowPoint: NSPoint) {
    let local = convert(windowPoint, from: nil)
    // In AppKit, `NSView.hitTest(_:)` expects the point in the receiver's SUPERview coordinate
    // space (not bounds space)! Convert `windowPoint` into `superview` for `self.hitTest`.
    let inSuper = superview.map { $0.convert(windowPoint, from: nil) } ?? local
    let hit = bounds.contains(local) ? hitTest(inSuper) : nil
    let nextId: UInt32? = (hit as? SceneBoxView)?.nodeId
    let prevId = hoveredNode
    hoveredNode = nextId

    if prevId != nextId, let session, let snapshot {
      if let prev = prevId, let node = snapshot.node(prev),
        (node.flags & SceneFlag.nativeHover) != 0,
        (node.flags & SceneFlag.disabled) == 0, !snapshot.inert(prev)
      {
        let target = ExactSceneTarget(
          revision: snapshot.header.revision, node: prev, generation: node.generation)
        if postAppNativeEvent(session, target, 8, "", snapshot) { take() }
      }
      if let next = nextId, let node = snapshot.node(next),
        (node.flags & SceneFlag.nativeHover) != 0,
        (node.flags & SceneFlag.disabled) == 0, !snapshot.inert(next)
      {
        let target = ExactSceneTarget(
          revision: snapshot.header.revision, node: next, generation: node.generation)
        if postAppNativeEvent(session, target, 7, "", snapshot) { take() }
      }
    }

    if hit is NSTextField || hit is NSTextView {
      currentCursor = .iBeam
    } else if let box = hit as? SceneBoxView, box.isPressable && !box.isDisabled {
      currentCursor = .pointingHand
    } else {
      currentCursor = .arrow
    }
    currentCursor.set()
  }

  override func mouseMoved(with event: NSEvent) {
    updatePointerTarget(windowPoint: event.locationInWindow)
  }

  override func mouseExited(with event: NSEvent) {
    if let prev = hoveredNode, let session, let snapshot, let node = snapshot.node(prev),
      (node.flags & SceneFlag.nativeHover) != 0,
      (node.flags & SceneFlag.disabled) == 0, !snapshot.inert(prev)
    {
      let target = ExactSceneTarget(
        revision: snapshot.header.revision, node: prev, generation: node.generation)
      if postAppNativeEvent(session, target, 8, "", snapshot) { take() }
    }
    hoveredNode = nil
    currentCursor = .arrow
    currentCursor.set()
  }

  override func cursorUpdate(with event: NSEvent) {
    updatePointerTarget(windowPoint: event.locationInWindow)
  }

  override func rightMouseDown(with event: NSEvent) {
    flushPendingFocusOut()
    let local = convert(event.locationInWindow, from: nil)
    let inSuper = superview.map { $0.convert(event.locationInWindow, from: nil) } ?? local
    let hit = bounds.contains(local) ? hitTest(inSuper) : nil
    var cur: NSView? = hit
    var targetId: UInt32?
    while let v = cur {
      if let box = v as? SceneBoxView {
        targetId = box.nodeId
        break
      }
      if let fid = macFieldNodeId(v) {
        targetId = fid
        break
      }
      if let cid = macFormControlNodeId(v) {
        targetId = cid
        break
      }
      cur = v.superview
    }
    if let targetId, triggerContextMenu(for: targetId, at: local) {
      return
    }
    super.rightMouseDown(with: event)
  }

  /// Dispatches `NativeEvent.contextmenu (18)` on `nodeId` (or nearest listening ancestor), runs
  /// `take()`, and opens a native `NSMenu` for any bound `Table::ContextMenu` target (`LLP 1258.001` D2).
  @discardableResult
  func triggerContextMenu(for nodeId: UInt32, at localPoint: NSPoint) -> Bool {
    guard let session, let snapshot else { return false }
    var handled = false
    // Walk up to find the nearest live non-inert node with a `contextmenu=` handler or bound `Table::ContextMenu`.
    var at = Int64(nodeId)
    var menuOwner: UInt32?
    var listenerId: UInt32?
    while at >= 0 {
      let cur = UInt32(at)
      if let n = snapshot.node(cur), !snapshot.inert(cur), (n.flags & SceneFlag.disabled) == 0 {
        if listenerId == nil {
          listenerId = cur
        }
        if macosHasContextMenus && snapshotContextMenuTarget(snapshot, cur) != nil {
          menuOwner = cur
          break
        }
      }
      at = snapshot.parent(cur)
    }
    if let lid = menuOwner ?? listenerId, let node = snapshot.node(lid),
      !snapshot.inert(lid), (node.flags & SceneFlag.disabled) == 0
    {
      let target = ExactSceneTarget(
        revision: snapshot.header.revision, node: lid, generation: node.generation)
      // Native event wire: contextmenu = 18.
      if postAppNativeEvent(session, target, 18, "", snapshot) {
        take()
        handled = true
      }
    }
    if macosHasContextMenus, let latest = self.snapshot, let owner = menuOwner ?? listenerId,
      let menuId = snapshotContextMenuTarget(latest, owner)
    {
      let items = collectAppContextMenuItems(latest, menuId)
      lastContextMenuItems = items
      if !items.isEmpty {
        if !ProcessInfo.processInfo.arguments.contains("--exact-background") {
          showAppContextMenu(self, items: items, at: localPoint)
        }
        return true
      }
    }
    return handled
  }

  /// Deliver real keyboard events (`SceneNativeEvent.key = 6`) from `SessionView` or focused
  /// controls with canonical W3C `key\ncode\nrepeated\ncomposing` payload (`apple/swift/FieldKeys.swift`).
  override func keyDown(with event: NSEvent) {
    flushPendingFocusOut()
    if dispatchMacKeyEvent(event) { return }
    super.keyDown(with: event)
  }

  override func keyUp(with event: NSEvent) {
    if forwardMacWorldKey(self, event: event, down: false) { return }
    super.keyUp(with: event)
  }

  @discardableResult
  func dispatchMacKeyEvent(_ event: NSEvent) -> Bool {
    guard let session, let snapshot else { return false }
    // Intercept Escape (`keyCode == 53`) when a modal dialog is open: trigger `request-close`
    // on the topmost dialog and never leak Escape into background workspace `keydown=` handlers
    // (`Wave 6f P0-4`).
    let isEscape = event.keyCode == 53 || event.charactersIgnoringModifiers == "\u{1B}"
    if macosHasDialogs && appOpenDialogsCount(self) > 0 {
      if isEscape {
        requestCloseTopmostAppDialog(self)
        return true
      }
      // Do not leak non-Escape keys to inert background listeners when a modal dialog is open;
      // only consider listeners inside open dialogs.
    }
    // 1. Check the focused responder (including `SceneTextField`/`SceneSecureTextField`/
    //    `SceneTextAreaView` and `SceneBoxView`) before falling back to document order so
    //    field `keydown=` handlers are never shadowed by listening ancestors (`Wave 6a B3`).
    var targetId: UInt32?
    if let responder = window?.firstResponder as? NSView {
      var cur: NSView? = responder
      while let v = cur {
        if let fid = macFieldNodeId(v), let fNode = snapshot.node(fid),
          (fNode.flags & SceneFlag.fieldKey) != 0, (fNode.flags & SceneFlag.disabled) == 0,
          !snapshot.inert(fid)
        {
          targetId = fid
          break
        }
        if let box = v as? SceneBoxView, box.listensKey, !box.isDisabled,
          !snapshot.inert(box.nodeId)
        {
          targetId = box.nodeId
          break
        }
        cur = v.superview
      }
    }
    if targetId == nil {
      let modalOpen = macosHasDialogs && appOpenDialogsCount(self) > 0
      // `O(key listeners)` lookup — zero `snapshot.all` scan on plain or unhandled keys (`LLP 1253.000` D2).
      for id in keyListenerIds {
        if let node = snapshot.node(id), (node.flags & SceneFlag.fieldKey) != 0,
          (node.flags & SceneFlag.disabled) == 0, !snapshot.inert(id)
        {
          if modalOpen && !isInsideOpenAppDialog(self, id, snapshot) { continue }
          targetId = id
          break
        }
      }
    }
    if let id = targetId, let node = snapshot.node(id) {
      let payload = macKeyboardPayload(event, composing: false)
      let target = ExactSceneTarget(
        revision: snapshot.header.revision, node: id, generation: node.generation)
      if postAppNativeEvent(session, target, 6, payload, snapshot) {
        take()
        return true
      }
    }
    // 2. If no Contract key listener handled the event, forward to an active Metal `MacWorldView`
    //    so WASD/Space/Arrows work immediately on launch without clicking the canvas (`Wave 6d B3`).
    if forwardMacWorldKey(self, event: event, down: true) {
      return true
    }
    return false
  }

  func performAccessiblePress(_ id: UInt32) -> Bool {
    guard let session, let snapshot, let node = snapshot.node(id),
      snapshot.acceptsTarget(id, generation: node.generation),
      node.flags & (SceneFlag.pressable | SceneFlag.disabled) == SceneFlag.pressable
    else { return false }
    // Refuse presses on `display: none` (zero-sized) controls unless they are native toolbar
    // chrome items projected into `NSToolbar` (`Wave 6h Bug #4`).
    if node.width <= 0 && node.height <= 0 && !isAppToolbarChromeNode(snapshot, id) {
      return false
    }
    flushPendingFocusOut()
    // 1. Check dialog invoker or dialog action part first (`apps/apple-alerts`).
    if macosHasDialogs && handleAppDialogPress(self, id, snapshot) {
      return true
    }
    // 2. Check authored `href` internal/external navigation (`apps/apple-navigation`).
    if macosHasHrefs && followAppHref(self, id, snapshot) {
      return true
    }
    let target = ExactSceneTarget(
      revision: snapshot.header.revision, node: id, generation: node.generation)
    guard postAppPress(session, target, snapshot) else { return false }
    take()
    return true
  }
}

/// Format macOS `NSEvent` into the canonical 4-line Exact native key event wire payload:
/// `<Chord><Key>\n<Code>\n<repeated>\n<composing>` (matching `apple/swift/FieldKeys.swift`).
func macKeyboardPayload(_ event: NSEvent, composing: Bool) -> String {
  let mods = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
  var chord = ""
  if mods.contains(.shift) { chord += "Shift+" }
  if mods.contains(.control) { chord += "Control+" }
  if mods.contains(.option) { chord += "Alt+" }
  if mods.contains(.command) { chord += "Meta+" }
  let (specialName, code) = macKeyCodeToW3C(event.keyCode)
  let typed: String
  if mods.intersection([.command, .control]).isEmpty, let c = event.characters, !c.isEmpty {
    typed = c
  } else {
    typed = event.charactersIgnoringModifiers ?? ""
  }
  let name = specialName ?? (typed.isEmpty ? "Unidentified" : typed)
  return "\(chord)\(name)\n\(code)\n\(event.isARepeat)\n\(composing)"
}

func macKeyCodeToW3C(_ keyCode: UInt16) -> (String?, String) {
  switch keyCode {
  case 0: return (nil, "KeyA")
  case 1: return (nil, "KeyS")
  case 2: return (nil, "KeyD")
  case 3: return (nil, "KeyF")
  case 4: return (nil, "KeyH")
  case 5: return (nil, "KeyG")
  case 6: return (nil, "KeyZ")
  case 7: return (nil, "KeyX")
  case 8: return (nil, "KeyC")
  case 9: return (nil, "KeyV")
  case 11: return (nil, "KeyB")
  case 12: return (nil, "KeyQ")
  case 13: return (nil, "KeyW")
  case 14: return (nil, "KeyE")
  case 15: return (nil, "KeyR")
  case 16: return (nil, "KeyY")
  case 17: return (nil, "KeyT")
  case 18: return (nil, "Digit1")
  case 19: return (nil, "Digit2")
  case 20: return (nil, "Digit3")
  case 21: return (nil, "Digit4")
  case 22: return (nil, "Digit6")
  case 23: return (nil, "Digit5")
  case 24: return (nil, "Equal")
  case 25: return (nil, "Digit9")
  case 26: return (nil, "Digit7")
  case 27: return (nil, "Minus")
  case 28: return (nil, "Digit8")
  case 29: return (nil, "Digit0")
  case 30: return (nil, "BracketRight")
  case 31: return (nil, "KeyO")
  case 32: return (nil, "KeyU")
  case 33: return (nil, "BracketLeft")
  case 34: return (nil, "KeyI")
  case 35: return (nil, "KeyP")
  case 36: return ("Enter", "Enter")
  case 37: return (nil, "KeyL")
  case 38: return (nil, "KeyJ")
  case 39: return (nil, "Quote")
  case 40: return (nil, "KeyK")
  case 41: return (nil, "Semicolon")
  case 42: return (nil, "Backslash")
  case 43: return (nil, "Comma")
  case 44: return (nil, "Slash")
  case 45: return (nil, "KeyN")
  case 46: return (nil, "KeyM")
  case 47: return (nil, "Period")
  case 48: return ("Tab", "Tab")
  case 49: return (" ", "Space")
  case 50: return (nil, "Backquote")
  case 51: return ("Backspace", "Backspace")
  case 53: return ("Escape", "Escape")
  case 76: return ("Enter", "NumpadEnter")
  case 115: return ("Home", "Home")
  case 116: return ("PageUp", "PageUp")
  case 117: return ("Delete", "Delete")
  case 119: return ("End", "End")
  case 121: return ("PageDown", "PageDown")
  case 123: return ("ArrowLeft", "ArrowLeft")
  case 124: return ("ArrowRight", "ArrowRight")
  case 125: return ("ArrowDown", "ArrowDown")
  case 126: return ("ArrowUp", "ArrowUp")
  case 122: return ("F1", "F1")
  case 120: return ("F2", "F2")
  case 99: return ("F3", "F3")
  case 118: return ("F4", "F4")
  case 96: return ("F5", "F5")
  case 97: return ("F6", "F6")
  case 98: return ("F7", "F7")
  case 100: return ("F8", "F8")
  case 101: return ("F9", "F9")
  case 109: return ("F10", "F10")
  case 103: return ("F11", "F11")
  case 111: return ("F12", "F12")
  case 105: return ("F13", "F13")
  default: return (nil, "")
  }
}

/// Window subclass hooking AppKit's real sequential focus traversal entry points
/// (`selectKeyView(following:/preceding:)`, `selectNextKeyView`, `selectPreviousKeyView`)
/// so the key-view loop rebuilds lazily only when Tab/Full Keyboard Access/VoiceOver traverses.
final class ExactWindow: NSWindow {
  weak var sessionView: SessionView?

  override func selectKeyView(following view: NSView) {
    sessionView?.rebuildKeyViewLoopIfNeeded()
    super.selectKeyView(following: view)
  }

  override func selectKeyView(preceding view: NSView) {
    sessionView?.rebuildKeyViewLoopIfNeeded()
    super.selectKeyView(preceding: view)
  }

  override func selectNextKeyView(_ sender: Any?) {
    sessionView?.rebuildKeyViewLoopIfNeeded()
    super.selectNextKeyView(sender)
  }

  override func selectPreviousKeyView(_ sender: Any?) {
    sessionView?.rebuildKeyViewLoopIfNeeded()
    super.selectPreviousKeyView(sender)
  }

  override func becomeKey() {
    super.becomeKey()
    sessionView?.isWindowKey = true
    if let sessionView {
      activateAppWindowMenus(sessionView)
    }
  }

  override func resignKey() {
    super.resignKey()
    // Update visual window key state without blurring logical text-field focus (`LLP 1252` D3.3).
    sessionView?.isWindowKey = false
    if let sessionView { deactivateAppWindowMenus(sessionView) }
  }
}
