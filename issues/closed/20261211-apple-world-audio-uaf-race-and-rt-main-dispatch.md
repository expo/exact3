# Apple `WorldAudioController` has `ExactWorldAudioHandle` UAF race on teardown and calls `DispatchQueue.main.async` on CoreAudio RT thread

**Status:** Closed
**Resolution:** Serialized `exact_world_audio_configure`, `exact_world_audio_set_interrupted`, `AVAudioEngine.start()`, and `teardownSync()`/`exact_world_audio_release` under `AudioEngineBox.lock`, and replaced `DispatchQueue.main.async` on the CoreAudio RT thread with lock-free `AudioMismatchSignal` (`OSAtomicCompareAndSwap32Barrier` + `DispatchSourceUserDataOr`).
**Systems:** apple/world (`swift/WorldAudio.swift`) — shared by iOS `WorldView` and macOS `MacWorldView`
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (thread affinity, locks, and mid-flight teardown; RT audio safety), LLP 1227 D2

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`apple/world/swift/WorldAudio.swift:49-105, 190-250` (shared across iOS and macOS embedded worlds) has two concurrency bugs:

1. **UAF race on `ExactWorldAudioHandle` (`WorldAudio.swift:71-79, 191-246`):** `startEngine()` and `reconfigureAndSync()` read `engine` and `handle` under `lock` and then release `lock` before calling `current.start()` or `exact_world_audio_configure(handle, rate)`. A concurrent `nonisolated stopSync()` (for example from `deinit`) runs `teardownSync()`, unlocks, stops `oldEngine`, and calls `exact_world_audio_release(oldHandle)`, allowing `start()` or `exact_world_audio_configure()` to execute on a freed `ExactWorldAudioHandle`.
2. **Blocking/allocating call on CoreAudio real-time thread (`WorldAudio.swift:232-238`):** On sample-rate mismatch inside the CoreAudio real-time render callback, the callback invokes `DispatchQueue.main.async`, performing heap allocation and lock acquisition on the RT audio thread.

### Reachable trigger
1. Close or deallocate an iOS `WorldView` or macOS `MacWorldView` concurrently with audio startup or hardware sample-rate reconfiguration, or trigger a sample-rate mismatch during active audio playback.

### Actual vs. expected
- **Actual:** `exact_world_audio_configure` / `engine.start()` can race with `exact_world_audio_release` (UAF), and sample-rate mismatches allocate/lock on the CoreAudio RT thread (audio glitches / priority inversion).
- **Expected:** Serialize handle use and release (or retain an extra handle ref / hold a teardown lock across `configure` and `start`), and signal sample-rate mismatch via a lock-free atomic flag polled off the RT thread instead of `DispatchQueue.main.async`.
