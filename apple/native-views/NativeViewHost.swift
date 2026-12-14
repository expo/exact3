import Foundation
import ObjectiveC
import QuartzCore
import UIKit

/// Platform view type exposed to app-owned Swift native views (`contract/reference/docs/recipes/native-views.md`).
public typealias ExactNativeView = UIView

/// Cancellation handle for frame and timer subscriptions owned by a native module session.
public final class ExactTicket {
  private var onStop: (() -> Void)?

  init(_ onStop: @escaping () -> Void) {
    self.onStop = onStop
  }

  public func stop() {
    let cancel = onStop
    onStop = nil
    cancel?()
  }

  deinit {
    stop()
  }
}

/// Frame tick delivered to `ExactModuleContext.frames(_:)`.
public struct ExactFrameTick {
  public let now: Double
  public let dt: Double
}

/// Session-scoped timing and scheduling surface passed to `ExactModule` (`P12`: zero process globals).
@MainActor
public final class ExactModuleContext {
  private final class DisplayTarget: NSObject {
    weak var owner: ExactModuleContext?
    @MainActor @objc func step(_ link: CADisplayLink) {
      owner?.fireFrames(timestamp: link.timestamp)
    }
  }

  private var nextId: UInt64 = 1
  private var frameCallbacks: [UInt64: (ExactFrameTick) -> Void] = [:]
  private var timers: [UInt64: Timer] = [:]
  private var displayLink: CADisplayLink?
  private var displayTarget: DisplayTarget?
  private var lastTimestamp: Double = 0
  private var closed = false

  public init() {}

  public func frames(_ body: @escaping (ExactFrameTick) -> Void) -> ExactTicket {
    guard !closed else { return ExactTicket {} }
    let id = nextId
    nextId &+= 1
    frameCallbacks[id] = body
    ensureDisplayLink()
    return ExactTicket { [weak self] in
      Task { @MainActor [weak self] in
        self?.removeFrame(id)
      }
    }
  }

  public func after(_ ms: Double, _ body: @escaping () -> Void) -> ExactTicket {
    guard !closed else { return ExactTicket {} }
    let id = nextId
    nextId &+= 1
    let delay = max(0, ms) / 1000.0
    let timer = Timer.scheduledTimer(withTimeInterval: delay, repeats: false) { [weak self] _ in
      Task { @MainActor [weak self] in
        guard let self, !self.closed else { return }
        self.timers.removeValue(forKey: id)
        body()
      }
    }
    timers[id] = timer
    return ExactTicket { [weak self] in
      Task { @MainActor [weak self] in
        self?.timers.removeValue(forKey: id)?.invalidate()
      }
    }
  }

  func close() {
    closed = true
    frameCallbacks.removeAll()
    displayLink?.invalidate()
    displayLink = nil
    displayTarget = nil
    for timer in timers.values { timer.invalidate() }
    timers.removeAll()
  }

  private func ensureDisplayLink() {
    guard displayLink == nil, !frameCallbacks.isEmpty else { return }
    let target = DisplayTarget()
    target.owner = self
    let link = CADisplayLink(target: target, selector: #selector(DisplayTarget.step(_:)))
    link.add(to: .main, forMode: .common)
    displayTarget = target
    displayLink = link
    lastTimestamp = 0
  }

  private func removeFrame(_ id: UInt64) {
    frameCallbacks.removeValue(forKey: id)
    if frameCallbacks.isEmpty {
      displayLink?.invalidate()
      displayLink = nil
      displayTarget = nil
      lastTimestamp = 0
    }
  }

  private func fireFrames(timestamp: Double) {
    guard !closed else { return }
    let nowMs = timestamp * 1000.0
    let dtMs = lastTimestamp == 0 ? 0.0 : max(0.0, (timestamp - lastTimestamp) * 1000.0)
    lastTimestamp = timestamp
    let tick = ExactFrameTick(now: nowMs, dt: dtMs)
    for callback in frameCallbacks.values { callback(tick) }
  }
}

/// Asynchronous reply channel for `ExactModule.later(_:reply:)`.
public final class ExactReply {
  private let lock = NSLock()
  private var completion: ((Result<[String: Any], Error>) -> Void)?

  public init(_ completion: @escaping (Result<[String: Any], Error>) -> Void) {
    self.completion = completion
  }

  public func send(_ value: [String: Any]) {
    let finish: ((Result<[String: Any], Error>) -> Void)?
    lock.lock()
    finish = completion
    completion = nil
    lock.unlock()
    finish?(.success(value))
  }

  public func fail(_ message: String) {
    let finish: ((Result<[String: Any], Error>) -> Void)?
    lock.lock()
    finish = completion
    completion = nil
    lock.unlock()
    finish?(
      .failure(
        NSError(
          domain: "ExactModule", code: 1,
          userInfo: [NSLocalizedDescriptionKey: message]
        )))
  }
}

/// Event emitter passed to each `ExactNativeInstance` (`contract/reference/docs/recipes/native-views.md`).
@MainActor
public final class ExactNativeEvents {
  private let emit: (SceneNativeEvent, String) -> Void
  private let onIntrinsicSize: (CGSize) -> Void

  init(
    emit: @escaping (SceneNativeEvent, String) -> Void,
    onIntrinsicSize: @escaping (CGSize) -> Void
  ) {
    self.emit = emit
    self.onIntrinsicSize = onIntrinsicSize
  }

  public func press() { emit(.activate, "") }
  public func change(_ value: String) { emit(.controlchange, value) }
  public func hover(_ over: Bool) { emit(over ? .hoverenter : .hoverleave, "") }
  public func focus() { emit(.focus, "") }
  public func blur() { emit(.blur, "") }
  public func key(_ chord: String) { emit(.key, chord) }
  public func submit() { emit(.submit, "") }
  public func load() { emit(.load, "") }
  public func message(_ text: String) { emit(.message, text) }
  public func intrinsicSize(_ size: CGSize) { onIntrinsicSize(size) }
}

/// Base class for an app-owned native view instance.
@MainActor
open class ExactNativeInstance {
  public let events: ExactNativeEvents

  public init(events: ExactNativeEvents) {
    self.events = events
  }

  open var view: ExactNativeView {
    fatalError("ExactNativeInstance subclasses must override var view")
  }

  /// UIKit can resize the container with its parent between scene layouts.
  /// The native view itself always fills the container.
  open var containerAutoresizingMask: UIView.AutoresizingMask { [] }

  open func setProps(_ props: [String: String]) throws {}
  open func destroy() {}
}

/// Factory registering one custom hyphenated tag on an `ExactModule`.
@MainActor
public final class ExactNativeFactory {
  public let firstFrame: Bool
  private let builder: (ExactModule, [String: String], ExactNativeEvents) -> ExactNativeInstance

  public init<M: ExactModule>(
    for _: M.Type,
    firstFrame: Bool = false,
    _ make: @escaping (M, [String: String], ExactNativeEvents) -> ExactNativeInstance
  ) {
    self.firstFrame = firstFrame
    self.builder = { module, props, events in
      guard let typed = module as? M else {
        fatalError("ExactNativeFactory registered for \(M.self) received \(type(of: module))")
      }
      return make(typed, props, events)
    }
  }

  func create(
    module: ExactModule,
    props: [String: String],
    events: ExactNativeEvents
  ) -> ExactNativeInstance {
    builder(module, props, events)
  }
}

/// Base class for an app's Swift module in `modules/apple/*.swift` (`let exactModule: ExactModule.Type = ...`).
@MainActor
open class ExactModule {
  /// Called once during `application(_:didFinishLaunchingWithOptions:)`, before launch returns.
  /// Register `BGTaskScheduler` handlers or other launch-time platform hooks here.
  open class func didFinishLaunching() {}

  /// Map an incoming app URL to a route. Treat all URL components as untrusted input.
  open class func location(for url: URL) -> String { url.absoluteString }

  /// Only the bundled app bytecode may invoke this handler. Validate each operation and its
  /// arguments here. The screen dispatches calls to a serial queue. Bound any wait for a platform reply.
  nonisolated open class var bundledService: ((String, Data) throws -> Data)? { nil }

  public let context: ExactModuleContext

  public required init(context: ExactModuleContext) {
    self.context = context
  }

  /// A declared hatch receives its existing UIKit view and the current data attributes.
  /// Undo any customization in endHatch before the host recycles the view.
  open func updateHatch(_ name: String, view: UIView, data: [String: String]) {}
  open func frameHatch(_ name: String, view: UIView, previous: CGRect) {}
  open func endHatch(_ name: String, view: UIView) {}

  open class var views: [String: ExactNativeFactory] { [:] }

  open func call(_ request: [String: Any]) throws -> [String: Any] {
    [:]
  }

  open func later(_ request: [String: Any], reply: ExactReply) {
    do {
      reply.send(try call(request))
    } catch {
      reply.fail(error.localizedDescription)
    }
  }

  open func destroy() {}
}

// UIKit looks through an explicit automation list in order. A full-size
// native subtree listed first can hide the button the window actually hits.
@MainActor
func nativeViewAutomation(_ publisher: UIView, _ elements: [Any], candidates: [Any]) -> [Any] {
  guard let window = publisher.window else { return elements }
  let native = candidates.compactMap { $0 as? SceneNativeViewContainer }
  guard !native.isEmpty else { return elements }
  // UIKit may traverse either the surface or the button through an identified
  // group. Keep one path to each and preserve the order of all surface groups.
  let exposed = Set(elements.compactMap { ($0 as? UIView).map(ObjectIdentifier.init) })
  func entry(for view: UIView) -> UIView? {
    var current: UIView? = view
    while let node = current, !exposed.contains(ObjectIdentifier(node)) {
      current = node.superview
    }
    return current
  }
  var surfaces: [UIView] = []
  var owners = Set<ObjectIdentifier>()
  for surface in native {
    guard surface.window === window, !surface.isHidden, !surface.accessibilityElementsHidden,
      let owner = entry(for: surface)
    else { continue }
    surfaces.append(surface)
    owners.insert(ObjectIdentifier(owner))
  }
  guard !surfaces.isEmpty else { return elements }
  var overlays = Set<ObjectIdentifier>()
  for case let control as UIControl in candidates where control.window === window {
    guard let branch = entry(for: control), !owners.contains(ObjectIdentifier(branch)),
      !overlays.contains(ObjectIdentifier(branch))
    else { continue }
    let center = CGPoint(x: control.bounds.midX, y: control.bounds.midY)
    let point = control.convert(center, to: window)
    guard
      surfaces.contains(where: {
        !$0.isDescendant(of: branch) && !branch.isDescendant(of: $0)
          && $0.bounds.contains($0.convert(point, from: window))
      }), let hit = window.hitTest(point, with: nil), hit.isDescendant(of: control)
    else { continue }
    overlays.insert(ObjectIdentifier(branch))
  }
  guard !overlays.isEmpty else { return elements }
  // The route’s full-window identifier can also obscure the control.
  func overlay(_ entry: Any) -> Bool {
    guard let view = entry as? UIView else { return false }
    return overlays.contains(ObjectIdentifier(view))
  }
  return elements.filter(overlay) + elements.filter { !overlay($0) }
}

/// Container UIView mounting one `ExactNativeInstance` child view inside the UIKit scene tree.
@MainActor
final class SceneNativeViewContainer: UIView {
  private(set) var tagName: String = ""
  private(set) var lastPropsJson: String = ""
  private(set) var instance: ExactNativeInstance?
  private(set) var lastIntrinsicSize: CGSize = .zero
  private var nonce: UInt64 = 0

  override init(frame: CGRect) {
    super.init(frame: frame)
    isOpaque = false
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) {
    fatalError("init(coder:) has not been implemented")
  }

  override func layoutSubviews() {
    super.layoutSubviews()
    if let child = instance?.view, child.frame != bounds {
      child.frame = bounds
    }
  }

  func configure(
    nodeId: UInt32,
    tagName: String,
    propsJson: String,
    host: NativeViewHost,
    sessionView: SessionView
  ) {
    let props = Self.decodeProps(propsJson)
    if let existing = instance, self.tagName == tagName {
      if lastPropsJson != propsJson {
        lastPropsJson = propsJson
        try? existing.setProps(props)
      }
      return
    }
    teardown()
    guard let factory = host.factory(for: tagName), let module = host.ensureModule() else { return }
    nonce &+= 1
    let mine = nonce
    let events = ExactNativeEvents(
      emit: { [weak self, weak sessionView] kind, value in
        guard let self, let sessionView, self.nonce == mine else { return }
        sessionView.deliverNativeViewEvent(nodeId: nodeId, kind: kind, value: value)
      },
      onIntrinsicSize: { [weak self] size in
        guard let self, self.nonce == mine else { return }
        self.lastIntrinsicSize = size
      }
    )
    let created = factory.create(module: module, props: props, events: events)
    autoresizingMask = created.containerAutoresizingMask
    let child = created.view
    child.frame = bounds
    child.autoresizingMask = [.flexibleWidth, .flexibleHeight]
    addSubview(child)
    self.tagName = tagName
    self.lastPropsJson = propsJson
    self.instance = created
  }

  func clipCorners(from paintLayer: CALayer?, hasClipRect: Bool = false) {
    // Style installs the scene clip before projecting the paint layer.
    if hasClipRect {
      if layer.cornerRadius != 0 { layer.cornerRadius = 0 }
    } else if let mask = paintLayer?.mask as? CAShapeLayer, let path = mask.path {
      let copy = (layer.mask as? CAShapeLayer) ?? CAShapeLayer()
      (copy.frame, copy.contentsScale, copy.path) = (mask.frame, mask.contentsScale, path)
      if layer.mask !== copy { layer.mask = copy }
      if layer.cornerRadius != 0 { layer.cornerRadius = 0 }
    } else if let l = paintLayer, l.cornerRadius > 0 {
      if layer.mask != nil { layer.mask = nil }
      if layer.cornerRadius != l.cornerRadius { layer.cornerRadius = l.cornerRadius }
      if layer.cornerCurve != l.cornerCurve { layer.cornerCurve = l.cornerCurve }
      if layer.maskedCorners != l.maskedCorners { layer.maskedCorners = l.maskedCorners }
    } else {
      if layer.mask != nil { layer.mask = nil }
      if layer.cornerRadius != 0 { layer.cornerRadius = 0 }
    }
    let clipped = hasClipRect || layer.mask != nil || layer.cornerRadius > 0
    if clipsToBounds != clipped { clipsToBounds = clipped }
  }

  func teardown() {
    nonce &+= 1
    if let existing = instance {
      instance = nil
      existing.destroy()
      existing.view.removeFromSuperview()
    }
    autoresizingMask = []
    tagName = ""
    lastPropsJson = ""
    lastIntrinsicSize = .zero
  }

  func resetRecycledNativeView() {
    frame = .zero
    teardown()
    accessibilityLabel = nil
    isAccessibilityElement = false
    clipCorners(from: nil)
  }

  private static func decodeProps(_ json: String) -> [String: String] {
    guard !json.isEmpty,
      let data = json.data(using: .utf8),
      let raw = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    else { return [:] }
    var out: [String: String] = [:]
    out.reserveCapacity(raw.count)
    for (k, v) in raw {
      if let s = v as? String {
        out[k] = s
      } else if let b = v as? Bool {
        out[k] = b ? "true" : "false"
      } else if let n = v as? NSNumber {
        out[k] = n.stringValue
      }
    }
    return out
  }
}

private final class NativeViewHostAssocKey {
  static let token = NativeViewHostAssocKey()
}

/// Session-owned manager for an app's `ExactModule` and its mounted `SceneNativeViewContainer` views (`P12`).
@MainActor
final class NativeViewHost {
  private let moduleType: ExactModule.Type
  private let context = ExactModuleContext()
  private var module: ExactModule?
  private var hatches: [ObjectIdentifier: String] = [:]

  func updateHatch(_ name: String, view: UIView, json: String) {
    let key = ObjectIdentifier(view)
    if hatches[key] != name { endHatch(view) }
    guard let data = try? JSONDecoder().decode([String: String].self, from: Data(json.utf8)) else {
      return
    }
    hatches[key] = name
    ensureModule()?.updateHatch(name, view: view, data: data)
  }

  func frameHatch(_ view: UIView, previous: CGRect) {
    if let name = hatches[ObjectIdentifier(view)] {
      module?.frameHatch(name, view: view, previous: previous)
    }
  }

  func endHatch(_ view: UIView) {
    if let name = hatches.removeValue(forKey: ObjectIdentifier(view)) {
      module?.endHatch(name, view: view)
    }
  }
  private lazy var factories: [String: ExactNativeFactory] = moduleType.views

  init(moduleType: ExactModule.Type) {
    self.moduleType = moduleType
  }

  private static func assocKey() -> UnsafeRawPointer {
    UnsafeRawPointer(Unmanaged.passUnretained(NativeViewHostAssocKey.token).toOpaque())
  }

  static func attached(to owner: AnyObject) -> NativeViewHost? {
    objc_getAssociatedObject(owner, assocKey()) as? NativeViewHost
  }

  static func attach(_ host: NativeViewHost, to owner: AnyObject) {
    if let existing = attached(to: owner), existing !== host { existing.close() }
    objc_setAssociatedObject(owner, assocKey(), host, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }

  static func detach(from owner: AnyObject) {
    guard let host = attached(to: owner) else { return }
    host.close()
    objc_setAssociatedObject(owner, assocKey(), nil, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }

  func factory(for tag: String) -> ExactNativeFactory? {
    factories[tag]
  }

  func ensureModule() -> ExactModule? {
    if let existing = module { return existing }
    let created = moduleType.init(context: context)
    module = created
    return created
  }

  func close() {
    module?.destroy()
    module = nil
    context.close()
  }
}

extension SessionView {
  func syncNativeViewFace(_ id: UInt32, moduleType: ExactModule.Type) {
    guard let snapshot, let view = views[id] else { return }
    let payload = stringBytes {
      exact_snapshot_side_text(snapshot.raw, SceneTable.nativeviewdata.rawValue, UInt64(id), $0)
    }
    guard !payload.isEmpty else {
      NativeViewHost.attached(to: self)?.endHatch(view)
      return
    }
    let host: NativeViewHost
    if let existing = NativeViewHost.attached(to: self) {
      host = existing
    } else {
      let created = NativeViewHost(moduleType: moduleType)
      NativeViewHost.attach(created, to: self)
      host = created
    }
    let (tagName, propsJson): (String, String)
    if let sep = payload.firstIndex(of: "\0") {
      tagName = String(payload[..<sep])
      propsJson = String(payload[payload.index(after: sep)...])
    } else {
      tagName = payload
      propsJson = "{}"
    }
    guard let container = view as? SceneNativeViewContainer else {
      host.updateHatch(tagName, view: view, json: propsJson)
      return
    }
    let label = snapshot.name(id)
    let axLabel = label.isEmpty ? nil : label
    if container.accessibilityLabel != axLabel { container.accessibilityLabel = axLabel }
    // A label alone must leave the module's own controls reachable.
    let element = axLabel != nil && snapshot.role(id) != .none
    if container.isAccessibilityElement != element { container.isAccessibilityElement = element }
    container.configure(
      nodeId: id,
      tagName: tagName,
      propsJson: propsJson,
      host: host,
      sessionView: self)
  }

  func deliverNativeViewEvent(nodeId: UInt32, kind: SceneNativeEvent, value: String) {
    guard let snapshot, let target = snapshot.nativeTarget(nodeId) else { return }
    nativeInput(target, kind, value: value)
  }

  func clipNativeViewCorners(_ id: UInt32, _ layer: CALayer?) {
    let hasClipRect: Bool = (snapshot?.row(id, .cliprect) as ExactSceneClipRect?) != nil
    (views[id] as? SceneNativeViewContainer)?.clipCorners(from: layer, hasClipRect: hasClipRect)
  }

  func retireNativeViewChild(_ view: UIView) {
    NativeViewHost.attached(to: self)?.endHatch(view)
    (view as? SceneNativeViewContainer)?.teardown()
  }

  func resetRecycledNativeViewChild(_ view: UIView) {
    NativeViewHost.attached(to: self)?.endHatch(view)
    (view as? SceneNativeViewContainer)?.resetRecycledNativeView()
  }

  func disposeAllNativeViews() {
    for view in views.values { retireNativeViewChild(view) }
    NativeViewHost.detach(from: self)
  }
}

@MainActor func frameMountedView(_ session: SessionView, _ view: UIView, layout: () -> Void) {
  let previous = view.frame
  layout()
  NativeViewHost.attached(to: session)?.frameHatch(view, previous: previous)
}

// A native list directly under the route is the screen's scroll view.
// Leave ambiguous layouts to the explicit navigationScroll binding.
@MainActor func nativeRootScrollView(_ session: SessionView, _ root: UIView?) -> UIScrollView? {
  var candidate: UIScrollView?
  for case let container as SceneNativeViewContainer in root?.subviews ?? [] {
    guard let scroll = container.instance?.view as? UIScrollView else { continue }
    if candidate != nil { return nil }
    candidate = scroll
  }
  return candidate
}
