// Keep the original events for AppKit's input manager, including dead keys and composition.
struct AppShortcutInput {
  private var next: UInt64 = 0
  private var pending: UInt64?
  var hasPendingKey: Bool { pending != nil }
  private enum Input {
    case key(NSEvent)
    case shortcut(UInt32, UInt32)
  }
  private var events: ArraySlice<Input> = []

  private mutating func waiting(_ session: UnsafeMutableRawPointer) -> Bool {
    guard let request = pending else { return false }
    if exact_worker_key_needs_wake(session, request) { return true }
    pending = nil
    return false
  }

  private mutating func didPost(_ session: UnsafeMutableRawPointer) {
    pending = next
    // During replay there can already be input behind this action.
    if !events.isEmpty { _ = waiting(session) }
  }

  @MainActor private static func keyWindow(_ host: SessionView) -> NSWindow? {
    guard let window = macInputWindow(host) else { return nil }
    if window === host.window { return host.isWindowKey ? window : nil }
    return window === host.routeSheets.front ? window : nil
  }

  @MainActor mutating func postKey(
    _ host: SessionView, _ session: UnsafeMutableRawPointer, _ target: ExactSceneTarget,
    _ snapshot: Snapshot, _ event: NSEvent, composing: Bool = false
  ) -> Bool {
    let ordered = Self.keyWindow(host) != nil
    if ordered && hold(event, session) { return true }
    next &+= 1
    let payload = macKeyboardPayload(event, composing: composing)
    guard postAppNativeEventWithRequest(session, target, 6, ordered ? next : 0, payload, snapshot)
    else { return false }
    if ordered { didPost(session) }
    return true
  }

  mutating func post(
    _ session: UnsafeMutableRawPointer, _ target: ExactSceneTarget, _ snapshot: Snapshot
  ) -> Bool {
    guard let authority = snapshot.authority else { return false }
    if waiting(session) {
      events.append(.shortcut(target.node, target.generation))
      return true
    }
    var t = target
    next &+= 1
    guard exact_worker_shortcut(session, &t, authority.raw, next) else { return false }
    didPost(session)
    return true
  }

  mutating func cancel() {
    pending = nil
    events.removeAll()
  }

  mutating func hold(_ event: NSEvent, _ session: UnsafeMutableRawPointer) -> Bool {
    guard pending != nil else { return false }
    switch event.type {
    case .keyDown, .keyUp:
      guard waiting(session) else { return false }
      events.append(.key(event))
      return true
    case .leftMouseDown, .rightMouseDown, .otherMouseDown:
      cancel()
    default:
      break
    }
    return false
  }

  // Let the window-update drain unwind before an editor can publish another change.
  @MainActor mutating func finish(_ host: SessionView, _ request: UInt64) {
    guard pending == request else { return }
    guard !events.isEmpty, let window = Self.keyWindow(host) else {
      cancel()
      return
    }
    DispatchQueue.main.async { [weak host, weak window] in
      guard let host, let window, host.shortcutInput.pending == request else { return }
      host.shortcutInput.pending = nil
      // Stop as soon as a key posts another action. Keep the tail in place across worker turns.
      defer {
        if host.shortcutInput.pending == nil { host.shortcutInput.cancel() }
      }
      while host.shortcutInput.pending == nil, let input = host.shortcutInput.events.popFirst() {
        guard !host.retired, Self.keyWindow(host) === window else { return }
        switch input {
        case .key(let event):
          guard event.window == nil || event.window === window else { return }
          if replayMacEdit(host, window, event) { continue }
          window.sendEvent(event)
        case .shortcut(let node, let generation):
          guard host.performAccessiblePress(node, shortcut: true, queuedGeneration: generation)
          else { return }
        }
      }
    }
  }
}
