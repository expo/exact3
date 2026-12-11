import Foundation
import GameController

@MainActor
protocol WorldGamepadHost: AnyObject {
  var handle: OpaquePointer? { get }
}

/// Resolve the binding decision once, even if the view wakes during construction.
@MainActor
struct WorldGamepadMount {
  private var pending = true
  private(set) var input: WorldGamepads?

  mutating func attachIfReady(_ host: WorldGamepadHost, center: NotificationCenter = .default)
    -> Bool
  {
    guard pending, let handle = host.handle else { return false }
    var enabled = false
    guard exact_world_gamepad_ready(handle, &enabled) else { return false }
    pending = false
    if enabled { input = WorldGamepads(host, center: center) }
    return enabled
  }
}

/// One mounted world owns these observations. Sampling avoids replacing the
/// single valueChangedHandler shared by every view of a physical controller.
@MainActor
final class WorldGamepads {
  private weak var host: WorldGamepadHost?
  private let center: NotificationCenter
  private var tokens: [NSObjectProtocol] = []
  private var timer: Timer?
  private var pads: [Pad] = []
  private var nextID: UInt32 = 0
  private var needsFocus = false
  private var running = true

  fileprivate init(_ host: WorldGamepadHost, center: NotificationCenter) {
    self.host = host
    self.center = center
  }

  deinit {
    timer?.invalidate()
    for token in tokens { center.removeObserver(token) }
  }

  func setActive(
    _ active: Bool, running: Bool = true,
    controllers: () -> [GCController] = GCController.controllers
  ) {
    self.running = running
    if active == !tokens.isEmpty {
      if !active { sample() }
      return
    }
    needsFocus = active
    if active {
      tokens = [Notification.Name.GCControllerDidConnect, .GCControllerDidDisconnect].map { name in
        center.addObserver(forName: name, object: nil, queue: .main) { [weak self] note in
          guard let controller = note.object as? GCController else { return }
          MainActor.assumeIsolated {
            guard let self, !self.tokens.isEmpty else { return }
            if name == .GCControllerDidConnect {
              self.connect(controller)
            } else {
              self.pads.first { $0.controller === controller }?.controller = nil
            }
            self.sample()
          }
        }
      }
      for controller in controllers() { connect(controller) }
    } else {
      for token in tokens { center.removeObserver(token) }
      tokens.removeAll()
      for pad in pads { pad.controller = nil }
    }
    sample()
  }

  private func connect(_ controller: GCController) {
    guard let profile = controller.extendedGamepad,
      !pads.contains(where: { $0.controller === controller })
    else { return }
    pads.append(Pad(controller, profile, nextID))
    nextID &+= 1
  }

  func sample() {
    guard let host, let handle = host.handle else { return }
    defer { withExtendedLifetime(host) {} }
    if needsFocus { needsFocus = !exact_world_set_focus(handle, true) }
    let now = ProcessInfo.processInfo.systemUptime
    // Retain a refused leave until the mount has room. A reconnect gets a
    // fresh id so that retry can never release the replacement's controls.
    pads.removeAll { pad in
      guard pad.controller != nil else {
        return exact_world_gamepad_left(handle, pad.id, now)
      }
      if !needsFocus { pad.sendChanges(handle, now) }
      return false
    }
    // A visible world can still tick after losing key-window focus. Keep
    // retrying departures there, and defer retries while the world sleeps.
    if !running || (pads.isEmpty && !needsFocus) {
      timer?.invalidate()
      timer = nil
    } else if timer == nil {
      let tick = Timer(timeInterval: 1.0 / 120, repeats: true) { [weak self] _ in
        MainActor.assumeIsolated { self?.sample() }
      }
      RunLoop.main.add(tick, forMode: .common)
      timer = tick
    }
  }

  @MainActor private final class Pad {
    var controller: GCController?
    let id: UInt32
    let profile: GCExtendedGamepad
    let buttons: [GCControllerButtonInput?]
    var held: UInt32 = 0
    var axes = [Float](repeating: 0, count: 6)
    var sampled: TimeInterval = 0

    init(_ controller: GCController, _ pad: GCExtendedGamepad, _ id: UInt32) {
      self.controller = controller
      self.id = id
      profile = pad
      // Standard GamepadButton order, including digital and analog triggers.
      buttons = [
        pad.buttonA, pad.buttonB, pad.buttonX, pad.buttonY,
        pad.leftShoulder, pad.rightShoulder, pad.leftTrigger, pad.rightTrigger,
        pad.buttonOptions, pad.buttonMenu, pad.leftThumbstickButton, pad.rightThumbstickButton,
        pad.dpad.up, pad.dpad.down, pad.dpad.left, pad.dpad.right, pad.buttonHome,
      ]
    }

    func sendChanges(_ handle: OpaquePointer, _ now: TimeInterval) {
      let stamp = profile.lastEventTimestamp
      guard stamp == 0 || stamp != sampled else { return }
      for (i, button) in buttons.enumerated() {
        let down = button?.isPressed == true
        let bit = UInt32(1) << i
        guard down != (held & bit != 0) else { continue }
        guard exact_world_gamepad_button(handle, id, UInt8(i), down, now) else { return }
        held ^= bit
      }
      // The C boundary takes standard stick coordinates, with down positive.
      let values = [
        profile.leftThumbstick.xAxis.value, -profile.leftThumbstick.yAxis.value,
        profile.rightThumbstick.xAxis.value, -profile.rightThumbstick.yAxis.value,
        profile.leftTrigger.value, profile.rightTrigger.value,
      ]
      for (i, value) in values.enumerated() where axes[i] != value {
        guard exact_world_gamepad_axis(handle, id, UInt8(i), value, now) else { return }
        axes[i] = value
      }
      sampled = stamp
    }
  }
}
