import CoreHaptics
import Foundation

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
  private let makeEngine: () throws -> PatternEngine?
  private var engine: (driver: PatternEngine, generation: PlaybackGeneration)?
  private var patterns: [String: Data] = [:]

  init(includesAudio: Bool, makeEngine: @escaping () throws -> PatternEngine?) {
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
    if engine == nil {
      guard active(), let next = try makeEngine() else { return false }
      next.playsHapticsOnly = !includesAudio
      next.isAutoShutdownEnabled = true
      // On reset, recreate the engine on demand. One-shot AHAP playback reloads
      // the custom audio resources from the original bundle-relative paths.
      let generation = PlaybackGeneration()
      let invalidate: @Sendable () -> Void = { [weak self] in
        self?.queue.async { [weak self] in
          if self?.engine?.generation === generation { self?.engine = nil }
        }
      }
      next.resetHandler = invalidate
      next.stoppedHandler = { _ in invalidate() }
      try next.start()
      engine = (next, generation)
    }
    guard active(), let engine else { return false }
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
  private let worker: PatternWorker

  convenience init(includesAudio: Bool) {
    self.init(includesAudio: includesAudio) {
      let device = CHHapticEngine.capabilitiesForHardware()
      guard device.supportsHaptics, !includesAudio || device.supportsAudio else { return nil }
      return try CHHapticEngine()
    }
  }

  init(includesAudio: Bool, makeEngine: @escaping () throws -> PatternEngine?) {
    worker = PatternWorker(includesAudio: includesAudio, makeEngine: makeEngine)
  }

  deinit {
    worker.stop()
  }

  func play(_ resource: String, fallback: @escaping @MainActor () -> Void) {
    // Match the world FIFO. A slow start must not build up seconds of delayed cues.
    guard pending < 32 else { return fallback() }
    pending += 1
    worker.queue.async { [worker, weak self, weak current] in
      let played: Bool
      do {
        played = try worker.play(resource) { current != nil }
      } catch {
        NSLog("Exact could not play %@: %@", resource, error.localizedDescription)
        played = false
      }
      DispatchQueue.main.async { [weak self, weak current] in
        guard let self else { return }
        self.pending -= 1
        if !played && current != nil { fallback() }
      }
    }
  }

  func stop() {
    current = PlaybackGeneration()
    worker.stop()
  }
}
