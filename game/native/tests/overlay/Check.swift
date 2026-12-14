import AppKit

@MainActor
final class ColorControl: NSControl {
  var events: [String] = []
  private var tracking = false

  override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

  override func viewWillMove(toWindow next: NSWindow?) {
    if let window {
      NotificationCenter.default.removeObserver(
        self, name: NSWindow.didResignKeyNotification, object: window)
    }
    cancelDrag()
    super.viewWillMove(toWindow: next)
    if let next {
      NotificationCenter.default.addObserver(
        self, selector: #selector(windowResigned(_:)), name: NSWindow.didResignKeyNotification,
        object: next)
    }
  }

  @objc private func windowResigned(_ notification: Notification) { cancelDrag() }

  private func cancelDrag() {
    if tracking {
      tracking = false
      events.append("cancel")
    }
  }

  override func mouseDown(with event: NSEvent) {
    tracking = true
    events.append("down")
    updateColor(event)
  }

  override func mouseDragged(with event: NSEvent) {
    guard tracking else { return }
    events.append("drag")
    updateColor(event)
  }

  override func mouseUp(with event: NSEvent) {
    guard tracking else { return }
    tracking = false
    events.append("up")
  }

  private func updateColor(_ event: NSEvent) {
    let x = convert(event.locationInWindow, from: nil).x
    wantsLayer = true
    layer?.backgroundColor =
      NSColor(
        calibratedHue: min(1, max(0, x / bounds.width)), saturation: 1, brightness: 0.9, alpha: 1
      ).cgColor
  }
}

@MainActor
final class RoutingCheck {
  enum Stage { case ready, worldDown, worldDrag, worldUp, secondDown, cancelled, freshClick, close }
  private var stage = Stage.ready
  weak var window: NSWindow?
  let control = ColorControl(frame: NSRect(x: 0, y: 0, width: 90, height: 180))
  var passed = false
  var progress: String { String(describing: stage) }

  func attach(_ view: NSView) {
    window = view.window
    view.addSubview(control)
  }

  private func send(_ type: NSEvent.EventType, x: CGFloat) {
    guard let window,
      let event = NSEvent.mouseEvent(
        with: type, location: NSPoint(x: x, y: 60), modifierFlags: [],
        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
        context: nil, eventNumber: 1, clickCount: 1, pressure: 1)
    else { fatalError("missing game window or mouse event") }
    window.sendEvent(event)
  }

  func record(_ text: String) {
    let counts = text.split(separator: " ").compactMap { Int($0) }
    precondition(counts.count == 4)
    let (down, drag, up, cancel) = (counts[0], counts[1], counts[2], counts[3])
    switch stage {
    case .ready:
      stage = .worldDown
      send(.leftMouseDown, x: 40)
      let pressed = control.layer?.backgroundColor
      send(.leftMouseDragged, x: 180)
      send(.leftMouseUp, x: 180)
      precondition(
        control.events == ["down", "drag", "up"] && control.layer?.backgroundColor != pressed)
      send(.leftMouseDown, x: 180)
    case .worldDown where down > 0:
      precondition(down == 1 && up == 0 && cancel == 0)
      stage = .worldDrag
      send(.leftMouseDragged, x: 40)
    case .worldDrag where drag > 0:
      stage = .worldUp
      send(.leftMouseUp, x: 40)
    case .worldUp where up > 0:
      precondition(down == 1 && up == 1 && cancel == 0 && control.events == ["down", "drag", "up"])
      stage = .secondDown
      send(.leftMouseDown, x: 180)
    case .secondDown where down == 2:
      stage = .cancelled
      window?.resignKey()
      window?.becomeKey()
    case .cancelled where cancel > 0:
      precondition(cancel == 1 && up == 1)
      send(.leftMouseUp, x: 40)
      control.events.removeAll()
      send(.leftMouseDown, x: 40)
      window?.resignKey()
      window?.becomeKey()
      send(.leftMouseUp, x: 180)
      precondition(control.events == ["down", "cancel"])
      send(.leftMouseDown, x: 40)
      let parent = control.superview!
      control.removeFromSuperview()
      parent.addSubview(control)
      send(.leftMouseUp, x: 40)
      precondition(control.events == ["down", "cancel", "down", "cancel"])
      send(.leftMouseDown, x: 40)
      send(.leftMouseUp, x: 40)
      stage = .freshClick
      send(.leftMouseDown, x: 180)
      send(.leftMouseUp, x: 180)
    case .freshClick where up > 1:
      precondition(down == 3 && up == 2 && cancel == 1)
      precondition(control.events == ["down", "cancel", "down", "cancel", "down", "up"])
      stage = .close
      send(.leftMouseDown, x: 40)
      window?.performClose(nil)
    default: break
    }
  }

  func detach() {
    control.removeFromSuperview()
    passed = stage == .close && Array(control.events.suffix(2)) == ["down", "cancel"]
  }
}

@main enum Check {
  @MainActor static func main() {
    let check = RoutingCheck()
    let status = tracking_window(
      Unmanaged.passUnretained(check).toOpaque(),
      { context, view in
        MainActor.assumeIsolated {
          Unmanaged<RoutingCheck>.fromOpaque(context!).takeUnretainedValue().attach(
            Unmanaged<NSView>.fromOpaque(view!).takeUnretainedValue())
        }
      },
      { context, text in
        MainActor.assumeIsolated {
          Unmanaged<RoutingCheck>.fromOpaque(context!).takeUnretainedValue().record(
            String(cString: text!))
        }
      },
      { context in
        MainActor.assumeIsolated {
          Unmanaged<RoutingCheck>.fromOpaque(context!).takeUnretainedValue().detach()
        }
      })
    precondition(status == 0 && check.passed, "Overlay routing stopped at \(check.progress)")
    print("AppKit overlay and game drags passed crossing, focus loss, removal and close")
  }
}
