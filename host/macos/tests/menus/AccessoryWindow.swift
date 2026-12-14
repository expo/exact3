extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView, macCoreOffMain == expectsWorker else {
      fatalError("missing accessory window or wrong engine")
    }
    func find(_ name: String) -> UInt32? { host.testIds.first { $0.value == name }?.key }
    func until(_ label: String, _ ready: () -> Bool) {
      let deadline = Date().addingTimeInterval(5)
      while !ready() {
        guard Date() < deadline else { fatalError("waiting for \(label)") }
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
      }
    }
    func page(_ state: String) {
      until(state) { find("page").flatMap { host.snapshot?.text($0) } == state }
    }
    func press(_ name: String) {
      guard let id = find(name), host.performAccessiblePress(id) else { fatalError(name) }
    }
    func menu() -> NSMenu {
      guard let menus = host.menuHostStorage as? MacMenuHost,
        let items = menus.statusStorage as? MacStatusItems,
        let id = find("tray"), let menu = items.items[id]?.menu
      else { fatalError("lost menu") }
      return menu
    }
    func select(_ row: NSMenuItem) {
      guard let action = row.action, let target = row.target,
        NSApp.sendAction(action, to: target, from: row)
      else { fatalError(row.title) }
    }
    until("accessory launch") { host.firstFrameTime != nil }
    guard NSApp.mainMenu == nil, NSApp.activationPolicy() == .accessory,
      Bundle.main.object(forInfoDictionaryKey: "LSUIElement") as? Bool == true
    else { fatalError("regular Mac launch") }
    if expectsWorker {
      page("hidden kept 0")
      guard keptWindow.active, !applicationShouldTerminateAfterLastWindowClosed(NSApp)
      else { fatalError("lost initial window") }
      let entries = menu().items
      guard entries.map(\.title) == ["Open", "Remove", "", "Quit Agenda"],
        entries[2].isSeparatorItem, entries[3].action == #selector(NSApplication.terminate(_:)),
        entries[3].target === NSApp
      else { fatalError("missing Quit \(entries)") }
    } else {
      page("visible live 0")
      guard !keptWindow.active else { fatalError("unreachable at launch") }
      press("toggle")
      until("status item") { hasMacStatusItems(host) }
      guard !keptWindow.active, menu().items.map(\.title) == ["Open", "Remove"]
      else { fatalError("unexpected hide or quit item") }
      window.performClose(nil)
      page("hidden kept 0")
    }
    select(menu().items[0])
    page("visible live 1")
    window.performClose(nil)
    page("hidden kept 1")
    press("lock")
    page("visible live 2")
    guard !keptWindow.active else { fatalError("all status items disabled") }
    press("lock")
    until("enabled status item") { hasMacStatusItems(host) }
    press("hide")
    page("hidden kept 2")
    select(menu().items[1])
    page("visible live 3")
    guard !keptWindow.active, !hasMacStatusItems(host), !host.retired
    else { fatalError("last item left app unreachable") }
    press("hide")
    until("refused hide") { find("attempts").flatMap { host.snapshot?.text($0) } == "Hide 2" }
    guard !keptWindow.active else { fatalError("hide without a status item") }
    window.performClose(nil)
    guard host.retired, applicationShouldTerminateAfterLastWindowClosed(NSApp)
    else { fatalError("kept an accessory with no way back") }
  }
}
