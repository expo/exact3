// Native Apple (iOS/macOS) audio-slice session adapter for `@exact/media`
// (LLP 1209.003 D1 row 9, LLP 1172.008 E2/E3/E7/E12, LLP 1172.008.000 §3.5).
// Conforms directly to generated `ExactMediaAudioSlice` with zero camera types linked (P9),
// zero `@MainActor` on `ExecutionAffinity::Pool` methods, coordinated per-session iOS
// `AVAudioSession` refcounting serialized with activation, bounded duration, rollback on
// start failure, and guaranteed audio-session teardown + temp-file unlink in `destroy(sessionId:)` and `deinit`.

import ExactModules
import Foundation
import os

#if canImport(AVFoundation)
  import AVFoundation
#endif

#if os(iOS) && canImport(AVFoundation)
  /// Coordinates shared iOS `AVAudioSession` activation across concurrent `ExactMediaSession`
  /// instances so destroying an idle session or stopping one recording never deactivates another
  /// active recording session. `setActive(true/false)` and its rollback run inside the same lock
  /// as the holder-count transition, so a release that empties the set cannot deactivate after a
  /// later acquire has activated: the session's activation state always follows the count.
  private final class AudioSessionHolderCoordinator: Sendable {
    static let shared = AudioSessionHolderCoordinator()
    private let holders = OSAllocatedUnfairLock<Set<ObjectIdentifier>>(initialState: [])

    func acquire(holder: ObjectIdentifier) throws {
      try holders.withLock { set in
        guard !set.contains(holder) else { return }
        if set.isEmpty {
          let audioSession = AVAudioSession.sharedInstance()
          try audioSession.setCategory(
            .playAndRecord,
            mode: .default,
            options: [.defaultToSpeaker]
          )
          // Throws before the insert: a failed activation leaves the count unchanged.
          try audioSession.setActive(true)
        }
        set.insert(holder)
      }
    }

    func release(holder: ObjectIdentifier) {
      holders.withLock { set in
        guard set.remove(holder) != nil, set.isEmpty else { return }
        try? AVAudioSession.sharedInstance().setActive(
          false,
          options: [.notifyOthersOnDeactivation]
        )
      }
    }
  }
#endif

/// Session-scoped Apple voice-note audio capture adapter conforming to `ExactMediaAudioSlice`.
public final class ExactMediaSession: ExactMediaAudioSlice, Sendable {
  public let packageId: String = "@exact/media"
  public let sliceName: String = "audio"
  public static let maxRecordingDurationMs: Int64 = 10 * 60 * 1000

  #if canImport(AVFoundation) && !os(tvOS)
    private struct RecorderBox: @unchecked Sendable {
      let recorder: AVAudioRecorder
    }
  #endif

  private struct State: Sendable {
    var destroyed: Bool = false
    var recording: Bool = false
    var holdsAudioSession: Bool = false
    var startedAtNs: UInt64 = 0
    var tempFiles: [URL] = []
    #if canImport(AVFoundation) && !os(tvOS)
      var audioRecorder: RecorderBox?
    #endif
  }

  private let lock: OSAllocatedUnfairLock<State>
  private let tempDirectory: URL

  public init(tempDirectory: URL = FileManager.default.temporaryDirectory) {
    self.lock = OSAllocatedUnfairLock(initialState: State())
    self.tempDirectory = tempDirectory
  }

  deinit {
    teardownInternal()
  }

  public func startAudioRecording(
    context _: CallContext,
    args: ExactMedia_StartAudioRecordingArgs
  ) async throws {
    try ensureAlive()
    try args.validate()
    #if os(tvOS)
      throw ModuleCallError.declaredRefusal(
        reason: "No local camera or microphone capture on tvOS."
      )
    #elseif canImport(AVFoundation)
      let fileUrl = tempDirectory.appendingPathComponent("exact-media-\(UUID().uuidString).m4a")
      try lock.withLock { st in
        if st.destroyed {
          throw ModuleCallError.custom(
            code: "SESSION_DESTROYED",
            message: "@exact/media session is destroyed"
          )
        }
        if st.recording {
          throw ModuleCallError.custom(
            code: "AlreadyRecording",
            message: "audio recording already active in session"
          )
        }
        st.recording = true
        st.startedAtNs = DispatchTime.now().uptimeNanoseconds
        st.tempFiles.append(fileUrl)
      }

      let holderId = ObjectIdentifier(self)
      var acquiredAudioSession = false
      do {
        #if os(iOS)
          try AudioSessionHolderCoordinator.shared.acquire(holder: holderId)
          acquiredAudioSession = true
          lock.withLock { st in
            st.holdsAudioSession = true
          }
        #endif

        let settings: [String: Any] = [
          AVFormatIDKey: Int(kAudioFormatMPEG4AAC),
          AVSampleRateKey: 48_000,
          AVNumberOfChannelsKey: 1,
          AVEncoderAudioQualityKey: AVAudioQuality.high.rawValue,
        ]
        let recorder = try AVAudioRecorder(url: fileUrl, settings: settings)
        let maxDurationSec = Double(Self.maxRecordingDurationMs) / 1000.0
        guard recorder.record(forDuration: maxDurationSec) else {
          throw ModuleCallError.custom(
            code: "RecordStartFailed",
            message: "AVAudioRecorder failed to start"
          )
        }
        let recorderBox = RecorderBox(recorder: recorder)
        let stillAlive = lock.withLock { st -> Bool in
          guard !st.destroyed else {
            st.recording = false
            st.holdsAudioSession = false
            st.audioRecorder = nil
            return false
          }
          st.audioRecorder = recorderBox
          return true
        }
        if !stillAlive {
          recorder.stop()
          #if os(iOS)
            if acquiredAudioSession {
              AudioSessionHolderCoordinator.shared.release(holder: holderId)
            }
          #endif
          try? FileManager.default.removeItem(at: fileUrl)
          throw ModuleCallError.custom(
            code: "SESSION_DESTROYED",
            message: "@exact/media session is destroyed"
          )
        }
      } catch {
        let shouldRelease = lock.withLock { st -> Bool in
          st.recording = false
          st.audioRecorder = nil
          let held = st.holdsAudioSession
          st.holdsAudioSession = false
          st.tempFiles.removeAll { $0 == fileUrl }
          return held
        }
        #if os(iOS)
          if acquiredAudioSession || shouldRelease {
            AudioSessionHolderCoordinator.shared.release(holder: holderId)
          }
        #else
          _ = (acquiredAudioSession, shouldRelease, holderId)
        #endif
        try? FileManager.default.removeItem(at: fileUrl)
        throw error
      }
    #else
      throw ModuleCallError.declaredRefusal(
        reason: "AVFoundation is unavailable on this platform"
      )
    #endif
  }

  public func stopAudioRecording(
    context _: CallContext,
    args: ExactMedia_StopAudioRecordingArgs
  ) async throws -> RecordingOutput {
    try ensureAlive()
    try args.validate()
    #if canImport(AVFoundation) && !os(tvOS)
      let (recorder, startedNs, heldSession) = try lock.withLock {
        st -> (RecorderBox?, UInt64, Bool) in
        guard st.recording else {
          throw ModuleCallError.custom(
            code: "NotRecording",
            message: "no active recording in session"
          )
        }
        st.recording = false
        let rec = st.audioRecorder
        st.audioRecorder = nil
        let held = st.holdsAudioSession
        st.holdsAudioSession = false
        return (rec, st.startedAtNs, held)
      }
      recorder?.recorder.stop()
      #if os(iOS)
        if heldSession {
          AudioSessionHolderCoordinator.shared.release(holder: ObjectIdentifier(self))
        }
      #else
        _ = heldSession
      #endif
      let elapsedMs = min(
        Self.maxRecordingDurationMs,
        Int64((DispatchTime.now().uptimeNanoseconds - startedNs) / 1_000_000)
      )
      return RecordingOutput(durationMs: max(0, elapsedMs), fragmentedMp4: true)
    #else
      throw ModuleCallError.declaredRefusal(
        reason: "AVFoundation is unavailable on this platform"
      )
    #endif
  }

  public func destroy(sessionId _: UInt64) async {
    teardownInternal()
  }

  private func teardownInternal() {
    #if canImport(AVFoundation) && !os(tvOS)
      let snapshot = lock.withLock { st -> (RecorderBox?, [URL], Bool) in
        st.destroyed = true
        st.recording = false
        let rec = st.audioRecorder
        let files = st.tempFiles
        let held = st.holdsAudioSession
        st.audioRecorder = nil
        st.holdsAudioSession = false
        st.tempFiles.removeAll()
        return (rec, files, held)
      }
      snapshot.0?.recorder.stop()
      #if os(iOS)
        if snapshot.2 {
          AudioSessionHolderCoordinator.shared.release(holder: ObjectIdentifier(self))
        }
      #endif
      for url in snapshot.1 {
        try? FileManager.default.removeItem(at: url)
      }
    #else
      let files = lock.withLock { st -> [URL] in
        st.destroyed = true
        st.recording = false
        st.holdsAudioSession = false
        let all = st.tempFiles
        st.tempFiles.removeAll()
        return all
      }
      for url in files {
        try? FileManager.default.removeItem(at: url)
      }
    #endif
  }

  private func ensureAlive() throws {
    let destroyed = lock.withLock { $0.destroyed }
    if destroyed {
      throw ModuleCallError.custom(
        code: "SESSION_DESTROYED",
        message: "@exact/media session is destroyed"
      )
    }
  }
}
