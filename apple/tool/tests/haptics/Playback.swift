import CoreHaptics
import Foundation
import os

private enum Fault: Error {
  case start, play, stop
}

private final class Engine: PatternEngine {
  var playsHapticsOnly = false
  var isAutoShutdownEnabled = false
  var stoppedHandler: CHHapticEngine.StoppedHandler = { _ in }
  var resetHandler: CHHapticEngine.ResetHandler = {}
  var beforeStart: () throws -> Void = {}
  var duringFirstPlay: () -> Void = {}
  var stops = 0
  var played: [Data] = []
  var refusePlay = false

  func start() throws {
    precondition(!Thread.isMainThread && isAutoShutdownEnabled)
    try beforeStart()
  }

  func playPattern(from data: Data) throws {
    precondition(!Thread.isMainThread)
    if refusePlay { throw Fault.play }
    if played.isEmpty { duringFirstPlay() }
    played.append(data)
  }

  func stop(completionHandler: (@Sendable (Error?) -> Void)?) {
    precondition(!Thread.isMainThread)
    stops += 1
    completionHandler?(Fault.stop)
  }
}

@main
@MainActor
private struct Playback {
  // Let the engine finish runnable work without letting main service any fallback.
  static func drainWorker(_ target: DispatchQueue) {
    let drained = DispatchSemaphore(value: 0)
    target.async { drained.signal() }
    drained.wait()
  }

  static func expectFallback(_ owner: PatternPlayback, _ path: String = "missing.ahap") async {
    await withCheckedContinuation { done in
      owner.play(path) {
        precondition(Thread.isMainThread)
        done.resume()
      }
    }
  }

  static func main() async throws {
    DispatchQueue.global().asyncAfter(deadline: .now() + 10) { fatalError("Playback timed out") }
    let cue = "haptics/pulse.ahap"
    let url = Bundle.main.resourceURL!.appendingPathComponent(cue)
    try FileManager.default.createDirectory(
      at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
    let data = Data(
      #"{"Version":1,"Pattern":[{"Event":{"EventType":"HapticTransient","Time":0}}]}"#.utf8)
    try data.write(to: url)
    let unsupported = PatternPlayback(includesAudio: false, supported: false) {
      fatalError("unsupported engine creation")
    }
    var order: [String] = []
    unsupported.play(cue) { order.append("bound") }
    order.append("unbound")
    unsupported.play(cue) { order.append("bound") }
    precondition(!unsupported.isSupported && order == ["bound", "unbound", "bound"])

    let stalled = Engine()
    let release = DispatchSemaphore(value: 0)
    let broken = Engine()
    broken.beforeStart = { throw Fault.start }
    let first = Engine()
    let reset = Engine()
    let resumed = Engine()
    let recovered = Engine()
    var engines = [stalled, broken, first, reset, resumed, recovered]
    let target = DispatchQueue(label: "test.haptics")
    let owner = PatternPlayback(includesAudio: false, target: target) { engines.removeFirst() }
    await withCheckedContinuation { started in
      stalled.beforeStart = {
        started.resume()
        release.wait()
      }
      owner.play(cue) { fatalError("retired start") }
    }
    owner.stop()
    release.signal()
    await expectFallback(owner, cue)
    precondition(stalled.played.isEmpty && stalled.stops == 1)
    await withCheckedContinuation { started in
      first.duringFirstPlay = {
        started.resume()
        release.wait()
      }
      owner.play(cue) { fatalError("start retry failed") }
    }
    // The reset must reach the second request even when it is already queued.
    try FileManager.default.removeItem(at: url)
    owner.play(cue) { fatalError("reset lost cached pattern") }
    first.resetHandler()
    release.signal()
    // A missing file fences all preceding requests and their main-actor callbacks.
    await expectFallback(owner)
    precondition(first.played == [data] && first.playsHapticsOnly)
    precondition(reset.played == [data])
    first.resetHandler()
    owner.play(cue) { fatalError("stale reset replaced the live engine") }
    await expectFallback(owner)
    precondition(reset.played == [data, data])
    reset.stoppedHandler(.idleTimeout)
    owner.play(cue) { fatalError("idle resume failed") }
    await expectFallback(owner)
    precondition(reset.played == [data, data, data])
    reset.stoppedHandler(.audioSessionInterrupt)
    owner.play(cue) { fatalError("restart failed") }
    await expectFallback(owner)
    precondition(resumed.played == [data])
    resumed.refusePlay = true
    let mixed = OSAllocatedUnfairLock(initialState: [String]())
    recovered.duringFirstPlay = { mixed.withLock { $0.append("pattern") } }
    owner.play(cue) { mixed.withLock { $0.append("failed") } }
    owner.play(nil) { mixed.withLock { $0.append("unbound") } }
    owner.play(cue) { fatalError("play failure poisoned the next cue") }
    drainWorker(target)
    precondition(mixed.withLock { $0.isEmpty })
    await expectFallback(owner)
    precondition(mixed.withLock { $0 } == ["failed", "unbound", "pattern"])
    precondition(recovered.played == [data])
    owner.stop()

    try data.write(to: url)
    let audio = Engine()
    let next = Engine()
    var audioEngines = [audio, next]
    let other = PatternPlayback(includesAudio: true, target: target) { audioEngines.removeFirst() }
    other.play(cue) { fatalError("audio refused") }
    await expectFallback(other)
    precondition(!audio.playsHapticsOnly && audio.played == [data])
    var overflow = 0
    other.play("missing.ahap") { fatalError("retired fallback") }
    for _ in 0..<32 { other.play(cue) { overflow += 1 } }
    drainWorker(target)
    precondition(overflow == 1)
    other.stop()
    other.play(cue) { fatalError("retired cues consumed the new queue") }
    drainWorker(target)
    precondition(audio.stops == 1 && audio.played == [data] && next.played == [data])
    await expectFallback(other)
    precondition(overflow == 1)
    other.stop()
  }
}
