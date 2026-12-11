# `@exact/media` and `@exact/local-auth` hang or leak active hardware sessions on mid-flight stop, cancel, or `destroy()`

**Status:** Closed
**Systems:** modules/packages (`modules/packages/media/web/audio.mjs`, `modules/packages/media/swift/ExactMedia.swift`, `modules/packages/media/swift/ExactMediaCamera.swift`, `modules/packages/local-auth/android/ExactLocalAuth.kt`, `modules/packages/local-auth/swift/ExactLocalAuth.swift`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Settled Web `audio.mjs` `stopped` waits on `destroy()`, synchronous `recorder.stop()` throws, and `onerror`; fenced Swift `ExactMedia.swift` `startAudioRecording` with a monotonic recording token; added post-`startRunning` liveness checks and `withTaskCancellationHandler` in Swift `ExactMediaCamera.swift`; bound Android `ExactLocalAuth.kt` prompts and continuations per request so `destroy()` settles hung calls and concurrent cancels never clear a newer prompt; and checked `ensureAlive()` in Swift `ExactLocalAuth.swift`'s `LAError` catch.
**Severity:** P1
**Related:** LLP 1184 (mid-flight cancellation and teardown, resource leaks), LLP 1172.008 E2/E9

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Mid-flight stop, cancellation, and teardown races across `@exact/media` and `@exact/local-auth` cause permanent hangs, leaked hardware capture/recording sessions, and misreported errors:

1. **Web audio (`media/web/audio.mjs:160-170,217-235,249-265`, verified by running):** `await stopped` inside `stopAudioRecording()` hangs forever if `destroy()` runs mid-stop, if `recorder.stop()` throws synchronously, or if `recorder` transitions to `inactive` via `onerror`.
2. **Swift audio (`media/swift/ExactMedia.swift:134-191,199-230`, verified by reading):** Calling `stopAudioRecording()` while `startAudioRecording()` is awaiting `audioSessions.acquire()` sets `st.recording = false`; when `acquire()` completes, `startAudioRecording()` starts `AVAudioRecorder` anyway with `st.recording == false`, stranding a live microphone recording (`stopAudioRecording` throws `NotRecording` and a later start overwrites `st.audioRecorder`).
3. **Swift camera (`media/swift/ExactMediaCamera.swift:124-172,206-223`, verified by reading):** If `destroy()` runs between `st.activeCapture = box` and `captureSession.startRunning()`, `destroy()` observes `isRunning == false`, skips `stopRunning()`, and allows `takePhoto()` to start hardware capture after `destroy()`; Swift Task cancellation is also unhandled (`withTaskCancellationHandler` missing).
4. **Android & Swift local-auth (`local-auth/android/ExactLocalAuth.kt:71-171`, `local-auth/swift/ExactLocalAuth.swift:170-189`, verified by reading):** Android `destroy()` never resumes a suspended `authenticate()` continuation (can hang if the OS omits an error callback, or report `UserCancelled` instead of destroyed), and cancelling caller 1 lets its late callback null or overwrite caller 2's `activePrompt`. Swift's `catch let error as LAError` skips `ensureAlive()`, reporting `UserCancelled`/`LocalAuthFailed` instead of `SESSION_DESTROYED` on `destroy()`.

### Reachable trigger
Call `destroy()` while `stopAudioRecording()` is awaiting `onstop` (or throw from `MediaRecorder.stop()`) in Web `audio.mjs`; overlap `stopAudioRecording()` with `startAudioRecording()`'s `audioSessions.acquire()` in Swift; call `destroy()` during `takePhoto()` startup or `authenticate()` in Swift/Android.

### Actual vs. expected
- **Actual:** Promises/continuations hang indefinitely, microphone or camera hardware keeps running after stop/`destroy()`, and destroyed sessions report `UserCancelled` instead of `SESSION_DESTROYED`.
- **Expected:** Settle all pending promises/continuations on error, cancel, and `destroy()`; fence state transitions with generation/liveness tokens before starting hardware; report `SESSION_DESTROYED` consistently when torn down.
