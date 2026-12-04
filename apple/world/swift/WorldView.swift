// iOS UIKit World Host view over CAMetalLayer (LLP 1187.000 U1-U3).
// Public UIKit and QuartzCore API only; zero process-global state.
import QuartzCore
import UIKit

private final class WorldWake {
  let source = DispatchSource.makeUserDataAddSource(queue: .main)

  init(_ view: WorldView) {
    source.setEventHandler { [weak view] in
      MainActor.assumeIsolated {
        view?.drainSurfaceRecord()
      }
    }
    source.resume()
  }

  deinit {
    source.cancel()
  }
}

/// UIKit canvas host backed directly by a `CAMetalLayer` for mounted game
/// worlds. Binds to `exact_world.h`, forwards coalesced touches with each
/// touch's own monotonic timestamp, physical hardware key codes, scene
/// lifecycle, memory/thermal pressure, and wakes the main thread via a
/// coalescing `DispatchSource` when a newer `exactSurface` JSON record arrives.
@MainActor
final class WorldView: UIView {
  override class var layerClass: AnyClass { CAMetalLayer.self }

  var metalLayer: CAMetalLayer { layer as! CAMetalLayer }

  var surfaceName: String = "world"
  var onRecord: ((String) -> Void)?

  private var handle: OpaquePointer?
  private var recordBuffer = [UInt8](repeating: 0, count: 65_536)
  private var lastDrawableSize: CGSize = .zero
  private var lastScale: CGFloat = 0
  private var memoryPressure: UInt8 = 0
  private var observers: [NSObjectProtocol] = []
  private weak var activeTouch: UITouch?

  override init(frame: CGRect) {
    super.init(frame: frame)
    isMultipleTouchEnabled = true
    isOpaque = true
    metalLayer.pixelFormat = .bgra8Unorm
    metalLayer.framebufferOnly = false
    installObservers()
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) {
    fatalError("WorldView is instantiated programmatically")
  }

  deinit {
    for token in observers {
      NotificationCenter.default.removeObserver(token)
    }
    if let h = handle {
      // Non-blocking unmount (LLP 1187.000 A1 / P2): signals the frame thread
      // and returns immediately without waiting on main.
      exact_world_close(h)
    }
  }

  private func installObservers() {
    let center = NotificationCenter.default
    observers.append(
      center.addObserver(
        forName: UIScene.willDeactivateNotification,
        object: nil,
        queue: .main
      ) { [weak self] _ in
        MainActor.assumeIsolated {
          guard let self, let h = self.handle else { return }
          exact_world_focus(h, false, CACurrentMediaTime())
        }
      }
    )
    observers.append(
      center.addObserver(
        forName: UIScene.didEnterBackgroundNotification,
        object: nil,
        queue: .main
      ) { [weak self] _ in
        MainActor.assumeIsolated {
          guard let self, let h = self.handle else { return }
          self.cancelActiveTouch(handle: h)
          exact_world_set_suspended(h, true)
        }
      }
    )
    observers.append(
      center.addObserver(
        forName: UIScene.willEnterForegroundNotification,
        object: nil,
        queue: .main
      ) { [weak self] _ in
        MainActor.assumeIsolated {
          guard let self, let h = self.handle else { return }
          self.memoryPressure = 0
          exact_world_set_suspended(h, false)
          self.publishPressure()
        }
      }
    )
    observers.append(
      center.addObserver(
        forName: UIScene.didActivateNotification,
        object: nil,
        queue: .main
      ) { [weak self] _ in
        MainActor.assumeIsolated {
          guard let self, let h = self.handle else { return }
          exact_world_focus(h, true, CACurrentMediaTime())
        }
      }
    )
    observers.append(
      center.addObserver(
        forName: UIApplication.didReceiveMemoryWarningNotification,
        object: nil,
        queue: .main
      ) { [weak self] _ in
        MainActor.assumeIsolated {
          guard let self else { return }
          self.memoryPressure = 2
          self.publishPressure()
        }
      }
    )
    observers.append(
      center.addObserver(
        forName: ProcessInfo.thermalStateDidChangeNotification,
        object: nil,
        queue: .main
      ) { [weak self] _ in
        MainActor.assumeIsolated {
          self?.publishPressure()
        }
      }
    )
  }

  private func publishPressure() {
    guard let handle else { return }
    let thermal: UInt8
    switch ProcessInfo.processInfo.thermalState {
    case .nominal: thermal = 0
    case .fair: thermal = 1
    case .serious: thermal = 2
    case .critical: thermal = 3
    @unknown default: thermal = 2
    }
    exact_world_pressure(handle, memoryPressure, thermal)
  }

  /// Mounts the underlying Rust world frame thread onto this view's `CAMetalLayer`.
  func mountIfNeeded() {
    guard handle == nil, window != nil, bounds.width >= 1, bounds.height >= 1 else { return }
    let scale = max(window?.screen.scale ?? traitCollection.displayScale, 1.0)
    let widthPx = max(UInt32((bounds.width * scale).rounded()), 1)
    let heightPx = max(UInt32((bounds.height * scale).rounded()), 1)
    let size = CGSize(width: CGFloat(widthPx), height: CGFloat(heightPx))
    lastDrawableSize = size
    lastScale = scale
    metalLayer.contentsScale = scale
    metalLayer.drawableSize = size
    let wake = Unmanaged.passRetained(WorldWake(self)).toOpaque()
    let layerPtr = Unmanaged.passUnretained(metalLayer).toOpaque()
    let nameBytes = Array(surfaceName.utf8)
    let mounted = nameBytes.withUnsafeBufferPointer { buf in
      exact_world_mount(
        buf.baseAddress,
        buf.count,
        layerPtr,
        widthPx,
        heightPx,
        Float(scale),
        UInt(bitPattern: wake),
        { token in
          guard let raw = UnsafeRawPointer(bitPattern: token) else { return }
          Unmanaged<WorldWake>.fromOpaque(raw).takeUnretainedValue().source.add(data: 1)
        },
        { token in
          guard let raw = UnsafeRawPointer(bitPattern: token) else { return }
          Unmanaged<WorldWake>.fromOpaque(raw).release()
        }
      )
    }
    if let mounted {
      handle = mounted
      publishPressure()
      drainSurfaceRecord()
    }
  }

  /// Releases a Contract `postMessage(text, surface)` command to the world thread.
  @discardableResult
  func postMessage(_ text: String) -> Bool {
    guard let handle else { return false }
    let bytes = Array(text.utf8)
    return bytes.withUnsafeBufferPointer { buf in
      exact_world_post_message(handle, buf.baseAddress, buf.count)
    }
  }

  func drainSurfaceRecord() {
    guard let handle else { return }
    let count = recordBuffer.withUnsafeMutableBufferPointer { buf in
      exact_world_take_record(handle, buf.baseAddress, buf.count)
    }
    if count > 0, let json = String(bytes: recordBuffer.prefix(count), encoding: .utf8) {
      onRecord?(json)
    }
  }

  override func layoutSubviews() {
    super.layoutSubviews()
    guard bounds.width >= 1, bounds.height >= 1 else { return }
    if handle == nil {
      mountIfNeeded()
      return
    }
    let scale = max(window?.screen.scale ?? traitCollection.displayScale, 1.0)
    let widthPx = max(UInt32((bounds.width * scale).rounded()), 1)
    let heightPx = max(UInt32((bounds.height * scale).rounded()), 1)
    let nextSize = CGSize(width: CGFloat(widthPx), height: CGFloat(heightPx))
    if nextSize != lastDrawableSize || scale != lastScale {
      lastDrawableSize = nextSize
      lastScale = scale
      metalLayer.contentsScale = scale
      metalLayer.drawableSize = nextSize
      if let handle {
        exact_world_resize(handle, widthPx, heightPx, Float(scale))
      }
    }
  }

  override func didMoveToWindow() {
    super.didMoveToWindow()
    if window != nil {
      mountIfNeeded()
      if let handle {
        exact_world_set_visible(handle, true)
      }
      setNeedsLayout()
    } else if let handle {
      cancelActiveTouch(handle: handle)
      exact_world_set_visible(handle, false)
    }
  }

  override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
    forwardTouches(touches, phase: 0, event: event)
  }

  override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
    forwardTouches(touches, phase: 1, event: event)
  }

  override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
    forwardTouches(touches, phase: 2, event: event)
  }

  override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
    forwardTouches(touches, phase: 3, event: event)
  }

  override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
    if !forwardPresses(presses, down: true, fallbackTimestamp: event?.timestamp ?? 0) {
      super.pressesBegan(presses, with: event)
    }
  }

  override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
    if !forwardPresses(presses, down: false, fallbackTimestamp: event?.timestamp ?? 0) {
      super.pressesEnded(presses, with: event)
    }
  }

  override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
    if !forwardPresses(presses, down: false, fallbackTimestamp: event?.timestamp ?? 0) {
      super.pressesCancelled(presses, with: event)
    }
  }

  private func cancelActiveTouch(handle: OpaquePointer) {
    guard let touch = activeTouch else { return }
    activeTouch = nil
    let pt = touch.location(in: self)
    exact_world_pointer(handle, 3, Double(pt.x), Double(pt.y), CACurrentMediaTime())
  }

  private func forwardTouches(_ touches: Set<UITouch>, phase: UInt8, event: UIEvent?) {
    guard let handle else { return }
    let tracked: UITouch?
    switch phase {
    case 0:
      if activeTouch == nil, let first = touches.first {
        activeTouch = first
        tracked = first
      } else {
        tracked = nil
      }
    case 1:
      tracked = activeTouch.flatMap { touches.contains($0) ? $0 : nil }
    default:
      if let current = activeTouch, touches.contains(current) {
        tracked = current
        activeTouch = nil
      } else {
        tracked = nil
      }
    }
    guard let touch = tracked else { return }
    // Deliver coalesced touches oldest-first with each touch's own monotonic timestamp (A5).
    let samples: [UITouch]
    if phase == 1, let coalesced = event?.coalescedTouches(for: touch), !coalesced.isEmpty {
      samples = coalesced
    } else {
      samples = [touch]
    }
    for sample in samples {
      let pt = sample.location(in: self)
      let ts = sample.timestamp > 0 ? sample.timestamp : (event?.timestamp ?? 0)
      exact_world_pointer(handle, phase, Double(pt.x), Double(pt.y), ts)
    }
  }

  private func forwardPresses(
    _ presses: Set<UIPress>,
    down: Bool,
    fallbackTimestamp: TimeInterval
  ) -> Bool {
    guard let handle else { return false }
    var handled = false
    for press in presses {
      guard let key = press.key else { continue }
      guard let code = physicalKeyCode(key.keyCode) else { continue }
      let ts = press.timestamp > 0 ? press.timestamp : fallbackTimestamp
      let bytes = Array(code.utf8)
      bytes.withUnsafeBufferPointer { buf in
        exact_world_key(handle, buf.baseAddress, buf.count, down, ts)
      }
      handled = true
    }
    return handled
  }

  private func physicalKeyCode(_ usage: UIKeyboardHIDUsage) -> String? {
    let raw = usage.rawValue
    if raw >= UIKeyboardHIDUsage.keyboardA.rawValue
      && raw <= UIKeyboardHIDUsage.keyboardZ.rawValue
    {
      let scalar = UnicodeScalar(
        Int(UInt8(ascii: "A")) + (raw - UIKeyboardHIDUsage.keyboardA.rawValue))!
      return "Key\(Character(scalar))"
    }
    if raw >= UIKeyboardHIDUsage.keyboard1.rawValue
      && raw <= UIKeyboardHIDUsage.keyboard9.rawValue
    {
      let digit = 1 + (raw - UIKeyboardHIDUsage.keyboard1.rawValue)
      return "Digit\(digit)"
    }
    switch usage {
    case .keyboard0: return "Digit0"
    case .keyboardSpacebar: return "Space"
    case .keyboardReturnOrEnter: return "Enter"
    case .keyboardEscape: return "Escape"
    case .keyboardTab: return "Tab"
    case .keyboardDeleteOrBackspace: return "Backspace"
    case .keyboardUpArrow: return "ArrowUp"
    case .keyboardDownArrow: return "ArrowDown"
    case .keyboardLeftArrow: return "ArrowLeft"
    case .keyboardRightArrow: return "ArrowRight"
    case .keyboardLeftShift: return "ShiftLeft"
    case .keyboardRightShift: return "ShiftRight"
    case .keyboardLeftControl: return "ControlLeft"
    case .keyboardRightControl: return "ControlRight"
    case .keyboardLeftAlt: return "AltLeft"
    case .keyboardRightAlt: return "AltRight"
    default: return nil
    }
  }
}
