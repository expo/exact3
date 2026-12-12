extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    precondition(
      FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)
        .first!.path.hasPrefix(ProcessInfo.processInfo.environment["CFFIXED_USER_HOME"]!))
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView else { preconditionFailure("missing window") }
    window.layoutIfNeeded()
    RunLoop.main.run(until: Date().addingTimeInterval(0.4))

    func find(_ name: String) -> UInt32? {
      host.testIds.first { $0.value == name }?.key
    }
    func press(_ name: String) {
      guard let id = find(name) else { preconditionFailure("missing \(name)") }
      precondition(host.performAccessiblePress(id))
    }
    func capture(_ name: String) {
      window.layoutIfNeeded()
      let bitmap = host.bitmapImageRepForCachingDisplay(in: host.bounds)!
      host.cacheDisplay(in: host.bounds, to: bitmap)
      try! bitmap.representation(using: .png, properties: [:])!.write(
        to: URL(fileURLWithPath: name + ".png"))
    }
    if find("editor-body") == nil {
      capture("light")
      press("new-note-btn")
      guard let id = find("sheet-title-input") else { preconditionFailure("missing sheet") }
      host.deliverFieldText(nodeId: id, value: "Tide pools at sunrise")
      press("sheet-create")
      RunLoop.main.run(until: Date().addingTimeInterval(0.5))
    }
    capture("note")
    for name in ["sidebar-size", "list-size"] {
      let range = host.views[find(name)!] as! SceneRangeView
      precondition(range.isHidden, "binding-only slider visible")
    }
    precondition(
      host.subviews.contains { $0 is NSSplitView && !$0.isHidden }, "hidden workspace dividers")
    guard let id = find("editor-body"), let scroll = host.views[id] as? SceneTextAreaScroll else {
      preconditionFailure("No editor body")
    }
    let editor = scroll.textArea
    precondition(window.makeFirstResponder(editor))
    editor.insertText(
      "Bring the field guide and a pencil.", replacementRange: NSRange(location: 0, length: 0))
    func key(_ value: String, _ code: UInt16, shift: Bool = false) -> NSEvent {
      NSEvent.keyEvent(
        with: .keyDown, location: .zero,
        modifierFlags: shift ? [.command, .shift] : .command,
        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
        context: nil, characters: value, charactersIgnoringModifiers: value, isARepeat: false,
        keyCode: code)!
    }
    func saveCommands() -> [NSMenuItem] {
      NSApp.mainMenu!.items.flatMap { $0.submenu?.items ?? [] }.filter {
        $0.keyEquivalent == "s" && $0.keyEquivalentModifierMask == .command
      }
    }
    func expectDocumentSave() {
      let commands = saveCommands()
      guard commands.count == 1 && commands[0].action == #selector(NSDocument.save(_:)) else {
        fatalError("a background library replaced the document Save command")
      }
    }
    // The fixture never orders the library window front. Booting it and
    // editing a note must leave the application's document commands intact.
    expectDocumentSave()
    let menuHost = host.menuHostStorage as! MacMenuHost
    precondition(!menuHost.dispatchKeyEquivalent(key("s", 1)))
    window.becomeKey()
    let names = NSApp.mainMenu!.items.compactMap { $0.submenu?.title }
    precondition(
      names.filter { $0 == "File" }.count == 1 && !names.contains("Document"), "menus \(names)")
    guard let add = find("new-note-btn").flatMap({ host.views[$0] }),
      add.toolTip == "Create a note (⌘N)", add.accessibilityLabel() == "New Note",
      let create = NSApp.mainMenu?.items.first(where: { $0.submenu?.title == "File" })?
        .submenu?.items.first(where: { $0.title == "New Note" }),
      create.toolTip == add.toolTip
    else { fatalError("the new note button and File command need the same help") }
    let toolbar = MacToolbarHost(identifier: "Actions", host: host)
    let createSpec = MacToolbarHost.ItemSpec(
      identifier: "create", title: create.title, toolTip: add.toolTip, symbolName: nil,
      nodeId: find("new-note-btn")!, enabled: true)
    toolbar.sync(items: [createSpec], showBack: false)
    guard let action = toolbar.toolbar.items.first, action.label == "New Note",
      action.toolTip == create.toolTip, action.view?.toolTip == create.toolTip
    else { fatalError("toolbar lost command help") }
    let save = saveCommands()
    precondition(save.count == 1 && save[0].tag == Int(find("save-note")!), "wrong save binding")
    let chord = MacKeyChord.parse("Meta+S")!
    precondition(menuHost.shortcutIndex[chord] == [find("save-note")!], "duplicated shortcut owner")
    window.resignKey()
    expectDocumentSave()
    precondition(!menuHost.dispatchKeyEquivalent(key("s", 1)))
    precondition(!menuHost.validateMenuItem(save[0]))
    window.becomeKey()
    precondition(window.firstResponder === editor)
    // The original item is detached, even though the new menu offers Save again.
    precondition(NSApp.sendAction(save[0].action!, to: menuHost, from: save[0]))
    guard menuHost.shortcutIndex[chord] != nil else {
      fatalError("a detached Save item acted on the current note")
    }
    precondition(host.performKeyEquivalent(with: key("s", 1)), "⌘S")

    RunLoop.main.run(until: Date().addingTimeInterval(0.5))
    capture("saved")
    precondition(host.views[id] === scroll && window.firstResponder === editor, "lost focus")
    precondition(host.window?.isDocumentEdited == false, "dirty after save")
    precondition(menuHost.shortcutIndex[chord] == nil, "disabled shortcut remained live")
    let saved = editor.string
    precondition(
      host.snapshot?.text(find("word-count")!) == "7 words", "missing writing statistics")
    precondition(window.makeFirstResponder(host))
    precondition(
      !editor.performKeyEquivalent(with: key("z", 6)), "undo targeted a background editor")
    precondition(window.makeFirstResponder(editor))
    precondition(editor.performKeyEquivalent(with: key("z", 6)), "undo lost while saving")
    precondition(
      editor.string == String(saved.dropFirst("Bring the field guide and a pencil.".count)),
      "undo data")
    precondition(editor.performKeyEquivalent(with: key("Z", 6, shift: true)), "redo unavailable")
    precondition(editor.string == saved, "redo data")
    guard let workspace = host.workspaceStorage as? MacWorkspace else { preconditionFailure() }
    if !workspace.showingTable { workspace.toggleTable() }
    capture("table")
    guard let table = window.firstResponder as? NSTableView else {
      preconditionFailure("table keyboard focus")
    }
    precondition(table.selectedRow == 0, "active note not selected")
    let range = host.views[find("sidebar-size")!] as! SceneRangeView
    precondition(range.setValueFromScript("252"))
    RunLoop.main.run(until: Date().addingTimeInterval(0.1))
    let preferences = MacWorkspaceLayout.load(from: .standard)
    precondition(
      preferences.table && preferences.widths["sidebar-size"] == 252, "unrecorded layout")
    precondition(workspace.focus(workspace.options.documentField))
    precondition(window.firstResponder === editor)
    host.rebuildKeyViewLoopIfNeeded()
    precondition(editor.nextKeyView != nil, "body missing in Tab order")
    window.setContentSize(NSSize(width: 820, height: 570))
    window.layoutIfNeeded()
    RunLoop.main.run(until: Date().addingTimeInterval(0.15))
    capture("narrow")
    for name in ["save-note", "delete-btn", "editor-body"] {
      let view = host.views[find(name)!]!
      let frame = host.convert(view.bounds, from: view)
      precondition(host.bounds.contains(frame), "clipped \(name): \(frame)")
    }
    window.appearance = NSAppearance(named: .darkAqua)
    host.appearance = window.appearance
    host.refreshAllAppearances()
    capture("dark")
    precondition(range.slider.doubleValue < 252, "pane failed to shrink")
    window.setContentSize(NSSize(width: 1160, height: 760))
    window.layoutIfNeeded()
    RunLoop.main.run(until: Date().addingTimeInterval(0.15))
    precondition(range.slider.doubleValue == 252, "shrink overwrote preferred width")
    table.moveColumn(0, toColumn: 1)
    workspace.toggleTable()
    workspace.toggleTable()
    let restored = window.firstResponder as! NSTableView
    precondition(restored.tableColumns[0].identifier.rawValue == "Details", "lost column order")
    func until(_ condition: () -> Bool) {
      let deadline = Date().addingTimeInterval(5)
      while !condition() && Date() < deadline {
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
      }
      precondition(condition(), "worker never settled")
    }
    until { macDraftReady(host) && !window.isDocumentEdited }
    let initial = workspace.tableWork
    host.deliverFieldText(nodeId: find("editor-title")!, value: "Cove at sunrise")
    let liveSave = saveCommands()[0]
    precondition(menuHost.validateMenuItem(liveSave))
    precondition(NSApp.sendAction(liveSave.action!, to: liveSave.target, from: liveSave))
    precondition(menuHost.shortcutIndex[chord] == nil, "File > Save did not save the title")
    until { macDraftReady(host) && !window.isDocumentEdited }
    let edited = workspace.tableWork
    let column = restored.tableColumns.first { $0.identifier.rawValue == "Title" }!
    precondition(
      restored.dataSource?.tableView?(restored, objectValueFor: column, row: 0) as? String
        == "Cove at sunrise", "stale table title")
    precondition(
      edited.pageReads == initial.pageReads && edited.reloads == initial.reloads
        && edited.rowReads == initial.rowReads + 1 && edited.patches == initial.patches + 1,
      "title edit rebuilt the note list")
    press("duplicate-btn")
    until { restored.numberOfRows == 2 && restored.selectedRow >= 0 && !window.isDocumentEdited }
    let oldTitle = workspace.text(workspace.options.documentTitle)
    let other = 1 - restored.selectedRow
    let before = workspace.tableWork
    restored.selectRowIndexes(IndexSet(integer: other), byExtendingSelection: false)
    until { workspace.text(workspace.options.documentTitle) != oldTitle && macDraftReady(host) }
    let after = workspace.tableWork
    precondition(
      after.selections > before.selections && restored.selectedRow == other, "stale selection")
    precondition(
      after.reloads == before.reloads && after.pageReads == before.pageReads
        && after.rowReads == before.rowReads, "selection rebuilt the note list")
    // Exercise the destructive acknowledgement with an isolated, real recovery file.
    cancelAppClock(host)
    until { macDraftReady(host) }
    host.deliverFieldText(nodeId: find("editor-body")!, value: "A draft to discard")
    precondition(!macDraftReady(host), "close review while a write is pending")
    until { macDraftReady(host) }
    let journal = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)
      .first!.appendingPathComponent(Bundle.main.bundleIdentifier!)
      .appendingPathComponent("library/drafts/0/draft")
    precondition(FileManager.default.fileExists(atPath: journal.path), "missing checkpoint")
    pauseMacDraft(host, true)
    var acknowledged: Bool?
    discardMacDraft(host) { acknowledged = $0 }
    precondition(acknowledged == nil, "discard blocked the window thread")
    until { acknowledged != nil }
    precondition(acknowledged == true && !FileManager.default.fileExists(atPath: journal.path))
    window.resignKey()
    expectDocumentSave()
  }
}
