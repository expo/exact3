// The framework's writable controller snapshots exercise the real profile mapping.
import Foundation
import GameController
import QuartzCore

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
    let pad = GCController.withExtendedGamepad()
    let background = DispatchQueue(label: "controller-events")
    pad.handlerQueue = background
    let world = World()
    let input = connect(world, center, [pad])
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
    let pad = GCController.withExtendedGamepad()
    let queue = DispatchQueue(label: "delayed", target: .main)
    pad.handlerQueue = queue
    let button = pad.extendedGamepad!.rightShoulder
    button.setValue(1)
    var previous: [Bool] = []
    button.pressedChangedHandler = { _, _, down in previous.append(down) }
    let first = World()
    let second = World()
    let one = connect(first, center, [pad])
    let two = connect(second, center, [pad])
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

    let center = NotificationCenter()
    let a = GCController.withExtendedGamepad()
    let b = GCController.withExtendedGamepad()
    a.handlerQueue = DispatchQueue(label: "original")
    let south = a.extendedGamepad!.buttonA
    south.setValue(1)
    let world = World()
    let input = connect(world, center, [a, b])
    a.handlerQueue = queue
    b.handlerQueue = queue
    precondition(world.buttons == [0: [0]])
    queue.suspend()
    b.extendedGamepad!.buttonA.setValue(1)
    south.setValue(0)
    b.extendedGamepad!.leftThumbstick.xAxis.setValue(0.5)
    a.handlerQueue = moved
    queue.resume()
    queue.sync {}
    a.handlerQueue = queue
    // The earlier press must use the only slot. A release first would
    // let the action go up for one tick and turn a handoff into a jump.
    world.slots = 1
    input.sample()
    precondition(world.buttons == [0: [0], 1: [0]])
    world.slots = 1
    input.sample()
    precondition(world.buttons == [0: [], 1: [0]] && world.axes[1]?[0] == 0.5)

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
      world.slots = 1
      input.sample()
      precondition(world.buttons == [0: [0], 1: []])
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
    let first = World()
    let second = World()
    let one = connect(first, center, [pad])
    precondition(first.taps == [true])
    button.pressedChangedHandler = nil
    button.setValue(0)
    let two = connect(second, center, [pad])
    one.sample()
    two.sample()
    precondition(first.taps == [true, false] && second.taps.isEmpty)
  }

  @MainActor static func overflow() {
    let pad = GCController.withExtendedGamepad()
    let queue = DispatchQueue(label: "burst")
    pad.handlerQueue = queue
    let profile = pad.extendedGamepad!
    profile.buttonA.setValue(1)
    let world = World()
    let input = connect(world, NotificationCenter(), [pad])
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
    world.slots = 1
    input.sample()
    precondition(world.buttons == [0: []])
    world.slots = 1
    input.sample()
    precondition(world.buttons == [0: [5]] && world.taps.count == 65)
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

  @MainActor static func delayedTakeover() {
    // The release callback can finish while the main thread still holds
    // a sampled press. It supersedes just that button’s initial level.
    let read = WorldGamepads.InitialRead(.main)
    defer { read.finish(on: .main) }
    var levels = WorldGamepads.ButtonLevels()
    levels.listen(0)
    levels.listen(1)
    precondition(levels.update(0, down: false, callback: true) == .none)
    precondition(levels.update(0, down: true, initial: read) == .none)
    precondition(levels.update(1, down: true, initial: read) == .edge && levels.held == 2)
    precondition(levels.update(0, down: true, callback: true) == .edge)
    levels.listen(0)
    precondition(levels.update(0, down: false, initial: read) == .edge)
    // A release on a new queue precedes the callback for the initial press.
    let moved = DispatchQueue(label: "new")
    precondition(moved.sync { levels.update(1, down: false, callback: true) } == .edge)
    precondition(levels.update(1, down: true, callback: true) == .none)
    precondition(levels.held == 0)

    let pad = GCController.withExtendedGamepad()
    let queue = DispatchQueue(label: "takeover")
    pad.handlerQueue = queue
    let center = NotificationCenter()
    let button = pad.extendedGamepad!.buttonA
    let first = World()
    let second = World()
    let one = connect(first, center, [pad])
    queue.suspend()
    button.setValue(1)
    button.pressedChangedHandler = nil
    button.setValue(0)
    let two = connect(second, center, [pad])
    queue.resume()
    queue.sync {}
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
    let pad = GCController.withExtendedGamepad()
    let old = DispatchQueue(label: "old")
    let new = DispatchQueue(label: "new")
    pad.handlerQueue = old
    let button = pad.extendedGamepad!.rightShoulder
    let world = World()
    let input = connect(world, NotificationCenter(), [pad])
    old.suspend()
    button.setValue(1)
    pad.handlerQueue = new
    button.setValue(0)
    new.sync {}
    input.sample()
    if restoreQueue { pad.handlerQueue = old }
    old.resume()
    old.sync {}
    input.sample()
    precondition(world.taps == [true, false] && world.buttons == [0: []])
  }

  @MainActor static func consecutiveTaps() {
    let pad = GCController.withExtendedGamepad()
    let presses = [DispatchQueue(label: "first"), DispatchQueue(label: "second")]
    let releases = DispatchQueue(label: "releases")
    pad.handlerQueue = presses[0]
    let button = pad.extendedGamepad!.rightShoulder
    let world = World()
    let input = connect(world, NotificationCenter(), [pad])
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
      queue.resume()
      queue.sync {}
      input.sample()
    }
    precondition(world.taps == [true, false, true, false])
  }

  @MainActor static func handoffAfterRepress() {
    let a = GCController.withExtendedGamepad()
    let b = GCController.withExtendedGamepad()
    let early = DispatchQueue(label: "first")
    let shared = DispatchQueue(label: "shared")
    a.handlerQueue = early
    b.handlerQueue = shared
    let button = a.extendedGamepad!.buttonA
    let world = World()
    let input = connect(world, NotificationCenter(), [a, b])
    early.suspend()
    button.setValue(1)
    a.handlerQueue = shared
    button.setValue(0)
    button.setValue(1)
    shared.sync {}
    early.resume()
    early.sync {}
    input.sample()
    precondition(world.buttons == [0: [0]])
    shared.suspend()
    b.extendedGamepad!.buttonA.setValue(1)
    button.setValue(0)
    world.slots = 1
    input.sample()
    precondition(world.slots == 1)
    shared.resume()
    shared.sync {}
    input.sample()
    precondition(world.buttons == [0: [0], 1: [0]])
    world.slots = 1
    input.sample()
    precondition(world.buttons == [0: [], 1: [0]])
  }

  @MainActor static func main() {
    consecutiveTaps()
    handoffAfterRepress()
    overtakenTap(restoreQueue: false)
    overtakenTap(restoreQueue: true)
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
