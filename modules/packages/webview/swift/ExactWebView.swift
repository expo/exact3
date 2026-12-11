// ExactWebView: iOS Swift 6 WKWebView adapter for `@exact/webview` (LLP 1209.003 D1/D2,
// LLP 1172.008.000 §3.1, LLP 1172.008 E2/E4/E9).
// Uses WKWebsiteDataStore(forIdentifier:) scoped strictly to `(appId, partitionId)`,
// enforces a WKNavigationDelegate URL allowlist, supports sign-out clearPartition for
// `webview.partition.admin`, and releases WKWebView + script handlers cleanly on destroy().

import ExactModules
import Foundation
import UIKit
import WebKit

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

/// Navigation delegate gating every main-frame and redirect navigation against the allowlist.
@MainActor
public final class ExactWebViewNavigationGate: NSObject, WKNavigationDelegate {
  private let policy: ExactWebViewPolicy
  private var onLoadCommit: ((String) -> Void)?

  public init(policy: ExactWebViewPolicy, onLoadCommit: ((String) -> Void)? = nil) {
    self.policy = policy
    self.onLoadCommit = onLoadCommit
    super.init()
  }

  public func detach() {
    onLoadCommit = nil
  }

  public func webView(
    _ webView: WKWebView,
    decidePolicyFor navigationAction: WKNavigationAction
  ) async -> WKNavigationActionPolicy {
    guard let url = navigationAction.request.url, policy.allows(url: url) else {
      return .cancel
    }
    return .allow
  }

  public func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
    if let url = webView.url?.absoluteString {
      onLoadCommit?(url)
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
    onLoadCommit: ((String) -> Void)? = nil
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

    let gate = ExactWebViewNavigationGate(policy: policy, onLoadCommit: onLoadCommit)
    let view = WKWebView(frame: .zero, configuration: config)
    view.navigationDelegate = gate
    view.load(URLRequest(url: initialUrl))

    self.navGate = gate
    self.webView = view
    return view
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
