import AppKit
import Foundation

/// Minimal AppKit floor baseline for `LLP 1158.003` packaged size, launch latency, and memory-at-rest
/// comparison against `apps/hello` on macOS (`LLP 1252` D4/D5).
final class FloorView: NSView {
  private var recorded = false
  override var isFlipped: Bool { true }

  override func draw(_ dirtyRect: NSRect) {
    NSColor.windowBackgroundColor.setFill()
    bounds.fill()
    let attrs: [NSAttributedString.Key: Any] = [
      .font: NSFont.systemFont(ofSize: NSFont.systemFontSize),
      .foregroundColor: NSColor.labelColor,
    ]
    ("Hello world" as NSString).draw(at: NSPoint(x: 0, y: 0), withAttributes: attrs)
    if !recorded {
      recorded = true
      let args = ProcessInfo.processInfo.arguments
      if let idx = args.firstIndex(of: "--exact-probe"), idx + 1 < args.count {
        let start = exact_process_start()
        let now = CFAbsoluteTimeGetCurrent() + kCFAbsoluteTimeIntervalSince1970
        let launchMs = start > 0 ? max(0, (now - start) * 1000.0) : -1
        let payload: [String: Any] = ["launch_ms": launchMs, "kind": "appkit-floor"]
        if let data = try? JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys]) {
          try? data.write(to: URL(fileURLWithPath: args[idx + 1]))
        }
        if args.contains("--exact-exit-after-probe") {
          DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) {
            NSApp.terminate(nil)
          }
        }
      }
    }
  }
}

@main
final class FloorDelegate: NSObject, NSApplicationDelegate {
  private var window: NSWindow?

  static func main() {
    let app = NSApplication.shared
    let delegate = FloorDelegate()
    app.delegate = delegate
    let headless = ProcessInfo.processInfo.arguments.contains("--exact-background")
    app.setActivationPolicy(headless ? .accessory : .regular)
    app.run()
  }

  func applicationDidFinishLaunching(_ notification: Notification) {
    let rect = NSRect(x: 0, y: 0, width: 402, height: 700)
    let win = NSWindow(
      contentRect: rect, styleMask: [.titled, .closable, .miniaturizable, .resizable],
      backing: .buffered, defer: false)
    win.title = "Floor"
    win.isRestorable = false
    win.contentView = FloorView(frame: rect)
    win.center()
    window = win
    if ProcessInfo.processInfo.arguments.contains("--exact-background") {
      win.orderBack(nil)
    } else {
      win.makeKeyAndOrderFront(nil)
      NSApp.activate(ignoringOtherApps: true)
    }
  }
}
