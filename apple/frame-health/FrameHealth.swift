import UIKit

/// The session owns the gesture and any active reader. The gesture lives on the
/// window so it also reaches a sheet presented above the session.
@available(iOS 18, *)
@MainActor final class FrameHealth: UIView, UIGestureRecognizerDelegate {
  private static let key = NSObject()
  private weak var session: UIView?
  private var identity: UInt64 = 0
  private var reader: UpdateRecorder?
  private var card: FrameCard?
  private var lastTrace: URL?
  private var exporting = false
  private lazy var tap = UITapGestureRecognizer(target: self, action: #selector(openMenu))
  private lazy var hold = UILongPressGestureRecognizer(target: self, action: #selector(held))

  static func attached(_ view: UIView) -> FrameHealth? {
    objc_getAssociatedObject(view, Unmanaged.passUnretained(key).toOpaque()) as? FrameHealth
  }

  static func install(_ view: UIView, identity: UInt64) {
    let health = FrameHealth()
    health.session = view
    health.identity = identity
    health.isUserInteractionEnabled = false
    health.isHidden = true
    objc_setAssociatedObject(
      view, Unmanaged.passUnretained(key).toOpaque(), health, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    view.addSubview(health)
  }

  override func didMoveToWindow() {
    super.didMoveToWindow()
    tap.view?.removeGestureRecognizer(tap)
    hold.view?.removeGestureRecognizer(hold)
    guard let window else { return }
    hold.minimumPressDuration = 0.6
    hold.allowableMovement = 60
    hold.numberOfTouchesRequired = 4
    tap.numberOfTouchesRequired = 4
    tap.require(toFail: hold)
    for gesture in [tap, hold] {
      gesture.delaysTouchesEnded = false
      gesture.allowedTouchTypes = [NSNumber(value: UITouch.TouchType.direct.rawValue)]
      gesture.delegate = self
      window.addGestureRecognizer(gesture)
    }
  }

  func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch)
    -> Bool
  {
    guard let session, session.window != nil else { return false }
    guard session.bounds.contains(touch.location(in: session)) else { return false }
    // UIKit can scroll without installing a delegate. Follow the touch through
    // the commit that settles the bounce without enabling scroll reports.
    if gestureRecognizer === tap, reader?.capture == true {
      var ancestor = touch.view
      while let view = ancestor {
        if let scroll = view as? UIScrollView, scroll.isScrollEnabled {
          follow(scroll)
          break
        }
        ancestor = view.superview
      }
    }
    return true
  }

  func dispose() {
    reader?.stop()
    reader = nil
    card?.close()
    card = nil
    removeFromSuperview()
    if let session {
      objc_setAssociatedObject(
        session, Unmanaged.passUnretained(Self.key).toOpaque(), nil, .OBJC_ASSOCIATION_ASSIGN)
    }
    session = nil
  }

  func beginBatch(_ revision: @autoclosure () -> UInt64) -> (() -> Void)? {
    guard let reader, reader.capture, reader.link.isEnabled else { return nil }
    let sequence = revision()
    let start = CACurrentMediaTime()
    return { reader.batch((sequence, sequence), ms: (CACurrentMediaTime() - start) * 1000) }
  }

  private func follow(_ scroll: UIScrollView) {
    guard let recording = reader?.recording, recording.scroller !== scroll,
      recording.records.count < FrameSampler.recordingKept,
      recording.scrollers.count < FrameSampler.recordingKept
    else { return }
    recording.scroller = scroll
    let id = ObjectIdentifier(scroll)
    let name: String
    if let saved = recording.names[id], saved.scroll === scroll {
      name = saved.name
    } else {
      let base = scroll.accessibilityIdentifier ?? "scroll-\(scroll.tag)"
      var candidate = base
      var suffix = 1
      while recording.given.contains(candidate) {
        suffix += 1
        candidate = "\(base) (\(suffix))"
      }
      name = candidate
      recording.names[id] = .init(scroll: scroll, name: name)
      recording.given.insert(name)
    }
    recording.scrollers.append(.init(name: name, from: scroll.scrollSample.0))
  }

  @objc private func held() {
    if hold.state == .began { openMenu() }
  }

  @objc private func openMenu() {
    guard presenter != nil, !(presenter is UIAlertController) else { return }
    let menu = UIAlertController(
      title: "Frame Health", message: exporting ? "Saving recording…" : nil,
      preferredStyle: .actionSheet)
    func option(_ title: String, _ action: @escaping (FrameHealth) -> Void) {
      menu.addAction(
        UIAlertAction(title: title, style: .default) { [weak self] _ in
          if let self { action(self) }
        })
    }
    option(card == nil ? "Show Frame Health" : "Hide Frame Health") { owner in
      if let card = owner.card {
        card.close()
        owner.card = nil
      } else if let scene = owner.window?.windowScene {
        owner.card = FrameCard.show(in: scene) { [weak owner] in owner?.openMenu() }
      }
      owner.observe(capture: owner.reader?.capture == true)
    }
    if let card {
      option(card.paused ? "Resume Chart" : "Pause Chart") { owner in
        card.paused.toggle()
        owner.observe(capture: owner.reader?.capture == true)
      }
    }
    if reader?.capture == true {
      option("Stop Recording Frames") { $0.finish() }
    } else if !exporting {
      option("Record Frames") { $0.observe(capture: true) }
    }
    if let lastTrace {
      option("Share Last Recording") { $0.share(lastTrace) }
      option("Copy Last Recording") { $0.copyReport(lastTrace) }
    }
    menu.addAction(UIAlertAction(title: "Cancel", style: .cancel))
    present(menu)
  }

  private func observe(capture: Bool) {
    card?.recording = capture
    let visible = card?.paused == false
    if !capture && !visible {
      reader?.stop()
      reader = nil
      return
    }
    if reader?.capture != capture, let session {
      reader?.stop()
      reader = UpdateRecorder(view: session, capture: capture)
    }
    reader?.onFrame = visible ? { [weak self] frame in self?.card?.sample(frame) } : nil
  }

  private func finish() {
    guard let reader, reader.capture, let window else { return }
    reader.stop()
    self.reader = nil
    let recording = reader.recording
    observe(capture: false)
    let identity = traceIdentity(recording)
    let start = CACurrentMediaTime()
    var render = FrameSampler.renderInventory(in: window, scroller: recording.scroller)
    render["ms"] = ((CACurrentMediaTime() - start) * 100000).rounded() / 100
    exporting = true
    // Only the completed recording crosses the queue. UIKit objects stay on the main thread.
    recording.scroller = nil
    recording.names.removeAll()
    let inventory = render
    let write = DispatchWorkItem { [weak self] in
      let result = Result { () throws -> URL in
        let report = FrameSampler.report(recording, identity: identity, render: inventory)
        guard let data = FrameSampler.traceJSON(report) else {
          throw CocoaError(.coderInvalidValue)
        }
        let format = ISO8601DateFormatter()
        format.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let stamp = format.string(from: Date()).replacingOccurrences(of: ":", with: "-")
        return try FrameSampler.save(data, in: FileManager.default.temporaryDirectory, stamp: stamp)
      }
      DispatchQueue.main.async { [weak self] in
        guard let self else { return }
        exporting = false
        switch result {
        case .success(let url):
          if let previous = lastTrace { try? FileManager.default.removeItem(at: previous) }
          lastTrace = url
          if !(presenter is UIAlertController) { openMenu() }
        case .failure(let e):
          error(e)
        }
      }
    }
    DispatchQueue.global(qos: .userInitiated).async(execute: write)
  }

  private func share(_ url: URL) {
    present(UIActivityViewController(activityItems: [url], applicationActivities: nil))
  }

  private func copyReport(_ url: URL) {
    do {
      let data = try Data(contentsOf: url)
      let report = try JSONSerialization.jsonObject(with: data) as? [String: Any] ?? [:]
      let copy =
        data.count <= 120000
        ? data
        : FrameSampler.compact(
          report, file: url.lastPathComponent, bytes: data.count, maxBytes: 120000)
      UIPasteboard.general.string = String(decoding: copy, as: UTF8.self)
    } catch let failure { error(failure) }
  }

  private func error(_ failure: Error) {
    let alert = UIAlertController(
      title: "Recording unavailable",
      message: "\(failure.localizedDescription) Try recording a shorter interaction.",
      preferredStyle: .alert)
    alert.addAction(UIAlertAction(title: "OK", style: .default))
    present(alert)
  }

  private var presenter: UIViewController? {
    var current = window?.rootViewController
    while let next = current?.presentedViewController, !next.isBeingDismissed { current = next }
    return current
  }

  private func present(_ controller: UIViewController) {
    guard let presenter else { return }
    if let popover = controller.popoverPresentationController {
      popover.sourceView = presenter.view
      popover.sourceRect = CGRect(
        x: presenter.view.bounds.midX, y: presenter.view.bounds.midY, width: 1, height: 1)
      popover.permittedArrowDirections = []
    }
    presenter.present(controller, animated: true)
  }
  private func traceIdentity(_ recording: FrameSampler.Recording) -> [String: Any] {
    let info = Bundle.main.infoDictionary ?? [:]
    var machine = utsname()
    uname(&machine)
    let model = withUnsafeBytes(of: &machine.machine) {
      String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self)
    }
    var out: [String: Any] = [
      "bundle": Bundle.main.bundleIdentifier ?? "?",
      "version":
        "\(info["CFBundleShortVersionString"] as? String ?? "?") (\(info["CFBundleVersion"] as? String ?? "?"))",
      "os": ProcessInfo.processInfo.operatingSystemVersionString,
      "device": ProcessInfo.processInfo.environment["SIMULATOR_MODEL_IDENTIFIER"].map {
        "\($0) (simulator)"
      } ?? model,
      "production": info["ExactProduction"] as? Bool ?? false,
      // Low Power Mode limits a ProMotion display to 60 Hz, and a hot device may lower its rate
      "lowPowerMode": ProcessInfo.processInfo.isLowPowerModeEnabled,
      "thermal": recording.thermal == ProcessInfo.processInfo.thermalState
        ? recording.thermal.name
        : "\(recording.thermal.name) to \(ProcessInfo.processInfo.thermalState.name)",
      "session": String(identity),
    ]
    for (key, name) in [
      ("ExactCommit", "exactCommit"), ("ExactAppCommit", "appCommit"),
      ("ExactBuildTime", "builtAt"),
    ] {
      if let value = info[key] { out[name] = value }
    }
    #if canImport(UIKit)
      if let window {
        out["window"] = [
          "width": window.bounds.width, "height": window.bounds.height,
          "scale": window.screen.scale,
          "maximumFramesPerSecond": window.screen.maximumFramesPerSecond,
        ]
      }
    #endif
    return out
  }
}
