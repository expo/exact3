@preconcurrency import AVFoundation
import Foundation

extension AVCaptureConnection {
  func align(_ angle: CGFloat) {
    if #available(iOS 17, *) {
      if isVideoRotationAngleSupported(angle) { videoRotationAngle = angle }
    } else if isVideoOrientationSupported {
      switch angle {
      case 0: videoOrientation = .landscapeRight
      case 180: videoOrientation = .landscapeLeft
      case 270: videoOrientation = .portraitUpsideDown
      default: videoOrientation = .portrait
      }
    }
  }
}

/// The session queue owns device configuration, start/stop and the in-flight shutter.
final class Capture: NSObject, AVCapturePhotoCaptureDelegate, @unchecked Sendable {
  typealias Completion = @MainActor @Sendable (Data?) -> Void
  let session = AVCaptureSession()
  private let queue = DispatchQueue(label: "frame.camera")
  private let output = AVCapturePhotoOutput()
  private var device: AVCaptureDevice?
  private var pending: (id: Int64, complete: Completion)?

  private func configure() -> Bool {
    if device != nil { return true }
    guard
      let camera = AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: .back),
      let input = try? AVCaptureDeviceInput(device: camera), session.canAddInput(input)
    else { return false }
    session.beginConfiguration()
    defer { session.commitConfiguration() }
    session.sessionPreset = .photo
    session.addInput(input)
    guard session.canAddOutput(output) else {
      session.removeInput(input)
      return false
    }
    session.addOutput(output)
    device = camera
    return true
  }

  func start(_ ready: @escaping @MainActor @Sendable (Bool) -> Void) {
    queue.async { [self] in
      if configure(), !session.isRunning { session.startRunning() }
      let ok = session.isRunning
      DispatchQueue.main.async { ready(ok) }
    }
  }

  func stop() {
    queue.async { [self] in
      pending = nil
      if session.isRunning { session.stopRunning() }
    }
  }

  func focus(at point: CGPoint) {
    queue.async { [self] in
      guard let device, (try? device.lockForConfiguration()) != nil else { return }
      defer { device.unlockForConfiguration() }
      if device.isFocusPointOfInterestSupported, device.isFocusModeSupported(.autoFocus) {
        device.focusPointOfInterest = point
        device.focusMode = .autoFocus
      }
      if device.isExposurePointOfInterestSupported,
        device.isExposureModeSupported(.continuousAutoExposure)
      {
        device.exposurePointOfInterest = point
        device.exposureMode = .continuousAutoExposure
      }
    }
  }

  func shoot(angle: CGFloat, completion: @escaping Completion) {
    queue.async { [self] in
      guard session.isRunning, let connection = output.connection(with: .video) else {
        DispatchQueue.main.async { completion(nil) }
        return
      }
      connection.align(angle)
      let settings = AVCapturePhotoSettings()
      pending = (settings.uniqueID, completion)
      output.capturePhoto(with: settings, delegate: self)
    }
  }

  private func finish(_ id: Int64, data: Data?) {
    queue.async { [self] in
      guard let shot = pending, shot.id == id else { return }
      pending = nil
      DispatchQueue.main.async { shot.complete(data) }
    }
  }

  func photoOutput(
    _ output: AVCapturePhotoOutput, didFinishProcessingPhoto photo: AVCapturePhoto, error: Error?
  ) {
    finish(
      photo.resolvedSettings.uniqueID, data: error == nil ? photo.fileDataRepresentation() : nil)
  }

  func photoOutput(
    _ output: AVCapturePhotoOutput, didFinishCaptureFor settings: AVCaptureResolvedPhotoSettings,
    error: Error?
  ) {
    if error != nil { finish(settings.uniqueID, data: nil) }
  }
}
