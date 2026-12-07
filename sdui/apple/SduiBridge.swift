// Opt-in Apple UIKit host bridge for Exact SDUI (`X3RS` + `X3WD` + Tier 2b artifact sheets).
// Linked only into apps declaring `<remote-surface>` or `<widget-surface>` (`P9`: 0 B on `hello`).
import ExactVectors
import Foundation
import UIKit
import WebKit

private final class ArtifactJailNavigationDelegate: NSObject, WKNavigationDelegate {
  var onProcessTerminated: (() -> Void)?

  func webView(
    _ webView: WKWebView,
    decidePolicyFor navigationAction: WKNavigationAction,
    decisionHandler: @escaping (WKNavigationActionPolicy) -> Void
  ) {
    if navigationAction.navigationType == .other,
      navigationAction.request.url?.absoluteString == "about:blank"
    {
      decisionHandler(.allow)
    } else {
      decisionHandler(.cancel)
    }
  }

  func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
    onProcessTerminated?()
  }
}

private final class ArtifactScriptMessageHandler: NSObject, WKScriptMessageHandler {
  var onEvent: ((String) -> Void)?

  func userContentController(
    _ userContentController: WKUserContentController,
    didReceive message: WKScriptMessage
  ) {
    guard message.name == ExactSduiSessionBridge.artifactBridgeName else { return }
    guard message.frameInfo.isMainFrame else { return }
    guard let body = message.body as? String,
      body.utf8.count <= ExactSduiSessionBridge.maxArtifactEventBytes
    else { return }
    onEvent?(body)
  }
}

/// Session-owned Swift bridge wrapping `ExactSduiHost` (`P12`: zero global mutable state).
public final class ExactSduiSessionBridge {
  fileprivate static let artifactBridgeName = "exactArtifactBridge"
  fileprivate static let maxArtifactEventBytes = 4096
  private static let artifactRuleListId = "exact-sdui-artifact-jail"
  private static let artifactContentWorld = WKContentWorld.world(name: "exact-sdui-artifact")
  private static let artifactBlockRules =
    #"[{"trigger":{"url-filter":".*"},"action":{"type":"block"}}]"#
  private static let artifactCsp =
    "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; "
    + "img-src data:image/png data:image/jpeg data:image/webp data:image/gif; "
    + "font-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; "
    + "base-uri 'none'; form-action 'none'"

  private var raw: OpaquePointer?
  private let jailNavDelegate = ArtifactJailNavigationDelegate()
  private var scriptMessageHandler: ArtifactScriptMessageHandler?
  private weak var activeWebView: WKWebView?
  private weak var activeSheet: UIViewController?

  public init(sessionId: UInt64, envelopeDigest: UInt64, viewportHeight: CGFloat) {
    self.raw = exact_sdui_host_create(sessionId, envelopeDigest, Float(viewportHeight))
  }

  deinit {
    detachArtifactWebView()
    if let raw { exact_sdui_host_destroy(raw) }
  }

  public func registerComponent(_ name: String) -> Int32 {
    guard let raw else { return -1 }
    return withUtf8Bytes(name) { ptr, count in
      exact_sdui_register_component(raw, ptr, count)
    }
  }

  public func registerAction(_ name: String) -> Int32 {
    guard let raw else { return -1 }
    return withUtf8Bytes(name) { ptr, count in
      exact_sdui_register_action(raw, ptr, count)
    }
  }

  public func mountSandboxedWidget(
    arenaId: UInt32,
    messageId: UInt64,
    widgetHash: UInt64,
    frame: Data,
    fallback: String
  ) -> Int32 {
    guard let raw else { return -1 }
    return frame.withUnsafeBytes { frameBuf in
      let fPtr = frameBuf.bindMemory(to: UInt8.self).baseAddress
      return withUtf8Bytes(fallback) { fbPtr, fbLen in
        exact_sdui_mount_x3wd_widget(
          raw, arenaId, messageId, widgetHash, fPtr, frame.count, fbPtr, fbLen
        )
      }
    }
  }

  public func setWidgetNumberCell(arenaId: UInt32, cellIndex: UInt16, value: Double) -> Int32 {
    guard let raw else { return -1 }
    return exact_sdui_widget_set_number_cell(raw, arenaId, cellIndex, value)
  }

  public func setWidgetBoolCell(arenaId: UInt32, cellIndex: UInt16, value: Bool) -> Int32 {
    guard let raw else { return -1 }
    return exact_sdui_widget_set_bool_cell(raw, arenaId, cellIndex, value)
  }

  public func setWidgetStringCell(arenaId: UInt32, cellIndex: UInt16, value: String) -> Int32 {
    guard let raw else { return -1 }
    return withUtf8Bytes(value) { ptr, count in
      exact_sdui_widget_set_string_cell(raw, arenaId, cellIndex, ptr, count)
    }
  }

  public func pressWidgetNode(arenaId: UInt32, nodeIndex: UInt32, userGesture: Bool) -> Int32 {
    guard let raw else { return -1 }
    return exact_sdui_widget_press_node(raw, arenaId, nodeIndex, userGesture)
  }

  public func deliverRemoteFrame(arenaId: UInt32, streamId: UInt64, frame: Data) -> Int32 {
    guard let raw else { return -1 }
    return frame.withUnsafeBytes { buf in
      let ptr = buf.bindMemory(to: UInt8.self).baseAddress
      return exact_sdui_deliver_x3rs_frame(raw, arenaId, streamId, ptr, frame.count)
    }
  }

  public func deliverRemoteStream(arenaId: UInt32, streamId: UInt64, stream: Data) -> Int32 {
    guard let raw else { return -1 }
    return stream.withUnsafeBytes { buf in
      let ptr = buf.bindMemory(to: UInt8.self).baseAddress
      return exact_sdui_deliver_x3rs_stream(raw, arenaId, streamId, ptr, stream.count)
    }
  }

  public func setRemoteIslandNumber(
    arenaId: UInt32,
    component: String,
    slot: String,
    key: String,
    value: Double
  ) -> Int32 {
    guard let raw else { return -1 }
    return withUtf8Bytes(component) { cPtr, cLen in
      withUtf8Bytes(slot) { sPtr, sLen in
        withUtf8Bytes(key) { kPtr, kLen in
          exact_sdui_remote_set_island_number(
            raw, arenaId, cPtr, cLen, sPtr, sLen, kPtr, kLen, value
          )
        }
      }
    }
  }

  public func getRemoteIslandNumber(
    arenaId: UInt32,
    component: String,
    slot: String,
    key: String
  ) -> Double? {
    guard let raw else { return nil }
    var value: Double = 0
    let rc = withUtf8Bytes(component) { cPtr, cLen in
      withUtf8Bytes(slot) { sPtr, sLen in
        withUtf8Bytes(key) { kPtr, kLen in
          exact_sdui_remote_get_island_number(
            raw, arenaId, cPtr, cLen, sPtr, sLen, kPtr, kLen, &value
          )
        }
      }
    }
    return rc == 0 ? value : nil
  }

  public func lowerChartVector(
    arenaId: UInt32,
    chartIndex: UInt32,
    size: CGSize
  ) throws -> VectorRecord {
    guard let raw else { throw VectorRecordError.truncated }
    let cap = 65_536
    var out = Data(count: cap)
    var written = 0
    let rc = out.withUnsafeMutableBytes { buf in
      let ptr = buf.bindMemory(to: UInt8.self).baseAddress
      return exact_sdui_widget_lower_chart(
        raw, arenaId, chartIndex, Float(size.width), Float(size.height), ptr, cap, &written
      )
    }
    guard rc == 0 else { throw VectorRecordError.budgetExceeded }
    return try VectorRecord.decodeRuntime(out.prefix(written))
  }

  public func copyLastTextsJson() -> Data? {
    guard let raw else { return nil }
    return copyJsonBuffer { ptr, cap, outLen in
      exact_sdui_copy_last_texts_json(raw, ptr, cap, outLen)
    }
  }

  public func copyProjectedTexts() -> [String] {
    guard let data = copyLastTextsJson(),
      let list = try? JSONSerialization.jsonObject(with: data) as? [String]
    else { return [] }
    return list
  }

  public func copyProjectedSceneJson() -> Data? {
    guard let raw else { return nil }
    return copyJsonBuffer { ptr, cap, outLen in
      exact_sdui_copy_projected_scene_json(raw, ptr, cap, outLen)
    }
  }

  public func copyArenaProjectedSceneJson(arenaId: UInt32) -> Data? {
    guard let raw else { return nil }
    return copyJsonBuffer { ptr, cap, outLen in
      exact_sdui_copy_arena_projected_scene_json(raw, arenaId, ptr, cap, outLen)
    }
  }

  public func copyArenaProjectedSceneBin(arenaId: UInt32, sinceRevision: UInt32 = 0) -> Data? {
    guard let raw else { return nil }
    return copyJsonBuffer { ptr, cap, outLen in
      exact_sdui_copy_arena_projected_scene_bin(raw, arenaId, sinceRevision, ptr, cap, outLen)
    }
  }

  /// Present one ephemeral jailed `WKWebView` inside a `.medium()` / `.large()` detent sheet
  /// (`LLP 1020` §1–§2, `LLP 1210.000` D7). Never mounts live WebViews inside recycled chat rows.
  public func presentArtifactSheet(
    from presenter: UIViewController,
    artifactId: String,
    html: String,
    largeDetent: Bool = false,
    onWidgetEvent: ((String) -> Void)? = nil
  ) {
    guard let raw else { return }
    dismissArtifactSheet()
    _ = withUtf8Bytes(artifactId) { ptr, count in
      exact_sdui_open_artifact_sheet(raw, ptr, count, largeDetent)
    }
    let config = WKWebViewConfiguration()
    config.websiteDataStore = .nonPersistent()
    config.allowsInlineMediaPlayback = false
    config.mediaTypesRequiringUserActionForPlayback = .all
    config.preferences.javaScriptCanOpenWindowsAutomatically = false

    let handler = ArtifactScriptMessageHandler()
    handler.onEvent = onWidgetEvent
    scriptMessageHandler = handler
    config.userContentController.add(
      handler,
      contentWorld: Self.artifactContentWorld,
      name: Self.artifactBridgeName
    )

    let webView = WKWebView(frame: .zero, configuration: config)
    webView.navigationDelegate = jailNavDelegate
    webView.allowsLinkPreview = false
    activeWebView = webView

    let sheet = UIViewController()
    sheet.view = webView
    sheet.modalPresentationStyle = .pageSheet
    if let presentation = sheet.sheetPresentationController {
      presentation.detents = [.medium(), .large()]
      presentation.selectedDetentIdentifier = largeDetent ? .large : .medium
      presentation.prefersGrabberVisible = true
    }
    jailNavDelegate.onProcessTerminated = { [weak self, weak sheet] in
      guard let self, let sheet else { return }
      self.quarantineSheet(sheet, message: "Artifact renderer stopped; preview quarantined.")
    }
    activeSheet = sheet
    presenter.present(sheet, animated: true)

    let jailedHtml = Self.injectCspMeta(into: html)
    WKContentRuleListStore.default().compileContentRuleList(
      forIdentifier: Self.artifactRuleListId,
      encodedContentRuleList: Self.artifactBlockRules
    ) { [weak self, weak webView, weak sheet] ruleList, _ in
      guard let self, let webView, let sheet, self.activeWebView === webView else { return }
      guard let ruleList else {
        self.quarantineSheet(sheet, message: "Artifact network jail unavailable.")
        return
      }
      webView.configuration.userContentController.add(ruleList)
      webView.loadHTMLString(jailedHtml, baseURL: nil)
    }
  }

  public func dismissArtifactSheet() {
    detachArtifactWebView()
    activeSheet?.dismiss(animated: true)
    activeSheet = nil
    if let raw {
      _ = exact_sdui_dismiss_artifact_sheet(raw)
    }
  }

  private func detachArtifactWebView() {
    if let controller = activeWebView?.configuration.userContentController {
      controller.removeScriptMessageHandler(
        forName: Self.artifactBridgeName,
        contentWorld: Self.artifactContentWorld
      )
      controller.removeAllContentRuleLists()
    }
    activeWebView?.navigationDelegate = nil
    activeWebView = nil
    scriptMessageHandler = nil
    jailNavDelegate.onProcessTerminated = nil
  }

  private func quarantineSheet(_ sheet: UIViewController, message: String) {
    detachArtifactWebView()
    let label = UILabel()
    label.text = message
    label.textAlignment = .center
    label.numberOfLines = 0
    label.backgroundColor = .systemBackground
    sheet.view = label
    if let raw {
      _ = exact_sdui_dismiss_artifact_sheet(raw)
    }
  }

  private static func injectCspMeta(into html: String) -> String {
    let meta = #"<meta http-equiv="Content-Security-Policy" content="\#(artifactCsp)">"#
    if let range = html.range(of: "<head>", options: .caseInsensitive) {
      var patched = html
      patched.insert(contentsOf: meta, at: range.upperBound)
      return patched
    }
    return "<!doctype html><head>\(meta)</head><body>\(html)</body>"
  }

  private func copyJsonBuffer(
    _ copy: (UnsafeMutablePointer<UInt8>?, Int, UnsafeMutablePointer<Int>?) -> Int32
  ) -> Data? {
    var written = 0
    let probe = copy(nil, 0, &written)
    if probe == 0 && written == 0 {
      return Data()
    }
    guard (probe == 0 || probe == -5) && written > 0 else { return nil }
    var out = Data(count: written)
    var actual = 0
    let rc = out.withUnsafeMutableBytes { buf in
      let ptr = buf.bindMemory(to: UInt8.self).baseAddress
      return copy(ptr, written, &actual)
    }
    guard rc == 0 else { return nil }
    return out.prefix(actual)
  }

  private func withUtf8Bytes<R>(
    _ s: String,
    _ body: (UnsafePointer<UInt8>?, Int) -> R
  ) -> R {
    s.utf8CString.withUnsafeBufferPointer { buf in
      let count = max(0, buf.count - 1)
      return buf.baseAddress!.withMemoryRebound(to: UInt8.self, capacity: count) { ptr in
        body(ptr, count)
      }
    }
  }
}
