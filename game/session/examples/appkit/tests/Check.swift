import AppKit

@main @MainActor
enum Check {
  static func key(_ window: NSWindow, _ code: UInt16, _ down: Bool) {
    let event = NSEvent.keyEvent(
      with: down ? .keyDown : .keyUp, location: .zero, modifierFlags: [],
      timestamp: 0, windowNumber: window.windowNumber, context: nil, characters: "",
      charactersIgnoringModifiers: "", isARepeat: false, keyCode: code)!
    window.sendEvent(event)
  }

  static func equal(_ a: ScenePicture, _ b: ScenePicture) -> Bool {
    a.tick == b.tick && a.x == b.x && a.coins == b.coins
  }

  static func main() {
    let app = NSApplication.shared
    app.setActivationPolicy(.accessory)
    app.finishLaunching()
    let host = GameWindow()
    let window = host.window!
    host.showWindow(nil)
    window.makeKeyAndOrderFront(nil)
    let view = host.game
    precondition(window.firstResponder === view)
    // The controlled timestamps exercise the same callback as the display link.
    view.setFocused(true)
    let control = Scene(seed: 7)
    control.focus(true)
    control.advance(0)
    view.frame(0)
    key(window, 124, true)
    key(window, 49, true)
    control.key(124, true)
    control.key(49, true)
    control.advance(58_000_000)
    view.frame(58_000_000)
    let a = view.picture
    precondition(a.tick == 3 && a.coins == 1 && equal(a, control.picture()))
    control.key(124, false)
    control.key(49, false)
    key(window, 48, true)
    view.frame(9_000_000_000)
    let b = view.picture
    precondition(b.tick == 0 && b.coins == 0)
    key(window, 49, true)
    view.frame(9_050_000_000)
    precondition(view.picture.coins == 1 && view.picture.x == b.x)
    key(window, 48, true)
    view.frame(12_000_000_000)
    precondition(equal(view.picture, a), "inactive session advanced")
    control.advance(67_000_000)
    view.frame(12_009_000_000)
    precondition(equal(view.picture, control.picture()), "leftover held input or time")

    key(window, 124, true)
    view.frame(12_059_000_000)
    let moving = view.picture
    precondition(moving.x == a.x + 3)
    window.resignKey()
    view.frame(30_000_000_000)
    window.becomeKey()
    view.frame(40_000_000_000)
    view.frame(40_050_000_000)
    precondition(
      view.picture.tick == moving.tick + 3 && view.picture.x == moving.x,
      "focus loss kept time or held input")
    window.close()
    let retired = view.picture
    let reopened = GameWindow()
    reopened.showWindow(nil)
    let next = reopened.game
    next.setFocused(true)
    let nextWindow = reopened.window!
    next.frame(0)
    key(nextWindow, 49, true)
    next.frame(50_000_000)
    key(nextWindow, 49, false)
    view.frame(60_000_000_000)
    precondition(next.picture.coins == 1 && equal(view.picture, retired))
    if CommandLine.arguments.contains("--live-display") {
      next.setFocused(false)
      next.setFocused(true)
      let tick = next.picture.tick
      let deadline = Date(timeIntervalSinceNow: 5)
      while next.picture.tick == tick && Date() < deadline {
        if let event = app.nextEvent(
          matching: .any, until: deadline, inMode: .default, dequeue: true)
        {
          app.sendEvent(event)
        }
        app.updateWindows()
      }
      precondition(next.picture.tick > tick, "the visible view received no display frames")
    }
    nextWindow.close()
    print("AppKit scene switching, focus and window reopening passed")
  }
}
