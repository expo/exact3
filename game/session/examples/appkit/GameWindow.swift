import AppKit
import QuartzCore

@MainActor
final class Scene {
  private let handle: OpaquePointer

  init(seed: UInt64) {
    guard let handle = scene_start(seed) else { fatalError("Game startup failed") }
    self.handle = handle
  }

  func focus(_ focused: Bool) {
    guard scene_focus(handle, focused) else { fatalError("Game refused focus change") }
  }

  func key(_ code: UInt16, _ down: Bool) {
    guard scene_key(handle, code, down) else { fatalError("Game refused key") }
  }

  @discardableResult
  func advance(_ nanos: UInt64) -> Bool {
    let ticks = scene_advance(handle, nanos)
    guard ticks >= 0 else { fatalError("Game refused display time") }
    return ticks > 0
  }

  func picture() -> ScenePicture {
    var result = ScenePicture()
    guard scene_present(handle, &result) else { fatalError("Game refused presentation") }
    return result
  }

  isolated deinit { scene_close(handle) }
}

@MainActor
final class GameView: NSView {
  private var scenes = [Scene(seed: 7), Scene(seed: 11)]
  private var active = 0
  private var focused = false
  private var link: CADisplayLink?
  private(set) var picture = ScenePicture()

  var isClosed: Bool { scenes.isEmpty }
  override var acceptsFirstResponder: Bool { true }

  func start() {
    picture = scenes[active].picture()
    let link = displayLink(target: self, selector: #selector(refresh(_:)))
    self.link = link
    link.isPaused = !focused
    link.add(to: .main, forMode: .common)
  }

  func setFocused(_ value: Bool) {
    guard !scenes.isEmpty, focused != value else { return }
    focused = value
    scenes[active].focus(value)
    link?.isPaused = !value
  }

  func shutdown() {
    link?.invalidate()
    link = nil
    setFocused(false)
    scenes.removeAll()
  }

  @objc private func refresh(_ sender: CADisplayLink) {
    frame(UInt64(sender.targetTimestamp * 1_000_000_000))
  }

  func frame(_ nanos: UInt64) {
    guard focused else { return }
    let scene = scenes[active]
    guard scene.advance(nanos) else { return }
    picture = scene.picture()
    needsDisplay = true
  }

  override func keyDown(with event: NSEvent) {
    guard focused, !event.isARepeat else { return }
    switch event.keyCode {
    case 48:
      scenes[active].focus(false)
      active = 1 - active
      scenes[active].focus(true)
      picture = scenes[active].picture()
      needsDisplay = true
    case 49, 124:
      scenes[active].key(event.keyCode, true)
    default:
      super.keyDown(with: event)
    }
  }

  override func keyUp(with event: NSEvent) {
    guard focused else { return }
    switch event.keyCode {
    case 49, 124: scenes[active].key(event.keyCode, false)
    case 48: break
    default: super.keyUp(with: event)
    }
  }

  override func draw(_ dirtyRect: NSRect) {
    NSColor.windowBackgroundColor.setFill()
    dirtyRect.fill()
    let name = active == 0 ? "Play" : "Sandbox"
    let seconds = String(format: "%.2f", Double(picture.tick) / 60)
    let status = "\(name)   ·   \(picture.coins) coins   ·   \(seconds) s"
    status.draw(
      at: NSPoint(x: 16, y: bounds.midY + 26),
      withAttributes: [
        .font: NSFont.monospacedSystemFont(ofSize: 18, weight: .medium),
        .foregroundColor: NSColor.labelColor,
      ])
    NSColor.controlAccentColor.setFill()
    let x = CGFloat(picture.x).truncatingRemainder(dividingBy: max(1, bounds.width - 32))
    NSBezierPath(ovalIn: NSRect(x: x, y: bounds.midY - 12, width: 24, height: 24)).fill()
    "→ Move     Space Collect     Tab Switch".draw(
      at: NSPoint(x: 16, y: 16),
      withAttributes: [.foregroundColor: NSColor.secondaryLabelColor])
  }
}

@MainActor
final class GameWindow: NSWindowController, NSWindowDelegate {
  let game = GameView()

  init() {
    let window = NSWindow(
      contentRect: NSRect(x: 0, y: 0, width: 460, height: 180),
      styleMask: [.titled, .closable, .resizable], backing: .buffered, defer: false)
    super.init(window: window)
    window.title = "Game sessions"
    window.isReleasedWhenClosed = false
    window.contentView = game
    window.delegate = self
    window.makeFirstResponder(game)
    window.center()
    game.start()
  }

  required init?(coder: NSCoder) { fatalError("Use init()") }

  func windowDidBecomeKey(_ notification: Notification) { game.setFocused(true) }
  func windowDidResignKey(_ notification: Notification) { game.setFocused(false) }
  func windowWillClose(_ notification: Notification) { game.shutdown() }
}
