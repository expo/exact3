// The framework's writable controller snapshots exercise the real profile mapping.
import Foundation
import GameController
import QuartzCore

private func resumeAndDrain(_ queue: DispatchQueue) {
  queue.resume()
  queue.sync {}
}

private final class World: WorldGamepadHost {
  var enabled = false
  var ready = false
  var checks = 0
  var full = false
  var slots = Int.max
  var refuseFocus = false
  var focused = false
  var focusAt: TimeInterval = 0
  var buttons: [UInt32: Set<UInt8>] = [:]
  var axes: [UInt32: [UInt8: Float]] = [:]
  var departures: [UInt32] = []
  var calls = 0
  var onButton: (() -> Void)?
  var taps: [Bool] = []
  var stamps: [TimeInterval] = []
  var handle: OpaquePointer? { OpaquePointer(Unmanaged.passUnretained(self).toOpaque()) }

  func expectOnePerTick(
    _ input: WorldGamepads, _ states: [[UInt32: Set<UInt8>]], line: UInt = #line
  ) {
    for expected in states {
      slots = 1
      input.sample()
      precondition(buttons == expected, line: line)
    }
  }
}

private func world(_ handle: OpaquePointer) -> World {
  Unmanaged<World>.fromOpaque(UnsafeRawPointer(handle)).takeUnretainedValue()
}

@MainActor func exact_world_gamepad_ready(_ handle: OpaquePointer, _ enabled: inout Bool) -> Bool {
  let w = world(handle)
  w.checks += 1
  enabled = w.enabled
  return w.ready
}

@MainActor func exact_world_set_focus(_ handle: OpaquePointer, _ focused: Bool) -> Bool {
  let w = world(handle)
  if w.refuseFocus { return false }
  w.focused = focused
  if focused { w.focusAt = CACurrentMediaTime() }
  return true
}

@MainActor func exact_world_gamepad_button(
  _ handle: OpaquePointer, _ pad: UInt32, _ button: UInt8, _ down: Bool, _ time: Double
) -> Bool {
  let w = world(handle)
  w.calls += 1
  if w.full || w.slots == 0 { return false }
  precondition(time >= w.focusAt)
  w.slots -= 1
  w.onButton?()
  if button == 5 {
    w.taps.append(down)
    w.stamps.append(time)
  }
  if down {
    w.buttons[pad, default: []].insert(button)
  } else {
    w.buttons[pad]?.remove(button)
  }
  return true
}

@MainActor func exact_world_gamepad_axis(
  _ handle: OpaquePointer, _ pad: UInt32, _ axis: UInt8, _ value: Float, _ time: Double
) -> Bool {
  let w = world(handle)
  w.calls += 1
  if w.full { return false }
  precondition(time >= w.focusAt)
  w.axes[pad, default: [:]][axis] = value
  return true
}

@MainActor func exact_world_gamepad_left(_ handle: OpaquePointer, _ pad: UInt32, _ time: Double)
  -> Bool
{
  let w = world(handle)
  if w.full { return false }
  precondition(time >= w.focusAt)
  w.buttons[pad] = nil
  w.axes[pad] = nil
  w.departures.append(pad)
  return true
}

@main
struct WorldGamepadsTests {
  @MainActor static func until(_ condition: () -> Bool) {
    let deadline = Date().addingTimeInterval(2)
    while !condition() && Date() < deadline {
      _ = RunLoop.main.run(
        mode: .default, before: min(deadline, Date().addingTimeInterval(1.0 / 120)))
    }
    precondition(condition())
  }

  @MainActor static func capturedBeforeDeparture() {
    let center = NotificationCenter()
    let background = DispatchQueue(label: "controller-events")
    let pad = controller(on: background)
    let (world, input) = connect([pad], center: center)
    defer { withExtendedLifetime(input) {} }
    let button = pad.extendedGamepad!.rightShoulder
    button.setValue(1)
    button.setValue(0)
    background.sync {}
    center.post(name: .GCControllerDidDisconnect, object: pad)
    precondition(world.departures == [0] && world.taps == [true, false])
  }

  @MainActor static func reactivation() {
    let center = NotificationCenter()
    let queue = DispatchQueue(label: "delayed", target: .main)
    let pad = controller(on: queue)
    let button = pad.extendedGamepad!.rightShoulder
    button.setValue(1)
    var previous: [Bool] = []
    button.pressedChangedHandler = { _, _, down in previous.append(down) }
    let (first, one) = connect([pad], center: center)
    let (second, two) = connect([pad], center: center)
    queue.suspend()
    button.setValue(0)
    button.setValue(1)
    one.setActive(false)
    one.setActive(true) { [pad] }
    queue.resume()
    until { previous.count == 2 }
    one.sample()
    two.sample()
    precondition(first.taps == [true, true])
    precondition(second.taps == [true, false, true])
    button.setValue(0)
    until { previous.count == 3 }
    one.sample()
    two.sample()
    precondition(first.taps == [true, true, false] && second.taps == [true, false, true, false])
  }

  @MainActor private static func controller(on queue: DispatchQueue) -> GCController {
    let pad = GCController.withExtendedGamepad()
    pad.handlerQueue = queue
    return pad
  }

  @MainActor private static func connect(
    _ pads: [GCController], center: NotificationCenter = NotificationCenter()
  ) -> (World, WorldGamepads) {
    let world = World()
    return (world, connect(world, center, pads))
  }

  @MainActor private static func connect(
    _ world: World, _ center: NotificationCenter, _ pads: [GCController]
  ) -> WorldGamepads {
    world.ready = true
    world.enabled = true
    var mount = WorldGamepadMount()
    precondition(mount.attachIfReady(world, center: center))
    let input = mount.input!
    input.setActive(true) { pads }
    return input
  }

  @MainActor static func handoff() {
    // Writable profiles may report zero. Exercise the profile times for a
    // press at 1, a release at 2 and a stick update at 3 before callbacks.
    let clock = WorldGamepads.ButtonClock()
    let queue = DispatchQueue(label: "handoff")
    let moved = DispatchQueue(label: "new")
    let press = queue.sync { clock.record(3, on: queue) }
    // Changing the assigned queue cannot move an already scheduled release.
    let release = queue.sync { clock.record(2, on: moved) }
    precondition(press.at == 3 && release.at == 3 && press < release)
    precondition(moved.sync { clock.record(2, on: moved).at } == 2)
    precondition(queue.sync { clock.record(4, on: queue).at } == 4)
    // A temporary queue can be gone from both controllers before it
    // delivers its first callback. It still has its own timestamp.
    let temporary = DispatchQueue(label: "temporary")
    let controller = GCController.withExtendedGamepad()
    let observation = clock.watch(controller)
    defer { observation.invalidate() }
    controller.handlerQueue = temporary
    controller.handlerQueue = moved
    temporary.sync {
      let first = clock.record(7, on: moved)
      let second = clock.record(6, on: moved)
      let third = clock.record(5, on: temporary)
      precondition(first.at == 7 && first < second && second < third)
    }
    precondition(moved.sync { clock.record(3, on: moved).at } == 3)
    // A new, unrelated queue can still be delivering an earlier press.
    let independent = DispatchQueue(label: "independent")
    precondition(independent.sync { clock.record(2, on: independent).at } == 2)

    let a = Self.controller(on: DispatchQueue(label: "original"))
    let b = GCController.withExtendedGamepad()
    let south = a.extendedGamepad!.buttonA
    south.setValue(1)
    let (world, input) = connect([a, b])
    a.handlerQueue = queue
    b.handlerQueue = queue
    precondition(world.buttons == [0: [0]])
    queue.suspend()
    b.extendedGamepad!.buttonA.setValue(1)
    south.setValue(0)
    b.extendedGamepad!.leftThumbstick.xAxis.setValue(0.5)
    a.handlerQueue = moved
    resumeAndDrain(queue)
    a.handlerQueue = queue
    // The earlier press must use the only slot. A release first would
    // let the action go up for one tick and turn a handoff into a jump.
    world.expectOnePerTick(input, [[0: [0], 1: [0]], [0: [], 1: [0]]])
    precondition(world.axes[1]?[0] == 0.5)

    // Both callbacks run on one queue. A sample can see any prefix of
    // that queue, but never the later release alone.
    for _ in 0..<64 {
      world.slots = 1
      queue.suspend()
      south.setValue(1)
      b.extendedGamepad!.buttonA.setValue(0)
      queue.resume()
      input.sample()
      queue.sync {}
      input.sample()
      precondition(world.buttons == [0: [0], 1: [0]])
      world.expectOnePerTick(input, [[0: [0], 1: []]])
      world.slots = 2
      b.extendedGamepad!.buttonA.setValue(1)
      south.setValue(0)
      queue.sync {}
      input.sample()
      precondition(world.buttons == [0: [], 1: [0]])
    }
  }

  @MainActor static func secondListener() {
    let center = NotificationCenter()
    let pad = GCController.withExtendedGamepad()
    let button = pad.extendedGamepad!.rightShoulder
    button.setValue(1)
    let (first, one) = connect([pad], center: center)
    precondition(first.taps == [true])
    button.pressedChangedHandler = nil
    button.setValue(0)
    let (second, two) = connect([pad], center: center)
    one.sample()
    two.sample()
    precondition(first.taps == [true, false] && second.taps.isEmpty)
  }

  @MainActor static func overflow() {
    let queue = DispatchQueue(label: "burst")
    let pad = controller(on: queue)
    let profile = pad.extendedGamepad!
    profile.buttonA.setValue(1)
    let (world, input) = connect([pad])
    precondition(world.buttons == [0: [0]])
    for _ in 0..<32 {
      profile.rightShoulder.setValue(1)
      profile.rightShoulder.setValue(0)
    }
    profile.buttonB.setValue(1)
    profile.buttonA.setValue(0)
    profile.buttonB.setValue(0)
    queue.sync {}
    world.slots = 64
    input.sample()
    precondition(world.taps.count == 64 && world.buttons == [0: [0]])
    // More input arrives before the next sample. The missing release
    // must get the next slot even though the controller never went idle.
    profile.rightShoulder.setValue(1)
    queue.sync {}
    world.expectOnePerTick(input, [[0: []], [0: [5]]])
    precondition(world.taps.count == 65)
  }

  @MainActor static func changeDuringSubmission() {
    let pad = GCController.withExtendedGamepad()
    let profile = pad.extendedGamepad!
    profile.buttonA.setValue(1)
    let world = World()
    // Simulate a client taking over and releasing the button between the
    // view’s button and axis samples.
    world.onButton = {
      profile.buttonA.pressedChangedHandler = nil
      profile.buttonA.setValue(0)
    }
    let input = connect(world, NotificationCenter(), [pad])
    precondition(world.buttons == [0: [0]])
    world.onButton = nil
    input.sample()
    precondition(world.buttons == [0: []])
  }

  @MainActor static func moveAfterTakeover() {
    let old = DispatchQueue(label: "before")
    let moved = DispatchQueue(label: "after")
    let pad = controller(on: old)
    let button = pad.extendedGamepad!.rightShoulder
    button.setValue(1)
    let (world, input) = connect([pad])
    button.pressedChangedHandler = nil
    old.suspend()
    button.setValue(0)
    pad.handlerQueue = old
    input.sample()
    precondition(world.taps == [true, false])
    button.setValue(1)
    pad.handlerQueue = moved
    input.sample()
    precondition(world.taps == [true, false, true])
    old.resume()
    for down in [false, true, false] {
      button.setValue(down ? 1 : 0)
      pad.handlerQueue = down ? old : moved
      old.sync {}
      moved.sync {}
      input.sample()
      precondition(world.taps.last == down)
    }
    precondition(world.taps == [true, false, true, false, true, false])
  }

  @MainActor static func reclaimAfterMove(pending: Bool) {
    let old = DispatchQueue(label: "old")
    let active = DispatchQueue(label: "active")
    let pad = controller(on: old)
    let button = pad.extendedGamepad!.rightShoulder
    let center = NotificationCenter()
    let (first, one) = connect([pad], center: center)
    old.suspend()
    defer { old.resume() }
    if pending { button.setValue(1) }
    pad.handlerQueue = active
    button.pressedChangedHandler = nil
    if !pending { button.setValue(1) }
    let (second, two) = connect([pad], center: center)
    one.sample()
    precondition(first.taps == [true] && second.taps == [true])
    button.setValue(0)
    active.sync {}
    one.sample()
    two.sample()
    precondition(first.taps == [true, false] && second.taps == [true, false])
  }

  @MainActor static func reclaimDuringMove(prior: Bool, held: Bool = false) {
    let old = DispatchQueue(label: "old")
    let active = DispatchQueue(label: "active")
    let pad = controller(on: old)
    let button = pad.extendedGamepad!.rightShoulder
    if held { button.setValue(1) }
    let center = NotificationCenter()
    let (first, one) = connect([pad], center: center)
    let second = World()
    var two: WorldGamepads?
    button.pressedChangedHandler = nil
    old.suspend()
    let join: @MainActor @Sendable () -> Void = {
      if !prior { button.setValue(1) }
      two = connect(second, center, [pad])
      if prior { button.setValue(held ? 0 : 1) }
    }
    let token = pad.observe(\.handlerQueue, options: [.prior, .new]) { _, note in
      if note.isPrior == prior { MainActor.assumeIsolated { join() } }
    }
    pad.handlerQueue = active
    token.invalidate()
    button.setValue(0)
    active.sync {}
    one.sample()
    two!.sample()
    if !prior { precondition(first.taps == [true, false] && second.taps == [true, false]) }
    resumeAndDrain(old)
    one.sample()
    two!.sample()
    precondition(first.taps == [true, false] && second.taps == [true, false])
  }

  @MainActor static func joinBeforeNextMove(releaseOnMiddle: Bool) {
    let old = DispatchQueue(label: "old")
    let middle = DispatchQueue(label: "middle")
    let final = DispatchQueue(label: "final")
    let pad = controller(on: old)
    let button = pad.extendedGamepad!.rightShoulder
    let center = NotificationCenter()
    let (first, one) = connect([pad], center: center)
    let second = World()
    var two: WorldGamepads?
    old.suspend()
    middle.suspend()
    let join: @MainActor @Sendable () -> Void = {
      two = connect(second, center, [pad])
      button.setValue(1)
    }
    let token = pad.observe(\.handlerQueue, options: [.prior]) { _, note in
      if note.isPrior { MainActor.assumeIsolated { join() } }
    }
    pad.handlerQueue = middle
    token.invalidate()
    // The second view first learns about the middle queue when it ends.
    if releaseOnMiddle { button.setValue(0) }
    pad.handlerQueue = final
    button.setValue(releaseOnMiddle ? 1 : 0)
    for queue in [final, middle, old] {
      if queue !== final { queue.resume() }
      queue.sync {}
      for _ in 0..<3 {
        first.slots = 1
        second.slots = 1
        one.sample()
        two!.sample()
      }
    }
    let expected = releaseOnMiddle ? [true, false, true] : [true, false]
    precondition(first.taps == expected && second.taps == expected)
  }

  @MainActor static func delayedTakeover() {
    let queue = DispatchQueue(label: "takeover")
    let pad = controller(on: queue)
    let center = NotificationCenter()
    let button = pad.extendedGamepad!.buttonA
    let (first, one) = connect([pad], center: center)
    queue.suspend()
    button.setValue(1)
    button.pressedChangedHandler = nil
    button.setValue(0)
    let (second, two) = connect([pad], center: center)
    resumeAndDrain(queue)
    one.sample()
    two.sample()
    precondition(first.buttons.isEmpty && second.buttons.isEmpty)
    button.setValue(1)
    queue.sync {}
    one.sample()
    two.sample()
    precondition(first.buttons == [0: [0]] && second.buttons == [0: [0]])
  }

  @MainActor static func overtakenTap(restoreQueue: Bool) {
    let old = DispatchQueue(label: "old")
    let new = DispatchQueue(label: "new")
    let pad = controller(on: old)
    let button = pad.extendedGamepad!.rightShoulder
    let (world, input) = connect([pad])
    old.suspend()
    button.setValue(1)
    pad.handlerQueue = new
    button.setValue(0)
    new.sync {}
    input.sample()
    if restoreQueue { pad.handlerQueue = old }
    resumeAndDrain(old)
    input.sample()
    precondition(world.taps == [true, false] && world.buttons == [0: []])
  }

  @MainActor static func consecutiveTaps() {
    let presses = [DispatchQueue(label: "first"), DispatchQueue(label: "second")]
    let releases = DispatchQueue(label: "releases")
    let pad = controller(on: presses[0])
    let button = pad.extendedGamepad!.rightShoulder
    let (world, input) = connect([pad])
    for queue in presses {
      queue.suspend()
      pad.handlerQueue = queue
      button.setValue(1)
      pad.handlerQueue = releases
      button.setValue(0)
      releases.sync {}
    }
    input.sample()
    for queue in presses {
      resumeAndDrain(queue)
      input.sample()
    }
    precondition(world.taps == [true, false, true, false])
  }

  @MainActor static func handoffAfterRepress() {
    let early = DispatchQueue(label: "first")
    let shared = DispatchQueue(label: "shared")
    let a = controller(on: early)
    let b = controller(on: shared)
    let button = a.extendedGamepad!.buttonA
    let (world, input) = connect([a, b])
    early.suspend()
    button.setValue(1)
    a.handlerQueue = shared
    button.setValue(0)
    button.setValue(1)
    shared.sync {}
    resumeAndDrain(early)
    input.sample()
    precondition(world.buttons == [0: [0]])
    shared.suspend()
    b.extendedGamepad!.buttonA.setValue(1)
    button.setValue(0)
    world.slots = 1
    input.sample()
    precondition(world.slots == 1)
    resumeAndDrain(shared)
    input.sample()
    precondition(world.buttons == [0: [0], 1: [0]])
    world.expectOnePerTick(input, [[0: [], 1: [0]]])
  }

  @MainActor static func delayedHandoff() {
    let old = DispatchQueue(label: "delayed")
    let shared = DispatchQueue(label: "shared")
    let a = controller(on: old)
    let b = controller(on: shared)
    let first = a.extendedGamepad!.buttonA
    let second = b.extendedGamepad!.buttonA
    second.setValue(1)
    let (world, input) = connect([a, b])
    old.suspend()
    first.setValue(1)
    a.handlerQueue = shared
    first.setValue(0)
    first.setValue(1)
    second.setValue(0)
    shared.sync {}
    world.slots = 1
    input.sample()
    precondition(world.slots == 1)
    resumeAndDrain(old)
    world.expectOnePerTick(
      input,
      [
        [0: [0], 1: [0]], [0: [], 1: [0]], [0: [0], 1: [0]], [0: [0], 1: []],
      ])
  }

  @MainActor static func moveDuringInstallation(earlyRelease: Bool) {
    let old = DispatchQueue(label: "original")
    let moved = DispatchQueue(label: "moved")
    let pad = controller(on: old)
    let button = pad.extendedGamepad!.rightShoulder
    let delayed = earlyRelease ? old : moved
    delayed.suspend()
    let move: @MainActor @Sendable () -> Void = { pad.handlerQueue = moved }
    let token = button.observe(\.pressedChangedHandler, options: [.new]) { installed, _ in
      if earlyRelease { installed.setValue(1) }
      MainActor.assumeIsolated { move() }
      installed.setValue(earlyRelease ? 0 : 1)
      if earlyRelease { moved.sync {} }
    }
    let (world, input) = connect([pad])
    token.invalidate()
    delayed.resume()
    old.sync {}
    moved.sync {}
    input.sample()
    if !earlyRelease {
      button.setValue(0)
      moved.sync {}
    }
    input.sample()
    precondition(world.taps == [true, false] && !button.isPressed)
  }

  @MainActor static func changesInsideSetter(pressInside: Bool, releaseInside: Bool) {
    let old = DispatchQueue(label: "first")
    let new = DispatchQueue(label: "second")
    let pad = controller(on: old)
    let button = pad.extendedGamepad!.rightShoulder
    let (world, input) = connect([pad])
    old.suspend()
    if !pressInside { button.setValue(1) }
    // An observer can press on the old queue before the setter runs
    // and release on the new queue before the setter returns.
    let observation = pad.observe(\.handlerQueue, options: [.prior, .new]) { controller, note in
      let button = controller.extendedGamepad!.rightShoulder
      if note.isPrior && pressInside {
        button.setValue(1)
      } else if !note.isPrior && releaseInside {
        button.setValue(0)
        new.sync {}
        MainActor.assumeIsolated { input.sample() }
      }
    }
    pad.handlerQueue = new
    observation.invalidate()
    if !releaseInside { button.setValue(0) }
    new.sync {}
    input.sample()
    precondition(world.taps.isEmpty)
    resumeAndDrain(old)
    input.sample()
    precondition(world.taps == [true, false])
  }

  @MainActor static func leaveSharedQueue() {
    let old = DispatchQueue(label: "shared")
    let new = DispatchQueue(label: "separate")
    let a = controller(on: old)
    let b = controller(on: old)
    let (world, input) = connect([a, b])
    old.suspend()
    b.extendedGamepad!.buttonA.setValue(1)
    a.extendedGamepad!.buttonA.setValue(1)
    let observation = a.observe(\.handlerQueue, options: [.new]) { pad, _ in
      pad.extendedGamepad!.buttonA.setValue(0)
      new.sync {}
      resumeAndDrain(old)
    }
    a.handlerQueue = new
    observation.invalidate()
    b.extendedGamepad!.buttonA.setValue(0)
    old.sync {}
    world.expectOnePerTick(
      input,
      [
        [1: [0]], [0: [0], 1: [0]], [0: [], 1: [0]], [0: [], 1: []],
      ])
  }

  @MainActor static func handoffBeforeMarker(insideSetter: Bool, joinDuringMove: Bool) {
    let shared = DispatchQueue(label: "shared")
    let separate = DispatchQueue(label: "separate")
    let a = controller(on: shared)
    let b = controller(on: joinDuringMove ? separate : shared)
    a.extendedGamepad!.buttonA.setValue(1)
    let (world, input) = connect([a, b])
    shared.suspend()
    let drained = DispatchSemaphore(value: 0)
    let resume = DispatchSemaphore(value: 0)
    let handoff: @MainActor @Sendable () -> Void = {
      if joinDuringMove { b.handlerQueue = shared }
      b.extendedGamepad!.buttonA.setValue(1)
      a.extendedGamepad!.buttonA.setValue(0)
      // Stop after both callbacks but before the marker that clears the move.
      shared.async {
        drained.signal()
        resume.wait()
      }
    }
    let sample: @MainActor @Sendable () -> Void = {
      shared.resume()
      precondition(drained.wait(timeout: .now() + 5) == .success)
      world.slots = 1
      input.sample()
      resume.signal()
      precondition(world.buttons == [0: [0], 1: [0]])
    }
    if !joinDuringMove { handoff() }
    let observation = a.observe(\.handlerQueue, options: [.prior, .new]) { _, note in
      if note.isPrior && joinDuringMove { MainActor.assumeIsolated { handoff() } }
      if !note.isPrior && insideSetter { MainActor.assumeIsolated { sample() } }
    }
    a.handlerQueue = separate
    observation.invalidate()
    if !insideSetter { sample() }
    shared.sync {}
    world.expectOnePerTick(input, [[0: [], 1: [0]]])
  }

  enum Join: CaseIterable { case queue, afterRelease, beforeRelease, unchangedAfterRelease }

  @MainActor static func handoffWithJoin(_ join: Join) {
    let old = DispatchQueue(label: "old")
    let other = DispatchQueue(label: "other")
    let a = controller(on: old)
    let b = controller(on: other)
    let beforeRelease = join == .beforeRelease
    let held = beforeRelease ? a : b
    held.extendedGamepad!.buttonA.setValue(1)
    let (world, input) = connect([a, b])
    let second = World()
    var joined: WorldGamepads?
    let reclaim = join != .queue
    if reclaim { a.extendedGamepad!.buttonB.pressedChangedHandler = nil }
    old.suspend()
    if !beforeRelease { a.extendedGamepad!.buttonA.setValue(1) }
    let handoff: @MainActor @Sendable () -> Void = {
      guard joined == nil else { return }
      b.extendedGamepad!.buttonA.setValue(beforeRelease ? 1 : 0)
      other.sync {}
      if beforeRelease { a.extendedGamepad!.buttonB.setValue(1) }
      if reclaim {
        joined = connect(second, NotificationCenter(), [a])
      } else {
        b.handlerQueue = old
      }
      if beforeRelease { a.extendedGamepad!.buttonA.setValue(0) }
      if join == .unchangedAfterRelease { a.handlerQueue = old }
    }
    let observation = a.observe(\.handlerQueue, options: [.prior, .new]) { _, note in
      if note.isPrior == reclaim { MainActor.assumeIsolated { handoff() } }
    }
    a.handlerQueue = reclaim ? other : DispatchQueue(label: "new")
    observation.invalidate()
    if !beforeRelease {
      input.sample()
      precondition(world.buttons == [1: [0]])
    }
    resumeAndDrain(old)
    let states: [[UInt32: Set<UInt8>]] =
      beforeRelease
      ? [[0: [0], 1: [0]], [0: [0, 1], 1: [0]], [0: [1], 1: [0]]]
      : [[0: [0], 1: [0]], [0: [0], 1: []]]
    world.expectOnePerTick(input, states)
    joined?.sample()
  }

  @MainActor static func overlappingMoves(swap: Bool, unchanged: Bool) {
    let left = DispatchQueue(label: "left")
    let right = DispatchQueue(label: "right")
    let a = controller(on: left)
    let b = controller(on: swap ? right : left)
    let (world, input) = connect([a, b])
    if swap { right.suspend() }
    b.extendedGamepad!.buttonA.setValue(1)
    if !swap { left.sync {} }
    let transfer: @MainActor @Sendable () -> Void = {
      if swap {
        b.handlerQueue = left
      } else {
        a.extendedGamepad!.buttonA.setValue(1)
        right.sync {}
      }
      b.extendedGamepad!.buttonA.setValue(0)
      left.sync {}
    }
    let observation = a.observe(\.handlerQueue, options: [.new]) { _, _ in
      MainActor.assumeIsolated { transfer() }
    }
    a.handlerQueue = unchanged ? left : right
    observation.invalidate()
    if swap { right.resume() }
    left.sync {}
    right.sync {}
    let states: [[UInt32: Set<UInt8>]] =
      swap ? [[1: [0]], [1: []]] : [[1: [0]], [0: [0], 1: [0]], [0: [0], 1: []]]
    world.expectOnePerTick(input, states)
  }

  @MainActor static func overlappingTap(unchanged: Bool, delayed: Bool, slots: Int) {
    let left = DispatchQueue(label: "left")
    let right = DispatchQueue(label: "right")
    let a = controller(on: left)
    let b = controller(on: right)
    let (world, input) = connect([a, b])
    right.suspend()
    if delayed { left.suspend() }
    b.extendedGamepad!.rightShoulder.setValue(1)
    // B joins A’s queue between notifications. Its release belongs
    // after its press even if A leaves the queue before either runs.
    let transfer: @MainActor @Sendable () -> Void = {
      b.handlerQueue = left
      b.extendedGamepad!.rightShoulder.setValue(0)
      a.extendedGamepad!.rightShoulder.setValue(1)
      if !delayed { left.sync {} }
    }
    let observation = a.observe(\.handlerQueue, options: [.prior, .new]) { _, note in
      if note.isPrior != unchanged { MainActor.assumeIsolated { transfer() } }
    }
    a.handlerQueue = unchanged ? left : right
    observation.invalidate()
    if delayed { left.resume() }
    left.sync {}
    resumeAndDrain(right)
    for _ in 0..<3 {
      world.slots = slots
      input.sample()
    }
    precondition(world.buttons == [0: [5], 1: []])
    precondition(world.taps == [true, false, true] && world.stamps == world.stamps.sorted())
  }

  @MainActor static func nestedMove() {
    let old = DispatchQueue(label: "old")
    let middle = DispatchQueue(label: "middle")
    let new = DispatchQueue(label: "new")
    let pad = controller(on: old)
    let peer = controller(on: middle)
    let (world, input) = connect([pad, peer])
    old.suspend()
    pad.extendedGamepad!.rightShoulder.setValue(1)
    let observation = pad.observe(\.handlerQueue, options: [.new]) { controller, _ in
      if controller.handlerQueue === middle { controller.handlerQueue = new }
    }
    pad.handlerQueue = middle
    observation.invalidate()
    // Draining the intermediate queue cannot retire the first move.
    middle.sync {}
    pad.extendedGamepad!.rightShoulder.setValue(0)
    new.sync {}
    resumeAndDrain(old)
    input.sample()
    precondition(world.taps == [true, false])
  }

  enum PriorTap: CaseIterable { case pending, drained, repress }

  @MainActor static func nestedPriorTap(_ tap: PriorTap) {
    let old = DispatchQueue(label: "old")
    let middle = DispatchQueue(label: "middle")
    let temporary = DispatchQueue(label: "temporary")
    let pad = controller(on: old)
    let (world, input) = connect([pad])
    old.suspend()
    temporary.suspend()
    // Only the nested setter sees the button held on the old queue.
    let token = pad.observe(\.handlerQueue, options: [.prior, .new]) { controller, note in
      let button = controller.extendedGamepad!.rightShoulder
      if note.isPrior && controller.handlerQueue === old && !button.isPressed {
        button.setValue(1)
        controller.handlerQueue = middle
      } else if tap != .pending && note.isPrior && controller.handlerQueue === old {
        resumeAndDrain(old)
        old.suspend()
        if tap == .repress { button.setValue(0) }
      } else if !note.isPrior && controller.handlerQueue === middle {
        controller.handlerQueue = temporary
        button.setValue(tap == .repress ? 1 : 0)
      }
    }
    pad.handlerQueue = .init(label: "final")
    token.invalidate()
    middle.sync {}
    resumeAndDrain(temporary)
    if tap == .repress {
      world.expectOnePerTick(input, [[0: [5]]])
      resumeAndDrain(old)
      world.expectOnePerTick(input, [[0: []], [0: [5]]])
      return
    }
    defer { if tap == .drained { old.resume() } }
    if tap == .pending {
      input.sample()
      precondition(world.taps.isEmpty)
      resumeAndDrain(old)
    }
    world.expectOnePerTick(input, [[0: [5]], [0: []]])
  }

  @MainActor static func nestedReturn(pressOnOriginal: Bool) {
    let old = DispatchQueue(label: "original")
    let middle = DispatchQueue(label: "temporary")
    let pad = controller(on: old)
    let (world, input) = connect([pad])
    old.suspend()
    middle.suspend()
    if pressOnOriginal { pad.extendedGamepad!.rightShoulder.setValue(1) }
    let observation = pad.observe(\.handlerQueue, options: [.new]) { controller, _ in
      guard controller.handlerQueue === middle else { return }
      let button = controller.extendedGamepad!.rightShoulder
      button.setValue(pressOnOriginal ? 0 : 1)
      controller.handlerQueue = old
      if !pressOnOriginal { button.setValue(0) }
    }
    pad.handlerQueue = middle
    observation.invalidate()
    resumeAndDrain(old)
    resumeAndDrain(middle)
    world.expectOnePerTick(input, [[0: [5]], [0: []]])
    precondition(world.taps == [true, false])
  }

  @MainActor static func earlyMarker(repress: Bool) {
    let old = DispatchQueue(label: "old")
    let middle = DispatchQueue(label: "middle")
    let new = DispatchQueue(label: "new")
    let pad = controller(on: old)
    let (world, input) = connect([pad])
    let button = pad.extendedGamepad!.rightShoulder
    old.suspend()
    button.setValue(1)
    let observation = pad.observe(\.handlerQueue, options: [.new]) { _, _ in
      resumeAndDrain(old)
      // The press itself enqueues the marker. Wait for it too.
      old.sync {}
    }
    pad.handlerQueue = middle
    observation.invalidate()
    input.sample()
    precondition(world.taps == [true])
    middle.suspend()
    if repress { button.setValue(0) }
    pad.handlerQueue = new
    button.setValue(repress ? 1 : 0)
    new.sync {}
    input.sample()
    precondition(world.taps == (repress ? [true] : [true, false]))
    resumeAndDrain(middle)
    input.sample()
    precondition(world.taps == (repress ? [true, false, true] : [true, false]))
  }

  @MainActor static func delayedSetterTap() {
    let old = DispatchQueue(label: "old")
    let new = DispatchQueue(label: "new")
    let a = controller(on: old)
    let b = controller(on: new)
    b.extendedGamepad!.buttonA.setValue(1)
    let (world, input) = connect([a, b])
    old.suspend()
    new.suspend()
    // Both samples see A up. Only the deferred release reveals its press.
    let release: @MainActor @Sendable () -> Void = { b.extendedGamepad!.buttonA.setValue(0) }
    let token = a.observe(\.handlerQueue, options: [.prior, .new]) { controller, note in
      if !note.isPrior { MainActor.assumeIsolated { release() } }
      controller.extendedGamepad!.buttonA.setValue(note.isPrior ? 1 : 0)
    }
    a.handlerQueue = new
    token.invalidate()
    resumeAndDrain(new)
    input.sample()
    precondition(world.buttons == [1: [0]])
    resumeAndDrain(old)
    world.expectOnePerTick(
      input,
      [
        [0: [0], 1: [0]], [0: [0], 1: []], [0: [], 1: []],
      ])
  }

  @MainActor static func releaseBetweenMoves(nested: Bool) {
    let idle = DispatchQueue(label: "idle")
    let middle = DispatchQueue(label: "middle")
    let active = DispatchQueue(label: "active")
    let other = DispatchQueue(label: "other")
    let a = controller(on: idle)
    let b = controller(on: other)
    b.extendedGamepad!.buttonA.setValue(1)
    let (world, input) = connect([a, b])
    idle.suspend()
    defer { idle.resume() }
    middle.suspend()
    let change: @MainActor @Sendable () -> Void = {
      b.extendedGamepad!.buttonA.setValue(0)
      other.sync {}
      a.extendedGamepad!.buttonA.setValue(1)
      a.handlerQueue = active
      a.extendedGamepad!.buttonA.setValue(0)
    }
    let token = a.observe(\.handlerQueue, options: [.new]) { controller, _ in
      if nested && controller.handlerQueue === middle { MainActor.assumeIsolated { change() } }
    }
    a.handlerQueue = middle
    token.invalidate()
    if !nested { change() }
    active.sync {}
    // Only A’s release depends on the press waiting on the middle queue.
    world.expectOnePerTick(input, [[1: []]])
    resumeAndDrain(middle)
    world.expectOnePerTick(input, [[0: [0], 1: []], [0: [], 1: []]])
  }

  @MainActor static func idleOuterQueue(repress: Bool) {
    let idle = DispatchQueue(label: "idle")
    let middle = DispatchQueue(label: "middle")
    let new = DispatchQueue(label: "new")
    let pad = controller(on: idle)
    pad.extendedGamepad!.rightShoulder.setValue(1)
    let (world, input) = connect([pad])
    idle.suspend()
    defer { idle.resume() }
    middle.suspend()
    let observation = pad.observe(\.handlerQueue, options: [.new]) { controller, _ in
      guard controller.handlerQueue === middle else { return }
      let button = controller.extendedGamepad!.rightShoulder
      button.setValue(0)
      controller.handlerQueue = new
      if repress {
        // The second press arrives before the release, both inside the setter.
        button.setValue(1)
        new.sync {}
        resumeAndDrain(middle)
      }
    }
    pad.handlerQueue = middle
    observation.invalidate()
    if !repress {
      resumeAndDrain(middle)
    }
    input.sample()
    precondition(world.taps == (repress ? [true, false, true] : [true, false]))
  }

  @MainActor static func nestedRepress(drainDuringPrior: Bool, pendingRelease: Bool) {
    let old = DispatchQueue(label: "old")
    let middle = DispatchQueue(label: "middle")
    let new = DispatchQueue(label: "new")
    let pad = controller(on: old)
    let button = pad.extendedGamepad!.rightShoulder
    button.setValue(1)
    let (world, input) = connect([pad])
    old.suspend()
    middle.suspend()
    button.setValue(0)
    // The first observation sees a release. The press that follows
    // still belongs to the old queue, even if it arrives after the move.
    let observation = pad.observe(\.handlerQueue, options: [.prior, .new]) { controller, note in
      let button = controller.extendedGamepad!.rightShoulder
      if note.isPrior && controller.handlerQueue === old {
        button.setValue(1)
        if drainDuringPrior {
          resumeAndDrain(old)
        }
      } else if !note.isPrior && controller.handlerQueue === middle {
        if pendingRelease { button.setValue(0) }
        controller.handlerQueue = new
      }
    }
    pad.handlerQueue = middle
    observation.invalidate()
    button.setValue(pendingRelease ? 1 : 0)
    new.sync {}
    if !drainDuringPrior { old.resume() }
    old.sync {}
    input.sample()
    let complete = [true, false, true, false]
    precondition(world.taps == (pendingRelease ? [true, false, true] : complete))
    resumeAndDrain(middle)
    input.sample()
    precondition(world.taps == (pendingRelease ? complete + [true] : complete))
  }

  @MainActor static func repeatedReturn() {
    let first = DispatchQueue(label: "first")
    let second = DispatchQueue(label: "second")
    let pad = controller(on: first)
    let (world, input) = connect([pad])
    first.suspend()
    second.suspend()
    pad.extendedGamepad!.rightShoulder.setValue(1)
    var remaining = 3
    let change: @MainActor @Sendable () -> Void = {
      remaining -= 1
      pad.extendedGamepad!.rightShoulder.setValue(remaining == 1 ? 1 : 0)
      if remaining > 0 { pad.handlerQueue = remaining == 2 ? first : second }
    }
    let observation = pad.observe(\.handlerQueue, options: [.new]) { _, _ in
      MainActor.assumeIsolated { change() }
    }
    pad.handlerQueue = second
    observation.invalidate()
    resumeAndDrain(first)
    input.sample()
    resumeAndDrain(second)
    input.sample()
    precondition(world.taps == [true, false, true, false])
  }

  enum QueueChange: CaseIterable {
    case subscribeBeforePress, nestedBeforePress, subscribeAfterPress, joinAfterPress
  }

  @MainActor static func stampedJoin(_ change: QueueChange) {
    let old = DispatchQueue(label: "old")
    let new = DispatchQueue(label: "new")
    let a = controller(on: old)
    let b = controller(on: change == .joinAfterPress ? DispatchQueue(label: "other") : old)
    let clock = WorldGamepads.ButtonClock()
    let first = WorldGamepads.Buttons(clock, [])
    let second = WorldGamepads.Buttons(clock, [])
    let one = clock.watch(a, input: first)
    let two = clock.watch(b, input: second)
    defer {
      withExtendedLifetime(second) {}
      one.invalidate()
      two.invalidate()
    }
    if change == .subscribeBeforePress || change == .nestedBeforePress {
      // A subscription precedes the press on either the shared queue
      // or the one assigned inside A’s prior notification.
      let time = ProcessInfo.processInfo.systemUptime
      let source = WorldGamepads.Buttons.Source()
      first.listen(0, to: source)
      let pending = change == .nestedBeforePress ? DispatchQueue(label: "middle") : old
      pending.suspend()
      let join = b.observe(\.handlerQueue, options: [.prior]) { _, note in
        if note.isPrior { second.listen(1, to: .init()) }
      }
      var nested = false
      let move: @MainActor @Sendable () -> Void = {
        guard !nested else { return }
        nested = true
        if change == .nestedBeforePress {
          a.handlerQueue = pending
          first.listen(1, to: .init())
        } else {
          b.handlerQueue = .init(label: "peer")
        }
        pending.async { first.capture(0, down: true, at: time, from: source, on: new) }
      }
      let press = a.observe(\.handlerQueue, options: [.prior]) { _, note in
        if note.isPrior { MainActor.assumeIsolated { move() } }
      }
      a.handlerQueue = new
      press.invalidate()
      join.invalidate()
      new.sync { first.capture(0, down: false, at: time, from: source, on: new) }
      resumeAndDrain(pending)
      precondition(first.snapshot().count == 2 && first.held == 0)
      return
    }
    // A press on A’s new queue keeps its time when B later joins or
    // subscribes on A’s old queue, even inside nested notifications.
    var time = 0.0
    let press: @MainActor @Sendable () -> Void = {
      time = ProcessInfo.processInfo.systemUptime
      if change == .subscribeAfterPress {
        second.listen(1, to: .init())
      } else {
        b.handlerQueue = old
      }
    }
    let observation = a.observe(\.handlerQueue, options: [.new]) { _, _ in
      MainActor.assumeIsolated { press() }
    }
    if change == .subscribeAfterPress {
      let move: @MainActor @Sendable () -> Void = { a.handlerQueue = new }
      let outer = b.observe(\.handlerQueue, options: [.prior]) { _, note in
        if note.isPrior { MainActor.assumeIsolated { move() } }
      }
      b.handlerQueue = .init(label: "peer")
      outer.invalidate()
    } else {
      a.handlerQueue = new
    }
    observation.invalidate()
    let stamp = new.sync { clock.lock.withLock { clock.record(time, on: new, input: first) } }
    precondition(stamp.at == time)
  }

  @MainActor static func leaveMainQueue() {
    let pad = GCController.withExtendedGamepad()
    let button = pad.extendedGamepad!.rightShoulder
    let (world, input) = connect([pad])
    button.setValue(1)
    let moved = DispatchQueue(label: "after-main")
    pad.handlerQueue = moved
    button.setValue(0)
    moved.sync {}
    input.sample()
    var drained = false
    DispatchQueue.main.async { drained = true }
    until { drained }
    input.sample()
    precondition(world.taps == [true, false])
  }

  @MainActor static func idleQueue(pressDuringMove: Bool) {
    let old = DispatchQueue(label: "idle")
    let active = DispatchQueue(label: "active")
    let pad = controller(on: old)
    let (world, input) = connect([pad])
    let observation = pad.observe(\.handlerQueue, options: [.prior]) { controller, note in
      guard note.isPrior else { return }
      if pressDuringMove {
        controller.extendedGamepad!.rightShoulder.setValue(1)
        old.sync {}
      }
      old.suspend()
    }
    pad.handlerQueue = active
    observation.invalidate()
    defer { old.resume() }
    pad.extendedGamepad!.rightShoulder.setValue(pressDuringMove ? 0 : 1)
    active.sync {}
    input.sample()
    precondition(world.taps == (pressDuringMove ? [true, false] : [true]))
  }

  @MainActor static func lateTap(duringSubmission: Bool) {
    let old = DispatchQueue(label: "tap")
    let active = DispatchQueue(label: "active")
    let pad = controller(on: old)
    let button = pad.extendedGamepad!.rightShoulder
    let (world, input) = connect([pad])
    old.suspend()
    button.setValue(1)
    button.setValue(0)
    pad.handlerQueue = active
    button.setValue(1)
    active.sync {}
    if duringSubmission { world.onButton = { resumeAndDrain(old) } }
    input.sample()
    world.onButton = nil
    if !duringSubmission { resumeAndDrain(old) }
    input.sample()
    precondition(world.taps == [true, false, true])
  }

  @MainActor static func tiedQueueChanges() {
    let queues = [DispatchQueue(label: "first"), DispatchQueue(label: "second")]
    let pad = controller(on: queues[0])
    let clock = WorldGamepads.ButtonClock()
    let inbox = WorldGamepads.Buttons(clock, [pad.extendedGamepad!.buttonA])
    let observation = clock.watch(pad, input: inbox)
    defer { observation.invalidate() }
    let source = WorldGamepads.Buttons.Source()
    inbox.listen(0, to: source)
    let time = ProcessInfo.processInfo.systemUptime
    for queue in queues { queue.suspend() }
    for i in 0..<4 {
      let queue = queues[i % 2]
      if i > 0 { pad.handlerQueue = queue }
      queue.async { inbox.capture(0, down: i % 2 == 0, at: time, from: source, on: queue) }
    }
    queues.reversed().forEach(resumeAndDrain)
    let changes = inbox.snapshot()
    precondition(changes.count == 4)
    for (i, edge) in changes.enumerated() {
      guard case .button(0, let down) = edge.kind else { preconditionFailure() }
      precondition(down == i.isMultiple(of: 2))
    }

    // A press on the old queue must hold a peer release at the first
    // timestamp shared by callbacks on the destination queue.
    let shared = queues[0]
    queues[1].suspend()
    let press = pad.observe(\.handlerQueue, options: [.prior]) { controller, note in
      if note.isPrior { controller.extendedGamepad!.buttonA.setValue(1) }
    }
    pad.handlerQueue = shared
    press.invalidate()
    let peer = shared.sync {
      _ = clock.record(time, on: shared, input: inbox)
      return clock.record(time, on: shared)
    }
    let wait = inbox.waits[0]
    precondition(!wait.blocks(0, at: peer.at.nextDown))
    precondition(wait.blocks(0, at: peer.at) && !wait.blocks(1, at: peer.at))
    resumeAndDrain(queues[1])
  }

  @MainActor static func tiedTaps() {
    // A newly installed handler can receive a release before the profile
    // timestamp advances past the initial press.
    let joined = WorldGamepads.Buttons(WorldGamepads.ButtonClock(), [])
    let source = WorldGamepads.Buttons.Source()
    joined.listen(0, to: source)
    joined.capture(0, down: true, at: joined.activated, from: source, initial: true)
    joined.capture(0, down: false, at: joined.activated - 1, from: source)
    precondition(joined.snapshot().count == 2 && joined.held == 0)

    // A stick update can give both halves of a tap one profile time.
    let inbox = WorldGamepads.Buttons(WorldGamepads.ButtonClock(), [])
    let t = inbox.activated
    inbox.capture(0, down: true, at: t + 2)
    inbox.capture(0, down: false, at: t + 2)
    inbox.consume(inbox.snapshot()[0])
    inbox.capture(0, down: true, at: t)
    inbox.capture(0, down: false, at: t + 1)
    for expected in [false, true, false] {
      guard let next = inbox.snapshot().first, case .button(0, expected) = next.kind else {
        preconditionFailure("A delayed tap must finish before the pending release")
      }
      inbox.consume(next)
    }
    precondition(inbox.snapshot().isEmpty)
  }

  @MainActor static func displacedTap() {
    for count in 62...65 {
      let first = DispatchQueue(label: "first")
      let second = DispatchQueue(label: "second")
      let third = DispatchQueue(label: "third")
      let pad = controller(on: first)
      let profile = pad.extendedGamepad!
      let (world, input) = connect([pad])
      first.suspend()
      for i in 0..<count { profile.buttonA.setValue(i.isMultiple(of: 2) ? 1 : 0) }
      second.suspend()
      pad.handlerQueue = second
      profile.rightShoulder.setValue(1)
      profile.rightShoulder.setValue(0)
      pad.handlerQueue = third
      profile.rightShoulder.setValue(1)
      third.sync {}
      input.sample()
      precondition(world.taps == [true])
      resumeAndDrain(second)
      world.slots = 0
      input.sample()
      resumeAndDrain(first)
      for _ in 0..<(count + 3) {
        world.slots = 1
        input.sample()
      }
      precondition(world.buttons[0]?.contains(0) == profile.buttonA.isPressed)
      precondition(world.buttons[0]?.contains(5) == true)
      precondition(world.taps == (count < 64 ? [true, false, true] : [true]))
    }
  }

  @MainActor static func main() {
    tiedQueueChanges()
    tiedTaps()
    displacedTap()
    idleQueue(pressDuringMove: false)
    idleQueue(pressDuringMove: true)
    lateTap(duringSubmission: false)
    lateTap(duringSubmission: true)
    for pressInside in [false, true] {
      for releaseInside in [false, true] {
        changesInsideSetter(pressInside: pressInside, releaseInside: releaseInside)
      }
    }
    leaveSharedQueue()
    for inside in [false, true] {
      handoffBeforeMarker(insideSetter: inside, joinDuringMove: false)
      handoffBeforeMarker(insideSetter: inside, joinDuringMove: true)
    }
    for join in Join.allCases { handoffWithJoin(join) }
    nestedMove()
    for tap in PriorTap.allCases { nestedPriorTap(tap) }
    nestedReturn(pressOnOriginal: false)
    nestedReturn(pressOnOriginal: true)
    delayedSetterTap()
    releaseBetweenMoves(nested: false)
    releaseBetweenMoves(nested: true)
    earlyMarker(repress: true)
    earlyMarker(repress: false)
    idleOuterQueue(repress: false)
    idleOuterQueue(repress: true)
    for drainDuringPrior in [false, true] {
      nestedRepress(drainDuringPrior: drainDuringPrior, pendingRelease: false)
      nestedRepress(drainDuringPrior: drainDuringPrior, pendingRelease: true)
    }
    repeatedReturn()
    for change in QueueChange.allCases { stampedJoin(change) }
    overlappingMoves(swap: true, unchanged: false)
    overlappingMoves(swap: true, unchanged: true)
    overlappingMoves(swap: false, unchanged: false)
    for slots in 1...2 {
      overlappingTap(unchanged: true, delayed: false, slots: slots)
      overlappingTap(unchanged: false, delayed: false, slots: slots)
      overlappingTap(unchanged: false, delayed: true, slots: slots)
    }
    leaveMainQueue()
    delayedHandoff()
    moveDuringInstallation(earlyRelease: false)
    moveDuringInstallation(earlyRelease: true)
    consecutiveTaps()
    handoffAfterRepress()
    overtakenTap(restoreQueue: false)
    overtakenTap(restoreQueue: true)
    moveAfterTakeover()
    reclaimAfterMove(pending: false)
    reclaimAfterMove(pending: true)
    reclaimDuringMove(prior: true)
    reclaimDuringMove(prior: true, held: true)
    reclaimDuringMove(prior: false)
    joinBeforeNextMove(releaseOnMiddle: true)
    joinBeforeNextMove(releaseOnMiddle: false)
    delayedTakeover()
    changeDuringSubmission()
    overflow()
    secondListener()
    handoff()
    capturedBeforeDeparture()
    reactivation()
    let center = NotificationCenter()
    let a = GCController.withExtendedGamepad()
    let b = GCController.withExtendedGamepad()
    a.playerIndex = .indexUnset
    b.playerIndex = .indexUnset
    a.extendedGamepad!.buttonA.setValue(1)
    a.extendedGamepad!.leftThumbstick.yAxis.setValue(0.75)
    b.extendedGamepad!.buttonB.setValue(1)
    let shoulder = b.extendedGamepad!.rightShoulder
    var outside: [Bool] = []
    shoulder.pressedChangedHandler = { _, _, down in outside.append(down) }
    let first = World()
    let second = World()
    var off = WorldGamepadMount()
    second.ready = true
    precondition(!off.attachIfReady(second, center: center))
    precondition(!off.attachIfReady(second, center: center))
    precondition(off.input == nil && second.checks == 1)
    var mount = WorldGamepadMount()
    precondition(!mount.attachIfReady(first, center: center))
    first.ready = true
    first.enabled = true
    second.enabled = true
    precondition(mount.attachIfReady(first, center: center))
    var observer = mount.input
    mount = WorldGamepadMount()
    observer!.setActive(true) { [a] }
    center.post(name: .GCControllerDidConnect, object: a)
    center.post(name: .GCControllerDidConnect, object: b)
    observer!.sample()
    precondition(first.buttons == [0: [0], 1: [1]])
    precondition(first.axes[0]?[1] == -0.75 && first.calls == 3)
    precondition(mount.attachIfReady(second, center: center))
    let other = mount.input!
    other.setActive(true) { [a, b] }
    first.full = true
    let delayed = DispatchQueue(label: "delayed-controller", target: .main)
    b.handlerQueue = delayed
    delayed.suspend()
    shoulder.setValue(1)
    other.sample()
    shoulder.setValue(0)
    other.sample()
    delayed.resume()
    precondition(second.taps.isEmpty)
    until { second.taps.count >= 2 && outside.count >= 2 }
    let relieved = ProcessInfo.processInfo.systemUptime
    precondition(first.taps.isEmpty && second.taps == [true, false] && outside == second.taps)
    first.full = false
    until { first.taps.count >= 2 }
    precondition(first.taps == second.taps && first.stamps == second.stamps)
    precondition(first.stamps.allSatisfy { $0 > 0 && $0 <= relieved })
    first.full = true
    center.post(name: .GCControllerDidDisconnect, object: a)
    precondition(second.departures == [0] && second.buttons == [1: [1]])
    first.full = false
    observer!.sample()
    precondition(first.departures == [0] && first.axes.isEmpty && first.buttons == [1: [1]])
    center.post(name: .GCControllerDidDisconnect, object: a)
    a.extendedGamepad!.buttonA.setValue(0)
    a.extendedGamepad!.leftThumbstick.yAxis.setValue(0)
    a.extendedGamepad!.buttonX.setValue(1)
    center.post(name: .GCControllerDidConnect, object: a)
    precondition(first.buttons.count == 2 && first.buttons.values.contains([2]))
    first.full = true
    observer!.setActive(false)
    precondition(!first.buttons.isEmpty)
    first.full = false
    until { first.buttons.isEmpty }
    let calls = first.calls
    b.extendedGamepad!.buttonB.setValue(0)
    b.extendedGamepad!.buttonY.setValue(1)
    center.post(name: .GCControllerDidConnect, object: b)
    until { second.buttons[1] == [3] }
    precondition(first.calls == calls)
    first.focused = false
    first.refuseFocus = true
    b.extendedGamepad!.leftThumbstick.xAxis.setValue(0.75)
    observer!.setActive(true) { [b] }
    precondition(first.calls == calls)
    let tapsBeforeRetry = outside.count
    shoulder.setValue(1)
    shoulder.setValue(0)
    until { outside.count == tapsBeforeRetry + 2 }
    observer!.sample()
    precondition(first.calls == calls)
    first.refuseFocus = false
    observer!.sample()
    precondition(first.focused && first.buttons.values.contains([3]))
    precondition(first.axes.values.contains { $0[0] == 0.75 })
    precondition(first.taps == [true, false, true, false])
    precondition(first.buttons.count == 1)
    let released = { [weak observer] in observer == nil }
    observer = nil
    precondition(released())
    shoulder.setValue(1)
    until { second.taps.count == 5 }
    precondition(first.taps == [true, false, true, false])
    var replacement: [Bool] = []
    shoulder.pressedChangedHandler = { _, _, down in replacement.append(down) }
    shoulder.setValue(0)
    until { replacement == [false] }
    other.sample()
    precondition(second.taps.suffix(2) == [true, false])
    center.post(name: .GCControllerDidDisconnect, object: b)
    shoulder.setValue(1)
    until { replacement == [false, true] }
    precondition(second.buttons.count == 1 && second.buttons.values.contains([2]))

    // The mount must receive captured taps ahead of an actual disconnect.
    let pad = GCController.withExtendedGamepad()
    center.post(name: .GCControllerDidConnect, object: pad)
    second.full = true
    let before = second.calls
    pad.extendedGamepad!.rightShoulder.setValue(1)
    pad.extendedGamepad!.rightShoulder.setValue(0)
    until { second.calls > before }
    center.post(name: .GCControllerDidDisconnect, object: pad)
    second.full = false
    until { second.departures.count == 3 }
    precondition(second.taps == [true, false, true, false, true, false, true, false])
  }
}
