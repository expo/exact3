// Drives the system WebKit, the engine Safari runs, for the browser delivery suite: one
// WKWebView in a small window of its own. Its pages share the driver's persistent website data
// store, as an ordinary Safari window's do, so one origin's storage, locks, caches and
// origin-private files carry across navigations; the store is emptied before the first command
// and again at exit. (A non-persistent store, like a private window's, drops CacheStorage across
// a reload and refuses the origin-private file system.)
//
// It reads one JSON command per line and answers each by its id: `goto` loads a URL and answers
// when it has loaded, `eval` runs a function body as an async function in the page and answers
// with its JSON value, and `init` adds a script that runs before each later page's own. A page's
// uncaught errors arrive as `pageerror` events.
//
// On a host with no display, WebKit runs no animation frames, so there the driver runs them
// from a 16 ms timer. Storage, WebCrypto, Web Locks and error events are WebKit's own either
// way; what such a run does not show is WebKit presenting a first frame to a screen.
import AppKit
import WebKit

final class Driver: NSObject, WKNavigationDelegate, WKScriptMessageHandler {
  let view: WKWebView
  let window: NSWindow
  var loading: Int?

  override init() {
    let configuration = WKWebViewConfiguration()
    configuration.websiteDataStore = .default()
    let errors = WKUserScript(
      source: """
        addEventListener('error', (e) => webkit.messageHandlers.pageerror.postMessage(String(e.message)));
        addEventListener('unhandledrejection', (e) => webkit.messageHandlers.pageerror.postMessage(String(e.reason)));
        """,
      injectionTime: .atDocumentStart, forMainFrameOnly: true)
    configuration.userContentController.addUserScript(errors)
    // A host with no display drives no animation frames, so there a 16 ms timer runs them.
    if NSScreen.screens.isEmpty {
      let frames = WKUserScript(
        source: """
          let frame = 0; const due = new Map();
          window.requestAnimationFrame = (f) => { const id = ++frame; due.set(id, setTimeout(() => { due.delete(id); f(performance.now()); }, 16)); return id; };
          window.cancelAnimationFrame = (id) => { clearTimeout(due.get(id)); due.delete(id); };
          """,
        injectionTime: .atDocumentStart, forMainFrameOnly: true)
      configuration.userContentController.addUserScript(frames)
    }
    let frame = NSRect(x: 0, y: 0, width: 480, height: 360)
    view = WKWebView(frame: frame, configuration: configuration)
    window = NSWindow(
      contentRect: frame, styleMask: [.titled], backing: .buffered, defer: false)
    super.init()
    configuration.userContentController.add(self, name: "pageerror")
    view.navigationDelegate = self
    // A window behind others, or on a desktop nobody is looking at, would otherwise read as
    // hidden, and a hidden page runs no animation frames.
    let occlusion = NSSelectorFromString("_setWindowOcclusionDetectionEnabled:")
    if view.responds(to: occlusion) { view.perform(occlusion, with: nil) }
    window.contentView = view
    window.title = "Exact delivery suite"
    window.orderFrontRegardless()
  }

  func send(_ object: [String: Any]) {
    guard
      let data = try? JSONSerialization.data(withJSONObject: object, options: [.fragmentsAllowed])
    else {
      FileHandle.standardOutput.write(Data("{\"error\":\"unserializable reply\"}\n".utf8))
      return
    }
    FileHandle.standardOutput.write(data + Data("\n".utf8))
  }

  func run(_ command: [String: Any]) {
    let id = command["id"] as? Int ?? 0
    switch command["op"] as? String {
    case "goto":
      guard let text = command["url"] as? String, let url = URL(string: text) else {
        send(["id": id, "error": "goto needs a URL"])
        return
      }
      loading = id
      view.load(URLRequest(url: url))
    case "eval":
      let body = command["body"] as? String ?? ""
      view.callAsyncJavaScript(body, arguments: [:], in: nil, in: .page) { result in
        switch result {
        case .success(let value):
          self.send(["id": id, "value": value])
        case .failure(let error):
          self.send(["id": id, "error": String(describing: error)])
        }
      }
    case "init":
      let source = command["source"] as? String ?? ""
      view.configuration.userContentController.addUserScript(
        WKUserScript(source: source, injectionTime: .atDocumentStart, forMainFrameOnly: true))
      send(["id": id, "value": NSNull()])
    case "version":
      let version =
        Bundle(for: WKWebView.self).object(forInfoDictionaryKey: "CFBundleVersion") as? String
      let frames = NSScreen.screens.isEmpty ? " (no display: frames from a 16 ms timer)" : ""
      send(["id": id, "value": "WebKit \(version ?? "unknown")\(frames)"])
    default:
      send(["id": id, "error": "unknown command"])
    }
  }

  func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    if let id = loading {
      loading = nil
      send(["id": id, "value": NSNull()])
    }
  }

  func webView(
    _ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error
  ) {
    failed(error)
  }

  func webView(
    _ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!,
    withError error: Error
  ) {
    failed(error)
  }

  func failed(_ error: Error) {
    if let id = loading {
      loading = nil
      send(["id": id, "error": String(describing: error)])
    }
  }

  func userContentController(
    _ controller: WKUserContentController, didReceive message: WKScriptMessage
  ) {
    send(["event": "pageerror", "message": "\(message.body)"])
  }
}

/// Empties the driver's data store (its storage, caches and origin-private files), then runs
/// `next`. A run begins and ends with it empty, so no run sees another's state.
func emptyStore(then next: @escaping () -> Void) {
  let store = WKWebsiteDataStore.default()
  store.removeData(
    ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(), modifiedSince: .distantPast,
    completionHandler: next)
}

let application = NSApplication.shared
application.setActivationPolicy(.accessory)
let driver = Driver()
emptyStore {
  Thread.detachNewThread {
    while let line = readLine() {
      guard let data = line.data(using: .utf8),
        let command = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
      else { continue }
      DispatchQueue.main.async { driver.run(command) }
    }
    DispatchQueue.main.async { emptyStore { exit(0) } }
  }
}
application.run()
