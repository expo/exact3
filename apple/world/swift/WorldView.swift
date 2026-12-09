// UIKit host view for an embedded exact3 GPU World (`CAMetalLayer`, LLP 1187.000,
// LLP 1225.004 D2-D4).
//
// Owns zero global state; every handle belongs to one WorldView instance and is
// released deterministically in `deinit`. All rendering and simulation run on
// the dedicated Rust world frame thread through `exact_world_*` C ABI.

import GameController
import QuartzCore
import UIKit

/// A single projected 3D anchor delivered from the world frame thread.
struct WorldAnchor: Equatable {
  let id: UInt32
  let screenX: Float
  let screenY: Float
  let depth: Float
  let visible: Bool
}

/// Main-thread coalescing wake source owned by a mounted world. The Rust world
/// calls `source.add(data: 1)` from its frame thread; GCD coalesces bursts into
/// one main-thread drain and holds only a weak reference to the view.
private final class WorldWake {
  let source: DispatchSourceUserDataAdd

  init(_ view: WorldView) {
    let s = DispatchSource.makeUserDataAddSource(queue: .main)
    s.setEventHandler { [weak view] in
      MainActor.assumeIsolated {
        view?.drainWorldOutputs()
      }
    }
    s.resume()
    self.source = s
  }

  deinit {
    source.cancel()
  }
}

/// Removes its notification observers when replaced or when the view deinitializes.
private final class LifecycleObservers {
  let tokens: [NSObjectProtocol]

  init(_ tokens: [NSObjectProtocol]) {
    self.tokens = tokens
  }

  deinit {
    for token in tokens {
      NotificationCenter.default.removeObserver(token)
    }
  }
}

/// Native UIKit view hosting a 3D/2D `exact-game` world on a `CAMetalLayer`.
@MainActor
final class WorldView: UIView {
  override class var layerClass: AnyClass { CAMetalLayer.self }

  var metalLayer: CAMetalLayer { layer as! CAMetalLayer }

  /// Declared surface name routed to `exactSurface(<name>)` and `postMessage(..., <name>)`.
  var surfaceName: String = "world"

  /// Called on the main thread when a fresher coalesced HUD JSON record arrives.
  var onRecord: ((String) -> Void)?

  /// Called on the main thread when projected 3D anchor coordinates update.
  var onAnchors: (([WorldAnchor]) -> Void)?

  /// Called on the main thread when the world reports a refusal; if the world
  /// ended, `failure` holds the terminal reason and no more records follow.
  var onRefusal: ((String) -> Void)?

  /// Set when the mount failed or the world ended; the view does not silently
  /// retry a failed mount.
  private(set) var failure: String?

  /// Cumulative frames presented while visible, answered by `exact-game-mount`.
  var frameCount: UInt64 {
    guard let handle else { return 0 }
    return exact_world_frame_count(handle)
  }

  private var handle: OpaquePointer?
  private let audio = WorldAudioController()
  private var lifecycleObservers: LifecycleObservers?
  private var gamepadObservers: LifecycleObservers?
  private var suspended: Bool = false
  private var lastRefusal: String?
  private var terminalFailureReported: Bool = false
  private weak var activeTouch: UITouch?
  private var lastSafeArea: UIEdgeInsets = .zero
  private var sentSafeArea: Bool = false
  private var memoryPressure: UInt8 = 0
  private var thermalPressure: UInt8 = 0
  private var sentPressure: Bool = false
  private var recordBuffer = [UInt8](repeating: 0, count: 65_536)
  private var refusalBuffer = [UInt8](repeating: 0, count: 4_096)
  private var anchorBuffer = [ExactWorldAnchor](
    repeating: ExactWorldAnchor(id: 0, screen_x: 0, screen_y: 0, depth: 0, visible: false),
    count: 128
  )
  private var hapticBuffer = [ExactWorldHaptic](
    repeating: ExactWorldHaptic(kind: 0, intensity: 0, sharpness: 0),
    count: 32
  )
  private let lightImpact = UIImpactFeedbackGenerator(style: .light)
  private let mediumImpact = UIImpactFeedbackGenerator(style: .medium)
  private let heavyImpact = UIImpactFeedbackGenerator(style: .heavy)
  private let selectionFeedback = UISelectionFeedbackGenerator()
  private let notificationFeedback = UINotificationFeedbackGenerator()
  private var lastDrawableSize: CGSize = .zero
  private var lastScale: CGFloat = 0

  override init(frame: CGRect) {
    super.init(frame: frame)
    precondition(exact_snapshot_admits_canvas())
    isMultipleTouchEnabled = true
    isOpaque = true
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) {
    fatalError("WorldView is instantiated programmatically")
  }

  deinit {
    audio.stopSync()
    if let h = handle {
      exact_world_close(h)
    }
  }

  private static func currentThermalLevel() -> UInt8 {
    switch ProcessInfo.processInfo.thermalState {
    case .nominal: return 0
    case .fair: return 1
    case .serious: return 2
    case .critical: return 3
    @unknown default: return 0
    }
  }

  /// The directory a world keeps its saves in across launches (A14): the
  /// app's Application Support, which the system neither shares nor purges.
  private static func saveDirectory() -> [UInt8]? {
    guard
      let base = try? FileManager.default.url(
        for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
    else {
      NSLog("Exact refused: no Application Support directory; world saves are not kept")
      return nil
    }
    return Array(base.appendingPathComponent("exact-worlds", isDirectory: true).path.utf8)
  }

  /// Mounts the underlying Rust world frame thread onto this view's `CAMetalLayer`.
  func mountIfNeeded() {
    guard handle == nil, failure == nil else { return }
    let scale = max(window?.screen.scale ?? traitCollection.displayScale, 1.0)
    let widthPx = max(UInt32((bounds.width * scale).rounded()), 1)
    let heightPx = max(UInt32((bounds.height * scale).rounded()), 1)
    let wake = Unmanaged.passRetained(WorldWake(self)).toOpaque()
    let layerPtr = Unmanaged.passUnretained(metalLayer).toOpaque()
    let nameBytes = Array(surfaceName.utf8)
    let dirBytes = Self.saveDirectory()
    let mounted = nameBytes.withUnsafeBufferPointer { name in
      (dirBytes ?? []).withUnsafeBufferPointer { dir in
        exact_world_mount(
          name.baseAddress,
          name.count,
          dirBytes == nil ? nil : dir.baseAddress,
          dir.count,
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
    }
    if let mounted {
      handle = mounted
      if !exact_world_ended(mounted) {
        thermalPressure = Self.currentThermalLevel()
        pushSafeArea(force: true)
        pushPressure(force: true)
      }
      drainWorldOutputs()
    } else {
      fail("world mount failed with null handle for \(surfaceName)")
    }
  }

  private func fail(_ reason: String) {
    failure = reason
    NSLog("Exact refused: world %@: %@", surfaceName, reason)
    if !terminalFailureReported {
      terminalFailureReported = true
      onRefusal?(reason)
    }
  }

  private func pushSafeArea(force: Bool = false) {
    guard let handle else { return }
    let insets = safeAreaInsets
    if !force && sentSafeArea && insets == lastSafeArea { return }
    lastSafeArea = insets
    sentSafeArea = true
    exact_world_set_safe_area(
      handle,
      Float(insets.top),
      Float(insets.right),
      Float(insets.bottom),
      Float(insets.left)
    )
  }

  private func pushPressure(force: Bool = false) {
    guard let handle else { return }
    let nextThermal = Self.currentThermalLevel()
    if !force && sentPressure && nextThermal == thermalPressure { return }
    thermalPressure = nextThermal
    sentPressure = true
    _ = exact_world_set_pressure(handle, memoryPressure, thermalPressure)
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

  func drainWorldOutputs() {
    if let handle {
      audio.attachIfReady(worldHandle: handle, active: window != nil && !suspended)
    }
    drainSurfaceRecord()
    drainAnchors()
    drainHaptics()
    drainRefusals()
  }

  /// Logs each refusal the world reports; a world that ended is closed, and
  /// its last refusal is the failure the view keeps (reported at most once on terminal end).
  func drainRefusals() {
    guard let handle else { return }
    var reasons: [String] = []
    func collectRefusals() {
      while true {
        let count = refusalBuffer.withUnsafeMutableBufferPointer { buf in
          exact_world_take_refusal(handle, buf.baseAddress, buf.count)
        }
        guard count > 0 else { break }
        let reason = String(decoding: refusalBuffer.prefix(count), as: UTF8.self)
        NSLog("Exact refused: world %@: %@", surfaceName, reason)
        reasons.append(reason)
        lastRefusal = reason
      }
    }
    let endedBefore = exact_world_ended(handle)
    collectRefusals()
    let ended = endedBefore || exact_world_ended(handle)
    if ended {
      collectRefusals()
      audio.stop()
      self.handle = nil
      lifecycleObservers = nil
      gamepadObservers = nil
      activeTouch = nil
      exact_world_close(handle)
      let terminalReason = lastRefusal ?? "the world ended"
      failure = terminalReason
      if !terminalFailureReported {
        terminalFailureReported = true
        if reasons.isEmpty {
          onRefusal?(terminalReason)
        } else {
          for reason in reasons {
            onRefusal?(reason)
          }
        }
      }
      return
    }
    for reason in reasons {
      onRefusal?(reason)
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

  func drainAnchors() {
    guard let handle else { return }
    let count = anchorBuffer.withUnsafeMutableBufferPointer { buf in
      exact_world_take_anchors(handle, buf.baseAddress, buf.count)
    }
    guard count > 0 else { return }
    let anchors = anchorBuffer.prefix(count).map { raw in
      WorldAnchor(
        id: raw.id,
        screenX: raw.screen_x,
        screenY: raw.screen_y,
        depth: raw.depth,
        visible: raw.visible
      )
    }
    onAnchors?(anchors)
  }

  func drainHaptics() {
    guard let handle else { return }
    let count = hapticBuffer.withUnsafeMutableBufferPointer { buf in
      exact_world_take_haptics(handle, buf.baseAddress, buf.count)
    }
    guard count > 0 else { return }
    for cue in hapticBuffer.prefix(count) {
      let intensity = CGFloat(min(max(cue.intensity, 0), 1))
      switch cue.kind {
      case 0:
        lightImpact.impactOccurred(intensity: intensity)
      case 1:
        mediumImpact.impactOccurred(intensity: intensity)
      case 2:
        heavyImpact.impactOccurred(intensity: intensity)
      case 3:
        selectionFeedback.selectionChanged()
      case 4:
        notificationFeedback.notificationOccurred(.success)
      case 5:
        notificationFeedback.notificationOccurred(.warning)
      default:
        notificationFeedback.notificationOccurred(.error)
      }
    }
  }

  override func layoutSubviews() {
    super.layoutSubviews()
    let scale = max(window?.screen.scale ?? traitCollection.displayScale, 1.0)
    let widthPx = max(UInt32((bounds.width * scale).rounded()), 1)
    let heightPx = max(UInt32((bounds.height * scale).rounded()), 1)
    let nextSize = CGSize(width: CGFloat(widthPx), height: CGFloat(heightPx))
    if nextSize != lastDrawableSize || scale != lastScale {
      lastDrawableSize = nextSize
      lastScale = scale
      metalLayer.contentsScale = scale
      if let handle {
        exact_world_resize(handle, widthPx, heightPx, Float(scale))
      }
    }
    pushSafeArea()
  }

  override func safeAreaInsetsDidChange() {
    super.safeAreaInsetsDidChange()
    pushSafeArea()
  }

  private func setSuspended(_ next: Bool) {
    guard suspended != next else { return }
    suspended = next
    if !next && memoryPressure > 0 {
      memoryPressure = 0
      pushPressure(force: true)
    }
    if let handle {
      exact_world_set_suspended(handle, next)
    }
    audio.setActive(window != nil && !next)
  }

  private func installLifecycleObservers(for window: UIWindow) {
    let center = NotificationCenter.default
    let entries: [(Notification.Name, Any?, Bool)]
    if let scene = window.windowScene {
      entries = [
        (UIScene.willDeactivateNotification, scene, true),
        (UIScene.didEnterBackgroundNotification, scene, true),
        (UIScene.willEnterForegroundNotification, scene, false),
        (UIScene.didActivateNotification, scene, false),
      ]
      if scene.activationState == .background {
        setSuspended(true)
      }
    } else {
      entries = [
        (UIApplication.willResignActiveNotification, nil, true),
        (UIApplication.didEnterBackgroundNotification, nil, true),
        (UIApplication.willEnterForegroundNotification, nil, false),
        (UIApplication.didBecomeActiveNotification, nil, false),
      ]
    }
    var tokens: [NSObjectProtocol] = entries.map { (name, object, shouldSuspend) in
      center.addObserver(forName: name, object: object, queue: .main) { [weak self] _ in
        MainActor.assumeIsolated {
          self?.setSuspended(shouldSuspend)
        }
      }
    }
    tokens.append(
      center.addObserver(
        forName: ProcessInfo.thermalStateDidChangeNotification, object: nil, queue: .main
      ) { [weak self] _ in
        MainActor.assumeIsolated {
          self?.pushPressure(force: true)
        }
      }
    )
    tokens.append(
      center.addObserver(
        forName: UIApplication.didReceiveMemoryWarningNotification, object: nil, queue: .main
      ) { [weak self] _ in
        MainActor.assumeIsolated {
          guard let self else { return }
          self.memoryPressure = 2
          self.pushPressure(force: true)
        }
      }
    )
    lifecycleObservers = LifecycleObservers(tokens)
  }

  override func didMoveToWindow() {
    super.didMoveToWindow()
    lifecycleObservers = nil
    if let window {
      mountIfNeeded()
      if let handle {
        exact_world_set_visible(handle, true)
        if suspended {
          exact_world_set_suspended(handle, true)
        }
      }
      installLifecycleObservers(for: window)
      audio.setActive(!suspended)
      setNeedsLayout()
    } else if let handle {
      activeTouch = nil
      audio.setActive(false)
      exact_world_set_visible(handle, false)
    } else {
      audio.setActive(false)
    }
  }

  override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
    if activeTouch == nil, let primary = touches.first {
      activeTouch = primary
      forwardTouch(primary, phase: 0, event: event)
    }
  }

  override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
    guard let primary = activeTouch, touches.contains(primary) else { return }
    forwardTouch(primary, phase: 1, event: event)
  }

  override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
    guard let primary = activeTouch, touches.contains(primary) else { return }
    forwardTouch(primary, phase: 2, event: event)
    activeTouch = nil
  }

  override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
    guard let primary = activeTouch, touches.contains(primary) else { return }
    forwardTouch(primary, phase: 3, event: event)
    activeTouch = nil
  }

  override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
    if !forwardPresses(presses, down: true, timestamp: event?.timestamp ?? 0) {
      super.pressesBegan(presses, with: event)
    }
  }

  override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
    if !forwardPresses(presses, down: false, timestamp: event?.timestamp ?? 0) {
      super.pressesEnded(presses, with: event)
    }
  }

  override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
    if !forwardPresses(presses, down: false, timestamp: event?.timestamp ?? 0) {
      super.pressesCancelled(presses, with: event)
    }
  }

  private func forwardTouch(_ touch: UITouch, phase: UInt8, event: UIEvent?) {
    guard let handle else { return }
    let samples = event?.coalescedTouches(for: touch) ?? [touch]
    for sample in samples {
      let pt = sample.location(in: self)
      let timestamp = sample.timestamp > 0 ? sample.timestamp : (event?.timestamp ?? 0)
      exact_world_pointer(handle, phase, Double(pt.x), Double(pt.y), timestamp)
    }
  }

  private func forwardPresses(_ presses: Set<UIPress>, down: Bool, timestamp: TimeInterval) -> Bool
  {
    guard let handle else { return false }
    var handled = false
    for press in presses {
      guard let key = press.key else { continue }
      let usage = UInt32(key.keyCode.rawValue)
      if exact_world_key_usage(handle, usage, down, timestamp) {
        handled = true
      } else {
        let chars = key.charactersIgnoringModifiers
        if !chars.isEmpty {
          let bytes = Array(chars.utf8)
          bytes.withUnsafeBufferPointer { buf in
            exact_world_key(handle, buf.baseAddress, buf.count, down, timestamp)
          }
          handled = true
        }
      }
    }
    return handled
  }

  /// Enables opt-in `GCController` forwarding into `exact_world_gamepad_*`
  /// (`LLP 1226.002 D3`). Zero listeners are registered unless opted in.
  func enableGamepad() {
    guard gamepadObservers == nil else { return }
    let center = NotificationCenter.default
    let onConnect = center.addObserver(
      forName: .GCControllerDidConnect,
      object: nil,
      queue: .main
    ) { [weak self] note in
      guard let controller = note.object as? GCController else { return }
      MainActor.assumeIsolated {
        self?.bindGamepad(controller)
      }
    }
    gamepadObservers = LifecycleObservers([onConnect])
    for controller in GCController.controllers() {
      bindGamepad(controller)
    }
  }

  private func bindGamepad(_ controller: GCController) {
    guard let pad = controller.extendedGamepad else { return }
    let padIndex = UInt32(max(0, controller.playerIndex.rawValue))
    pad.valueChangedHandler = { [weak self] gamepad, element in
      MainActor.assumeIsolated {
        guard let handle = self?.handle else { return }
        let ts = ProcessInfo.processInfo.systemUptime
        switch element {
        case gamepad.buttonA:
          _ = exact_world_gamepad_button(handle, padIndex, 0, gamepad.buttonA.isPressed, ts)
        case gamepad.buttonB:
          _ = exact_world_gamepad_button(handle, padIndex, 1, gamepad.buttonB.isPressed, ts)
        case gamepad.buttonX:
          _ = exact_world_gamepad_button(handle, padIndex, 2, gamepad.buttonX.isPressed, ts)
        case gamepad.buttonY:
          _ = exact_world_gamepad_button(handle, padIndex, 3, gamepad.buttonY.isPressed, ts)
        case gamepad.leftShoulder:
          _ = exact_world_gamepad_button(handle, padIndex, 4, gamepad.leftShoulder.isPressed, ts)
        case gamepad.rightShoulder:
          _ = exact_world_gamepad_button(handle, padIndex, 5, gamepad.rightShoulder.isPressed, ts)
        case gamepad.leftTrigger:
          _ = exact_world_gamepad_axis(handle, padIndex, 4, gamepad.leftTrigger.value, ts)
        case gamepad.rightTrigger:
          _ = exact_world_gamepad_axis(handle, padIndex, 5, gamepad.rightTrigger.value, ts)
        case gamepad.leftThumbstick:
          _ = exact_world_gamepad_axis(handle, padIndex, 0, gamepad.leftThumbstick.xAxis.value, ts)
          _ = exact_world_gamepad_axis(handle, padIndex, 1, -gamepad.leftThumbstick.yAxis.value, ts)
        case gamepad.rightThumbstick:
          _ = exact_world_gamepad_axis(handle, padIndex, 2, gamepad.rightThumbstick.xAxis.value, ts)
          _ = exact_world_gamepad_axis(
            handle,
            padIndex,
            3,
            -gamepad.rightThumbstick.yAxis.value,
            ts
          )
        case gamepad.dpad:
          _ = exact_world_gamepad_button(handle, padIndex, 12, gamepad.dpad.up.isPressed, ts)
          _ = exact_world_gamepad_button(handle, padIndex, 13, gamepad.dpad.down.isPressed, ts)
          _ = exact_world_gamepad_button(handle, padIndex, 14, gamepad.dpad.left.isPressed, ts)
          _ = exact_world_gamepad_button(handle, padIndex, 15, gamepad.dpad.right.isPressed, ts)
        default:
          break
        }
      }
    }
  }
}
