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

private final class PlaybackGeneration: Sendable {}

/// All engine access and file reads run on one queue per owner.
private final class PatternWorker: @unchecked Sendable {
  let queue = DispatchQueue(label: "exact.haptics", qos: .userInteractive)
  private let includesAudio: Bool
  private let makeEngine: () throws -> PatternEngine
  private var engine: (driver: PatternEngine, retired: OSAllocatedUnfairLock<Bool>)?
  private var patterns: [String: Data] = [:]

  init(includesAudio: Bool, makeEngine: @escaping () throws -> PatternEngine) {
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
  private var current = PlaybackGeneration()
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
    includesAudio: Bool, supported: Bool = true, makeEngine: @escaping () throws -> PatternEngine
  ) {
    worker = supported ? PatternWorker(includesAudio: includesAudio, makeEngine: makeEngine) : nil
  }

  deinit {
    worker?.stop()
  }

  func play(_ resource: String?, fallback: @escaping @MainActor () -> Void) {
    // Match the world FIFO. A slow start must not build up seconds of delayed cues.
    guard let worker, pending < 32 else { return fallback() }
    // A UIKit cue behind a pattern must wait for that pattern's possible fallback.
    if resource == nil && pending == 0 { return fallback() }
    pending += 1
    worker.queue.async { [worker, weak self, weak current] in
      let played: Bool
      if let resource {
        do {
          played = try worker.play(resource) { current != nil }
        } catch {
          NSLog("Exact could not play %@: %@", resource, error.localizedDescription)
          played = false
        }
      } else {
        played = false
      }
      // A later pattern must not start until UIKit has handled this fallback.
      if !played { worker.queue.suspend() }
      DispatchQueue.main.async { [weak self, weak current] in
        defer { if !played { worker.queue.resume() } }
        guard let self else { return }
        self.pending -= 1
        if !played && current != nil { fallback() }
      }
    }
  }

  func stop() {
    current = PlaybackGeneration()
    worker?.stop()
  }
}
