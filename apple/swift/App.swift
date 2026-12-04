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
  // A launch by URL carries it here, never to scene(_:openURLContexts:).
  func scene(
    _ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions
  ) {
    let url = options.urlContexts.first.map { normalizedLaunchURL($0.url.absoluteString) }
    #if OBSERVATION
      logEvent(["event": "entry", "via": "willConnectTo", "url": url ?? ""])
    #endif
    guard let scene = scene as? UIWindowScene else { return }
    let controller = ScreenController()
    controller.location = url ?? argument("--url") ?? "exact3:///"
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
    didConnectWindow()
  }
  func scene(_ scene: UIScene, openURLContexts contexts: Set<UIOpenURLContext>) {
    guard let url = contexts.first?.url else { return }
    #if OBSERVATION
      logEvent([
        "event": "entry", "via": "openURLContexts", "url": url.absoluteString,
        "connected": window != nil,
      ])
    #endif
    (window?.rootViewController as? ScreenController)?.open(
      normalizedLaunchURL(url.absoluteString))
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
@inline(__always)
private func normalizedLaunchURL(_ raw: String) -> String {
  if raw == "exact3://" { return "exact3:///" }
  if raw.hasPrefix("exact3://?") || raw.hasPrefix("exact3://#") {
    return "exact3:///" + raw.dropFirst("exact3://".count)
  }
  return raw
}

func argument(_ name: String) -> String? {
  guard let index = CommandLine.arguments.firstIndex(of: name),
    index + 1 < CommandLine.arguments.count
  else { return nil }
  return CommandLine.arguments[index + 1]
}
final class ScreenController: LaunchScreen {
  var location = "exact3:///"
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
  }
  override func viewDidLayoutSubviews() {
    super.viewDidLayoutSubviews()
    let area = view.safeAreaLayoutGuide.layoutFrame
    guard area.width > 0 && area.height > 0 else { return }
    // Every later layout carries the platform's size, safe area and text size to the sessions.
    guard sessions.isEmpty else {
      #if VIEWPORT
        sessions.forEach { fitViewport($0, cover: $0.viewportCover) }
        return
      #else
        return resized(
          sessions.map { $0.resize(slot(Int($0.identity) - 1, of: area)) }.contains(true))
      #endif
    }
    count = CommandLine.arguments.contains("--two") ? 2 : 1
    for i in 0..<count {
      let session = SessionView(
        frame: slot(i, of: area), identity: UInt64(i + 1), openAtCreation: false)
      sessions.append(session)
      #if ACCEPTANCE
        session.prepareAcceptanceTraitsOnMount()
      #endif
      view.addSubview(session)
      installAppTransport(self, session)
      #if !RESIDENT
        session.open(location, launching: true)
      #endif
    }
    #if RESIDENT
      if let first = sessions.first, first.session != nil, let path = argument("--host-socket") {
        do { listener = try ResidentListener(first, path) } catch {
          first.refuse(String(describing: error))
        }
      } else if let first = sessions.first, CommandLine.arguments.contains("--interactive") {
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
  // A text size change asks for a layout, which resizes the sessions.
  override func traitCollectionDidChange(_ previous: UITraitCollection?) {
    super.traitCollectionDidChange(previous)
    if previous?.preferredContentSizeCategory != traitCollection.preferredContentSizeCategory {
      view.setNeedsLayout()
    }
  }
  #if VIEWPORT
    func fitViewport(_ session: SessionView, cover: Bool) {
      let area = cover ? view.bounds : view.safeAreaLayoutGuide.layoutFrame
      _ = session.resize(slot(Int(session.identity) - 1, of: area))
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
  extension SceneDelegate {
    // ActivePrewarm=1 is set during iOS prewarmed launches (LLP 1203 D2).
    // Background/foreground lifecycle delegates enter through generated Links.swift
    // only when an app selects a native package, keeping unused apps at zero bytes (P9).
    var isActivePrewarm: Bool {
      ProcessInfo.processInfo.environment["ActivePrewarm"] == "1"
    }
    @inline(__always)
    func didConnectWindow() {
      handleNativeLifecycleConnect(isActivePrewarm: isActivePrewarm)
    }
  }
  extension SessionView {
    @inline(__always)
    func rootAccessibility(_ content: () -> [Any]) -> [Any] {
      #if ALERTS
        if dialogues.coversAccessibility(of: dialogues.hostController()) { return [] }
      #endif
      #if NAVIGATION
        if !navigation.isEmpty, let snapshot {
          let bars = mountOrder(snapshot.all).compactMap { navigation[$0]?.navigationBar }
          return seeded("back-reads-last") ? content() + bars : bars + content()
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
          guard !seeded("drops-viewless-accessibility"), let (parent, frame) = placement(id) else {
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
          element.accessibilityFrameInContainerSpace = frame
          return element
        }
      }
    #endif
  }
#else
  extension SceneDelegate {
    @inline(__always)
    func didConnectWindow() {}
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
