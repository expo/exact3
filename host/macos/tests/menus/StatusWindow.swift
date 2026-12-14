extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView, let scene = host.snapshot,
      let menus = host.menuHostStorage as? MacMenuHost
    else { fatalError("missing status app") }
    func find(_ name: String) -> UInt32 {
      guard let id = host.testIds.first(where: { $0.value == name })?.key else { fatalError(name) }
      return id
    }
    let pin = find("pin")
    let tray = find("tray")
    let invocation: ExactSceneInvocation? = scene.row(tray, .invocation)
    guard invocation?.target == find("tools") else { fatalError("missing status menu target") }
    guard menus.commands.values.compactMap(\.item).map(\.nodeId) == [pin, tray] else {
      fatalError("lost status buttons \(menus.commands.values)")
    }
    guard let status = menus.statusStorage as? MacStatusItems,
      let pinItem = status.items[pin], let direct = pinItem.button,
      let tools = status.items[tray], let symbol = tools.button
    else { fatalError("no native buttons") }
    func press(_ name: String) {
      guard host.performAccessiblePress(find(name)) else { fatalError("press \(name)") }
    }
    func send(_ row: NSMenuItem) {
      guard let action = row.action, let target = row.target,
        NSApp.sendAction(action, to: target, from: row)
      else { fatalError("no menu action") }
    }
    guard direct.title == "Pin", direct.toolTip == "Toggle pin", pinItem.menu == nil,
      symbol.image?.isTemplate == true, symbol.title.isEmpty, symbol.toolTip == "Tools",
      host.views[pin]?.isHidden == true, host.views[tray]?.isHidden == true
    else {
      fatalError(
        "presentation \(direct.title) \(direct.toolTip ?? "-") \(symbol.title) \(symbol.toolTip ?? "-") \(String(describing: symbol.image))"
      )
    }
    guard let initial = tools.menu,
      initial.items.map(\.title) == ["Mute", "", "Pin message", "Show window"],
      initial.items[1].isSeparatorItem, initial.items[0].state == .off, initial.items[2].isEnabled
    else {
      fatalError(
        "status menu \(String(describing:tools.menu?.items)) rows \(collectAppContextMenuItems(scene,find("tools")))"
      )
    }
    window.performClose(nil)
    guard !applicationShouldTerminateAfterLastWindowClosed(NSApp), !host.retired, !window.isVisible,
      let action = direct.action, let target = direct.target,
      NSApp.sendAction(action, to: target, from: direct),
      status.items[pin] === pinItem, direct.title == "Pinned"
    else { fatalError("direct press while closed \(direct.title)") }
    guard let menu = tools.menu else { fatalError("lost menu") }
    send(menu.items[0])
    guard let updated = tools.menu, updated.items[0].title == "Resume",
      updated.items[0].state == .on, !updated.items[2].isEnabled
    else { fatalError("menu after mute \(String(describing:tools.menu?.items))") }
    send(menu.items[0])
    send(updated.items[2])
    guard direct.title == "Pinned", tools.menu === updated else {
      fatalError("stale or disabled row")
    }
    guard NSApp.delegate?.applicationShouldHandleReopen?(NSApp, hasVisibleWindows: false) == false,
      sessionView === host, status.items[tray] === tools
    else { fatalError("lost status items on reopen") }
    press("hide")
    guard keptWindow.active, let show = tools.menu?.items.last else {
      fatalError("placed item did not keep the window")
    }
    send(show)
    guard !keptWindow.active, sessionView === host, !host.retired,
      NSApp.delegate?.applicationShouldHandleReopen?(NSApp, hasVisibleWindows: false) == true
    else { fatalError("status menu did not restore the window") }
    press("lock")
    _ = NSApp.sendAction(action, to: target, from: direct)
    guard !direct.isEnabled, !symbol.isEnabled, direct.title == "Pinned", tools.menu == nil
    else { fatalError("disabled commands") }
    press("lock")
    guard direct.isEnabled, tools.menu != nil else { fatalError("reactivation") }
    press("toggle")
    guard status.items.isEmpty, !hasMacStatusItems(host), tools.menu == nil
    else { fatalError("removed status items survived") }
    press("hide")
    guard !keptWindow.active else { fatalError("hid the window without a way back") }
    press("toggle")
    _ = NSApp.sendAction(action, to: target, from: direct)
    guard let current = menus.statusStorage as? MacStatusItems,
      let next = current.items[find("pin")], next !== pinItem, next.button?.title == "Pinned"
    else { fatalError("retired action reached a new owner") }
    guard let dialogs = host.dialogHostStorage as? MacDialogHost else {
      fatalError("missing dialog presenter")
    }
    let popover = find("tools")
    let source = find("toggle")
    let content = host.views[popover]!
    let priorSubviews = host.subviews.count
    dialogs.showDialog(popover, invoker: source)
    precondition(dialogs.openDialogIds == [popover] && !content.isHidden)
    dialogs.popoverClosedByPlatform(popover)
    let count = dialogs.presentedCount
    precondition(dialogs.openDialogIds.isEmpty && content.isHidden)
    precondition(content.superview === host && host.subviews.count == priorSubviews)
    dialogs.showDialog(popover, invoker: source)
    guard dialogs.openDialogIds.isEmpty, dialogs.presentedCount == count,
      dialogs.inputWindow == nil, content.isHidden
    else { fatalError("dismissal click left a popover open") }
    dialogs.showDialog(popover, invoker: find("lock"))
    precondition(dialogs.openDialogIds == [popover] && dialogs.presentedCount == count + 1)
    dialogs.dismissDialog(popover, notifyClose: true)
    dialogs.showDialog(popover, invoker: find("lock"))
    precondition(dialogs.openDialogIds == [popover] && dialogs.presentedCount == count + 2)
    dialogs.popoverClosedByPlatform(popover)
    dialogs.showDialog(popover, invoker: nil)
    precondition(dialogs.openDialogIds == [popover] && dialogs.presentedCount == count + 3)
    dialogs.dismissDialog(popover, notifyClose: true)

    let oldTray = find("tray")
    let generation = scene.node(oldTray)!.generation
    dialogs.showDialog(popover, invoker: oldTray)
    dialogs.popoverClosedByPlatform(popover)
    press("toggle")
    press("toggle")
    let newTray = find("tray")
    precondition(newTray != oldTray || scene.node(newTray)!.generation != generation)
    dialogs.showDialog(popover, invoker: newTray)
    precondition(dialogs.openDialogIds == [popover])
    dialogs.dismissDialog(popover, notifyClose: true)
    let alert = find("alert")
    let counts = find("counts")
    press("review")
    let first = dialogs.openAlerts[alert]!
    dialogs.dismissDialog(alert, notifyClose: false)
    press("review")
    let reopened = dialogs.openAlerts[alert]!
    precondition(first !== reopened && first.target.generation == reopened.target.generation)
    dialogs.finishAlert(first, .cancel)
    precondition(dialogs.openAlerts[alert] === reopened && scene.text(counts) == "0/0")
    dialogs.finishAlert(first, .alertFirstButtonReturn)
    guard dialogs.openAlerts[alert] === reopened, scene.text(counts) == "0/0" else {
      fatalError("an old alert response reached the reopened alert")
    }
    precondition(!dialogs.ownsAlert(first) && dialogs.ownsAlert(reopened))
    dialogs.finishAlert(reopened, .alertFirstButtonReturn)
    dialogs.finishAlert(reopened, .alertFirstButtonReturn)
    guard dialogs.openDialogIds.isEmpty, scene.text(counts) == "1/1" else {
      fatalError("expected one activation and one close, got \(scene.text(counts))")
    }
    press("review")
    dialogs.finishAlert(dialogs.openAlerts[alert]!, .cancel)
    precondition(dialogs.openDialogIds.isEmpty && scene.text(counts) == "1/2")
    press("review")
    let disabled = dialogs.openAlerts[alert]!
    press("lock")
    dialogs.finishAlert(disabled, .alertFirstButtonReturn)
    guard dialogs.openDialogIds.isEmpty, scene.text(counts) == "1/3" else {
      fatalError("a disabled alert action ran or left a closed alert on the stack")
    }
    press("lock")
    press("review")
    let renamed = dialogs.openAlerts[alert]!
    press("toggle")
    dialogs.finishAlert(renamed, .alertFirstButtonReturn)
    guard dialogs.openDialogIds.isEmpty, scene.text(counts) == "1/4" else {
      fatalError("an old alert button activated a different command")
    }
    press("toggle")

    for name in ["editor", "options"] {
      let id = find(name)
      let view = host.views[id]!
      let parent = view.superview
      let generation = scene.node(id)!.generation
      let kind = snapshotDialogSpec(scene, id)!.kind
      precondition(kind == (name == "editor" ? 1 : 3))
      let opening = MacDialogOpening(node: id, generation: generation, kind: kind)
      let stale = MacDialogOpening(node: id, generation: generation &+ 1, kind: kind)
      precondition(opening.matches(scene) && !stale.matches(scene))
      let originalCount = host.subviews.count
      dialogs.showDialog(id, invoker: source)
      precondition(dialogs.isExternallyHostedDialog(id) && !view.isHidden)
      if name == "editor" {
        guard scene.role(id) == .dialog, view.accessibilityRole() == .group,
          view.accessibilityLabel() == "Edit item"
        else { fatalError("lost the sheet's authored role or name") }
      }
      let container = view.superview
      press("lock")
      press("lock")
      guard dialogs.openDialogIds == [id], view.superview === container, !view.isHidden
      else { fatalError("an unrelated edit closed or moved the dialog") }
      press("warn")
      guard find(name) == id, scene.node(id)?.generation == generation,
        snapshotDialogSpec(scene, id)?.kind == 0
      else { fatalError("expected a new presentation kind on the same node") }
      guard dialogs.openDialogIds.isEmpty, dialogs.inputWindow == nil,
        view.superview === parent, view.isHidden, host.subviews.count == originalCount,
        !opening.matches(scene), scene.text(counts) == "1/4"
      else { fatalError("old \(name) presentation survived its replacement") }
      dialogs.showDialog(id, invoker: source)
      let replacement = dialogs.openAlerts[id]!
      press("warn")
      precondition(opening.matches(scene) && dialogs.openDialogIds.isEmpty && view.isHidden)
      dialogs.showDialog(id, invoker: source)
      dialogs.finishAlert(replacement, .alertFirstButtonReturn)
      guard dialogs.openDialogIds == [id], !view.isHidden, scene.text(counts) == "1/4"
      else { fatalError("a stale alert dismissed the replacement") }
      dialogs.dismissDialog(id, notifyClose: false)
    }
    let editor = find("editor")
    dialogs.showDialog(editor, invoker: source)
    let countBeforeReopen = dialogs.presentedCount
    press("reopen")
    guard dialogs.openDialogIds == [editor], !host.views[editor]!.isHidden,
      dialogs.presentedCount == countBeforeReopen + 1, scene.text(counts) == "1/5"
    else {
      fatalError(
        "reopen left \(dialogs.openDialogIds), \(dialogs.presentedCount - countBeforeReopen) new presentations and \(scene.text(counts))"
      )
    }
    dialogs.dismissDialog(editor, notifyClose: false)
    press("flash")
    guard dialogs.openDialogIds.isEmpty, dialogs.presentedCount == countBeforeReopen + 2,
      scene.text(counts) == "1/6"
    else { fatalError("open followed by close left the sheet up or lost a close") }
    window.close()
    guard host.retired, current.items.isEmpty else { fatalError("leaked status items") }
  }
}
