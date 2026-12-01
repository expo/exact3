import UIKit

/// The spike inside a real session: it finds the app's `SessionView`, puts the
/// world's view under the session's own views, mounts the frame thread on its
/// layer, and reads what the main thread spends. No touch can be made here by
/// public API, so presses are stamped on the main thread with the clock a
/// touch's timestamp is on and sent through the call a touch takes.
final class Spike: NSObject {
  static let shared = Spike()
  private var world: SpikeWorldView?
  private var label: UILabel?
  private var mount: UnsafeMutableRawPointer?
  private var presses: Timer?
  private var lines: [String] = []
  private var baseline = 0.0
  private var window: (began: Double, cpu: Double)?
  private var measured: (seconds: Double, cpu: Double)?
  private var applied = 0
  private var applyCPU = 0.0
  private var forwarded = 0
  private var forwardCPU = 0.0
  private let frames =
    UInt32(ProcessInfo.processInfo.environment["EXACT_SPIKE_FRAMES"] ?? "") ?? 600

  private func uptime() -> Double { ProcessInfo.processInfo.systemUptime }

  private func sessionView(in view: UIView) -> UIView? {
    if String(describing: type(of: view)) == "SessionView" { return view }
    for child in view.subviews { if let found = sessionView(in: child) { return found } }
    return nil
  }

  func start() {
    let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
    guard let window = scenes.flatMap(\.windows).first, let session = sessionView(in: window)
    else { return finish(["FAIL no SessionView in the app's windows"]) }
    let screen = window.screen
    lines.append(
      "session view \(type(of: session)) of \(session.subviews.count) views, \(Int(session.bounds.width)) x \(Int(session.bounds.height)) points at scale \(screen.scale) on a screen of \(screen.maximumFramesPerSecond) frames a second"
    )
    lines.append(
      "the session's own views above the world: "
        + session.subviews.map { v in
          "\(type(of: v))" + ((v as? UILabel)?.text.map { " \"\($0)\"" } ?? "")
        }.joined(separator: ", "))
    // The world's view goes under every view the session made.
    let world = SpikeWorldView(frame: session.bounds)
    world.contentScaleFactor = screen.scale
    session.insertSubview(world, at: 0)
    let label = UILabel(
      frame: CGRect(
        x: 12, y: session.bounds.midY - 14, width: session.bounds.width - 24, height: 28))
    label.textColor = .white
    label.font = .boldSystemFont(ofSize: 15)
    label.text = "HUD label: no record yet"
    session.addSubview(label)
    (self.world, self.label) = (world, label)
    // The main thread with no world mounted: the same views and presses.
    presses = Timer.scheduledTimer(withTimeInterval: 0.097, repeats: true) { [weak self] _ in
      self?.press()
    }
    let (began, cpu) = (uptime(), exact_spike_thread_cpu())
    DispatchQueue.main.asyncAfter(deadline: .now() + 4) { [self] in
      baseline = (exact_spike_thread_cpu() - cpu) / (uptime() - began)
      mountWorld(world, scale: screen.scale)
    }
  }

  private func mountWorld(_ world: SpikeWorldView, scale: CGFloat) {
    let width = UInt32(world.bounds.width * scale)
    let height = UInt32(world.bounds.height * scale)
    let layer = Unmanaged.passUnretained(world.layer).toOpaque()
    mount = exact_spike_mount(
      layer, width, height, frames,
      { _ in DispatchQueue.main.async { Spike.shared.turn() } }, nil)
    guard let mount else {
      return finish(lines + ["FAIL the mount was refused; see the app's log"])
    }
    world.mount = mount
  }

  /// A press as the world's view would forward a touch: the stamp is taken on
  /// the clock `UITouch.timestamp` is on.
  private func press() {
    let began = exact_spike_thread_cpu()
    if let mount { exact_spike_input(mount, uptime(), 1) }
    forwardCPU += exact_spike_thread_cpu() - began
    forwarded += 1
  }

  /// The main thread's turn for the world: the newest record, if one waits,
  /// and the edges of the measured frames.
  private func turn() {
    guard let mount else { return }
    let began = exact_spike_thread_cpu()
    var bytes = [UInt8](repeating: 0, count: 256)
    let count = exact_spike_record(mount, &bytes, bytes.count)
    if count > 0 {
      label?.text =
        "HUD label, above the Metal layer: " + String(decoding: bytes[..<count], as: UTF8.self)
      applied += 1
    }
    applyCPU += exact_spike_thread_cpu() - began
    let measuring = exact_spike_measuring(mount)
    if measuring, window == nil {
      window = (uptime(), exact_spike_thread_cpu())
      (applied, applyCPU, forwarded, forwardCPU) = (0, 0, 0, 0)
    } else if !measuring, let window, measured == nil {
      measured = (uptime() - window.began, exact_spike_thread_cpu() - window.cpu)
    }
    if exact_spike_finished(mount) { end() }
  }

  private func end() {
    guard let mount else { return }
    self.mount = nil
    world?.mount = nil
    presses?.invalidate()
    var bytes = [UInt8](repeating: 0, count: 8192)
    let count = exact_spike_end(mount, &bytes, bytes.count)
    lines.append(String(decoding: bytes[..<count], as: UTF8.self))
    if let measured {
      let with = measured.cpu / measured.seconds
      let frame = (with - baseline) * measured.seconds / Double(frames)
      lines.append(
        String(
          format:
            "main thread CPU: %.3f ms a second with no world mounted, %.3f ms a second with it, over %.2f s",
          baseline * 1e3, with * 1e3, measured.seconds))
      lines.append(
        String(
          format: "main thread CPU a frame attributable to the world: %.1f us (%d frames)",
          frame * 1e6, frames))
      lines.append(
        String(
          format:
            "of which timed directly: %d presses forwarded at %.2f us each, %d records applied to the label at %.1f us each",
          forwarded, forwardCPU / Double(max(forwarded, 1)) * 1e6, applied,
          applyCPU / Double(max(applied, 1)) * 1e6))
    }
    finish(lines)
  }

  private func finish(_ lines: [String]) {
    let text = lines.joined(separator: "\n") + "\n"
    if let path = ProcessInfo.processInfo.environment["EXACT_SPIKE_OUT"] {
      try? text.write(toFile: path, atomically: true, encoding: .utf8)
    }
    NSLog("exact spike:\n%@", text)
    exit(0)
  }
}

/// Called when the library is loaded: waits for the app's first scene to be
/// active and its session to have shown its first revision.
@_cdecl("exact_spike_ios_start")
public func exactSpikeStart() {
  var token: NSObjectProtocol?
  token = NotificationCenter.default.addObserver(
    forName: UIScene.didActivateNotification, object: nil, queue: .main
  ) { _ in
    if let token { NotificationCenter.default.removeObserver(token) }
    token = nil
    DispatchQueue.main.asyncAfter(deadline: .now() + 1) { Spike.shared.start() }
  }
}
