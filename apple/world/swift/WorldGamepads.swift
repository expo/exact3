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

/// One mounted world owns the connection numbers and its pending inputs.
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
              self.pads.first { $0.controller === controller }?.disconnect()
            }
            self.sample()
          }
        }
      }
      for controller in controllers() { connect(controller) }
    } else {
      for token in tokens { center.removeObserver(token) }
      tokens.removeAll()
      for pad in pads { pad.disconnect(cancel: true) }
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
      guard !needsFocus else { return false }
      guard pad.controller != nil else {
        return pad.flushButtons(handle) && exact_world_gamepad_left(handle, pad.id, pad.leftAt)
      }
      pad.sendChanges(handle, now)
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
    private(set) var controller: GCController?
    private(set) var leftAt: TimeInterval = 0
    let id: UInt32
    let profile: GCExtendedGamepad
    let buttons: [GCControllerButtonInput?]
    var held: UInt32 = 0
    var axes = [Float](repeating: 0, count: 6)
    private var edges: ButtonEdges?
    private var queued: [(UInt8, Bool, TimeInterval)] = []
    private var readLevels = true
    private var sampled: TimeInterval?
    private let activated = ProcessInfo.processInfo.systemUptime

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
      edges = ButtonEdges.listen(self)
      readButtons(activated)
    }

    private func readButtons(_ at: TimeInterval) {
      readLevels = false
      for (i, input) in buttons.enumerated() {
        button(UInt8(i), down: input?.isPressed == true, at: at)
      }
    }

    func button(_ index: UInt8, down: Bool, at: TimeInterval) {
      let bit = UInt32(1) << index
      // Match the host queue bound. After a burst, resample the live levels.
      guard controller != nil, at >= activated, down != (held & bit != 0) else { return }
      guard queued.count < 64 else {
        readLevels = true
        return
      }
      held ^= bit
      queued.append((index, down, at))
    }

    func disconnect(cancel: Bool = false) {
      // Losing activity cancels input. A physical disconnect follows any
      // captured edges for this connection in the same world queue.
      if cancel { queued.removeAll() }
      guard controller != nil else { return }
      leftAt = ProcessInfo.processInfo.systemUptime
      controller = nil
      edges = nil
    }

    func flushButtons(_ handle: OpaquePointer) -> Bool {
      while let (index, down, time) = queued.first {
        guard exact_world_gamepad_button(handle, id, index, down, time) else { return false }
        queued.removeFirst()
      }
      return true
    }

    func sendChanges(_ handle: OpaquePointer, _ now: TimeInterval) {
      let stamp = profile.lastEventTimestamp
      let at = sampled == nil ? activated : (stamp > 0 ? max(stamp, activated) : now)
      guard flushButtons(handle) else { return }
      // Read levels only on activation or overflow. Between those points
      // callbacks own every edge, including ones still on the device queue.
      if readLevels {
        readButtons(at)
        guard flushButtons(handle) else { return }
      }
      guard stamp == 0 || stamp != sampled else { return }
      // The C boundary takes standard stick coordinates, with down positive.
      let values = [
        profile.leftThumbstick.xAxis.value, -profile.leftThumbstick.yAxis.value,
        profile.rightThumbstick.xAxis.value, -profile.rightThumbstick.yAxis.value,
        profile.leftTrigger.value, profile.rightTrigger.value,
      ]
      for (i, value) in values.enumerated() where axes[i] != value {
        guard exact_world_gamepad_axis(handle, id, UInt8(i), value, at) else { return }
        axes[i] = value
      }
      sampled = stamp
    }
  }

  // The framework has a single pressedChangedHandler per button. Share a
  // subscription only between views of this profile and preserve other clients.
  @MainActor private final class ButtonEdges {
    private static let key = NSObject()
    private final class Link {
      weak var source: ButtonEdges?
    }
    private let pads = NSHashTable<Pad>.weakObjects()
    private var restore: [() -> Void] = []

    static func listen(_ pad: Pad) -> ButtonEdges {
      let key = Unmanaged.passUnretained(Self.key).toOpaque()
      let link = objc_getAssociatedObject(pad.profile, key) as? Link ?? Link()
      let source = link.source ?? ButtonEdges(pad)
      source.pads.add(pad)
      link.source = source
      objc_setAssociatedObject(pad.profile, key, link, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
      return source
    }

    private init(_ pad: Pad) {
      for (index, element) in pad.buttons.enumerated() {
        guard let button = element else { continue }
        let previous = button.pressedChangedHandler
        button.pressedChangedHandler = {
          [weak self, weak profile = pad.profile] button, value, down in
          let stamp = profile?.lastEventTimestamp ?? 0
          let at = stamp > 0 ? stamp : ProcessInfo.processInfo.systemUptime
          previous?(button, value, down)
          let deliver = { @MainActor [weak self] in
            guard let self else { return }
            for pad in self.pads.allObjects { pad.button(UInt8(index), down: down, at: at) }
          }
          if Thread.isMainThread {
            MainActor.assumeIsolated { deliver() }
          } else {
            DispatchQueue.main.async { deliver() }
          }
        }
        // The Swift getter bridges the block to a new closure. Compare the
        // original Objective-C blocks so teardown leaves a newer handler alone.
        let key = #keyPath(GCControllerButtonInput.pressedChangedHandler)
        let installed = button.value(forKey: key) as AnyObject?
        restore.append { [weak button] in
          if let button, (button.value(forKey: key) as AnyObject?) === installed {
            button.pressedChangedHandler = previous
          }
        }
      }
    }

    deinit {
      for remove in restore { remove() }
    }
  }
}
