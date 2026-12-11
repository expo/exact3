// ExactWebView: Apple (iOS UIKit + macOS AppKit) Swift 6 WKWebView adapter for `@exact/webview`
// (LLP 1209.003 D1/D2, LLP 1172.008.000 §3.1, LLP 1172.008 E2/E4/E9, LLP 1253.002).
// Uses WKWebsiteDataStore(forIdentifier:) scoped strictly to `(appId, partitionId)`,
// enforces a WKNavigationDelegate URL allowlist + optional async navigation-policy hook,
// supports sign-out clearPartition for `webview.partition.admin`, isolated WKContentWorld
// intrinsic height measurement (even with page JS disabled), and releases WKWebView + script
// handlers cleanly on destroy().

import ExactModules
import Foundation
import WebKit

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

/// Navigation delegate gating every main-frame and redirect navigation against the allowlist
/// and optional async engine policy decision (`LLP 1253.002` D2, fail-closed on nil/error).
@MainActor
public final class ExactWebViewNavigationGate: NSObject, WKNavigationDelegate {
  private let policy: ExactWebViewPolicy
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
    if !policy.allows(url: url) {
      return .cancel
    }
    if navigationAction.navigationType == .linkActivated, let decider = asyncPolicyDecider {
      let allowed = await decider(url, navigationAction.navigationType)
      return allowed ? .allow : .cancel
    }
    return .allow
  }

  public func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
    if let url = webView.url?.absoluteString {
      onLoadCommit?(url)
    }
  }

  public func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    guard let onContentHeight else { return }
    // Measure document scrollHeight inside an isolated WKContentWorld so page JavaScript
    // remains completely disabled (`allowsContentJavaScript = false`, `LLP 1253.002` D3).
    let world = WKContentWorld.world(name: "exact.webview.measure")
    webView.evaluateJavaScript(
      "Math.max(document.documentElement ? document.documentElement.scrollHeight : 0, document.body ? document.body.scrollHeight : 0)",
      in: nil,
      in: world
    ) { result in
      if case .success(let value) = result, let num = value as? NSNumber {
        let h = num.doubleValue
        if h.isFinite && h > 0 {
          Task { @MainActor in
            onContentHeight(h)
          }
        }
      }
    }
  }
}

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

    let config = WKWebViewConfiguration()
    config.defaultWebpagePreferences.allowsContentJavaScript = allowsContentJavaScript
    if let partitionId {
      guard hasAttachGrant else {
        throw ModuleCallError.grantDenied(capability: "webview.partition.attach")
      }
      let uuid = try exactPartitionUUID(appId: appId, partitionId: partitionId)
      config.websiteDataStore = WKWebsiteDataStore(forIdentifier: uuid)
      // Recorded once the store exists, so the partitioned slice lists it after relaunch.
      partitionIndex.record(partitionId)
    } else {
      config.websiteDataStore = .nonPersistent()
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
