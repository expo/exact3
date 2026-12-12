import UIKit

// Core Animation commits in a before-waiting observer. This observer runs after it.
@discardableResult
func afterFrameCommit(_ action: @escaping () -> Void) -> CFRunLoopObserver? {
  let observer = CFRunLoopObserverCreateWithHandler(
    nil, CFRunLoopActivity.beforeWaiting.rawValue, false, CFIndex.max
  ) { _, _ in action() }
  CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
  return observer
}

#if OBSERVATION
  import os
  // Simulator checks wait for these events; a fixed checkpoint can read the screen before delivery.
  let entryLog = Logger(subsystem: "org.exact.skeleton", category: "entry")
  func logEvent(_ fields: [String: Any]) {
    do {
      let bytes = try JSONSerialization.data(
        withJSONObject: fields, options: [.sortedKeys, .withoutEscapingSlashes])
      entryLog.log("\(String(decoding: bytes, as: UTF8.self), privacy: .public)")
    } catch { entryLog.error("event refused: \(String(describing: error), privacy: .public)") }
  }
#endif
// With a scene manifest, UIKit sends URLs only to the scene delegate.
@main
final class AppDelegate: LaunchAppDelegate, UIApplicationDelegate {
  private var exactApp: UnsafeMutableRawPointer?
  private var nextSessionId: UInt64 = 0
  func sharedExactApp() -> UnsafeMutableRawPointer? {
    ensureSharedExactApp(self, &exactApp)
  }
  func allocateSessionId() -> UInt64 {
    nextSessionId &+= 1
    return nextSessionId
  }
  deinit { destroySharedExactApp(self, &exactApp) }
  func application(
    _ application: UIApplication, configurationForConnecting session: UISceneSession,
    options: UIScene.ConnectionOptions
  ) -> UISceneConfiguration {
    let configuration = UISceneConfiguration(name: "Exact", sessionRole: session.role)
    configuration.delegateClass = appSceneDelegate(SceneDelegate.self)
    return configuration
  }
}
final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
  var window: UIWindow?
  private func activityLocation(_ activity: NSUserActivity) -> String? {
    if let raw = activity.userInfo?["exactUrl"] as? String, !raw.isEmpty { return raw }
    if let web = activity.webpageURL {
      let path = web.path.isEmpty ? "/" : web.path
      if let query = web.query, !query.isEmpty { return "\(path)?\(query)" }
      return path
    }
    return nil
  }
  private func location(for url: URL) -> String {
    #if NATIVE_VIEWS
      return exactModule.location(for: url)
    #else
      return url.absoluteString
    #endif
  }

  // A launch by URL carries it here, never to scene(_:openURLContexts:).
  func scene(
    _ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions
  ) {
    let activity = options.userActivities.first
    let url =
      options.urlContexts.first.map { location(for: $0.url) } ?? activity.flatMap(activityLocation)
    #if OBSERVATION
      logEvent(["event": "entry", "via": "willConnectTo", "url": url ?? ""])
    #endif
    guard let scene = scene as? UIWindowScene else { return }
    let controller = ScreenController()
    controller.location = url ?? argument("--url") ?? "exact3:///"
    let rooted =
      (activity?.userInfo?["rooted"] as? Bool) ?? (activity?.userInfo?["exactUrl"] != nil)
    controller.rootedLaunch = rooted
    controller.isPrimaryScene = !rooted && UIApplication.shared.connectedScenes.count <= 1
    controller.restorationActivity = session.stateRestorationActivity
    prepareAppTransport(controller)
    #if FIELD_KEYS
      let window = KeyWindow(windowScene: scene)
    #else
      let window = UIWindow(windowScene: scene)
    #endif
    #if ACCEPTANCE
      configureAcceptanceWindow(window)
    #endif
    window.rootViewController = controller
    self.window = window
    window.makeKeyAndVisible()
  }
  func stateRestorationActivity(for scene: UIScene) -> NSUserActivity? {
    (window?.rootViewController as? ScreenController)?.sessions.first?
      .exportWindowRestorationActivity()
  }
  func scene(_ scene: UIScene, continue userActivity: NSUserActivity) {
    guard let controller = window?.rootViewController as? ScreenController else { return }
    controller.sessions.forEach { $0.syncWindowAuthFence() }
    if let target = activityLocation(userActivity) {
      let reusedSameURL =
        (userActivity.userInfo?["reuse"] as? Bool) == true
        && controller.sessions.contains { $0.isWindowAtURL(target) }
      if !reusedSameURL { controller.open(target) }
    }
  }
  func sceneWillEnterForeground(_ scene: UIScene) {
    guard let screen = window?.rootViewController as? ScreenController else { return }
    screen.sessions.forEach { $0.syncWindowAuthFence() }
    observeLaunchForeground(screen)
  }
  func sceneDidDisconnect(_ scene: UIScene) {
    (window?.rootViewController as? ScreenController)?.sessions.forEach { $0.dispose() }
  }
  func scene(_ scene: UIScene, openURLContexts contexts: Set<UIOpenURLContext>) {
    guard let url = contexts.first?.url else { return }
    #if OBSERVATION
      logEvent([
        "event": "entry", "via": "openURLContexts", "url": url.absoluteString,
        "connected": window != nil,
      ])
    #endif
    (window?.rootViewController as? ScreenController)?.open(location(for: url))
  }
  #if DEVELOPMENT
    // The system routes an app's open of its own URL to scene(_:openURLContexts:) without the
    // confirmation it asks of a person for an open from another process; checks qualify the entry so.
    var ownURL = argument("--open-own-url")
    func sceneDidBecomeActive(_ scene: UIScene) {
      guard let text = ownURL else { return }
      ownURL = nil
      guard let url = URL(string: text) else {
        NSLog("Exact refused: --open-own-url %@ is not a URL; pass one such as exact3:///", text)
        return
      }
      // The launch location is handled before the URL leaves the app.
      window?.layoutIfNeeded()
      #if OBSERVATION
        logEvent(["event": "openOwnURL", "url": text])
      #endif
      UIApplication.shared.open(url) { opened in
        #if OBSERVATION
          logEvent(["event": "ownURLOpened", "url": text, "opened": opened])
        #endif
        if !opened {
          NSLog(
            "Exact refused: the system did not open %@; check the URL scheme in Info.plist", text)
        }
      }
    }
  #endif
}
func argument(_ name: String) -> String? {
  guard let index = CommandLine.arguments.firstIndex(of: name),
    index + 1 < CommandLine.arguments.count
  else { return nil }
  return CommandLine.arguments[index + 1]
}
/// Return the keyboard guide's `minY` in `host`'s coordinates only when the software
/// keyboard (or input bar) is actually open above the bottom safe-area inset (`P11`).
/// When dismissed on iOS 15+, `keyboardLayoutGuide.layoutFrame` sits flush with
/// `safeAreaInsets.bottom` (34pt on home-indicator devices) rather than height 0.
@MainActor
func openKeyboardMinY(in host: UIView) -> CGFloat? {
  guard #available(iOS 15.0, *) else { return nil }
  let kb = host.keyboardLayoutGuide.layoutFrame
  let safeBottom = max(0, host.safeAreaInsets.bottom)
  let safeMaxY = host.safeAreaLayoutGuide.layoutFrame.maxY
  guard kb.height.isFinite, kb.minY.isFinite, safeMaxY.isFinite,
    kb.height > safeBottom + 0.5, kb.minY < safeMaxY - 0.5
  else { return nil }
  return kb.minY
}

@MainActor private func usesVisualViewport<T: UIView>(_ session: T) -> Bool { false }

final class ScreenController: LaunchScreen {
  var location = "exact3:///"
  var isPrimaryScene = true
  var rootedLaunch = false
  var restorationActivity: NSUserActivity?
  var sessions: [SessionView] = []
  #if RESIDENT
    var listener: ResidentListener?
  #endif
  #if ACCEPTANCE
    var acceptanceChecks: [AnyObject] = []
    private var appearedForAcceptance = false
    override func viewDidAppear(_ animated: Bool) {
      super.viewDidAppear(animated)
      guard !appearedForAcceptance else { return }
      appearedForAcceptance = true
      runAcceptanceAfterAppear()
    }
  #endif
  private var count = 1
  #if OBSERVATION
    var observer: FrameObserver?
  #endif
  override func loadView() {
    view = UIView()
    view.backgroundColor = .systemBackground
    if #available(iOS 15, *) {
      // Make layout depend on the keyboard guide so interactive dismissal and
      // navigation away from a first responder both trigger a new layout.
      let visible = UIView()
      visible.isHidden = true
      visible.translatesAutoresizingMaskIntoConstraints = false
      view.addSubview(visible)
      NSLayoutConstraint.activate([
        visible.topAnchor.constraint(equalTo: view.topAnchor),
        visible.leadingAnchor.constraint(equalTo: view.leadingAnchor),
        visible.trailingAnchor.constraint(equalTo: view.trailingAnchor),
        visible.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
      ])
    }
  }
  private func keyboardAdjustedArea(_ base: CGRect) -> CGRect {
    if let kbMinY = openKeyboardMinY(in: view), kbMinY < base.maxY, kbMinY > base.minY {
      return CGRect(x: base.minX, y: base.minY, width: base.width, height: kbMinY - base.minY)
    }
    return base
  }
  override func viewDidLayoutSubviews() {
    super.viewDidLayoutSubviews()
    let area = keyboardAdjustedArea(view.safeAreaLayoutGuide.layoutFrame)
    guard area.width > 0 && area.height > 0 else { return }
    // Every later layout carries the platform's size, safe area and text size to the sessions.
    guard sessions.isEmpty else {
      #if VIEWPORT
        sessions.forEach { fitViewport($0, cover: $0.viewportCover) }
        return
      #else
        return resized(
          sessions.enumerated().map { idx, s in s.resize(slot(idx, of: area)) }.contains(true))
      #endif
    }
    count = CommandLine.arguments.contains("--two") ? 2 : 1
    let appDelegate = UIApplication.shared.delegate as? AppDelegate
    let sharedApp = appDelegate?.sharedExactApp()
    for i in 0..<count {
      let sessionId = appDelegate?.allocateSessionId() ?? UInt64(i + 1)
      let session = SessionView(
        frame: slot(i, of: area), identity: sessionId, openAtCreation: false,
        exactApp: sharedApp, isPrimary: isPrimaryScene && i == 0, rooted: rootedLaunch)
      sessions.append(session)
      #if ACCEPTANCE
        session.prepareAcceptanceTraitsOnMount()
      #endif
      view.addSubview(session)
      installAppTransport(self, session)
      installIbexCarrier(self, session)
      #if !RESIDENT
        session.open(location, launching: true)
        if i == 0, let activity = restorationActivity {
          restorationActivity = nil
          _ = session.restoreWindowActivity(activity)
        }
      #endif
    }
    #if RESIDENT
      if let first = sessions.first, first.session != nil, let path = argument("--host-socket") {
        do { listener = try ResidentListener(first, path) } catch {
          first.refuse(String(describing: error))
        }
      } else if let first = sessions.first {
        first.openInteractive(location)
      }
    #endif
    #if ACCEPTANCE
      attachScreenAcceptanceSuites(in: area)
    #endif
    handled(location)
    #if NOTES && DEVELOPMENT && !RESIDENT
      if CommandLine.arguments.contains("--notes-suite"), let first = sessions.first {
        notes = NotesDrive(first)
        notes?.start()
      }
    #endif
  }
  #if NOTES && DEVELOPMENT && !RESIDENT
    var notes: NotesDrive?
  #endif
  // Re-fit sessions when safe-area insets settle or change (e.g. Dynamic Island / home indicator).
  override func viewSafeAreaInsetsDidChange() {
    super.viewSafeAreaInsetsDidChange()
    view.setNeedsLayout()
  }
  // A text size change asks for a layout, which resizes the sessions.
  override func traitCollectionDidChange(_ previous: UITraitCollection?) {
    super.traitCollectionDidChange(previous)
    if previous?.preferredContentSizeCategory != traitCollection.preferredContentSizeCategory {
      view.setNeedsLayout()
    }
  }
  #if VIEWPORT
    #if NAV_CHROME && SCROLL
      // Keep the tab and navigation controllers at their normal size. Only the
      // part of the keyboard that UIKit has not already inset obscures content.
      private func insetRouteScrolls(_ session: SessionView, above bottom: CGFloat) {
        for (route, ids) in session.scrollInsets.scrolls {
          guard let route, let id = session.chrome(route)?.scroll, ids.contains(id),
            let scroll = session.views[id] as? UIScrollView, scroll.window != nil
          else { continue }
          let frame = scroll.convert(scroll.bounds, to: view)
          let automatic = scroll.adjustedContentInset.bottom - scroll.contentInset.bottom
          let inset = max(0, frame.maxY - bottom - automatic)
          if scroll.contentInset.bottom != inset {
            scroll.contentInset.bottom = inset
            scroll.verticalScrollIndicatorInsets.bottom = inset
          }
        }
      }
    #endif
    func fitViewport(_ session: SessionView, cover: Bool) {
      let raw = cover ? view.bounds : view.safeAreaLayoutGuide.layoutFrame
      let area = keyboardAdjustedArea(raw)
      let idx = sessions.firstIndex(where: { $0 === session }) ?? 0
      #if NAV_CHROME && SCROLL
        if usesVisualViewport(session) {
          _ = session.resize(slot(idx, of: raw))
          insetRouteScrolls(session, above: area.maxY)
          return
        }
      #endif
      _ = session.resize(slot(idx, of: area))
    }
  #endif
  private func slot(_ index: Int, of area: CGRect) -> CGRect {
    CGRect(
      x: area.minX, y: area.minY + area.height * CGFloat(index) / CGFloat(count),
      width: area.width, height: area.height / CGFloat(count))
  }
  func open(_ location: String) {
    sessions.forEach { $0.open(location) }
    handled(location)
  }
  private func resized(_ changed: Bool) {
    #if OBSERVATION
      guard changed else { return }
      logEvent([
        "event": "resized", "contentSize": traitCollection.preferredContentSizeCategory.rawValue,
        "sessions": sessions.map { $0.observation() },
      ])
    #endif
  }
  private func handled(_ location: String) {
    #if OBSERVATION
      logEvent([
        "event": "handled", "location": location, "main": Thread.isMainThread,
        "sessions": sessions.map { s -> [String: Any] in
          let o = s.observation()
          let nodes = o["nodes"] as? [[String: Any]] ?? []
          return [
            "session": o["session"] ?? 0, "revision": o["revision"] ?? 0,
            "label": nodes.first?["text"] ?? "", "refusal": o["refusal"] ?? "",
          ]
        },
      ])
      #if NOTES && DEVELOPMENT && !RESIDENT
        if CommandLine.arguments.contains("--notes-suite") { return }
      #endif
      if argument("--tree") != nil {
        if argument("--navigation-walk") != nil && observer != nil { return }
        observer = FrameObserver(controller: self)
        observer?.start()
      }
      armLaunchMark()
    #endif
  }
}
#if !REFERENCE
  extension SessionView {
    @inline(__always)
    func rootAccessibility(_ content: () -> [Any]) -> [Any] {
      #if ALERTS
        if dialogues.coversAccessibility(of: dialogues.hostController()) { return [] }
      #endif
      return appendTabBarAccessibility(self, rootAccessibilityCore(content))
    }
    @inline(__always)
    private func rootAccessibilityCore(_ content: () -> [Any]) -> [Any] {
      #if NAVIGATION
        if !navigation.isEmpty, let snapshot {
          let bars =
            mountOrder(snapshot.all).compactMap { navigation[$0]?.navigationBar }
            + splitColumnNavs().map(\.navigationBar)
          return bars + content()
        }
      #endif
      return content()
    }
    #if !ACCESSIBILITY
      @inline(__always)
      func baseAccessibility(_ root: UInt32?, forAutomation: Bool) -> [Any] {
        guard let snapshot else { return [] }
        return snapshot.order.compactMap { id -> Any? in
          if let root {
            var at = Int64(id)
            while at >= 0 && at != Int64(root) { at = snapshot.parent(at) }
            if at < 0 { return nil }
          }
          if snapshot.role(id) == .none {
            #if TEST_IDENTIFIERS
              return identifiedContainer(id, forAutomation: forAutomation, children: { [] })?.first
            #else
              return nil
            #endif
          }
          if let view = views[id] { return view }
          guard let (parent, frame) = placement(id) else {
            return nil
          }
          #if NOTES && DEVELOPMENT && !RESIDENT
            let element = ComparedAccessibilityElement(id, parent: parent)
          #else
            let element = UIAccessibilityElement(accessibilityContainer: parent)
          #endif
          #if TEST_IDENTIFIERS
            element.accessibilityIdentifier = testIdentifier(id) ?? String(id)
          #else
            element.accessibilityIdentifier = String(id)
          #endif
          element.accessibilityLabel = snapshot.name(id)
          element.accessibilityTraits = snapshot.role(id).traits
          element.accessibilityFrameInContainerSpace =
            frame.origin.x.isFinite && frame.origin.y.isFinite && frame.size.width.isFinite
              && frame.size.height.isFinite ? frame : .zero
          return element
        }
      }
    #endif
  }
#endif
#if NAVIGATION || ALERTS
  final class SceneContent: UIView {
    weak var host: SessionView?
    #if APPEARANCE
      override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
        sceneHit(self, point, event)
      }
    #endif
    #if NAVIGATION
      override func layoutSubviews() {
        super.layoutSubviews()
        if let host { sceneContentDidLayoutHook(host, self) }
      }
      override func safeAreaInsetsDidChange() {
        super.safeAreaInsetsDidChange()
        if let host { sceneContentDidLayoutHook(host, self) }
      }
    #endif
    override var accessibilityElements: [Any]? {
      get {
        #if ALERTS
          if host?.dialogues.coversAccessibility(of: next as? UIViewController) == true {
            return []
          }
        #endif
        return host?.accessibleContent(UInt32(tag))
      }
      set { super.accessibilityElements = newValue }
    }
    #if TEST_IDENTIFIERS
      @available(iOS 17.0, *)
      override var automationElements: [Any]? {
        get {
          #if ALERTS
            if host?.dialogues.coversAccessibility(of: next as? UIViewController) == true {
              return []
            }
          #endif
          return host.map { automationList($0.accessibleContent(UInt32(tag), forAutomation: true)) }
        }
        set { super.automationElements = newValue }
      }
    #endif
  }
#endif

@inline(__always)
private func appSceneDelegate<T: UIResponder>(_ ordinary: T.Type) -> AnyClass { ordinary }
@inline(__always)
private func ensureSharedExactApp<T: UIResponder>(
  _: T, _ slot: inout UnsafeMutableRawPointer?
) -> UnsafeMutableRawPointer? { nil }
@inline(__always)
private func destroySharedExactApp<T: UIResponder>(_: T, _ slot: inout UnsafeMutableRawPointer?) {}
@inline(__always)
private func appendTabBarAccessibility<T: UIView>(_: T, _ base: [Any]) -> [Any] { base }
@inline(__always)
private func sceneContentDidLayoutHook<T: UIView>(_: T, _: UIView) {}
@inline(__always)
private func installIbexCarrier<S: UIViewController, V: UIView>(_: S, _: V) {}
