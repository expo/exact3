import AppKit
import Foundation

@main
final class ExactMacAppDelegate: NSObject, NSApplicationDelegate {
  private var window: ExactWindow?
  private var sessionView: SessionView?
  private var sigtermSource: DispatchSourceSignal?
  var windowRegistryStorage: AnyObject?
  var appHandle: UnsafeMutableRawPointer?
  var planData: Data = Data()
  var mainMenuControllerStorage: AnyObject?

  static func main() {
    let app = NSApplication.shared
    let delegate = ExactMacAppDelegate()
    app.delegate = delegate
    let headless = ProcessInfo.processInfo.arguments.contains("--exact-background")
    app.setActivationPolicy(headless ? .accessory : .regular)
    withExtendedLifetime(delegate) {
      app.run()
    }
  }

  func applicationDidFinishLaunching(_ notification: Notification) {
    installSigtermHandler()
    installStandardMenuBar()
    installMacDocumentCommands()
    let planData: Data
    if macosUsesOrigin {
      planData = Data()
    } else {
      guard let planURL = Bundle.main.url(forResource: "plan", withExtension: "bin"),
        let loaded = try? Data(contentsOf: planURL)
      else {
        fputs("exact-macos: missing Resources/plan.bin\n", stderr)
        NSApp.terminate(nil)
        return
      }
      planData = loadMacLaunchPlan(self, embedded: loaded)
    }
    self.planData = planData
    if macosHasMultiWindow && !macosUsesOrigin {
      self.appHandle = createMacExactApp(planData)
    }
    let info = Bundle.main.infoDictionary ?? [:]
    let title =
      (info["CFBundleDisplayName"] as? String) ?? (info["CFBundleName"] as? String) ?? "Exact"
    let startURL = (info["ExactStartURL"] as? String) ?? "/"
    let winDict = info["ExactWindow"] as? [String: Any] ?? [:]
    let width = (winDict["width"] as? NSNumber)?.doubleValue ?? 900
    let height = (winDict["height"] as? NSNumber)?.doubleValue ?? 640
    let minWidth = (winDict["minWidth"] as? NSNumber)?.doubleValue ?? 320
    let minHeight = (winDict["minHeight"] as? NSNumber)?.doubleValue ?? 240

    let contentRect = NSRect(x: 0, y: 0, width: width, height: height)
    let win = ExactWindow(
      contentRect: contentRect,
      styleMask: [.titled, .closable, .miniaturizable, .resizable],
      backing: .buffered,
      defer: false)
    win.title = title
    win.minSize = NSSize(width: minWidth, height: minHeight)
    // Optional `--exact-appearance light|dark` flag so automated screenshots can verify both
    // `light-dark(...)` colour schemes cleanly.
    let cliArgs = ProcessInfo.processInfo.arguments
    if let idx = cliArgs.firstIndex(of: "--exact-appearance"), idx + 1 < cliArgs.count {
      switch cliArgs[idx + 1].lowercased() {
      case "dark": win.appearance = NSAppearance(named: .darkAqua)
      case "light": win.appearance = NSAppearance(named: .aqua)
      default: break
      }
    }
    // Opt out of AppKit automatic restoration unless configured; avoids scroll-time window-server stalls (`D3.4`).
    win.isRestorable = false
    // Prevent AppKit from over-releasing ARC-owned NSWindow on close (`Exact2 Trap 27`).
    win.isReleasedWhenClosed = false
    // Disable AppKit automatic whole-tree key-view-loop recalculation (`D3.1`).
    win.autorecalculatesKeyViewLoop = false
    win.center()

    let view = SessionView(
      planData: planData, startURL: startURL, frame: contentRect,
      appHandle: appHandle, sessionId: 1, isPrimary: true, rooted: true)
    view.autoresizingMask = [.width, .height]
    if let explicitAppearance = win.appearance {
      view.appearance = explicitAppearance
    }
    win.contentView = view
    win.sessionView = view
    win.initialFirstResponder = view
    self.window = win
    self.sessionView = view
    registerAppWindow(self, win, sessionId: 1)
    installMacWorkspace(win, view)

    view.bootIfNeeded()
    if ProcessInfo.processInfo.arguments.contains("--exact-background") {
      win.orderBack(nil)
    } else {
      win.makeKeyAndOrderFront(nil)
      NSApp.activate(ignoringOtherApps: true)
    }
  }

  func releasePrimaryWindow(_ closed: NSWindow) {
    guard window === closed else { return }
    sessionView = nil
    window = nil
  }

  func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
    true
  }

  func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
    let review = reviewMacQuit()
    guard review == .terminateNow else { return review }
    if let win = window {
      for sheet in win.sheets {
        win.endSheet(sheet)
      }
    }
    return .terminateNow
  }

  func applicationWillTerminate(_ notification: Notification) {
    // `NSApp.terminate(nil)` exits without running `SessionView.deinit`; stop background hosts
    // and unlink `--exact-control-socket` explicitly here (`Wave 5d Bug #2`).
    sessionView?.teardownForTermination()
    closeMacUpdates(self)
    if let app = appHandle {
      destroyMacExactApp(app)
      appHandle = nil
    }
  }

  @objc private func openSettingsMenuAction(_ sender: Any?) {
    let targetView = (NSApp.keyWindow as? ExactWindow)?.sessionView ?? sessionView
    if let targetView, dispatchAppSettingsShortcut(targetView) {
      return
    }
    if macosHasMultiWindow {
      _ = openAuxiliaryAppWindow(
        self, url: "/settings", title: "Settings", size: NSSize(width: 560, height: 420),
        targetId: "exact.settings", reuse: true)
    }
  }

  /// Intercept `SIGTERM` cleanly via `DispatchSource` so teardown finishes instead of leaving
  /// half-closed sessions or sockets (`Exact2 Trap 34`).
  private func installSigtermHandler() {
    signal(SIGTERM, SIG_IGN)
    let src = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)
    src.setEventHandler {
      NSApp.terminate(nil)
    }
    src.resume()
    sigtermSource = src
  }

  private func installStandardMenuBar() {
    let mainMenu = NSMenu()

    let appItem = NSMenuItem()
    mainMenu.addItem(appItem)
    let appMenu = NSMenu()
    let name = ProcessInfo.processInfo.processName
    if macosHasShortcuts || macosHasMultiWindow {
      let settingsItem = NSMenuItem(
        title: "Settings…", action: #selector(openSettingsMenuAction(_:)), keyEquivalent: ",")
      settingsItem.target = self
      appMenu.addItem(settingsItem)
      appMenu.addItem(.separator())
    }
    appMenu.addItem(
      withTitle: "Quit \(name)", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
    appItem.submenu = appMenu

    let editItem = NSMenuItem()
    mainMenu.addItem(editItem)
    let editMenu = NSMenu(title: "Edit")
    editMenu.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
    editMenu.addItem(withTitle: "Redo", action: Selector(("redo:")), keyEquivalent: "Z")
    editMenu.addItem(.separator())
    editMenu.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
    editMenu.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
    editMenu.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
    editMenu.addItem(
      withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
    editItem.submenu = editMenu

    let windowItem = NSMenuItem()
    mainMenu.addItem(windowItem)
    let windowMenu = NSMenu(title: "Window")
    windowMenu.addItem(
      withTitle: "Close", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w")
    windowMenu.addItem(
      withTitle: "Minimize", action: #selector(NSWindow.performMiniaturize(_:)), keyEquivalent: "m")
    windowItem.submenu = windowMenu

    NSApp.mainMenu = mainMenu
    NSApp.windowsMenu = windowMenu
  }
}
