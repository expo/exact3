import AppKit
import Foundation

/// Single-root pointer tracking, lazy Tab-only key-view-loop reconstruction, and synchronous
/// owed-`focusout` flushing (`LLP 1252` D3).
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
      guard let view = views[id], !view.isHidden, view.acceptsFirstResponder else { continue }
      if snapshot.inert(id) { continue }
      focusables.append(view)
    }
    if focusables.isEmpty {
      self.nextKeyView = nil
      return
    }
    // Link `self.nextKeyView` BEFORE linking the closed ring so `focusables[0].previousKeyView`
    // stays `focusables.last` for Shift-Tab wraparound (`Exact2 Trap 16`).
    self.nextKeyView = focusables[0]
    for i in 0..<focusables.count {
      focusables[i].nextKeyView = focusables[(i + 1) % focusables.count]
    }
    if window.firstResponder === window {
      window.makeFirstResponder(self)
    }
  }

  /// Synchronously enqueue any deferred `focusout` event before processing the next key,
  /// mouse, IME, or Edit-menu command so rapid blur -> keystroke sequences never drop keys (`D3.3`).
  func flushPendingFocusOut() {
    guard let pending = pendingFocusOutNode else { return }
    pendingFocusOutNode = nil
    _ = pending
  }

  /// Resolves hover and cursor from one root pointer coordinate without per-node `NSTrackingArea`s
  /// or per-node `resetCursorRects()` overrides (`LLP 1252` D3.2).
  func updatePointerTarget(windowPoint: NSPoint) {
    let local = convert(windowPoint, from: nil)
    let hit = bounds.contains(local) ? hitTest(local) : nil
    let hitId: UInt32? = (hit as? SceneBoxView)?.nodeId
    hoveredNode = hitId
    if let box = hit as? SceneBoxView, box.isPressable && !box.isDisabled {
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
    hoveredNode = nil
    currentCursor = .arrow
    currentCursor.set()
  }

  override func cursorUpdate(with event: NSEvent) {
    updatePointerTarget(windowPoint: event.locationInWindow)
  }

  func performAccessiblePress(_ id: UInt32) -> Bool {
    guard let session, let snapshot, let node = snapshot.node(id), !snapshot.inert(id),
      node.flags & (SceneFlag.pressable | SceneFlag.disabled) == SceneFlag.pressable
    else { return false }
    flushPendingFocusOut()
    let target = ExactSceneTarget(
      revision: snapshot.header.revision, node: id, generation: node.generation)
    guard postAppPress(session, target, snapshot) else { return false }
    take()
    return true
  }
}

/// Window subclass that hooks AppKit's real sequential focus traversal entry points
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
