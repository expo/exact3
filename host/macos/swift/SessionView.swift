import AppKit
import Foundation

/// Flipped, layer-backed AppKit host view owning one Exact 3 session (`LLP 1252` D1/D3, `P12`).
/// Installs strictly ONE viewport-level `NSTrackingArea` (never per-node tracking areas or
/// `resetCursorRects()` overrides).
final class SessionView: NSView {
  var session: UnsafeMutableRawPointer?
  var snapshot: Snapshot?
  var views: [UInt32: NSView] = [:]
  var testIds: [UInt32: String] = [:]
  var identifierCursor: OpaquePointer?
  var keyViewLoopDirty = true
  var pendingFocusOutNode: UInt32?
  var hoveredNode: UInt32?
  var currentCursor: NSCursor = .arrow

  // Runtime work-law counters (`W10`).
  var keyLoopRebuildCount = 0
  var createdViewCount = 0
  var firstFrameTime: Double?

  private var rootTrackingArea: NSTrackingArea?
  private var lastViewportSize: CGSize = .zero
  private let planData: Data
  private let startURL: String

  init(planData: Data, startURL: String, frame: NSRect) {
    self.planData = planData
    self.startURL = startURL
    super.init(frame: frame)
    wantsLayer = true
    layerContentsRedrawPolicy = .onSetNeedsDisplay
    installRootTrackingArea()
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SessionView programmatically")
  }

  deinit {
    freeTestIdentifierCursor(identifierCursor)
    identifierCursor = nil
    if let s = session {
      exact_session_free(s)
      session = nil
    }
  }

  override var isFlipped: Bool { true }
  override var acceptsFirstResponder: Bool { true }

  private func installRootTrackingArea() {
    let area = NSTrackingArea(
      rect: .zero,
      options: [
        .mouseMoved, .mouseEnteredAndExited, .cursorUpdate, .activeInKeyWindow, .inVisibleRect,
      ],
      owner: self,
      userInfo: nil)
    addTrackingArea(area)
    rootTrackingArea = area
  }

  func bootIfNeeded() {
    guard session == nil else { return }
    let w = Float(max(1, bounds.width))
    let h = Float(max(1, bounds.height))
    let font = Float(NSFont.systemFontSize)
    lastViewportSize = bounds.size
    let raw = planData.withUnsafeBytes { buf -> UnsafeMutableRawPointer? in
      let ptr = buf.bindMemory(to: UInt8.self).baseAddress
      return createAppSession(ptr, buf.count, 1, w, h, font, true)
    }
    guard let raw else {
      presentRefusal("exact_session_create returned null")
      return
    }
    session = raw
    let urlBytes = Array(startURL.utf8)
    let opened = urlBytes.withUnsafeBufferPointer {
      exact_session_open(raw, $0.baseAddress, $0.count)
    }
    if !opened {
      presentRefusal(sessionError())
      return
    }
    take()
  }

  override func layout() {
    super.layout()
    if session == nil {
      bootIfNeeded()
      return
    }
    let size = bounds.size
    guard size.width > 0, size.height > 0, size != lastViewportSize, let session else { return }
    lastViewportSize = size
    let font = Float(NSFont.systemFontSize)
    if exact_session_resize(session, Float(size.width), Float(size.height), font) {
      take()
    }
  }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    refreshAllAppearances()
  }

  func sessionError() -> String {
    guard let session else { return "" }
    return stringBytes { exact_session_error(session, $0) }
  }

  func take() {
    guard let session else { return }
    guard let raw = exact_session_take(session) else {
      let err = sessionError()
      if !err.isEmpty { presentRefusal(err) }
      return
    }
    let revision = Revision(raw)
    var ack = ExactSceneAcknowledgement(
      session: revision.header.session,
      revision: revision.header.revision,
      generation: revision.header.generation)
    do {
      try apply(revision)
      _ = exact_session_acknowledge(session, &ack)
      if firstFrameTime == nil {
        firstFrameTime = CFAbsoluteTimeGetCurrent() + kCFAbsoluteTimeIntervalSince1970
        emitProbeIfRequested()
      }
    } catch {
      _ = exact_session_refuse(session, &ack)
      presentRefusal(String(describing: error))
    }
  }

  private func presentRefusal(_ message: String) {
    fputs("exact-macos refusal: \(message)\n", stderr)
  }

  /// Optional outside-process verification probe (`--exact-probe <path>`), emitting launch time,
  /// work-law counters, and mounted node summary once the first frame has presented (`P16`).
  private func emitProbeIfRequested() {
    let args = ProcessInfo.processInfo.arguments
    guard let idx = args.firstIndex(of: "--exact-probe"), idx + 1 < args.count else { return }
    let outPath = args[idx + 1]
    let start = exact_process_start()
    let now = firstFrameTime ?? (CFAbsoluteTimeGetCurrent() + kCFAbsoluteTimeIntervalSince1970)
    let launchMs = start > 0 ? max(0, (now - start) * 1000.0) : -1
    var trackingAreas = 0
    func countTracking(_ v: NSView) {
      trackingAreas += v.trackingAreas.count
      for c in v.subviews { countTracking(c) }
    }
    countTracking(self)
    let payload: [String: Any] = [
      "launch_ms": launchMs,
      "node_count": snapshot?.all.count ?? 0,
      "view_count": views.count,
      "created_views": createdViewCount,
      "tracking_areas": trackingAreas,
      "key_loop_rebuilds": keyLoopRebuildCount,
      "window_width": bounds.width,
      "window_height": bounds.height,
      "texts": (snapshot?.all ?? []).compactMap { id -> String? in
        guard let t = snapshot?.text(id), !t.isEmpty else { return nil }
        return t
      },
    ]
    if let data = try? JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys]) {
      try? data.write(to: URL(fileURLWithPath: outPath))
    }
    if args.contains("--exact-exit-after-probe") {
      DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) {
        NSApp.terminate(nil)
      }
    }
  }
}
