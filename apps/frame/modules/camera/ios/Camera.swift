import AVFoundation
import ExactAppModules
import UIKit

import struct ExactModules.CallContext

final class CameraModule: ExactModule {
  override class var views: [String: ExactNativeFactory] {
    [Finder.tag: Finder.factory { _, events in Finder(events: events) }]
  }

  func enable(context: CallContext, args: LocalCamera_EnableArgs) async throws -> String {
    try await self.context.request(.camera, for: context) ? "live" : "denied"
  }
}

private final class Finder: LocalCamera_CameraPreview {
  private let finder = Viewfinder()
  private let camera = Capture()
  private lazy var scene = sampleScene()
  private var feed = ""
  private var phase = ""
  private var grid = false
  private var generation = 0
  private var observers = [NSObjectProtocol]()
  private var countdown: Task<Void, Never>?

  override var view: UIView { finder }

  override init(events: ExactNativeEvents) {
    super.init(events: events)
    finder.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(tap)))
    let center = NotificationCenter.default
    center.addObserver(
      self, selector: #selector(pause), name: UIApplication.willResignActiveNotification,
      object: nil)
    center.addObserver(
      self, selector: #selector(resume), name: UIApplication.didBecomeActiveNotification,
      object: nil)
    for name in [
      AVCaptureSession.wasInterruptedNotification, AVCaptureSession.runtimeErrorNotification,
    ] {
      observers.append(
        center.addObserver(forName: name, object: camera.session, queue: .main) {
          [weak self] _ in
          MainActor.assumeIsolated {
            guard let self, self.phase == "live" || self.phase == "busy", self.feed != "sample"
            else { return }
            self.pause()
            self.show("error")
          }
        })
    }
  }

  override func update(_ props: Props) {
    grid = props.grid
    finder.grid.isHidden = !grid || phase == "review"
    if feed != props.feed {
      feed = props.feed
      DispatchQueue.main.async { [weak self] in self?.resume() }
    }
  }

  private func show(_ state: String) {
    phase = state
    finder.grid.isHidden = !grid || state == "review"
    try? emitPhase(state)
  }

  @objc private func pause() {
    generation += 1
    countdown?.cancel()
    finder.count.text = nil
    finder.preview.isHidden = true
    finder.still.isHidden = true
    camera.stop()
  }

  @objc private func resume() {
    guard !feed.isEmpty, UIApplication.shared.applicationState == .active else { return }
    if phase == "review" {
      finder.still.isHidden = false
      return
    }
    pause()
    phase = ""
    finder.clear()
    finder.still.isHidden = false
    #if targetEnvironment(simulator)
      finder.still.image = scene
      show("sample")
    #else
      if feed == "sample" {
        finder.still.image = scene
        show("sample")
        return
      }
      switch AVCaptureDevice.authorizationStatus(for: .video) {
      case .authorized:
        let ticket = generation
        finder.still.image = nil
        if finder.preview.session == nil { finder.preview.session = camera.session }
        camera.start { [weak self] ok in
          guard let self, generation == ticket else { return }
          if ok {
            finder.preview.isHidden = false
            finder.setNeedsLayout()
          }
          show(ok ? "live" : "error")
        }
      case .notDetermined:
        finder.still.image = scene
        show("ask")
      default:
        finder.still.image = scene
        show("denied")
      }
    #endif
  }

  override func perform(_ command: Command) throws {
    switch command {
    case .settings:
      if let settings = URL(string: UIApplication.openSettingsURLString) {
        UIApplication.shared.open(settings)
      }
    case .retake:
      guard phase == "review" || phase == "error" else { return }
      phase = ""
      resume()
    case .shutter(let delay):
      guard phase == "sample" || phase == "live", !finder.bounds.isEmpty else { return }
      let sample = phase == "sample"
      let ticket = generation
      show("busy")
      countdown = Task { [weak self] in
        if delay {
          for n in [3, 2, 1] {
            self?.finder.count.text = String(n)
            do { try await Task.sleep(nanoseconds: 1_000_000_000) } catch { return }
          }
        }
        guard let self, generation == ticket else { return }
        finder.clear()
        if sample {
          review(scene)
        } else {
          camera.shoot(angle: finder.angle) { [weak self] data in
            guard let self, generation == ticket else { return }
            guard let data, let image = UIImage(data: data) else {
              pause()
              show("error")
              return
            }
            review(image)
          }
        }
      }
    }
  }

  private func review(_ image: UIImage) {
    camera.stop()
    finder.freeze(image)
    show("review")
    pick(CGPoint(x: finder.bounds.midX, y: finder.bounds.midY))
  }

  private func pick(_ point: CGPoint) {
    if let hex = finder.sample(point) {
      finder.mark(point, focus: false)
      try? emitPicked(hex)
    }
  }

  @objc private func tap(_ gesture: UITapGestureRecognizer) {
    let point = gesture.location(in: finder)
    if phase == "review" {
      pick(point)
    } else if phase == "live" {
      camera.focus(at: finder.preview.captureDevicePointConverted(fromLayerPoint: point))
      finder.mark(point, focus: true)
    }
  }

  override func destroy() {
    feed = ""
    NotificationCenter.default.removeObserver(self)
    for observer in observers { NotificationCenter.default.removeObserver(observer) }
    pause()
    finder.still.image = nil
    finder.preview.session = nil
  }
}
