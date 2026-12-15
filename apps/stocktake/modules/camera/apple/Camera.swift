@preconcurrency import AVFoundation
import ExactAppModules
import Vision

import struct ExactModules.CallContext

#if os(macOS)
  import AppKit
#else
  import UIKit
#endif

final class CameraModule: ExactModule {
  override class var views: [String: ExactNativeFactory] {
    [Scanner.tag: Scanner.factory { _, events in Scanner(events: events) }]
  }

  func requestCamera(context: CallContext, args: LocalCamera_RequestCameraArgs) async throws -> Bool
  {
    try await self.context.request(.camera, for: context)
  }
}

private final class Preview: ExactNativeView {
  let stream = AVCaptureVideoPreviewLayer()

  #if os(macOS)
    override func layout() {
      super.layout()
      stream.frame = bounds
    }
  #else
    override func layoutSubviews() {
      super.layoutSubviews()
      stream.frame = bounds
      guard let connection = stream.connection, connection.isVideoOrientationSupported else {
        return
      }
      switch window?.windowScene?.interfaceOrientation {
      case .landscapeLeft: connection.videoOrientation = .landscapeLeft
      case .landscapeRight: connection.videoOrientation = .landscapeRight
      case .portraitUpsideDown: connection.videoOrientation = .portraitUpsideDown
      default: connection.videoOrientation = .portrait
      }
    }
  #endif
}

private final class Scanner: LocalCamera_CameraBox {
  private let preview = Preview()
  private let reader = Reader()
  private var active = true
  override var view: ExactNativeView { preview }

  override init(events: ExactNativeEvents) {
    super.init(events: events)
    preview.stream.session = reader.session
    preview.stream.videoGravity = .resizeAspectFill
    #if os(macOS)
      preview.wantsLayer = true
      preview.layer?.addSublayer(preview.stream)
    #else
      preview.layer.addSublayer(preview.stream)
    #endif
    reader.start { [weak self] code in
      guard let self, self.active else { return }
      self.active = false
      if let code {
        try? self.emitScanned(code)
      } else {
        try? self.emitUnavailable("Camera unavailable")
      }
    }
  }

  override func destroy() {
    active = false
    // Detaching the preview reconfigures the session. Wait until capture is idle.
    reader.stop { [preview] in preview.stream.session = nil }
  }
}

// All capture configuration, frame processing and retirement run on the same queue.
private final class Reader: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate,
  @unchecked Sendable
{
  typealias Reply = @MainActor @Sendable (String?) -> Void
  let session = AVCaptureSession()
  private let queue = DispatchQueue(label: "stocktake.reader")
  private var reply: Reply?

  func start(_ callback: @escaping Reply) {
    queue.async { [self] in
      let output = AVCaptureVideoDataOutput()
      output.alwaysDiscardsLateVideoFrames = true
      guard let camera = AVCaptureDevice.default(for: .video),
        let input = try? AVCaptureDeviceInput(device: camera), session.canAddInput(input)
      else { return DispatchQueue.main.async { callback(nil) } }
      session.addInput(input)
      guard session.canAddOutput(output) else {
        return DispatchQueue.main.async { callback(nil) }
      }
      session.addOutput(output)
      reply = callback
      output.setSampleBufferDelegate(self, queue: queue)
      session.startRunning()
      if !session.isRunning {
        reply = nil
        DispatchQueue.main.async { callback(nil) }
      }
    }
  }

  func stop(_ detach: @escaping @MainActor @Sendable () -> Void) {
    queue.async { [self] in
      reply = nil
      if session.isRunning { session.stopRunning() }
      DispatchQueue.main.async(execute: detach)
    }
  }

  func captureOutput(
    _ output: AVCaptureOutput, didOutput sample: CMSampleBuffer,
    from connection: AVCaptureConnection
  ) {
    guard let callback = reply, let frame = CMSampleBufferGetImageBuffer(sample) else { return }
    let read = VNDetectBarcodesRequest()
    let handler = VNImageRequestHandler(cvPixelBuffer: frame, options: [:])
    guard (try? handler.perform([read])) != nil,
      let value = read.results?.first?.payloadStringValue
    else { return }
    reply = nil
    DispatchQueue.main.async { callback(value) }
  }
}
