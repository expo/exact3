// Native Apple (iOS/macOS) camera-slice session adapter for `@exact/media`
// (LLP 1209.003 D1 row 9, LLP 1172.008 E2/E3/E7/E12, LLP 1172.008.000 §3.5).
// Separate P9 link unit conforming directly to generated `ExactMediaCameraSlice`,
// capturing real photo bytes via `AVCaptureDeviceInput` + `AVCapturePhotoOutput` +
// `AVCapturePhotoCaptureDelegate` and writing them atomically to a unique temp file
// before returning its path.

import ExactModules
import Foundation
import os

#if canImport(AVFoundation)
  @preconcurrency import AVFoundation
#endif

/// Session-scoped Apple still-camera capture adapter conforming to `ExactMediaCameraSlice`.
public final class ExactMediaCameraSession: ExactMediaCameraSlice, Sendable {
  public let packageId: String = "@exact/media"
  public let sliceName: String = "camera"

  #if canImport(AVFoundation) && !os(tvOS)
    private struct ActiveCaptureBox: @unchecked Sendable {
      let requestId: UInt64
      let session: AVCaptureSession
      let delegate: PhotoCaptureDelegate
      let cancelOnDestroy: @Sendable () -> Void
      let cancelForTask: @Sendable () -> Void
    }
  #endif

  private struct State: Sendable {
    var destroyed: Bool = false
    var inFlight: Bool = false
    var tempFiles: [URL] = []
    #if canImport(AVFoundation) && !os(tvOS)
      var activeCapture: ActiveCaptureBox?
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

  public func takePhoto(
    context: CallContext,
    args: ExactMedia_TakePhotoArgs
  ) async throws -> String {
    try ensureAlive()
    try args.validate()
    guard context.foreground else {
      throw ModuleCallError.custom(
        code: "FOREGROUND_REQUIRED",
        message: "takePhoto requires foreground session state"
      )
    }
    #if os(tvOS)
      throw ModuleCallError.declaredRefusal(
        reason: "No local camera or microphone capture on tvOS."
      )
    #elseif canImport(AVFoundation)
      guard let device = AVCaptureDevice.default(for: .video) else {
        throw ModuleCallError.custom(
          code: "CameraUnavailable",
          message: "no video capture device available"
        )
      }

      try lock.withLock { st in
        if st.destroyed {
          throw ModuleCallError.custom(
            code: "SESSION_DESTROYED",
            message: "@exact/media camera session is destroyed"
          )
        }
        if st.inFlight {
          throw ModuleCallError.busy(resource: "camera")
        }
        st.inFlight = true
      }

      let captureSession = AVCaptureSession()
      defer {
        if captureSession.isRunning {
          captureSession.stopRunning()
        }
        lock.withLock { st in
          st.inFlight = false
          st.activeCapture = nil
        }
      }

      let deviceInput: AVCaptureDeviceInput
      do {
        deviceInput = try AVCaptureDeviceInput(device: device)
      } catch {
        throw ModuleCallError.custom(
          code: "CameraUnavailable",
          message: "failed to create AVCaptureDeviceInput: \(error.localizedDescription)"
        )
      }

      let photoOutput = AVCapturePhotoOutput()
      captureSession.beginConfiguration()
      if captureSession.canSetSessionPreset(.photo) {
        captureSession.sessionPreset = .photo
      }
      guard captureSession.canAddInput(deviceInput), captureSession.canAddOutput(photoOutput) else {
        captureSession.commitConfiguration()
        throw ModuleCallError.custom(
          code: "CameraUnavailable",
          message: "unable to attach video input or photo output to AVCaptureSession"
        )
      }
      captureSession.addInput(deviceInput)
      captureSession.addOutput(photoOutput)
      captureSession.commitConfiguration()

      let requestId = context.requestId
      let cancelOnTaskCancel: @Sendable () -> Void = { [weak self] in
        guard let self else { return }
        let active = self.lock.withLock { st -> ActiveCaptureBox? in
          guard st.activeCapture?.requestId == requestId else { return nil }
          let cap = st.activeCapture
          st.activeCapture = nil
          return cap
        }
        if active?.session.isRunning == true {
          active?.session.stopRunning()
        }
        active?.cancelForTask()
      }

      let photoData: Data = try await withTaskCancellationHandler {
        try await withCheckedThrowingContinuation { continuation in
          let gate = OSAllocatedUnfairLock<CheckedContinuation<Data, Error>?>(
            initialState: continuation
          )
          let resumeOnce: @Sendable (Result<Data, Error>) -> Void = { result in
            let pending = gate.withLock { current -> CheckedContinuation<Data, Error>? in
              let taken = current
              current = nil
              return taken
            }
            guard let pending else { return }
            switch result {
            case .success(let data):
              pending.resume(returning: data)
            case .failure(let error):
              pending.resume(throwing: error)
            }
          }

          let delegate = PhotoCaptureDelegate(resumeOnce: resumeOnce)
          let box = ActiveCaptureBox(
            requestId: requestId,
            session: captureSession,
            delegate: delegate,
            cancelOnDestroy: {
              resumeOnce(
                .failure(
                  ModuleCallError.custom(
                    code: "SESSION_DESTROYED",
                    message: "@exact/media camera session is destroyed"
                  )
                )
              )
            },
            cancelForTask: {
              resumeOnce(.failure(ModuleCallError.cancelled(requestId: requestId)))
            }
          )

          let shouldStart = lock.withLock { st -> Bool in
            guard !st.destroyed else { return false }
            st.activeCapture = box
            return true
          }
          guard shouldStart else {
            box.cancelOnDestroy()
            return
          }
          if Task.isCancelled {
            cancelOnTaskCancel()
            return
          }

          captureSession.startRunning()
          // Re-check liveness after startRunning(): if destroy() or cancellation raced
          // between publishing `activeCapture` and `startRunning()`, stop hardware immediately.
          let stillActive = lock.withLock { st in
            !st.destroyed && st.activeCapture?.requestId == requestId
          }
          guard stillActive && !Task.isCancelled else {
            if captureSession.isRunning {
              captureSession.stopRunning()
            }
            if lock.withLock({ $0.destroyed }) {
              box.cancelOnDestroy()
            } else {
              box.cancelForTask()
            }
            return
          }
          let settings = AVCapturePhotoSettings()
          photoOutput.capturePhoto(with: settings, delegate: delegate)
        }
      } onCancel: {
        cancelOnTaskCancel()
      }

      try ensureAlive()
      if Task.isCancelled {
        throw ModuleCallError.cancelled(requestId: requestId)
      }
      let photoUrl = tempDirectory.appendingPathComponent("exact-photo-\(UUID().uuidString).jpg")
      try FileManager.default.createDirectory(
        at: tempDirectory,
        withIntermediateDirectories: true
      )
      try photoData.write(to: photoUrl, options: [.withoutOverwriting])

      let recorded = lock.withLock { st -> Bool in
        guard !st.destroyed else { return false }
        st.tempFiles.append(photoUrl)
        return true
      }
      if !recorded {
        try? FileManager.default.removeItem(at: photoUrl)
        throw ModuleCallError.custom(
          code: "SESSION_DESTROYED",
          message: "@exact/media camera session is destroyed"
        )
      }
      return photoUrl.path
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
      let snapshot = lock.withLock { st -> (ActiveCaptureBox?, [URL]) in
        st.destroyed = true
        st.inFlight = false
        let cap = st.activeCapture
        let files = st.tempFiles
        st.activeCapture = nil
        st.tempFiles.removeAll()
        return (cap, files)
      }
      if snapshot.0?.session.isRunning == true {
        snapshot.0?.session.stopRunning()
      }
      snapshot.0?.cancelOnDestroy()
      for url in snapshot.1 {
        try? FileManager.default.removeItem(at: url)
      }
    #else
      let files = lock.withLock { st -> [URL] in
        st.destroyed = true
        st.inFlight = false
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
        message: "@exact/media camera session is destroyed"
      )
    }
  }
}

#if canImport(AVFoundation) && !os(tvOS)
  private final class PhotoCaptureDelegate: NSObject, AVCapturePhotoCaptureDelegate,
    @unchecked Sendable
  {
    private let resumeOnce: @Sendable (Result<Data, Error>) -> Void

    init(resumeOnce: @escaping @Sendable (Result<Data, Error>) -> Void) {
      self.resumeOnce = resumeOnce
    }

    func photoOutput(
      _ output: AVCapturePhotoOutput,
      didFinishProcessingPhoto photo: AVCapturePhoto,
      error: Error?
    ) {
      if let error {
        resumeOnce(
          .failure(
            ModuleCallError.custom(
              code: "CameraUnavailable",
              message: "photo capture failed: \(error.localizedDescription)"
            )
          )
        )
        return
      }
      guard let data = photo.fileDataRepresentation(), !data.isEmpty else {
        resumeOnce(
          .failure(
            ModuleCallError.custom(
              code: "CameraUnavailable",
              message: "captured photo contained no image bytes"
            )
          )
        )
        return
      }
      resumeOnce(.success(data))
    }
  }
#endif
