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
      guard let view = views[id], !view.isHiddenOrHasHiddenAncestor, view.acceptsFirstResponder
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

  /// Deliver real keyboard events (`SceneNativeEvent.key = 6`) from `SessionView` or focused
  /// controls with canonical W3C `key\ncode\nrepeated\ncomposing` payload (`apple/swift/FieldKeys.swift`).
  override func keyDown(with event: NSEvent) {
    flushPendingFocusOut()
    if dispatchMacKeyEvent(event) { return }
    super.keyDown(with: event)
  }

  @discardableResult
  func dispatchMacKeyEvent(_ event: NSEvent) -> Bool {
    guard let session, let snapshot else { return false }
    // Pick focused node if it listens to keys, otherwise find the first enabled non-inert key listener.
    var targetId: UInt32?
    if let responder = window?.firstResponder as? NSView {
      var cur: NSView? = responder
      while let v = cur {
        if let box = v as? SceneBoxView, box.listensKey, !box.isDisabled {
          targetId = box.nodeId
          break
        }
        cur = v.superview
      }
    }
    if targetId == nil {
      for id in snapshot.all {
        if let node = snapshot.node(id), (node.flags & SceneFlag.fieldKey) != 0,
          (node.flags & SceneFlag.disabled) == 0, !snapshot.inert(id)
        {
          targetId = id
          break
        }
      }
    }
    guard let id = targetId, let node = snapshot.node(id) else { return false }
    let payload = macKeyboardPayload(event, composing: false)
    let target = ExactSceneTarget(
      revision: snapshot.header.revision, node: id, generation: node.generation)
    if postAppNativeEvent(session, target, 6, payload, snapshot) {
      take()
      return true
    }
    return false
  }

  func performAccessiblePress(_ id: UInt32) -> Bool {
    guard let session, let snapshot, let node = snapshot.node(id),
      snapshot.acceptsTarget(id, generation: node.generation),
      node.flags & (SceneFlag.pressable | SceneFlag.disabled) == SceneFlag.pressable
    else { return false }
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

private func macKeyCodeToW3C(_ keyCode: UInt16) -> (String?, String) {
  switch keyCode {
  case 36: return ("Enter", "Enter")
  case 76: return ("Enter", "NumpadEnter")
  case 48: return ("Tab", "Tab")
  case 49: return (" ", "Space")
  case 51: return ("Backspace", "Backspace")
  case 53: return ("Escape", "Escape")
  case 117: return ("Delete", "Delete")
  case 115: return ("Home", "Home")
  case 119: return ("End", "End")
  case 116: return ("PageUp", "PageUp")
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
}
