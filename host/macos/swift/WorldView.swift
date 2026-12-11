import AppKit
import Foundation
import GameController
import QuartzCore

/// Native macOS `CAMetalLayer` host view for embedded `exact-game` 3D/2D worlds (`apps/plant-life`,
/// `LLP 1187.000`, `LLP 1252` Slice 3). Owns zero global state (`P12`), runs simulation and Metal
/// rendering on the Rust world frame thread via `exact_world_*`, routes mouse/keyboard/gamepad input,
/// and coalesces HUD JSON records back to `SessionView`.
private final class MacWorldWake {
  let source: DispatchSourceUserDataAdd
  init(_ view: MacWorldView) {
    let s = DispatchSource.makeUserDataAddSource(queue: .main)
    s.setEventHandler { [weak view] in
      MainActor.assumeIsolated { view?.drainOutputs() }
    }
    s.resume()
    self.source = s
  }
  deinit { source.cancel() }
}

@MainActor
final class MacWorldView: NSView {
  var surfaceName: String = "world"
  var onRecord: ((String) -> Void)?
  var onRefusal: ((String) -> Void)?
  private(set) var failure: String?
  private var handle: OpaquePointer?
  private let audio = WorldAudioController()
  private var lifecycleObservers: [NSObjectProtocol] = []
  private var suspended = false
  private var lastRefusal: String?
  private var terminalFailureReported = false
  private var recordBuffer = [UInt8](repeating: 0, count: 65_536)
  private var refusalBuffer = [UInt8](repeating: 0, count: 4_096)
  private var lastDrawableSize: CGSize = .zero
  private var lastScale: CGFloat = 0

  var frameCount: UInt64 {
    guard let handle else { return 0 }
    return exact_world_frame_count(handle)
  }

  override init(frame: NSRect) {
    super.init(frame: frame)
    // Set `wantsLayer = true` and rely on `makeBackingLayer()` returning `CAMetalLayer()` so
    // AppKit owns one stable `CAMetalLayer` without double-assigning `layer`.
    wantsLayer = true
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create MacWorldView programmatically")
  }

  func closeHandle() {
    removeLifecycleObservers()
    audio.stopSync()
    if let h = handle {
      handle = nil
      exact_world_close(h)
    }
  }

  deinit {
    for tok in lifecycleObservers { NotificationCenter.default.removeObserver(tok) }
    audio.stopSync()
    if let h = handle { exact_world_close(h) }
  }

  override var isFlipped: Bool { true }
  override var acceptsFirstResponder: Bool { true }
  override func makeBackingLayer() -> CALayer { CAMetalLayer() }
  private var metalLayer: CAMetalLayer? { layer as? CAMetalLayer }

  func mountIfNeeded() {
    guard handle == nil, failure == nil, bounds.width > 1, bounds.height > 1 else { return }
    guard let metalLayer = self.metalLayer else { return }
    let scale = max(window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2.0, 1.0)
    let wPx = max(UInt32((bounds.width * scale).rounded()), 1)
    let hPx = max(UInt32((bounds.height * scale).rounded()), 1)
    metalLayer.contentsScale = scale
    metalLayer.drawableSize = CGSize(width: CGFloat(wPx), height: CGFloat(hPx))
    lastDrawableSize = bounds.size
    lastScale = scale

    let wakePtr = Unmanaged.passRetained(MacWorldWake(self)).toOpaque()
    let wakeCtx = UInt(bitPattern: wakePtr)
    let layerPtr = Unmanaged.passUnretained(metalLayer).toOpaque()
    let nameBytes = Array(surfaceName.utf8)
    let bundleId = (Bundle.main.bundleIdentifier ?? "exact.world").map {
      $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "." || $0 == "-" || $0 == "_") ? $0 : "_"
    }
    let saveDir: [UInt8]? =
      (try? FileManager.default.url(
        for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true))
      .map {
        let dir = $0.appendingPathComponent("exact-worlds", isDirectory: true)
          .appendingPathComponent(String(bundleId), isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return Array(dir.path.utf8)
      }
    let mounted = nameBytes.withUnsafeBufferPointer { name in
      (saveDir ?? []).withUnsafeBufferPointer { dir in
        exact_world_mount(
          name.baseAddress, name.count,
          saveDir == nil ? nil : dir.baseAddress, dir.count,
          layerPtr, wPx, hPx, Float(scale),
          wakeCtx,
          { raw in
            guard let ptr = UnsafeMutableRawPointer(bitPattern: raw) else { return }
            Unmanaged<MacWorldWake>.fromOpaque(ptr).takeUnretainedValue().source.add(data: 1)
          },
          { raw in
            guard let ptr = UnsafeMutableRawPointer(bitPattern: raw) else { return }
            Unmanaged<MacWorldWake>.fromOpaque(ptr).release()
          })
      }
    }
    guard let mounted else {
      // Release retained wake object if mount returned null before taking ownership.
      Unmanaged<MacWorldWake>.fromOpaque(wakePtr).release()
      let msg = "exact_world_mount returned null for surface \(surfaceName)"
      failure = msg
      if !terminalFailureReported {
        terminalFailureReported = true
        onRefusal?(msg)
      }
      return
    }
    handle = mounted
    if window != nil {
      exact_world_set_visible(mounted, true)
      if suspended { exact_world_set_suspended(mounted, true) }
    }
    drainOutputs()
  }

  func sendCommand(_ command: String) {
    guard let handle else { return }
    let bytes = Array(command.utf8)
    bytes.withUnsafeBufferPointer {
      _ = exact_world_post_message(handle, $0.baseAddress, $0.count)
    }
  }

  private func syncDrawableSize() {
    guard let handle, let metalLayer, bounds.width > 1, bounds.height > 1 else { return }
    let scale = max(window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2.0, 1.0)
    guard bounds.size != lastDrawableSize || scale != lastScale else { return }
    lastDrawableSize = bounds.size
    lastScale = scale
    let wPx = max(UInt32((bounds.width * scale).rounded()), 1)
    let hPx = max(UInt32((bounds.height * scale).rounded()), 1)
    metalLayer.contentsScale = scale
    metalLayer.drawableSize = CGSize(width: CGFloat(wPx), height: CGFloat(hPx))
    exact_world_resize(handle, wPx, hPx, Float(scale))
  }

  private func setSuspended(_ next: Bool) {
    guard suspended != next else { return }
    suspended = next
    if let handle {
      exact_world_set_suspended(handle, next)
    }
    audio.setActive(window != nil && !next)
  }

  private func removeLifecycleObservers() {
    for tok in lifecycleObservers { NotificationCenter.default.removeObserver(tok) }
    lifecycleObservers.removeAll(keepingCapacity: true)
  }

  private func installLifecycleObservers(for window: NSWindow) {
    removeLifecycleObservers()
    let center = NotificationCenter.default
    let entries: [(Notification.Name, Any?, Bool)] = [
      (NSApplication.willResignActiveNotification, nil, true),
      (NSApplication.didHideNotification, nil, true),
      (NSWindow.didMiniaturizeNotification, window, true),
      (NSApplication.didBecomeActiveNotification, nil, false),
      (NSApplication.didUnhideNotification, nil, false),
      (NSWindow.didDeminiaturizeNotification, window, false),
    ]
    lifecycleObservers = entries.map { name, obj, shouldSuspend in
      center.addObserver(forName: name, object: obj, queue: .main) { [weak self] _ in
        MainActor.assumeIsolated { self?.setSuspended(shouldSuspend) }
      }
    }
  }

  override func viewDidMoveToWindow() {
    super.viewDidMoveToWindow()
    if let window {
      mountIfNeeded()
      if let handle {
        exact_world_set_visible(handle, true)
        if suspended { exact_world_set_suspended(handle, true) }
      }
      installLifecycleObservers(for: window)
      audio.setActive(!suspended)
      syncDrawableSize()
    } else {
      removeLifecycleObservers()
      audio.setActive(false)
      if let handle {
        exact_world_set_visible(handle, false)
      }
    }
  }

  override func viewDidChangeBackingProperties() {
    super.viewDidChangeBackingProperties()
    syncDrawableSize()
  }

  override func layout() {
    super.layout()
    if handle == nil {
      mountIfNeeded()
      return
    }
    syncDrawableSize()
  }

  override func mouseDown(with event: NSEvent) {
    window?.makeFirstResponder(self)
    postPointer(phase: 0, event: event)
  }

  override func mouseDragged(with event: NSEvent) {
    postPointer(phase: 1, event: event)
  }

  override func mouseUp(with event: NSEvent) {
    postPointer(phase: 2, event: event)
  }

  private func postPointer(phase: UInt8, event: NSEvent) {
    guard let handle else { return }
    let pt = convert(event.locationInWindow, from: nil)
    exact_world_pointer(handle, phase, Double(pt.x), Double(pt.y), event.timestamp)
  }

  func sendKeyEvent(_ event: NSEvent, down: Bool) -> Bool {
    guard let handle else { return false }
    let w3cCode = Self.w3cCodeForKeyEvent(event)
    guard !w3cCode.isEmpty else { return false }
    let bytes = Array(w3cCode.utf8)
    bytes.withUnsafeBufferPointer {
      exact_world_key(handle, $0.baseAddress, $0.count, down, event.timestamp)
    }
    return true
  }

  private static func w3cCodeForKeyEvent(_ event: NSEvent) -> String {
    let (_, mapped) = macKeyCodeToW3C(event.keyCode)
    if !mapped.isEmpty { return mapped }
    guard let chars = event.charactersIgnoringModifiers, !chars.isEmpty else { return "" }
    switch chars {
    case " ": return "Space"
    case "\r", "\n": return "Enter"
    case "\t": return "Tab"
    case "\u{1B}": return "Escape"
    case "\u{7F}": return "Backspace"
    case "\u{F700}": return "ArrowUp"
    case "\u{F701}": return "ArrowDown"
    case "\u{F702}": return "ArrowLeft"
    case "\u{F703}": return "ArrowRight"
    default:
      if chars.count == 1, let ch = chars.first {
        if ch.isASCII && ch.isLetter { return "Key\(ch.uppercased())" }
        if ch.isASCII && ch.isNumber { return "Digit\(ch)" }
      }
      return chars
    }
  }

  override func keyDown(with event: NSEvent) {
    if !sendKeyEvent(event, down: true) {
      super.keyDown(with: event)
    }
  }

  override func keyUp(with event: NSEvent) {
    if !sendKeyEvent(event, down: false) {
      super.keyUp(with: event)
    }
  }

  func drainOutputs() {
    guard let handle else { return }
    audio.attachIfReady(worldHandle: handle, active: window != nil && !suspended)
    let n = recordBuffer.withUnsafeMutableBufferPointer {
      exact_world_take_record(handle, $0.baseAddress, $0.count)
    }
    if n > 0 {
      let json = String(decoding: recordBuffer[..<n], as: UTF8.self)
      onRecord?(json)
    }
    var reasons: [String] = []
    func collectRefusals() {
      while true {
        let r = refusalBuffer.withUnsafeMutableBufferPointer {
          exact_world_take_refusal(handle, $0.baseAddress, $0.count)
        }
        guard r > 0 else { break }
        let msg = String(decoding: refusalBuffer[..<r], as: UTF8.self)
        reasons.append(msg)
        lastRefusal = msg
      }
    }
    let endedBefore = exact_world_ended(handle)
    collectRefusals()
    if endedBefore || exact_world_ended(handle) {
      collectRefusals()
      audio.stop()
      removeLifecycleObservers()
      self.handle = nil
      exact_world_close(handle)
      let terminalReason = lastRefusal ?? "the world ended"
      failure = terminalReason
      if !terminalFailureReported {
        terminalFailureReported = true
        if reasons.isEmpty {
          onRefusal?(terminalReason)
        } else {
          for reason in reasons { onRefusal?(reason) }
        }
      }
      return
    }
    for reason in reasons {
      onRefusal?(reason)
    }
  }
}
