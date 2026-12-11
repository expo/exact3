// iOS real-time audio output bridge for an embedded exact3 GPU World
// (`AVAudioSession` + `AVAudioEngine` + `AVAudioSourceNode`, LLP 1227 D2).
//
// Pay for what you use (P9): silent worlds return nil from
// `exact_world_audio_retain` and never touch `AVAudioSession` or allocate
// `AVAudioEngine`. Session-owned (P12): zero global mutable state.

import AVFoundation
import Dispatch
import Foundation

/// Immutable sendable wrapper holding only the raw opaque pointer for the
/// real-time CoreAudio callback; `engine.stop()` synchronously drains callbacks
/// before `exact_world_audio_release` runs.
private struct AudioHandleRef: @unchecked Sendable {
  let pointer: OpaquePointer
}

/// Lock-free atomic flag signaling a sample-rate mismatch from the CoreAudio
/// real-time render callback without allocating or acquiring locks on the RT thread.
/// Uses `DispatchSourceUserDataOr` to wake the main queue strictly lock-free (`dispatch_source_merge_data`).
private final class AudioMismatchSignal: @unchecked Sendable {
  private let source: DispatchSourceUserDataOr
  private let flag = UnsafeMutablePointer<Int32>.allocate(capacity: 1)

  init(onMismatch: @escaping () -> Void) {
    flag.initialize(to: 0)
    let src = DispatchSource.makeUserDataOrSource(queue: .main)
    let flagPtr = flag
    src.setEventHandler {
      if OSAtomicCompareAndSwap32Barrier(1, 0, flagPtr) {
        onMismatch()
      }
    }
    src.resume()
    self.source = src
  }

  func signalFromRT() {
    if OSAtomicCompareAndSwap32Barrier(0, 1, flag) {
      source.or(data: 1)
    }
  }

  func cancel() {
    source.cancel()
  }

  deinit {
    source.cancel()
    flag.deinitialize(count: 1)
    flag.deallocate()
  }
}

/// Synchronously tears down `AVAudioEngine` and releases `ExactWorldAudioHandle`
/// on both main-thread shutdown and `WorldView.deinit`, serializing every handle
/// and engine access against teardown so `exact_world_audio_release` never races
/// with `exact_world_audio_configure`, `exact_world_audio_set_interrupted`, or
/// `AVAudioEngine.start()`.
private final class AudioEngineBox: @unchecked Sendable {
  private let lock = NSLock()
  private var engine: AVAudioEngine?
  private var sourceNode: AVAudioSourceNode?
  private var handle: OpaquePointer?
  private var observers: [NSObjectProtocol] = []
  private var mismatchSignal: AudioMismatchSignal?

  func setHandle(_ handle: OpaquePointer) {
    lock.lock()
    defer { lock.unlock() }
    self.handle = handle
  }

  func hasHandle() -> Bool {
    lock.lock()
    defer { lock.unlock() }
    return handle != nil
  }

  func setObservers(_ tokens: [NSObjectProtocol]) {
    lock.lock()
    let previous = observers
    observers = tokens
    lock.unlock()
    for token in previous {
      NotificationCenter.default.removeObserver(token)
    }
  }

  func setMismatchSignal(_ signal: AudioMismatchSignal?) {
    lock.lock()
    let previous = mismatchSignal
    mismatchSignal = signal
    lock.unlock()
    previous?.cancel()
  }

  /// Configure `ExactWorldAudioHandle` and install the new `AVAudioEngine` atomically
  /// under `lock` so a concurrent `teardownSync()` cannot release `handle` while configuring
  /// or installing the render callback.
  func configureAndReplaceEngine(
    resolveRate: (AVAudioEngine) -> UInt32,
    makeNode: (OpaquePointer, UInt32, AVAudioFormat, AudioMismatchSignal?) -> AVAudioSourceNode
  ) -> UInt32? {
    lock.lock()
    guard let liveHandle = handle else {
      lock.unlock()
      return nil
    }
    let nextEngine = AVAudioEngine()
    let rate = resolveRate(nextEngine)
    guard exact_world_audio_configure(liveHandle, rate) else {
      lock.unlock()
      NSLog("Exact refused: world audio rejected hardware sample rate %u Hz", rate)
      return nil
    }
    guard let format = AVAudioFormat(standardFormatWithSampleRate: Double(rate), channels: 2) else {
      lock.unlock()
      NSLog("Exact refused: failed to build stereo AVAudioFormat at %u Hz", rate)
      return nil
    }
    let node = makeNode(liveHandle, rate, format, mismatchSignal)
    nextEngine.attach(node)
    nextEngine.connect(node, to: nextEngine.mainMixerNode, format: format)
    nextEngine.prepare()
    let oldEngine = engine
    let oldNode = sourceNode
    engine = nextEngine
    sourceNode = node
    if let oldEngine {
      oldEngine.stop()
      if let oldNode {
        oldEngine.detach(oldNode)
      }
    }
    lock.unlock()
    return rate
  }

  func setInterrupted(_ interrupted: Bool) {
    lock.lock()
    defer { lock.unlock() }
    guard let liveHandle = handle else { return }
    exact_world_audio_set_interrupted(liveHandle, interrupted)
  }

  func pauseEngine() {
    lock.lock()
    defer { lock.unlock() }
    engine?.pause()
  }

  func startEngine() throws {
    lock.lock()
    defer { lock.unlock() }
    guard handle != nil, let current = engine else { return }
    if !current.isRunning {
      try current.start()
    }
  }

  func teardownSync() {
    lock.lock()
    let tokens = observers
    observers = []
    let oldSignal = mismatchSignal
    mismatchSignal = nil
    let oldEngine = engine
    let oldNode = sourceNode
    let oldHandle = handle
    engine = nil
    sourceNode = nil
    handle = nil
    if let oldEngine {
      oldEngine.stop()
      if let oldNode {
        oldEngine.detach(oldNode)
      }
    }
    if let oldHandle {
      exact_world_audio_release(oldHandle)
    }
    lock.unlock()

    oldSignal?.cancel()
    for token in tokens {
      NotificationCenter.default.removeObserver(token)
    }
  }

  deinit {
    teardownSync()
  }
}

/// Per-`WorldView` OS audio controller managing `AVAudioSession` and
/// `AVAudioEngine` for one sounding world.
@MainActor
final class WorldAudioController {
  private let box = AudioEngineBox()
  private var resolvedSilent = false
  private var isActive = false
  private var isInterrupted = false
  private var configuredRate: UInt32 = 0

  /// Attaches OS audio once the world frame thread publishes an audio pull node.
  /// Silent worlds settle without touching `AVAudioSession` or `AVAudioEngine`.
  func attachIfReady(worldHandle: OpaquePointer, active: Bool) {
    isActive = active
    guard !box.hasHandle(), !resolvedSilent else { return }
    guard let retained = exact_world_audio_retain(worldHandle) else {
      if exact_world_frame_count(worldHandle) > 0 || exact_world_ended(worldHandle) {
        resolvedSilent = true
      }
      return
    }
    box.setHandle(retained)
    box.setMismatchSignal(
      AudioMismatchSignal { [weak self] in
        MainActor.assumeIsolated {
          self?.reconfigureAndSync()
        }
      })
    installAudioSessionObservers()
    reconfigureAndSync()
  }

  /// Reflects view visibility and app suspension transitions.
  func setActive(_ active: Bool) {
    guard isActive != active else { return }
    isActive = active
    guard box.hasHandle() else { return }
    if active && !isInterrupted {
      ensureRunning()
    } else {
      box.pauseEngine()
    }
  }

  /// Stops `AVAudioEngine` and releases `ExactWorldAudioHandle` synchronously.
  func stop() {
    configuredRate = 0
    resolvedSilent = false
    isInterrupted = false
    box.teardownSync()
  }

  /// Non-isolated synchronous teardown invoked from `WorldView.deinit` before
  /// `exact_world_close`.
  nonisolated func stopSync() {
    box.teardownSync()
  }

  private func resolveHardwareSampleRate(engine: AVAudioEngine) -> UInt32 {
    #if os(iOS) || os(tvOS)
      let sessionRate = AVAudioSession.sharedInstance().sampleRate
      if sessionRate >= 8_000 && sessionRate <= 192_000 {
        return UInt32(sessionRate.rounded())
      }
    #endif
    let outputRate = engine.outputNode.outputFormat(forBus: 0).sampleRate
    if outputRate >= 8_000 && outputRate <= 192_000 {
      return UInt32(outputRate.rounded())
    }
    return 48_000
  }

  private func configureAudioSession() {
    #if os(iOS) || os(tvOS)
      let session = AVAudioSession.sharedInstance()
      do {
        try session.setCategory(.ambient, mode: .default, options: [.mixWithOthers])
        try session.setActive(true)
      } catch {
        NSLog("Exact refused: AVAudioSession configuration failed: %@", error.localizedDescription)
      }
    #endif
  }

  private func reconfigureAndSync() {
    guard box.hasHandle() else { return }
    configureAudioSession()

    guard
      let rate = box.configureAndReplaceEngine(
        resolveRate: { self.resolveHardwareSampleRate(engine: $0) },
        makeNode: { handle, expectedRate, format, mismatchSignal in
          let handleRef = AudioHandleRef(pointer: handle)
          return AVAudioSourceNode(format: format) { _, _, frameCount, audioBufferList -> OSStatus in
            let abl = UnsafeMutableAudioBufferListPointer(audioBufferList)
            guard abl.count >= 2,
              let leftRaw = abl[0].mData,
              let rightRaw = abl[1].mData
            else {
              for index in 0..<abl.count {
                if let ptr = abl[index].mData {
                  memset(ptr, 0, Int(abl[index].mDataByteSize))
                }
              }
              return noErr
            }
            let left = leftRaw.assumingMemoryBound(to: Float.self)
            let right = rightRaw.assumingMemoryBound(to: Float.self)
            let mismatch = exact_world_audio_render_planar(
              handleRef.pointer,
              left,
              right,
              frameCount,
              expectedRate
            )
            if mismatch != 0 {
              mismatchSignal?.signalFromRT()
            }
            return noErr
          }
        })
    else { return }
    configuredRate = rate

    if isActive && !isInterrupted {
      ensureRunning(allowRetry: false)
    }
  }

  private func ensureRunning(allowRetry: Bool = true) {
    guard box.hasHandle() else { return }
    #if os(iOS) || os(tvOS)
      let liveRate = AVAudioSession.sharedInstance().sampleRate
      if liveRate >= 8_000 && liveRate <= 192_000 {
        let rounded = UInt32(liveRate.rounded())
        if rounded != configuredRate {
          reconfigureAndSync()
          return
        }
      }
      try? AVAudioSession.sharedInstance().setActive(true)
    #endif
    do {
      try box.startEngine()
    } catch {
      NSLog("Exact refused: AVAudioEngine start failed: %@", error.localizedDescription)
      if allowRetry {
        reconfigureAndSync()
      }
    }
  }

  private func installAudioSessionObservers() {
    #if os(iOS) || os(tvOS)
      let center = NotificationCenter.default
      let session = AVAudioSession.sharedInstance()
      let onInterrupt = center.addObserver(
        forName: AVAudioSession.interruptionNotification,
        object: session,
        queue: .main
      ) { [weak self] note in
        let rawType =
          (note.userInfo?[AVAudioSessionInterruptionTypeKey] as? NSNumber)?.uintValue ?? 0
        MainActor.assumeIsolated {
          self?.handleInterruption(rawType: rawType)
        }
      }
      let onRoute = center.addObserver(
        forName: AVAudioSession.routeChangeNotification,
        object: session,
        queue: .main
      ) { [weak self] _ in
        MainActor.assumeIsolated {
          self?.handleRouteChange()
        }
      }
      let onReset = center.addObserver(
        forName: AVAudioSession.mediaServicesWereResetNotification,
        object: session,
        queue: .main
      ) { [weak self] _ in
        MainActor.assumeIsolated {
          self?.reconfigureAndSync()
        }
      }
      box.setObservers([onInterrupt, onRoute, onReset])
    #endif
  }

  #if os(iOS) || os(tvOS)
    private func handleInterruption(rawType: UInt) {
      guard box.hasHandle(),
        let kind = AVAudioSession.InterruptionType(rawValue: rawType)
      else { return }
      switch kind {
      case .began:
        isInterrupted = true
        box.setInterrupted(true)
        box.pauseEngine()
      case .ended:
        isInterrupted = false
        box.setInterrupted(false)
        if isActive {
          ensureRunning()
        }
      @unknown default:
        break
      }
    }

    private func handleRouteChange() {
      guard box.hasHandle() else { return }
      let liveRate = AVAudioSession.sharedInstance().sampleRate
      if liveRate >= 8_000 && liveRate <= 192_000 {
        let rounded = UInt32(liveRate.rounded())
        if rounded != configuredRate {
          reconfigureAndSync()
          return
        }
      }
      if isActive && !isInterrupted {
        ensureRunning()
      }
    }
  #endif
}
