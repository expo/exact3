// @exact/haptics real iOS Swift 6 host adapter (LLP 1210.005 D2/D4, P12, P14).
// Uses CoreHaptics (CHHapticEngine) with UIImpactFeedbackGenerator fallback and zero globals.

import CoreHaptics
import ExactModules
import Foundation
import UIKit

@_cdecl("exact_pkg_haptics_waveforms_entry")
public func exact_pkg_haptics_waveforms_entry() -> UInt32 {
  1
}

public enum HapticWaveformKind: String, Sendable, Equatable {
  case transient = "transient"
  case continuous = "continuous"
}

public struct HapticWaveformEvent: Sendable, Equatable {
  public let kind: HapticWaveformKind
  public let timeMs: UInt32
  public let durationMs: UInt32
  public let intensity: Float
  public let sharpness: Float

  public init(
    kind: HapticWaveformKind,
    timeMs: UInt32,
    durationMs: UInt32,
    intensity: Float,
    sharpness: Float
  ) {
    self.kind = kind
    self.timeMs = timeMs
    self.durationMs = durationMs
    self.intensity = intensity
    self.sharpness = sharpness
  }
}

/// Per-session iOS CoreHaptics adapter conforming to ExactModuleSlice.
@MainActor
public final class HapticsModule: ExactModuleSlice {
  public let packageId: String = "@exact/haptics"
  public let sliceName: String = "waveforms"

  private let sessionId: UInt64
  private var destroyed: Bool = false
  private var engine: CHHapticEngine?

  public init(sessionId: UInt64) {
    self.sessionId = sessionId
  }

  public func playPattern(
    context: CallContext,
    events: [HapticWaveformEvent] = [
      HapticWaveformEvent(
        kind: .transient,
        timeMs: 0,
        durationMs: 15,
        intensity: 0.8,
        sharpness: 0.5
      )
    ]
  ) async throws {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard context.foreground else {
      throw ModuleCallError.custom(
        code: "ForegroundRequired",
        message: "haptic playback requires a foreground session"
      )
    }
    guard !events.isEmpty else {
      throw ModuleCallError.custom(code: "EmptyPattern", message: "pattern cannot be empty")
    }
    guard events.count <= 256 else {
      throw ModuleCallError.custom(
        code: "InvalidParameter",
        message: "pattern exceeds 256 events"
      )
    }
    for event in events {
      guard event.intensity.isFinite, event.sharpness.isFinite,
        (0.0...1.0).contains(event.intensity), (0.0...1.0).contains(event.sharpness)
      else {
        throw ModuleCallError.custom(
          code: "InvalidParameter",
          message: "intensity and sharpness must be finite in 0.0...1.0"
        )
      }
      if event.kind == .continuous && event.durationMs == 0 {
        throw ModuleCallError.custom(
          code: "InvalidParameter",
          message: "continuous event requires durationMs > 0"
        )
      }
    }

    if !CHHapticEngine.capabilitiesForHardware().supportsHaptics {
      let generator = UIImpactFeedbackGenerator(style: .medium)
      generator.prepare()
      generator.impactOccurred()
      return
    }

    let hapticEngine: CHHapticEngine
    if let existing = engine {
      hapticEngine = existing
    } else {
      let created = try CHHapticEngine()
      try await created.start()
      engine = created
      hapticEngine = created
    }

    let chEvents: [CHHapticEvent] = events.map { ev in
      let params = [
        CHHapticEventParameter(parameterID: .hapticIntensity, value: ev.intensity),
        CHHapticEventParameter(parameterID: .hapticSharpness, value: ev.sharpness),
      ]
      let relativeTime = TimeInterval(ev.timeMs) / 1000.0
      if ev.kind == .continuous {
        let duration = TimeInterval(ev.durationMs) / 1000.0
        return CHHapticEvent(
          eventType: .hapticContinuous,
          parameters: params,
          relativeTime: relativeTime,
          duration: duration
        )
      } else {
        return CHHapticEvent(
          eventType: .hapticTransient,
          parameters: params,
          relativeTime: relativeTime
        )
      }
    }

    let pattern = try CHHapticPattern(events: chEvents, parameters: [])
    let player = try hapticEngine.makePlayer(with: pattern)
    try player.start(atTime: CHHapticTimeImmediate)
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    if let existing = engine {
      engine = nil
      try? await existing.stop()
    }
  }
}
