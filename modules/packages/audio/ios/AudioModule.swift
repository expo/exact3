// @exact/audio real iOS Swift 6 host adapter (LLP 1210.005 D2/D4, P12, P14).
// Implements a preloaded multitrack sample bank over AVAudioSession + AVAudioEngine with zero globals.

import AVFoundation
import ExactModules
import Foundation

@_cdecl("exact_pkg_audio_sequencer_entry")
public func exact_pkg_audio_sequencer_entry() -> UInt32 {
  1
}

/// Per-session iOS AVAudioEngine sample sequencer conforming to ExactModuleSlice.
@MainActor
public final class AudioModule: ExactModuleSlice {
  public let packageId: String = "@exact/audio"
  public let sliceName: String = "sequencer"
  public static let maxPolyphony: Int = 32
  public static let maxPreloadedBytes: Int = 64 * 1024 * 1024

  private let sessionId: UInt64
  private let engine: AVAudioEngine = AVAudioEngine()
  private var destroyed: Bool = false
  private var samples: [String: (buffer: AVAudioPCMBuffer, byteCount: Int)] = [:]
  private var bankBytes: Int = 0
  private var activeVoices: [UInt64: AVAudioPlayerNode] = [:]
  private var voiceOrder: [UInt64] = []
  private var nextVoiceId: UInt64 = 1

  public init(sessionId: UInt64) {
    self.sessionId = sessionId
  }

  public func preloadSample(
    context: CallContext,
    id: String,
    sampleRateHz: Double = 48_000,
    channels: AVAudioChannelCount = 1,
    frames: [Float] = []
  ) async throws {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard !id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
      throw ModuleCallError.invalidArgument(field: "id", detail: "sample id is required")
    }
    guard (8_000.0...192_000.0).contains(sampleRateHz) else {
      throw ModuleCallError.custom(
        code: "InvalidSampleRate",
        message: "sampleRateHz must be within 8000..192000"
      )
    }
    guard channels == 1 || channels == 2 else {
      throw ModuleCallError.custom(
        code: "InvalidChannels",
        message: "channels must be 1 or 2"
      )
    }
    let addedBytes = frames.count * MemoryLayout<Float>.size
    let replacedBytes = samples[id]?.byteCount ?? 0
    guard bankBytes - replacedBytes + addedBytes <= Self.maxPreloadedBytes else {
      throw ModuleCallError.custom(
        code: "BankMemoryExceeded",
        message: "preloaded audio bank exceeded 64 MiB"
      )
    }
    guard let format = AVAudioFormat(standardFormatWithSampleRate: sampleRateHz, channels: channels)
    else {
      throw ModuleCallError.invalidArgument(
        field: "format", detail: "failed to construct AVAudioFormat")
    }
    let frameLen = max(1, frames.count / Int(channels))
    guard let pcm = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frameLen))
    else {
      throw ModuleCallError.custom(
        code: "BankMemoryExceeded", message: "failed to allocate PCM buffer")
    }
    pcm.frameLength = AVAudioFrameCount(frameLen)
    if let channelData = pcm.floatChannelData, !frames.isEmpty {
      for idx in 0..<min(frames.count, frameLen) {
        channelData[0][idx] = frames[idx]
      }
    }
    bankBytes = bankBytes - replacedBytes + addedBytes
    samples[id] = (buffer: pcm, byteCount: addedBytes)
  }

  public func triggerSample(
    context: CallContext,
    sampleId: String,
    gain: Float = 1.0,
    loop: Bool = false
  ) async throws -> UInt64 {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard let sample = samples[sampleId] else {
      throw ModuleCallError.custom(code: "UnknownSample", message: "unknown sample \(sampleId)")
    }
    guard gain.isFinite, (0.0...2.0).contains(gain) else {
      throw ModuleCallError.custom(code: "InvalidGain", message: "gain must be finite in 0..2")
    }
    if activeVoices.count >= Self.maxPolyphony, let oldestId = voiceOrder.first {
      voiceOrder.removeFirst()
      if let oldestNode = activeVoices.removeValue(forKey: oldestId) {
        oldestNode.stop()
        engine.detach(oldestNode)
      }
    }
    let session = AVAudioSession.sharedInstance()
    try? session.setCategory(.ambient, options: [.mixWithOthers])
    try? session.setActive(true)

    let player = AVAudioPlayerNode()
    engine.attach(player)
    engine.connect(player, to: engine.mainMixerNode, format: sample.buffer.format)
    player.volume = min(1.0, max(0.0, gain))
    if !engine.isRunning {
      try engine.start()
    }
    let voiceId = nextVoiceId
    nextVoiceId += 1
    activeVoices[voiceId] = player
    voiceOrder.append(voiceId)
    let options: AVAudioPlayerNodeBufferOptions = loop ? [.loops] : []
    player.scheduleBuffer(sample.buffer, at: nil, options: options) { [weak self] in
      Task { @MainActor in
        guard let self, !loop else {
          return
        }
        if let node = self.activeVoices.removeValue(forKey: voiceId) {
          self.voiceOrder.removeAll { $0 == voiceId }
          self.engine.detach(node)
        }
      }
    }
    player.play()
    return voiceId
  }

  public func stopVoice(context: CallContext, voiceId: UInt64) async throws {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    if let player = activeVoices.removeValue(forKey: voiceId) {
      voiceOrder.removeAll { $0 == voiceId }
      player.stop()
      engine.detach(player)
    }
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    for player in activeVoices.values {
      player.stop()
      engine.detach(player)
    }
    activeVoices.removeAll()
    voiceOrder.removeAll()
    samples.removeAll()
    bankBytes = 0
    if engine.isRunning {
      engine.stop()
    }
  }
}
