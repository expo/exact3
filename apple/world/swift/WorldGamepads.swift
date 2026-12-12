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
    var changes: [(pad: Pad, edge: Edge, at: TimeInterval)] = []
    let waits = clock.lock.withLock {
      for pad in pads {
        let captured = pad.inbox.snapshot()
        for edge in captured { changes.append((pad, edge, edge.stamp.at)) }
        if pad.controller == nil {
          let at = max(pad.leftAt, captured.last?.stamp.at ?? 0)
          changes.append((pad, .init(stamp: Stamp(at: at, order: .max), kind: .left), at))
        }
      }
      return pads.flatMap { $0.inbox.waits }
    }
    // A callback left on its former queue may predate another pad’s
    // profile time. Only callbacks ahead of it on that queue inherit
    // its deadline. Later arrivals and other queues remain independent.
    if changes.contains(where: { $0.edge.stamp.outgoing }) {
      changes.sort { $0.edge.stamp.order < $1.edge.stamp.order }
      var deadlines: [ObjectIdentifier: TimeInterval] = [:]
      for i in changes.indices.reversed() {
        let stamp = changes[i].edge.stamp
        guard let stream = stamp.stream else { continue }
        if let end = deadlines[stream] { changes[i].at = min(end, stamp.at) }
        if stamp.outgoing { deadlines[stream] = changes[i].at }
      }
    }
    changes.sort { ($0.at, $0.edge.stamp.order) < ($1.at, $1.edge.stamp.order) }
    for (pad, edge, time) in changes {
      let at = max(time, focusAt)
      switch edge.kind {
      case .button(let index, let down):
        let bit = UInt32(1) << index
        if pad.controller != nil, waits.contains(where: { $0.blocks(index, at: time) }) {
          continue
        }
        if down != (pad.sent & bit != 0) {
          guard exact_world_gamepad_button(handle, pad.id, index, down, at) else { return }
          pad.sent ^= bit
        }
        pad.inbox.consume(edge)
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
  struct Stamp: Comparable {
    let at: TimeInterval
    let order: UInt64
    var stream: ObjectIdentifier?
    var outgoing = false
    var start: TimeInterval = 0

    static func < (lhs: Stamp, rhs: Stamp) -> Bool {
      (lhs.at, lhs.order) < (rhs.at, rhs.order)
    }
  }
  final class ButtonClock: @unchecked Sendable {
    let lock = NSLock()
    // Callback queues share this value only within one view. All accesses
    // to the timestamp and queue registrations hold that view’s lock.
    fileprivate final class Stream: @unchecked Sendable {
      var last: TimeInterval = 0
      // A departure must allow for every earlier assignment or subscription
      // on this queue. Only the ones that have run affect a callback.
      var reserved: TimeInterval = 0
      var floor: TimeInterval = 0
    }
    private let key = DispatchSpecificKey<Stream>()
    private let queues = NSHashTable<DispatchQueue>.weakObjects()
    fileprivate final class Move: @unchecked Sendable {
      let old: DispatchQueue
      let stream: Stream
      let start: TimeInterval
      var at = ProcessInfo.processInfo.systemUptime
      var before: UInt32 = 0
      var observed: [UInt8: Buttons.Observation] = [:]
      var unseen: UInt32 = 0
      var nextStart: TimeInterval?
      var depth = 1
      weak var controller: GCController?
      weak var input: Buttons?

      init(_ old: DispatchQueue, _ stream: Stream, _ controller: GCController, _ input: Buttons) {
        self.old = old
        self.stream = stream
        start = input.checkpoint
        self.controller = controller
        self.input = input
      }
    }
    fileprivate let setters = NSHashTable<Move>.weakObjects()
    private var order: UInt64 = 0

    // A nested setter or subscription can run on either side of a queue
    // change. Read GameController outside the lock, then confirm departures
    // before reserving any more time on the old queues.
    fileprivate func withAssignments(
      refresh: Bool = true, _ body: ([(move: Move, queue: DispatchQueue?)]) -> Void
    ) {
      let active = refresh ? lock.withLock { setters.allObjects } : []
      let assignments = active.map { ($0, $0.controller?.handlerQueue) }
      lock.withLock {
        for (setter, queue) in assignments {
          guard let queue, setter.nextStart == nil, setters.contains(setter) else { continue }
          setter.input?.confirmMove(to: observe(queue))
        }
        body(assignments)
      }
    }

    // A new assignment does not move callbacks already on the old queue.
    // Register even a temporary assignment before its callbacks run.
    func watch(_ controller: GCController, input: Buttons? = nil) -> NSKeyValueObservation {
      controller.observe(\.handlerQueue, options: [.initial, .prior, .old, .new]) {
        [weak self, weak input] pad, change in
        guard let self else { return }
        let actual = change.oldValue == nil ? nil : input?.readLevels()
        self.withAssignments(refresh: change.isPrior) { _ in
          guard let queue = change.isPrior ? change.oldValue : change.newValue else { return }
          let stream = self.observe(queue)
          guard let input else { return }
          guard let actual else {
            input.registration = Move(queue, stream, pad, input)
            return
          }
          var depth = 1
          if change.isPrior {
            input.checkRegistration(on: stream, levels: actual)
            input.registration = nil
            // Setters nested before a departure share the outgoing queue.
            // Each return leaves the next setter on the queue just installed.
            if let outer = input.assignments.last {
              input.observeLevels(actual, for: outer, at: ProcessInfo.processInfo.systemUptime)
              if outer.nextStart == nil {
                outer.depth += 1
                return
              }
            }
          } else {
            guard let current = input.assignments.last else { return }
            current.depth -= 1
            depth = current.depth
            if depth > 0, current.nextStart == nil, current.stream === stream { return }
            input.finishMove(to: stream, levels: actual)
            guard depth > 0 else { return }
          }
          let setter = Move(queue, stream, pad, input)
          setter.depth = depth
          self.setters.add(setter)
          input.beginMove(setter, levels: actual)
        }
      }
    }

    // Enqueue the marker as soon as the controller leaves. A nested
    // setter can return to this queue before the outer setter finishes.
    fileprivate func mark(_ setter: Move) {
      setter.old.async { [weak self, weak setter] in
        guard let self, let setter else { return }
        self.lock.withLock {
          setter.input?.transfers.removeAll { $0 === setter }
        }
      }
    }

    fileprivate func observe(_ queue: DispatchQueue) -> Stream {
      if let stream = queue.getSpecific(key: key) { return stream }
      let stream = Stream()
      queues.add(queue)
      queue.setSpecific(key: key, value: stream)
      return stream
    }

    func record(_ at: TimeInterval, on queue: DispatchQueue?, input: Buttons? = nil) -> Stamp {
      order &+= 1
      guard let queue else { return Stamp(at: at, order: order) }
      let destination = observe(queue)
      input?.checkRegistration(on: destination)
      input?.confirmMove(to: destination)
      guard let stream = DispatchQueue.getSpecific(key: key) else {
        return Stamp(at: at, order: order)
      }
      // An unchanged profile timestamp can span several assignments.
      // The oldest undrained use of this queue owns the callback.
      var start = input?.checkpoint ?? 0
      var end = TimeInterval.infinity
      if let move = input?.transfers.first(where: { $0.stream === stream }) {
        start = move.start
        if move.nextStart == nil {
          // The setter still names this queue. The move cannot precede
          // this callback and may turn out to be a no-op.
          move.at = max(move.at, stream.last, at)
        } else {
          // Only a callback already ahead of this one can move its deadline.
          end = max(move.at, stream.floor)
          move.at = end
        }
      }
      stream.floor = max(stream.floor, start.nextUp)
      stream.last = max(stream.last, min(at, end), stream.floor)
      return Stamp(
        at: min(stream.last, end), order: order, stream: ObjectIdentifier(stream),
        outgoing: end.isFinite, start: start)
    }

    deinit {
      for queue in queues.allObjects { queue.setSpecific(key: key, value: nil) }
    }
  }

  struct Edge {
    enum Kind {
      case button(UInt8, Bool)
      case left
    }
    let stamp: Stamp
    let kind: Kind
  }

  // A profile can call its handler on a private queue. Keep actual changes
  // until the main actor can order them with samples from the other pads.
  final class Buttons: @unchecked Sendable {
    final class Source: Sendable {}
    private struct Subscription {
      let source: Source
      let start: Stamp
      var awaitingLevel = true
    }
    private var subscriptions: [UInt8: Subscription] = [:]
    let activated = ProcessInfo.processInfo.systemUptime
    private let clock: ButtonClock
    private var accepting = true
    private static let capacity = 64
    private var pending: [Edge] = []
    private var changed: [UInt8: Edge] = [:]
    private var latest: [UInt8: Stamp] = [:]
    private var delivered: [UInt8: (stamp: Stamp, down: Bool)] = [:]
    private var late: UInt32 = 0
    private var captured: UInt32 = 0
    // Each pressedChangedHandler call flips one bit. Counting those
    // flips works even when a newer queue delivers its callback first.
    private var parity: UInt32 = 0
    fileprivate private(set) var checkpoint: TimeInterval = 0
    fileprivate var registration: ButtonClock.Move?
    // Setters finish in nesting order. Queue markers can arrive in any
    // order, even before the corresponding setter finishes.
    fileprivate private(set) var assignments: [ButtonClock.Move] = []
    fileprivate var transfers: [ButtonClock.Move] = []
    let inputs: [GCControllerButtonInput?]

    init(_ clock: ButtonClock, _ inputs: [GCControllerButtonInput?]) {
      self.clock = clock
      self.inputs = inputs
    }

    func readLevels() -> UInt32 {
      var value: UInt32 = 0
      for (i, input) in inputs.enumerated() where input?.isPressed == true { value |= 1 << i }
      return value
    }

    // A sample includes its own time. A callback belongs strictly after
    // the start of its assignment. A resolved level blocks no events.
    struct Observation {
      let at: TimeInterval
      let waitFrom: TimeInterval?
    }

    // Copy the pending levels with the edges while holding the view’s lock.
    struct Wait {
      let deadline: TimeInterval
      let unseen: UInt32
      let observed: [UInt8: Observation]

      func blocks(_ index: UInt8, at time: TimeInterval) -> Bool {
        guard deadline < time else { return false }
        if unseen & (1 << index) != 0 { return true }
        guard let first = observed[index]?.waitFrom else { return false }
        return first <= time
      }
    }

    var waits: [Wait] {
      transfers.map { Wait(deadline: $0.at, unseen: $0.unseen, observed: $0.observed) }
    }

    // A listener installed inside a prior notification sees the old queue
    // at registration but misses the matching notification after the move.
    fileprivate func checkRegistration(on stream: ButtonClock.Stream, levels: UInt32? = nil) {
      guard let registration, registration.stream !== stream else { return }
      self.registration = nil
      registration.at = max(registration.stream.last, ProcessInfo.processInfo.systemUptime)
      beginMove(registration, levels: captured)
      finishMove(to: stream, levels: levels ?? captured)
    }

    fileprivate func observeLevels(
      _ actual: UInt32, for move: ButtonClock.Move, at: TimeInterval? = nil
    ) {
      if move.nextStart == nil {
        move.before = actual
        move.unseen |= parity ^ actual
        return
      }
      // A nested sample can reveal another change after earlier callbacks
      // drained. It cannot hold back a peer event from before that sample.
      let sample = at ?? checkpoint.nextUp
      var unresolved = (parity ^ actual) & ~move.unseen
      while unresolved != 0 {
        let index = UInt8(unresolved.trailingZeroBitCount)
        unresolved &= unresolved - 1
        if move.observed[index] == nil {
          move.observed[index] = Observation(at: sample, waitFrom: sample)
        }
      }
    }

    fileprivate func beginMove(_ move: ButtonClock.Move, levels actual: UInt32) {
      guard accepting else { return }
      if transfers.isEmpty { parity = captured }
      observeLevels(actual, for: move)
      assignments.append(move)
      transfers.append(move)
    }

    fileprivate func confirmMove(to destination: ButtonClock.Stream) {
      guard let move = assignments.last, move.nextStart == nil, move.stream !== destination
      else { return }
      checkpoint = max(move.at, move.stream.reserved)
      move.nextStart = checkpoint
      destination.reserved = max(destination.reserved, checkpoint.nextUp)
      clock.mark(move)
    }

    fileprivate func finishMove(to destination: ButtonClock.Stream, levels actual: UInt32) {
      confirmMove(to: destination)
      guard let move = assignments.popLast() else { return }
      clock.setters.remove(move)
      guard move.nextStart != nil else {
        transfers.removeAll { $0 === move }
        return
      }
      observeLevels(actual, for: move)
    }

    // A polled or reclaimed button no longer waits for callbacks from
    // the old handler. Other buttons keep their own pending changes.
    private func retireHandler(_ index: UInt8) {
      let bit = UInt32(1) << index
      for move in transfers {
        if move.nextStart != nil { move.observed[index] = Observation(at: 0, waitFrom: nil) }
        move.unseen &= ~bit
      }
    }

    func listen(_ index: UInt8, to source: Source) {
      clock.withAssignments { active in
        let start = clock.record(ProcessInfo.processInfo.systemUptime, on: nil)
        let subscription = Subscription(source: source, start: start)
        if subscriptions.updateValue(subscription, forKey: index) != nil {
          retireHandler(index)
        }
        late &= ~(1 << index)
        // Mark the subscription on the queue itself. A pending press keeps
        // its deadline, and a later callback on any button follows the sample.
        if let queue = active.first(where: { $0.move === assignments.last })?.queue {
          let stream = clock.observe(queue)
          stream.reserved = max(stream.reserved, start.at)
          queue.async { [weak clock] in
            clock?.lock.withLock { stream.floor = max(stream.floor, start.at) }
          }
        }
      }
    }

    func capture(
      _ index: UInt8, down: Bool, at: TimeInterval, from source: Source? = nil,
      on queue: DispatchQueue? = nil, initial: Bool = false
    ) {
      clock.lock.withLock {
        guard accepting, source != nil || at >= activated else { return }
        let subscription = subscriptions[index]
        if let source, subscription?.source !== source { return }
        // A callback during the read supersedes the sampled level. Order
        // other initial levels at subscription, before delayed callbacks.
        if subscription?.awaitingLevel == true { subscriptions[index]?.awaitingLevel = false }
        let bit = UInt32(1) << index
        let stamp: Stamp
        if initial {
          guard let subscription, subscription.awaitingLevel else { return }
          for move in transfers where move.nextStart == nil {
            if down { move.before |= bit } else { move.before &= ~bit }
          }
          guard down || latest[index] != nil else { return }
          stamp = subscription.start
        } else {
          // The installed handler proves the callback belongs to this
          // subscription even if the profile still has an older timestamp.
          let time = max(at, subscription?.start.at ?? activated)
          stamp = clock.record(time, on: queue, input: self)
          if source == nil { retireHandler(index) }
        }
        if latest[index].map({ stamp > $0 }) ?? true {
          latest[index] = stamp
          if down { captured |= bit } else { captured &= ~bit }
        }
        if source == nil || initial {
          parity = (parity & ~bit) | (captured & bit)
        } else {
          parity ^= bit
          for move in transfers {
            if stamp.at <= move.start {
              move.unseen ^= bit
            } else if move.nextStart == nil {
              move.unseen &= ~bit
              move.before = (move.before & ~bit) | (captured & bit)
            } else if move.nextStart == stamp.start || move.observed[index]?.waitFrom != nil,
              stamp.at > move.at, stamp.start < (move.observed[index]?.at ?? .infinity)
            {
              // Each queue is serial. Only a callback from an earlier
              // assignment can supersede its first report for this button.
              let pending = down == (move.before & bit != 0)
              move.observed[index] = Observation(
                at: stamp.start, waitFrom: pending ? stamp.start.nextUp : nil)
            }
          }
        }
        enqueue(index, down, stamp)
      }
    }

    private func enqueue(_ index: UInt8, _ down: Bool, _ stamp: Stamp) {
      let edge = Edge(stamp: stamp, kind: .button(index, down))
      let place = pending.lastIndex { $0.stamp <= stamp }.map { $0 + 1 } ?? 0
      pending.insert(edge, at: place)
      if pending.count > Self.capacity {
        let extra = pending.removeLast()
        if case .button(let button, _) = extra.kind, latest[button]?.order == extra.stamp.order {
          // An overflow can displace either half of a late tap. Retain
          // the final captured level even if both halves leave the queue.
          let held = captured & (1 << button) != 0
          changed[button] = Edge(stamp: extra.stamp, kind: .button(button, held))
        }
      }
    }

    func close(cancel: Bool) {
      clock.lock.withLock {
        accepting = false
        registration = nil
        assignments.removeAll()
        transfers.removeAll()
        if cancel { pending.removeAll() }
      }
    }

    // Observing a queue change does not deliver a missing handler’s edge.
    var held: UInt32 { clock.lock.withLock { captured } }

    // Delivery can finish while older callbacks arrive. Decide which
    // callbacks are late only after the host has accepted the newer level.
    func snapshot() -> [Edge] {
      for edge in pending {
        guard case .button(let index, _) = edge.kind, let sent = delivered[index],
          edge.stamp < sent.stamp
        else { continue }
        pending.removeAll { $0.stamp == edge.stamp }
        // Matching levels at a queue change can hide a complete tap.
        // Replay both halves around the last level accepted by the host.
        let bit = UInt32(1) << index
        late ^= bit
        if late & bit == 0 && pending.count + 2 <= Self.capacity {
          // Keep both halves at the accepted position, before any
          // later callback with the same profile timestamp.
          enqueue(index, !sent.down, sent.stamp)
          enqueue(index, sent.down, sent.stamp)
        }
      }
      refill()
      return pending
    }

    private func refill() {
      while accepting, pending.count < Self.capacity,
        let (index, edge) = changed.min(by: { $0.value.stamp < $1.value.stamp })
      {
        changed[index] = nil
        pending.append(edge)
      }
    }

    func consume(_ edge: Edge) {
      clock.lock.withLock {
        if case .button(let index, let down) = edge.kind,
          delivered[index]?.stamp.order != edge.stamp.order
        {
          delivered[index] = (edge.stamp, down)
        }
        if let i = pending.firstIndex(where: { $0.stamp == edge.stamp }) { pending.remove(at: i) }
        refill()
      }
    }
  }

  @MainActor private final class Pad {
    private(set) var controller: GCController?
    private(set) var leftAt: TimeInterval = 0
    let id: UInt32
    let profile: GCExtendedGamepad
    var buttons: [GCControllerButtonInput?] { inbox.inputs }
    let inbox: Buttons
    var sent: UInt32 = 0
    var axes = [Float](repeating: 0, count: 6)
    private var edges: ButtonEdges?
    private var axisStamp: TimeInterval?
    private var queueObservation: NSKeyValueObservation?

    init(_ controller: GCController, _ pad: GCExtendedGamepad, _ id: UInt32, _ clock: ButtonClock) {
      self.controller = controller
      self.id = id
      profile = pad
      // Standard GamepadButton order, including digital and analog triggers.
      inbox = Buttons(
        clock,
        [
          pad.buttonA, pad.buttonB, pad.buttonX, pad.buttonY,
          pad.leftShoulder, pad.rightShoulder, pad.leftTrigger, pad.rightTrigger,
          pad.buttonOptions, pad.buttonMenu, pad.leftThumbstickButton, pad.rightThumbstickButton,
          pad.dpad.up, pad.dpad.down, pad.dpad.left, pad.dpad.right, pad.buttonHome,
        ])
      queueObservation = clock.watch(controller, input: inbox)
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
          listener.inbox?.capture(UInt8(index), down: down, at: now, from: source, initial: true)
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
