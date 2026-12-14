import AppKit

@main @MainActor
final class Application: NSObject, NSApplicationDelegate {
  private var host: GameWindow?

  static func main() {
    let app = NSApplication.shared
    let delegate = Application()
    app.delegate = delegate
    app.setActivationPolicy(.regular)
    withExtendedLifetime(delegate) { app.run() }
  }

  func applicationDidFinishLaunching(_ notification: Notification) {
    let bar = NSMenu()
    let menu = NSMenu()
    let appMenu = NSMenuItem()
    appMenu.submenu = menu
    bar.addItem(appMenu)
    let new = menu.addItem(
      withTitle: "Open Game Window", action: #selector(open), keyEquivalent: "n")
    new.target = self
    menu.addItem(
      withTitle: "Close Window", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w")
    menu.addItem(
      withTitle: "Quit", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
    NSApp.mainMenu = bar
    open()
    NSApp.activate()
  }

  @objc private func open() {
    if host?.game.isClosed != false { host = GameWindow() }
    host?.window?.deminiaturize(nil)
    host?.showWindow(nil)
    host?.window?.makeKeyAndOrderFront(nil)
  }

  func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
    open()
    return true
  }
}
