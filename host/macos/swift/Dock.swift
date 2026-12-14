extension ExactMacAppDelegate {
  @MainActor func applicationDockMenu(_ sender: NSApplication) -> NSMenu? {
    let controller = mainMenuControllerStorage as? MacMainMenuController
    return (controller?.dockStorage as? MacDockCommands)?.dockMenu()
  }
}

@MainActor func activateMacDock(_ controller: MacMainMenuController, _ owner: MacMenuHost) {
  let dock = controller.dockStorage as? MacDockCommands ?? MacDockCommands()
  dock.activate(owner)
  controller.dockStorage = dock
}

@MainActor
private final class MacDockCommands: NSObject {
  // Another app can be frontmost when the Dock asks for our commands.
  private weak var dockHost: MacMenuHost?
  private var dockRequest: UInt64 = 0

  func activate(_ owner: MacMenuHost) {
    guard dockHost !== owner else { return }
    dockRequest += 1
    dockHost = owner
  }

  func dockMenu() -> NSMenu? {
    dockRequest += 1
    guard let owner = dockHost, let view = owner.host, !view.retired,
      view.window != nil, view.snapshot != nil
    else { return nil }
    var menu: NSMenu?
    for command in owner.commands.values {
      guard let entry = command.item, entry.inDock else { continue }
      let list = menu ?? NSMenu()
      if entry.startsSection && list.numberOfItems > 0 { list.addItem(.separator()) }
      let item = NSMenuItem(
        title: entry.title, action: #selector(performDockCommand(_:)), keyEquivalent: "")
      item.target = self
      item.representedObject = (dockRequest, entry)
      item.isEnabled = entry.enabled
      item.state = entry.checked ? .on : .off
      item.toolTip = entry.toolTip
      list.addItem(item)
      menu = list
    }
    menu?.autoenablesItems = false
    return menu
  }

  @objc private func performDockCommand(_ sender: NSMenuItem) {
    guard
      let (request, entry) = sender.representedObject as? (UInt64, MacProjectedMenuItem),
      request == dockRequest, entry.enabled, sender.isEnabled,
      let owner = dockHost, let view = owner.host, !view.retired
    else { return }
    view.flushPendingFocusOut()
    guard request == dockRequest, !view.retired, view.window != nil,
      view.snapshot?.acceptsTarget(entry.nodeId, generation: entry.generation) == true,
      owner.commands.values.contains(where: { $0.item == entry })
    else { return }
    _ = view.performAccessiblePress(entry.nodeId)
  }
}
