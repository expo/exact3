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
  private var handle: OpaquePointer?
  private let audio = WorldAudioController()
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
    wantsLayer = true
    layer = CAMetalLayer()
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create MacWorldView programmatically")
  }

  deinit {
    audio.stopSync()
    if let h = handle { exact_world_close(h) }
  }

  override var isFlipped: Bool { true }
  override var acceptsFirstResponder: Bool { true }
  override func makeBackingLayer() -> CALayer { CAMetalLayer() }
  private var metalLayer: CAMetalLayer { (layer as? CAMetalLayer) ?? CAMetalLayer() }

  func mountIfNeeded() {
    guard handle == nil, bounds.width > 1, bounds.height > 1 else { return }
    let scale = max(window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2.0, 1.0)
    let wPx = max(UInt32((bounds.width * scale).rounded()), 1)
    let hPx = max(UInt32((bounds.height * scale).rounded()), 1)
    metalLayer.contentsScale = scale
    metalLayer.drawableSize = CGSize(width: CGFloat(wPx), height: CGFloat(hPx))
    lastDrawableSize = bounds.size
    lastScale = scale

    let wakeCtx = UInt(bitPattern: Unmanaged.passRetained(MacWorldWake(self)).toOpaque())
    let layerPtr = Unmanaged.passUnretained(metalLayer).toOpaque()
    let nameBytes = Array(surfaceName.utf8)
    let saveDir: [UInt8]? =
      (try? FileManager.default.url(
        for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true))
      .map { Array($0.appendingPathComponent("exact-worlds", isDirectory: true).path.utf8) }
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
      onRefusal?("exact_world_mount returned null for surface \(surfaceName)")
      return
    }
    handle = mounted
    audio.attachIfReady(worldHandle: mounted, active: true)
  }

  func sendCommand(_ command: String) {
    guard let handle else { return }
    let bytes = Array(command.utf8)
    bytes.withUnsafeBufferPointer {
      _ = exact_world_post_message(handle, $0.baseAddress, $0.count)
    }
  }

  override func layout() {
    super.layout()
    if handle == nil {
      mountIfNeeded()
      return
    }
    guard let handle, bounds.width > 1, bounds.height > 1 else { return }
    let scale = max(window?.backingScaleFactor ?? 2.0, 1.0)
    guard bounds.size != lastDrawableSize || scale != lastScale else { return }
    lastDrawableSize = bounds.size
    lastScale = scale
    let wPx = max(UInt32((bounds.width * scale).rounded()), 1)
    let hPx = max(UInt32((bounds.height * scale).rounded()), 1)
    metalLayer.contentsScale = scale
    metalLayer.drawableSize = CGSize(width: CGFloat(wPx), height: CGFloat(hPx))
    exact_world_resize(handle, wPx, hPx, Float(scale))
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

  override func keyDown(with event: NSEvent) {
    guard let handle else {
      super.keyDown(with: event)
      return
    }
    let chars = event.charactersIgnoringModifiers ?? ""
    let bytes = Array(chars.utf8)
    bytes.withUnsafeBufferPointer {
      exact_world_key(handle, $0.baseAddress, $0.count, true, event.timestamp)
    }
  }

  override func keyUp(with event: NSEvent) {
    guard let handle else {
      super.keyUp(with: event)
      return
    }
    let chars = event.charactersIgnoringModifiers ?? ""
    let bytes = Array(chars.utf8)
    bytes.withUnsafeBufferPointer {
      exact_world_key(handle, $0.baseAddress, $0.count, false, event.timestamp)
    }
  }

  func drainOutputs() {
    guard let handle else { return }
    let n = recordBuffer.withUnsafeMutableBufferPointer {
      exact_world_take_record(handle, $0.baseAddress, $0.count)
    }
    if n > 0 {
      let json = String(decoding: recordBuffer[..<n], as: UTF8.self)
      onRecord?(json)
    }
    let r = refusalBuffer.withUnsafeMutableBufferPointer {
      exact_world_take_refusal(handle, $0.baseAddress, $0.count)
    }
    if r > 0 {
      let msg = String(decoding: refusalBuffer[..<r], as: UTF8.self)
      onRefusal?(msg)
    }
  }
}
