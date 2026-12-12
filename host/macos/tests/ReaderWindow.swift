import WebKit

extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView else { preconditionFailure("no window") }
    window.layoutIfNeeded()
    func waitFor(_ label: String, _ done: () -> Bool) {
      let until = Date().addingTimeInterval(12)
      while !done() && Date() < until {
        RunLoop.main.run(until: Date().addingTimeInterval(0.025))
      }
      if !done() {
        FileHandle.standardError.write(Data(("Timeout waiting for " + label + "\n").utf8))
        preconditionFailure(label + " " + host.sessionError())
      }
    }
    guard let id = host.testIds.first(where: { $0.value == "message" })?.key,
      let reader = host.views[id] as? ExactWebViewReader
    else { preconditionFailure("no reader " + host.sessionError()) }
    waitFor("no WKWebView") { reader.subviews.first is WKWebView }
    let web = reader.subviews[0] as! WKWebView
    precondition(!web.configuration.defaultWebpagePreferences.allowsContentJavaScript)
    precondition(!web.configuration.websiteDataStore.isPersistent)
    waitFor("initial measurement") { host.snapshot?.node(id)?.height == 312 }
    var text: String?
    web.evaluateJavaScript("document.body.innerText", in: nil, in: .defaultClient) { reply in
      text = try? reply.get() as? String
    }
    waitFor("unexpected guest content") { text == "Local message" }
    var clicked = false
    web.evaluateJavaScript(
      "document.querySelector('a').click(); true", in: nil, in: .defaultClient
    ) { reply in clicked = (try? reply.get() as? Bool) == true }
    waitFor("link activation") { clicked }
    RunLoop.main.run(until: Date().addingTimeInterval(0.1))
    precondition(web.url?.fragment == nil, "guest was allowed to navigate")
    for (width, height): (CGFloat, Float) in [(470, 486), (800, 312)] {
      window.setContentSize(NSSize(width: width, height: 640))
      window.layoutIfNeeded()
      waitFor("height after resize") { host.snapshot?.node(id)?.height == height }
      precondition(host.views[id] === reader && reader.subviews.first === web)
      window.layoutIfNeeded()
      precondition(web.frame == reader.bounds, "guest width differs from frame")
    }
    func press(_ name: String) {
      let button = host.testIds.first(where: { $0.value == name })!.key
      precondition(host.performAccessiblePress(button))
    }
    let inlineID = host.testIds.first(where: { $0.value == "inline" })!.key
    let inline = host.views[inlineID] as! ExactWebViewReader
    waitFor("first inline body") { host.snapshot?.node(inlineID)?.height == 90 }
    let first = inline.subviews.first as! WKWebView
    press("next")
    waitFor("new body at the same node") {
      host.snapshot?.node(inlineID)?.height == 218 && inline.subviews.first !== first
    }
    precondition(host.views[inlineID] === inline && first.superview == nil)
    let next = inline.subviews.first as! WKWebView
    next.evaluateJavaScript("document.body.innerText", in: nil, in: .defaultClient) { reply in
      text = try? reply.get() as? String
    }
    waitFor("inline page script or bad UTF-8") { text == "Reply ✓" }
    press("invalid")
    waitFor("remote source refused") { inline.subviews.first is NSTextField }
    precondition(next.superview == nil)
    waitFor("refusal inherited the previous body height") {
      guard let height = host.snapshot?.node(inlineID)?.height else { return false }
      return height > 0 && height < 60
    }
    let wide = host.snapshot!.node(inlineID)!.height
    window.setContentSize(NSSize(width: 300, height: 640))
    window.layoutIfNeeded()
    waitFor("refusal did not wrap") { (host.snapshot?.node(inlineID)?.height ?? 0) > wide }
    window.setContentSize(NSSize(width: 800, height: 640))
    window.layoutIfNeeded()
    waitFor("refusal did not shrink") { host.snapshot?.node(inlineID)?.height == wide }
    press("reset")
    press("next")
    press("reset")
    waitFor("a late measurement replaced the current document") {
      host.snapshot?.node(inlineID)?.height == 62 && inline.subviews.first is WKWebView
    }
    let toggle = host.testIds.first(where: { $0.value == "toggle" })!.key
    precondition(host.performAccessiblePress(toggle))
    waitFor("removal") { host.views[id] == nil }
    waitFor("detached reader kept the guest") { reader.subviews.isEmpty }
    precondition(host.performAccessiblePress(toggle))
    waitFor("replacement") {
      host.views.values.contains {
        $0 is ExactWebViewReader && $0 !== inline && !$0.subviews.isEmpty
      }
    }
    let replacement = host.views.values.first { $0 is ExactWebViewReader && $0 !== inline }!
    precondition(replacement !== reader)
    host.teardownForTermination()
    precondition(reader.subviews.isEmpty && replacement.subviews.isEmpty && inline.subviews.isEmpty)
  }
}
