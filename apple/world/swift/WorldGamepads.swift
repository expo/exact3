import Foundation
import GameController
import QuartzCore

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
  private let clock = ButtonClock()
  private var pads: [Pad] = []
  private var nextID: UInt32 = 0
  private var needsFocus = false
  private var focusAt: TimeInterval = 0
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
    pads.append(Pad(controller, profile, nextID, clock))
    nextID &+= 1
  }

  func sample() {
    guard let host, let handle = host.handle else { return }
    defer { withExtendedLifetime(host) {} }
    if needsFocus && exact_world_set_focus(handle, true) {
      // The host sorts by time and ignores controls that precede focus.
      focusAt = CACurrentMediaTime()
      needsFocus = false
    }
    if !needsFocus { submit(handle) }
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

  // Rust can only order events that fit in the same tick. Offer earlier
  // transitions first even when the mount will admit just one more event.
  private func submit(_ handle: OpaquePointer) {
    let now = ProcessInfo.processInfo.systemUptime
    for pad in pads where pad.controller != nil { pad.readButtons(now) }
    // A handoff can span two controllers. Take one snapshot without calling
    // GameController or the host while callbacks wait on the lock.
    var changes: [(pad: Pad, edge: Edge)] = []
    clock.lock.withLock {
      for pad in pads {
        let captured = pad.inbox.pending
        for edge in captured { changes.append((pad, edge)) }
        if pad.controller == nil {
          let at = max(pad.leftAt, captured.last?.stamp.at ?? 0)
          changes.append((pad, .init(stamp: (at, .max), kind: .left)))
        }
      }
    }
    changes.sort { $0.edge.stamp < $1.edge.stamp }
    for (pad, edge) in changes {
      let at = max(edge.stamp.at, focusAt)
      switch edge.kind {
      case .button(let index, let down):
        guard exact_world_gamepad_button(handle, pad.id, index, down, at) else { return }
        pad.inbox.consume()
      case .left:
        guard exact_world_gamepad_left(handle, pad.id, at) else { return }
        pads.removeAll { $0 === pad }
      }
    }
    for pad in pads { pad.sendAxes(handle, now, focusAt) }
  }

  // lastEventTimestamp covers the whole profile. A stick can advance it
  // before a queued press runs. Keep the order of callbacks on the same
  // handler queue, even when the next profile reports an earlier time.
  typealias Stamp = (at: TimeInterval, order: UInt64)
  final class ButtonClock: @unchecked Sendable {
    let lock = NSLock()
    // Callback queues share this value only within one view. All accesses
    // to the timestamp and queue registrations hold that view’s lock.
    private final class Stream: @unchecked Sendable { var last: TimeInterval = 0 }
    private let key = DispatchSpecificKey<Stream>()
    private let queues = NSHashTable<DispatchQueue>.weakObjects()
    private var order: UInt64 = 0

    // A new assignment does not move callbacks already on the old queue.
    // Register even a temporary assignment before its callbacks run.
    func watch(_ controller: GCController) -> NSKeyValueObservation {
      controller.observe(\.handlerQueue, options: [.initial, .new]) { [weak self] _, change in
        guard let self, let queue = change.newValue else { return }
        self.lock.withLock { self.observe(queue) }
      }
    }

    private func observe(_ queue: DispatchQueue) {
      guard !queues.contains(queue) else { return }
      queues.add(queue)
      queue.setSpecific(key: key, value: Stream())
    }

    func record(_ at: TimeInterval, on queue: DispatchQueue?) -> Stamp {
      order &+= 1
      guard let queue else { return (at, order) }
      observe(queue)
      guard let stream = DispatchQueue.getSpecific(key: key) else { return (at, order) }
      stream.last = max(at, stream.last)
      return (stream.last, order)
    }

    deinit {
      for queue in queues.allObjects { queue.setSpecific(key: key, value: nil) }
    }
  }

  private struct Edge {
    enum Kind {
      case button(UInt8, Bool)
      case left
    }
    let stamp: Stamp
    let kind: Kind
  }

  // A callback scheduled during installation may report a press that
  // the initial read already saw. Mark just that prefix of the original
  // queue, even if a second queue has started delivering newer input.
  final class InitialRead: @unchecked Sendable {
    private let key = DispatchSpecificKey<Bool>()

    init(_ queue: DispatchQueue) { queue.setSpecific(key: key, value: true) }

    func finish(on queue: DispatchQueue) {
      queue.async { queue.setSpecific(key: self.key, value: nil) }
    }

    var current: Bool { DispatchQueue.getSpecific(key: key) == true }
  }

  struct ButtonLevels {
    enum Change { case none, edge, pair }
    private var awaiting: UInt32 = 0
    private var unmatched: [UInt8: Int] = [:]
    private var observed: [UInt8: (read: InitialRead, down: Bool)] = [:]
    private(set) var held: UInt32 = 0

    mutating func listen(_ index: UInt8) {
      awaiting |= 1 << index
      unmatched[index] = nil
      observed[index] = nil
    }

    mutating func update(
      _ index: UInt8, down: Bool, initial: InitialRead? = nil, callback: Bool = false
    ) -> Change {
      let bit = UInt32(1) << index
      let reading = awaiting & bit != 0
      if let initial {
        guard reading else { return .none }
        observed[index] = (initial, down)
      }
      awaiting &= ~bit
      let changed = down != (held & bit != 0)
      // Pressed callbacks alternate. Across queues, several releases can
      // precede their presses. Pair each with the next opposite callback.
      // A callback during the initial read establishes the level itself.
      if callback && !reading {
        if let prior = observed[index], prior.read.current {
          observed[index] = nil
          if prior.down == down { return .none }
        }
        if !changed {
          unmatched[index, default: 0] += 1
          return .none
        }
        if let count = unmatched[index], count > 0 {
          unmatched[index] = count - 1
          return .pair
        }
      }
      guard changed else { return .none }
      held ^= bit
      return .edge
    }
  }

  // A profile can call its handler on a private queue. Capture the transition
  // there, before a main-thread disconnect can retire the subscription.
  private final class Buttons: @unchecked Sendable {
    final class Source: Sendable {}
    private var sources: [UInt8: Source] = [:]
    let activated = ProcessInfo.processInfo.systemUptime
    private let clock: ButtonClock
    private var last: TimeInterval = 0
    private var accepting = true
    private var buttons = ButtonLevels()
    private(set) var pending: [Edge] = []
    // Once full, coalesce further changes to the final level of each button.
    private var changed: [(index: UInt8, stamp: Stamp)] = []

    init(_ clock: ButtonClock) { self.clock = clock }

    func listen(_ index: UInt8, to source: Source) {
      clock.lock.withLock {
        sources[index] = source
        buttons.listen(index)
      }
    }

    func capture(
      _ index: UInt8, down: Bool, at: TimeInterval, from source: Source? = nil,
      on queue: DispatchQueue? = nil, initial: InitialRead? = nil
    ) {
      clock.lock.withLock {
        if let source, sources[index] !== source { return }
        guard accepting, at >= activated else { return }
        let change = buttons.update(
          index, down: down, initial: initial, callback: source != nil && initial == nil)
        guard change != .none else { return }
        let stamp = clock.record(max(at, last), on: queue)
        last = stamp.at
        enqueue(index, down, stamp)
        if change == .pair { enqueue(index, !down, stamp) }
      }
    }

    private func enqueue(_ index: UInt8, _ down: Bool, _ stamp: Stamp) {
      if pending.count < 64 {
        pending.append(Edge(stamp: stamp, kind: .button(index, down)))
      } else if let i = changed.firstIndex(where: { $0.index == index }) {
        // A second change returns to the level already in the queue.
        changed.remove(at: i)
      } else {
        changed.append((index, stamp))
      }
    }

    func close(cancel: Bool) {
      clock.lock.withLock {
        accepting = false
        if cancel { pending.removeAll() }
      }
    }

    var held: UInt32 { clock.lock.withLock { buttons.held } }

    func consume() {
      clock.lock.withLock {
        pending.removeFirst()
        if accepting && !changed.isEmpty {
          let level = changed.removeFirst()
          enqueue(level.index, buttons.held & (1 << level.index) != 0, level.stamp)
        }
      }
    }
  }

  @MainActor private final class Pad {
    private(set) var controller: GCController?
    private(set) var leftAt: TimeInterval = 0
    let id: UInt32
    let profile: GCExtendedGamepad
    let buttons: [GCControllerButtonInput?]
    let inbox: Buttons
    var axes = [Float](repeating: 0, count: 6)
    private var edges: ButtonEdges?
    private var axisStamp: TimeInterval?
    private var queueObservation: NSKeyValueObservation?

    init(_ controller: GCController, _ pad: GCExtendedGamepad, _ id: UInt32, _ clock: ButtonClock) {
      inbox = Buttons(clock)
      queueObservation = clock.watch(controller)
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
    }

    func readButtons(_ now: TimeInterval) {
      let held = inbox.held
      for (i, input) in buttons.enumerated() {
        guard let input else { continue }
        let down = input.isPressed
        if down != (held & (1 << i) != 0) && edges?.owns(i) != true {
          inbox.capture(UInt8(i), down: down, at: now)
        }
      }
    }

    func disconnect(cancel: Bool = false) {
      // Losing activity cancels input. A physical disconnect follows any
      // captured edges for this connection in the same world queue.
      inbox.close(cancel: cancel)
      guard controller != nil else { return }
      leftAt = ProcessInfo.processInfo.systemUptime
      queueObservation = nil
      controller = nil
      edges = nil
    }

    func sendAxes(_ handle: OpaquePointer, _ now: TimeInterval, _ focusAt: TimeInterval) {
      let stamp = profile.lastEventTimestamp
      let activated = inbox.activated
      let at = axisStamp == nil ? activated : (stamp > 0 ? max(stamp, activated) : now)
      guard stamp == 0 || stamp != axisStamp else { return }
      // The C boundary takes standard stick coordinates, with down positive.
      let values = [
        profile.leftThumbstick.xAxis.value, -profile.leftThumbstick.yAxis.value,
        profile.rightThumbstick.xAxis.value, -profile.rightThumbstick.yAxis.value,
        profile.leftTrigger.value, profile.rightTrigger.value,
      ]
      for (i, value) in values.enumerated() where axes[i] != value {
        guard exact_world_gamepad_axis(handle, id, UInt8(i), value, max(at, focusAt)) else {
          return
        }
        axes[i] = value
      }
      axisStamp = stamp
    }
  }

  // Each queued callback keeps the listeners present when it was scheduled.
  // A later activation gets a new inbox, even on a shared, unstamped profile.
  @MainActor private final class ButtonEdges {
    private static let key = NSObject()
    private final class Link {
      weak var source: ButtonEdges?
    }
    private struct Listener {
      weak var inbox: Buttons?
    }
    private struct Handler {
      let source: Buttons.Source
      weak var button: GCControllerButtonInput?
      let previous: GCControllerButtonValueChangedHandler?
      let installed: AnyObject?

      var ownsHandler: Bool {
        (button?.value(forKey: #keyPath(GCControllerButtonInput.pressedChangedHandler))
          as AnyObject?)
          === installed
      }
    }

    private var listeners: [Listener] = []
    private var handlers: [Int: Handler] = [:]

    static func listen(_ pad: Pad) -> ButtonEdges {
      let key = Unmanaged.passUnretained(Self.key).toOpaque()
      let link = objc_getAssociatedObject(pad.profile, key) as? Link ?? Link()
      let source = link.source ?? ButtonEdges()
      source.add(pad)
      link.source = source
      objc_setAssociatedObject(pad.profile, key, link, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
      return source
    }

    func owns(_ index: Int) -> Bool {
      handlers[index]?.ownsHandler == true
    }

    // GameController calls this block on the device's handler queue, which
    // can be different from the main actor that installs it.
    private nonisolated static func callback(
      _ index: UInt8, _ profile: GCExtendedGamepad, _ source: Buttons.Source,
      _ listeners: [Listener],
      _ previous: GCControllerButtonValueChangedHandler?
    ) -> GCControllerButtonValueChangedHandler {
      { [weak profile] button, value, down in
        let stamp = profile?.lastEventTimestamp ?? 0
        let at = stamp > 0 ? stamp : ProcessInfo.processInfo.systemUptime
        let queue = profile?.device?.handlerQueue
        for listener in listeners {
          listener.inbox?.capture(index, down: down, at: at, from: source, on: queue)
        }
        previous?(button, value, down)
      }
    }

    private func add(_ pad: Pad) {
      listeners.removeAll { $0.inbox == nil }
      listeners.append(Listener(inbox: pad.inbox))
      guard let queue = pad.controller?.handlerQueue else { return }
      let read = InitialRead(queue)
      defer { read.finish(on: queue) }
      for (index, element) in pad.buttons.enumerated() {
        guard let button = element else { continue }
        let old = handlers[index]
        let current = old.flatMap { $0.ownsHandler ? $0 : nil }
        let previous = current == nil ? button.pressedChangedHandler : current?.previous
        // Joining an uninterrupted subscription preserves queued callbacks.
        // Reclaiming it retires callbacks from before the missing changes.
        let source = current?.source ?? Buttons.Source()
        let joining = current == nil ? listeners[...] : listeners.suffix(1)
        for listener in joining {
          listener.inbox?.listen(UInt8(index), to: source)
        }
        button.pressedChangedHandler = Self.callback(
          UInt8(index), pad.profile, source, listeners, previous)
        // Save the Objective-C block before reading the level. The Swift
        // getter bridges it to a new closure, and a client can take over
        // while the level read is in progress.
        let key = #keyPath(GCControllerButtonInput.pressedChangedHandler)
        handlers[index] = Handler(
          source: source, button: button, previous: previous,
          installed: button.value(forKey: key) as AnyObject?)
        let down = button.isPressed
        let now = ProcessInfo.processInfo.systemUptime
        for listener in joining {
          listener.inbox?.capture(UInt8(index), down: down, at: now, from: source, initial: read)
        }
      }
    }

    deinit {
      for handler in handlers.values where handler.ownsHandler {
        handler.button?.pressedChangedHandler = handler.previous
      }
    }
  }
}
