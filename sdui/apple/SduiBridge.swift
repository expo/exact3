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

public struct ExactSduiRemoteCursor: Equatable {
  public let hasSkeleton: Bool
  public let epoch: UInt64
  public let skeletonId: UInt64
  public let lastSeq: UInt64
}

public struct ExactSduiWidgetEvent: Equatable {
  public let action: String
  public let payloadJson: String
}

public struct ExactSduiVerifiedAction: Equatable {
  public let name: String
  public let envelopeDigest: UInt64
}

/// Session-owned Swift bridge wrapping `ExactSduiHost` (`P12`: zero global mutable state).
public final class ExactSduiSessionBridge {
  public static let ok: Int32 = 0
  public static let errInvalidArg: Int32 = -1
  public static let errProfileMismatch: Int32 = -2
  public static let errBudgetExceeded: Int32 = -3
  public static let errInvalidData: Int32 = -4
  public static let errBufferTooSmall: Int32 = -5
  public static let errQuarantined: Int32 = -6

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

  public func setQuarantinePath(_ path: String) -> Int32 {
    guard let raw else { return Self.errInvalidArg }
    return withUtf8Bytes(path) { ptr, count in
      exact_sdui_set_quarantine_path(raw, ptr, count)
    }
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

  public func unmountArena(arenaId: UInt32) -> Int32 {
    guard let raw else { return Self.errInvalidArg }
    return exact_sdui_unmount_arena(raw, arenaId)
  }

  public func setWidgetNumberCell(arenaId: UInt32, cellIndex: UInt16, value: Double) -> Int32 {
    guard let raw else { return Self.errInvalidArg }
    return exact_sdui_widget_set_number_cell(raw, arenaId, cellIndex, value)
  }

  public func setWidgetBoolCell(arenaId: UInt32, cellIndex: UInt16, value: Bool) -> Int32 {
    guard let raw else { return Self.errInvalidArg }
    return exact_sdui_widget_set_bool_cell(raw, arenaId, cellIndex, value)
  }

  public func setWidgetStringCell(arenaId: UInt32, cellIndex: UInt16, value: String) -> Int32 {
    guard let raw else { return Self.errInvalidArg }
    return withUtf8Bytes(value) { ptr, count in
      exact_sdui_widget_set_string_cell(raw, arenaId, cellIndex, ptr, count)
    }
  }

  public func pressWidgetNode(arenaId: UInt32, nodeIndex: UInt32, userGesture: Bool) -> Int32 {
    guard let raw else { return Self.errInvalidArg }
    return exact_sdui_widget_press_node(raw, arenaId, nodeIndex, userGesture)
  }

  /// Drain one pending length-framed `WidgetEvent` emitted by `pressWidgetNode` (`LLP 1222.000` D2).
  public func takeWidgetEvent(arenaId: UInt32) -> (Int32, ExactSduiWidgetEvent?) {
    guard let raw else { return (Self.errInvalidArg, nil) }
    var needed = 0
    let probe = exact_sdui_widget_take_event(raw, arenaId, nil, 0, &needed)
    if probe == Self.ok && needed == 0 {
      return (Self.ok, nil)
    }
    guard (probe == Self.ok || probe == Self.errBufferTooSmall) && needed > 0 else {
      return (probe, nil)
    }
    var buf = Data(count: needed)
    var written = 0
    let rc = buf.withUnsafeMutableBytes { mb in
      let ptr = mb.bindMemory(to: UInt8.self).baseAddress
      return exact_sdui_widget_take_event(raw, arenaId, ptr, needed, &written)
    }
    guard rc == Self.ok, written >= 6 else {
      return (rc == Self.ok ? Self.errInvalidData : rc, nil)
    }
    let bytes = [UInt8](buf.prefix(written))
    let actionLen = Int(UInt16(bytes[0]) | (UInt16(bytes[1]) << 8))
    guard 2 + actionLen + 4 <= bytes.count else { return (Self.errInvalidData, nil) }
    guard let action = String(bytes: bytes[2..<(2 + actionLen)], encoding: .utf8) else {
      return (Self.errInvalidData, nil)
    }
    let pOff = 2 + actionLen
    let payloadLen = Int(
      UInt32(bytes[pOff])
        | (UInt32(bytes[pOff + 1]) << 8)
        | (UInt32(bytes[pOff + 2]) << 16)
        | (UInt32(bytes[pOff + 3]) << 24)
    )
    guard pOff + 4 + payloadLen == bytes.count else { return (Self.errInvalidData, nil) }
    guard
      let payload = String(
        bytes: bytes[(pOff + 4)..<(pOff + 4 + payloadLen)], encoding: .utf8)
    else {
      return (Self.errInvalidData, nil)
    }
    return (Self.ok, ExactSduiWidgetEvent(action: action, payloadJson: payload))
  }

  public func deliverRemoteFrame(arenaId: UInt32, streamId: UInt64, frame: Data) -> Int32 {
    guard let raw else { return Self.errInvalidArg }
    return frame.withUnsafeBytes { buf in
      let ptr = buf.bindMemory(to: UInt8.self).baseAddress
      return exact_sdui_deliver_x3rs_frame(raw, arenaId, streamId, ptr, frame.count)
    }
  }

  public func deliverRemoteStream(arenaId: UInt32, streamId: UInt64, stream: Data) -> Int32 {
    guard let raw else { return Self.errInvalidArg }
    return stream.withUnsafeBytes { buf in
      let ptr = buf.bindMemory(to: UInt8.self).baseAddress
      return exact_sdui_deliver_x3rs_stream(raw, arenaId, streamId, ptr, stream.count)
    }
  }

  public func remotePushBegin(arenaId: UInt32, streamId: UInt64, epoch: UInt64) -> Int32 {
    guard let raw else { return Self.errInvalidArg }
    return exact_sdui_remote_push_begin(raw, arenaId, streamId, epoch)
  }

  public func remotePushFeed(
    arenaId: UInt32,
    streamId: UInt64,
    chunk: Data
  ) -> (Int32, UInt32, UInt32) {
    guard let raw else { return (Self.errInvalidArg, 0, 0) }
    var applied: UInt32 = 0
    var keepalives: UInt32 = 0
    let rc = chunk.withUnsafeBytes { buf in
      let ptr = buf.bindMemory(to: UInt8.self).baseAddress
      return exact_sdui_remote_push_feed(
        raw, arenaId, streamId, ptr, chunk.count, &applied, &keepalives
      )
    }
    return (rc, applied, keepalives)
  }

  public func remoteResumeCursor(arenaId: UInt32) -> (Int32, ExactSduiRemoteCursor) {
    let empty = ExactSduiRemoteCursor(hasSkeleton: false, epoch: 0, skeletonId: 0, lastSeq: 0)
    guard let raw else { return (Self.errInvalidArg, empty) }
    var hasSkel: UInt8 = 0
    var epoch: UInt64 = 0
    var skelId: UInt64 = 0
    var lastSeq: UInt64 = 0
    let rc = exact_sdui_remote_resume_cursor(
      raw, arenaId, &hasSkel, &epoch, &skelId, &lastSeq
    )
    return (
      rc,
      ExactSduiRemoteCursor(
        hasSkeleton: hasSkel != 0, epoch: epoch, skeletonId: skelId, lastSeq: lastSeq
      )
    )
  }

  /// Verify a FirstParty Server Action against Rust `envelope_digest` and allow-list (`LLP 1222.000` D2).
  public func invokeServerAction(
    arenaId: UInt32,
    nodeIndex: UInt32
  ) -> (Int32, ExactSduiVerifiedAction?) {
    guard let raw else { return (Self.errInvalidArg, nil) }
    var nameLen = 0
    var digest: UInt64 = 0
    let probe = exact_sdui_remote_invoke_server_action(
      raw, arenaId, nodeIndex, nil, 0, &nameLen, &digest
    )
    guard probe == Self.ok || probe == Self.errBufferTooSmall else {
      return (probe, nil)
    }
    var buf = Data(count: max(nameLen, 1))
    var written = 0
    let rc = buf.withUnsafeMutableBytes { mb in
      let ptr = mb.bindMemory(to: UInt8.self).baseAddress
      return exact_sdui_remote_invoke_server_action(
        raw, arenaId, nodeIndex, ptr, mb.count, &written, &digest
      )
    }
    guard rc == Self.ok, let name = String(data: buf.prefix(written), encoding: .utf8) else {
      return (rc == Self.ok ? Self.errInvalidData : rc, nil)
    }
    return (Self.ok, ExactSduiVerifiedAction(name: name, envelopeDigest: digest))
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

  public func copyArenaLeafScene(
    arenaId: UInt32,
    nodeIndex: UInt32,
    fontSizePt: Float = 17.0
  ) -> Data? {
    guard let raw else { return nil }
    return copyJsonBuffer { ptr, cap, outLen in
      exact_sdui_copy_arena_leaf_scene(raw, arenaId, nodeIndex, fontSizePt, ptr, cap, outLen)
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
