import CoreHaptics
import Foundation
import os

protocol PatternEngine: AnyObject {
  var playsHapticsOnly: Bool { get set }
  var isAutoShutdownEnabled: Bool { get set }
  var stoppedHandler: CHHapticEngine.StoppedHandler { get set }
  var resetHandler: CHHapticEngine.ResetHandler { get set }
  func start() throws
  func playPattern(from data: Data) throws
  func stop(completionHandler: (@Sendable (Error?) -> Void)?)
}

extension CHHapticEngine: PatternEngine {}

private final class PlaybackGeneration: Sendable {
  let cues: DispatchQueue

  init(worker: PatternWorker) {
    // A pending UIKit fallback may pause cue submission, never engine shutdown.
    cues = DispatchQueue(label: "exact.haptics.cues", target: worker.queue)
  }
}

/// All engine access and file reads run on one queue per owner.
private final class PatternWorker: @unchecked Sendable {
  let queue: DispatchQueue
  private let includesAudio: Bool
  private let makeEngine: () throws -> PatternEngine
  private var engine: (driver: PatternEngine, retired: OSAllocatedUnfairLock<Bool>)?
  private var patterns: [String: Data] = [:]

  init(
    includesAudio: Bool, target: DispatchQueue?, makeEngine: @escaping () throws -> PatternEngine
  ) {
    queue = DispatchQueue(label: "exact.haptics", qos: .userInteractive, target: target)
    self.includesAudio = includesAudio
    self.makeEngine = makeEngine
  }

  func play(_ resource: String, active: () -> Bool) throws -> Bool {
    guard active() else { return false }
    let data: Data
    if let cached = patterns[resource] {
      data = cached
    } else {
      guard let base = Bundle.main.resourceURL else { throw CocoaError(.fileNoSuchFile) }
      data = try Data(contentsOf: base.appendingPathComponent(resource))
      patterns[resource] = data
    }
    if engine?.retired.withLock({ $0 }) == true { engine = nil }
    if engine == nil {
      guard active() else { return false }
      let next = try makeEngine()
      next.playsHapticsOnly = !includesAudio
      next.isAutoShutdownEnabled = true
      // A callback can arrive behind an in-flight play but ahead of queued cues.
      // Mark only this driver, synchronously, without waiting for the worker.
      let retired = OSAllocatedUnfairLock(initialState: false)
      next.resetHandler = { retired.withLock { $0 = true } }
      next.stoppedHandler = { reason in
        if reason != .idleTimeout { retired.withLock { $0 = true } }
      }
      try next.start()
      engine = (next, retired)
    }
    guard active(), let engine, !engine.retired.withLock({ $0 }) else { return false }
    do {
      try engine.driver.playPattern(from: data)
      return true
    } catch {
      self.engine = nil
      throw error
    }
  }

  func stop() {
    queue.async { [self] in
      engine?.driver.stop { error in
        if let error { NSLog("Exact could not stop haptics: %@", error.localizedDescription) }
      }
      engine = nil
    }
  }
}

@MainActor
final class PatternPlayback {
  private var current: PlaybackGeneration?
  private var pending = 0
  private let worker: PatternWorker?
  var isSupported: Bool { worker != nil }

  convenience init(includesAudio: Bool) {
    #if targetEnvironment(simulator)
      let supported = false
    #else
      let device = CHHapticEngine.capabilitiesForHardware()
      let supported = device.supportsHaptics && (!includesAudio || device.supportsAudio)
    #endif
    self.init(includesAudio: includesAudio, supported: supported) { try CHHapticEngine() }
  }

  init(
    includesAudio: Bool, supported: Bool = true, target: DispatchQueue? = nil,
    makeEngine: @escaping () throws -> PatternEngine
  ) {
    worker =
      supported
      ? PatternWorker(includesAudio: includesAudio, target: target, makeEngine: makeEngine) : nil
  }

  deinit {
    worker?.stop()
  }

  func play(_ resource: String?, fallback: @escaping @MainActor () -> Void) {
    // Match the world FIFO. A slow start must not build up seconds of delayed cues.
    guard let worker, pending < 32 else { return fallback() }
    // A UIKit cue behind a pattern must wait for that pattern's possible fallback.
    if resource == nil && pending == 0 { return fallback() }
    let generation = current ?? PlaybackGeneration(worker: worker)
    current = generation
    pending += 1
    let cues = generation.cues
    cues.async { [weak self, weak generation] in
      guard generation != nil else { return }
      let played: Bool
      if let resource {
        do {
          played = try worker.play(resource) { generation != nil }
        } catch {
          NSLog("Exact could not play %@: %@", resource, error.localizedDescription)
          played = false
        }
      } else {
        played = false
      }
      guard generation != nil else { return }
      if !played { cues.suspend() }
      DispatchQueue.main.async { [weak self, weak generation] in
        defer { if !played { cues.resume() } }
        guard let self, let generation, self.current === generation else { return }
        self.pending -= 1
        if !played { fallback() }
      }
    }
  }

  func stop() {
    current = nil
    pending = 0
    worker?.stop()
  }
}
