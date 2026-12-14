// ExactWebView: Apple (iOS UIKit + macOS AppKit) Swift 6 WKWebView adapter for `@exact/webview`
// (LLP 1209.003 D1/D2, LLP 1172.008.000 §3.1, LLP 1172.008 E2/E4/E9, LLP 1253.002).
// Uses WKWebsiteDataStore(forIdentifier:) scoped strictly to `(appId, partitionId)`,
// enforces a WKNavigationDelegate URL allowlist + optional async navigation-policy hook,
// supports sign-out clearPartition for `webview.partition.admin`, isolated WKContentWorld
// intrinsic height measurement (even with page JS disabled), and releases WKWebView + script
// handlers cleanly on destroy().

import Foundation
import WebKit

#if canImport(ExactModules)
  import ExactModules
#endif

#if canImport(UIKit)
  import UIKit
#elseif canImport(AppKit)
  import AppKit
#endif

public struct ExactWebViewPolicy: Sendable, Equatable {
  public let allowedOrigins: Set<String>
  public let allowHttpsOnly: Bool

  public init(allowedOrigins: Set<String>, allowHttpsOnly: Bool = true) {
    self.allowedOrigins = Set(allowedOrigins.map { $0.lowercased() })
    self.allowHttpsOnly = allowHttpsOnly
  }

  public func allows(url: URL) -> Bool {
    guard let scheme = url.scheme?.lowercased(), let host = url.host?.lowercased() else {
      return false
    }
    if allowHttpsOnly, scheme != "https" {
      return false
    }
    if scheme != "https" && scheme != "http" {
      return false
    }
    if url.user != nil || url.password != nil {
      return false
    }
    let origin: String
    if let port = url.port {
      origin = "\(scheme)://\(host):\(port)"
    } else {
      origin = "\(scheme)://\(host)"
    }
    return allowedOrigins.contains(origin)
  }
}

@MainActor
private func webConfiguration(scripts: Bool) -> WKWebViewConfiguration {
  let config = WKWebViewConfiguration()
  config.defaultWebpagePreferences.allowsContentJavaScript = scripts
  config.websiteDataStore = .nonPersistent()
  return config
}

/// Navigation delegate gating every main-frame and redirect navigation against the allowlist
/// and optional async engine policy decision (`LLP 1253.002` D2, fail-closed on nil/error).
@MainActor
public final class ExactWebViewNavigationGate: NSObject, WKNavigationDelegate {
  private let policy: ExactWebViewPolicy
  private var detached = false
  private var local = false
  private var initialRequest = true
  private var finished = false
  private var probe: UInt64 = 0

  convenience init(
    localPolicy: @escaping @MainActor () -> Bool, height: @escaping (Double) -> Void
  ) {
    self.init(
      policy: ExactWebViewPolicy(allowedOrigins: []), onContentHeight: height,
      asyncPolicyDecider: { _, _ in
        await Task.yield()
        return localPolicy()
      })
    local = true
  }

  private var onLoadCommit: ((String) -> Void)?
  private var onContentHeight: ((Double) -> Void)?
  private var asyncPolicyDecider: (@MainActor (URL, WKNavigationType) async -> Bool)?

  public init(
    policy: ExactWebViewPolicy,
    onLoadCommit: ((String) -> Void)? = nil,
    onContentHeight: ((Double) -> Void)? = nil,
    asyncPolicyDecider: (@MainActor (URL, WKNavigationType) async -> Bool)? = nil
  ) {
    self.policy = policy
    self.onLoadCommit = onLoadCommit
    self.onContentHeight = onContentHeight
    self.asyncPolicyDecider = asyncPolicyDecider
    super.init()
  }

  public func detach() {
    detached = true
    probe &+= 1
    onLoadCommit = nil
    onContentHeight = nil
    asyncPolicyDecider = nil
  }

  public func webView(
    _ webView: WKWebView,
    decidePolicyFor navigationAction: WKNavigationAction
  ) async -> WKNavigationActionPolicy {
    guard let url = navigationAction.request.url else {
      return .cancel
    }
    return await decision(
      url, navigationAction.navigationType,
      mainFrame: navigationAction.targetFrame?.isMainFrame == true)
  }

  func decision(_ url: URL, _ type: WKNavigationType, mainFrame: Bool) async
    -> WKNavigationActionPolicy
  {
    guard !detached else { return .cancel }
    if local {
      guard initialRequest, mainFrame, type == .other, url.absoluteString == "about:blank",
        let decider = asyncPolicyDecider
      else { return .cancel }
      initialRequest = false
      let allowed = await decider(url, type)
      return !detached && allowed ? .allow : .cancel
    }
    if !policy.allows(url: url) {
      return .cancel
    }
    if type == .linkActivated, let decider = asyncPolicyDecider {
      let allowed = await decider(url, type)
      return !detached && allowed ? .allow : .cancel
    }
    return .allow
  }

  public func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
    if let url = webView.url?.absoluteString {
      onLoadCommit?(url)
    }
  }

  public func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    finished = true
    measure(webView)
  }

  func invalidateMeasurement() {
    probe &+= 1
  }

  func measure(_ webView: WKWebView) {
    invalidateMeasurement()
    let stamp = probe
    guard finished, !detached, onContentHeight != nil else { return }
    let world = WKContentWorld.world(name: "exact.webview.measure")
    // The root scroll height includes the current viewport, so it cannot report a shrink.
    let expression =
      local
      ? """
      (() => {
        const body = document.body;
        if (!body) return 0;
        const style = getComputedStyle(body);
        return Math.max(1, Math.ceil(body.getBoundingClientRect().top + scrollY
          + Math.max(body.scrollHeight, body.offsetHeight) + (parseFloat(style.marginBottom) || 0)));
      })()
      """
      : "Math.max(document.documentElement?.scrollHeight || 0, document.body?.scrollHeight || 0)"
    webView.evaluateJavaScript(expression, in: nil, in: world) { [weak self] result in
      guard case .success(let value) = result, let num = value as? NSNumber else { return }
      let height = num.doubleValue
      guard height.isFinite, height > 0 else { return }
      Task { @MainActor [weak self] in
        guard let self, self.probe == stamp, !self.detached else { return }
        self.onContentHeight?(height)
      }
    }
  }
}

#if canImport(ExactModules)
  /// Session-scoped iOS WKWebView host conforming directly to the schema-generated
  /// `ExactWebviewEmbedSlice` protocol and `ExactNativeView`. Holds zero global state (P12).
  public final class ExactWebViewInstance: ExactWebviewEmbedSlice, ExactNativeView,
    @unchecked Sendable
  {
    public let packageId = "@exact/webview"
    public let sliceName = "embed"

    private let lock = NSLock()
    private let appId: String
    private let sessionId: UInt64
    private let generation: UInt64
    private let policy: ExactWebViewPolicy
    private let partitionIndex: ExactPartitionIndex
    private var snapshotSize: MeasuredSize
    private var destroyed = false

    @MainActor private var webView: WKWebView?
    @MainActor private var navGate: ExactWebViewNavigationGate?
    @MainActor private var scriptHandlerNames: [String] = []

    public init(
      appId: String,
      sessionId: UInt64,
      generation: UInt64,
      policy: ExactWebViewPolicy,
      initialSize: MeasuredSize = MeasuredSize(width: 320, height: 480),
      partitionIndex: UserDefaults = .standard
    ) {
      self.appId = appId
      self.sessionId = sessionId
      self.generation = generation
      self.policy = policy
      self.partitionIndex = ExactPartitionIndex(appId: appId, defaults: partitionIndex)
      self.snapshotSize = initialSize
    }

    /// Snapshot-only synchronous measurement; never acquires a door reservation (LLP 1172.008 E2).
    public func measure(maxWidth: Double, maxHeight: Double) -> MeasuredSize {
      lock.withLock {
        MeasuredSize(
          width: min(snapshotSize.width, maxWidth),
          height: min(snapshotSize.height, maxHeight)
        )
      }
    }

    @MainActor
    public func mount(
      partitionId: String?,
      hasAttachGrant: Bool,
      initialUrl: URL,
      allowsContentJavaScript: Bool = true,
      onLoadCommit: ((String) -> Void)? = nil,
      onContentHeight: ((Double) -> Void)? = nil,
      asyncPolicyDecider: (@MainActor (URL, WKNavigationType) async -> Bool)? = nil
    ) throws -> WKWebView {
      let isDead: Bool = lock.withLock { destroyed }
      if isDead {
        throw ModuleCallError.cancelled(requestId: 0)
      }
      // One instance hosts one view: a second mount would orphan the first, which `destroy`
      // could then no longer reach.
      guard webView == nil else {
        throw ModuleCallError.custom(
          code: "AlreadyMounted",
          message: "this WebView instance is mounted; destroy it before mounting another"
        )
      }
      guard policy.allows(url: initialUrl) else {
        throw ModuleCallError.invalidArgument(
          field: "src",
          detail: "URL origin is outside the WebView navigation allowlist"
        )
      }

      let config = webConfiguration(scripts: allowsContentJavaScript)
      if let partitionId {
        guard hasAttachGrant else {
          throw ModuleCallError.grantDenied(capability: "webview.partition.attach")
        }
        let uuid = try exactPartitionUUID(appId: appId, partitionId: partitionId)
        config.websiteDataStore = WKWebsiteDataStore(forIdentifier: uuid)
        // Recorded once the store exists, so the partitioned slice lists it after relaunch.
        partitionIndex.record(partitionId)
      }

      let gate = ExactWebViewNavigationGate(
        policy: policy,
        onLoadCommit: onLoadCommit,
        onContentHeight: { [weak self] h in
          self?.recordIntrinsicHeight(h)
          onContentHeight?(h)
        },
        asyncPolicyDecider: asyncPolicyDecider
      )
      let view = WKWebView(frame: .zero, configuration: config)
      view.navigationDelegate = gate
      view.load(URLRequest(url: initialUrl))

      self.navGate = gate
      self.webView = view
      return view
    }

    /// Update the synchronous snapshot height after isolated WKContentWorld measurement (`LLP 1253.002` D3).
    public func recordIntrinsicHeight(_ height: Double) {
      guard height.isFinite && height > 0 else { return }
      lock.withLock {
        snapshotSize = MeasuredSize(width: snapshotSize.width, height: height)
      }
    }

    @MainActor
    public func apply(command: ViewCommandEnvelope) throws {
      let isDead: Bool = lock.withLock { destroyed }
      if isDead {
        throw ModuleCallError.cancelled(requestId: command.commandSeq)
      }
      guard webView != nil else {
        throw ModuleCallError.custom(
          code: "NotMounted",
          message: "mount WebView before applying view command \(command.commandName)"
        )
      }
      switch command.commandName {
      case "navigate", "postMessage":
        // ViewCommandEnvelope carries no typed command payload on Swift yet; refuse rather than
        // silently succeeding as a no-op (LLP 1172.008 E7). Callers must invoke `navigate(to:)`
        // directly until typed command payloads are carried in ViewCommandEnvelope.
        throw ModuleCallError.declaredRefusal(
          reason:
            "WebView command `\(command.commandName)` requires typed arguments; use `navigate(to:)` directly"
        )
      default:
        throw ModuleCallError.invalidArgument(
          field: "commandName",
          detail: "unsupported WebView command \(command.commandName)"
        )
      }
    }

    @MainActor
    public func navigate(to url: URL) throws {
      let isDead: Bool = lock.withLock { destroyed }
      if isDead {
        throw ModuleCallError.cancelled(requestId: 0)
      }
      guard policy.allows(url: url) else {
        throw ModuleCallError.invalidArgument(
          field: "url",
          detail: "navigation target origin is outside allowlist"
        )
      }
      webView?.load(URLRequest(url: url))
    }

    /// Protocol-required session teardown hopping to MainActor only for WKWebView cleanup.
    public func destroy(sessionId: UInt64) async {
      guard sessionId == self.sessionId else { return }
      await MainActor.run {
        self.destroy()
      }
    }

    /// Releases the WKWebView, removes all script message handlers, and detaches delegates.
    @MainActor
    public func destroy() {
      lock.withLock {
        destroyed = true
      }
      if let view = webView {
        view.stopLoading()
        view.navigationDelegate = nil
        for name in scriptHandlerNames {
          view.configuration.userContentController.removeScriptMessageHandler(forName: name)
        }
        view.configuration.userContentController.removeAllScriptMessageHandlers()
        view.removeFromSuperview()
      }
      scriptHandlerNames.removeAll()
      navGate?.detach()
      navGate = nil
      webView = nil
    }
  }
#endif

#if canImport(AppKit) && !canImport(UIKit)
  /// A single script-free document. The host resolves its declaration in the live session.
  @MainActor
  final class ExactWebViewReader: NSView {
    nonisolated static func decode(_ source: String) -> String? {
      guard let comma = source.firstIndex(of: ",") else { return nil }
      let header = source[..<comma].lowercased()
      let encoded = source[source.index(after: comma)...]
      switch header {
      case "data:text/html", "data:text/html;charset=utf-8":
        return String(encoded).removingPercentEncoding
      case "data:text/html;base64", "data:text/html;charset=utf-8;base64":
        guard let bytes = Data(base64Encoded: String(encoded)) else { return nil }
        return String(data: bytes, encoding: .utf8)
      default:
        return nil
      }
    }

    private struct Document: Equatable {
      let session: UInt64
      let node: UInt32
      let generation: UInt32
      let resource: UInt32
      let source: String

      static func == (lhs: Document, rhs: Document) -> Bool {
        lhs.session == rhs.session && lhs.node == rhs.node
          && lhs.generation == rhs.generation && lhs.resource == rhs.resource
          && lhs.source.utf8.elementsEqual(rhs.source.utf8)
      }
    }

    private var current: Document?
    private var width: Float = 0
    private var height: Float?
    private var gate: ExactWebViewNavigationGate?
    private var content: WKWebView?
    private var refusal: NSTextField?

    // A full engine queue can defer a height. Only retry the latest measurement
    // of the same document, even if its replacement has the same dimensions.
    private var retry: Task<Void, Never>?

    private func report(_ next: Float, _ send: @escaping @MainActor (Float, Float) -> Bool) {
      retry?.cancel()
      height = next
      let measuredWidth = width
      guard !send(measuredWidth, next) else { return }
      retry = Task { @MainActor in
        while !Task.isCancelled {
          do { try await Task.sleep(nanoseconds: 1_000_000) } catch { return }
          if Task.isCancelled || send(measuredWidth, next) { return }
        }
      }
    }

    private func measureRefusal(
      _ label: NSTextField, _ resized: @escaping @MainActor (Float, Float) -> Bool
    ) {
      // A width change can arrive mid-apply. Publish on the next turn and
      // discard the measurement if another document took this frame.
      Task { @MainActor [weak self, weak label] in
        guard let self, let label, self.refusal === label, self.width > 0,
          let cell = label.cell
        else { return }
        let rect = NSRect(x: 0, y: 0, width: CGFloat(self.width), height: .greatestFiniteMagnitude)
        let next = Float(ceil(cell.cellSize(forBounds: rect).height))
        guard next.isFinite, next > 0, next != self.height else { return }
        self.report(next, resized)
      }
    }

    private func refuse(_ resized: @escaping @MainActor (Float, Float) -> Bool) {
      gate?.detach()
      let label = NSTextField(
        wrappingLabelWithString:
          "Unable to display this document. Use a local HTML file or UTF-8 HTML data.")
      label.frame = bounds
      label.autoresizingMask = [.width, .height]
      refusal = label
      addSubview(label)
      measureRefusal(label, resized)
    }

    private var pending: Task<Void, Never>?
    private var measureAfterLayout = false

    override func viewDidMoveToSuperview() {
      super.viewDidMoveToSuperview()
      guard superview == nil else { return }
      // Reparenting briefly removes a live frame within the same apply turn.
      Task { @MainActor [weak self] in
        guard let self, self.superview == nil else { return }
        self.detach()
      }
    }

    override func layout() {
      super.layout()
      guard let content else { return }
      if content.frame != bounds { content.frame = bounds }
      if measureAfterLayout {
        measureAfterLayout = false
        gate?.measure(content)
      }
    }

    func detach() {
      retry?.cancel()
      retry = nil
      measureAfterLayout = false
      pending?.cancel()
      pending = nil
      current = nil
      height = nil
      gate?.detach()
      content?.stopLoading()
      refusal?.removeFromSuperview()
      refusal = nil
      content?.removeFromSuperview()
      content = nil
      gate = nil
    }

    func present(
      session: UInt64, node: UInt32, generation: UInt32, document: UInt32, source: String,
      width: Float,
      policy: @escaping @MainActor () -> Bool,
      resized: @escaping @MainActor (Float, Float) -> Bool, csp: String, rules: String
    ) {
      let key = Document(
        session: session, node: node, generation: generation, resource: document, source: source)
      guard current != key else {
        if self.width != width {
          retry?.cancel()
          self.width = width
          height = nil
          if let refusal {
            measureRefusal(refusal, resized)
            return
          }
          gate?.invalidateMeasurement()
          measureAfterLayout = true
          needsLayout = true
        }
        return
      }
      detach()
      self.width = width
      current = key
      let gate = ExactWebViewNavigationGate(localPolicy: policy) { [weak self] measured in
        guard let self, self.current == key, self.width > 0, policy() else { return }
        let next = Float(measured)
        guard next.isFinite, next != self.height else { return }
        self.report(next, resized)
      }
      self.gate = gate
      pending = Task { @MainActor [weak self] in
        // Only a literal file declaration has a resource at this index. Never resolve
        // a path from the guest, even when a computed source looks like a file URL.
        let url = Bundle.main.url(
          forResource: String(document), withExtension: "html", subdirectory: "WebViews")
        let body = await Task.detached {
          if let url { return try? String(contentsOf: url, encoding: .utf8) }
          return ExactWebViewReader.decode(source)
        }.value
        guard !Task.isCancelled, self?.gate === gate, policy() else { return }
        guard let body else {
          self?.refuse(resized)
          return
        }
        do {
          let list = try await WKContentRuleListStore.default().compileContentRuleList(
            forIdentifier: "exact.webview.reader", encodedContentRuleList: rules)
          guard let self, !Task.isCancelled, self.gate === gate, policy() else { return }
          guard let list else {
            self.refuse(resized)
            return
          }
          let config = webConfiguration(scripts: false)
          config.userContentController.add(list)
          let view = WKWebView(frame: self.bounds, configuration: config)
          view.navigationDelegate = gate
          self.content = view
          self.addSubview(view)
          let policyMeta = "<meta http-equiv=\"Content-Security-Policy\" content=\"\(csp)\">"
          view.loadHTMLString("<!doctype html>" + policyMeta + body, baseURL: nil)
        } catch {
          // No guest bytes enter WebKit when the content blocker is unavailable.
          if let self, self.gate === gate { self.refuse(resized) }
        }
      }
    }
  }
#endif
