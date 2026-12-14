extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView, macCoreOffMain == expectsWorker
    else { fatalError("missing window or wrong owner") }

    func find(_ name: String) -> UInt32? { host.testIds.first { $0.value == name }?.key }
    func text(_ name: String) -> String? { find(name).flatMap { host.snapshot?.text($0) } }
    func until(_ label: String, _ ready: () -> Bool) {
      let deadline = Date().addingTimeInterval(4)
      while !ready() {
        if Date() > deadline { fatalError("\(label) received \(text("events") ?? "no events")") }
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
      }
    }
    // The app appends F for focus, C for change, B for blur, S for submit and j for the list key.
    var events = ""
    func expect(_ suffix: String) {
      events += suffix
      until(events) { text("events") == events }
    }
    func press(_ name: String) {
      guard let id = find(name), host.performAccessiblePress(id) else {
        fatalError("press \(name)")
      }
    }
    func key() {
      host.keyDown(
        with: NSEvent.keyEvent(
          with: .keyDown, location: .zero, modifierFlags: [],
          timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
          context: nil, characters: "j", charactersIgnoringModifiers: "j", isARepeat: false,
          keyCode: 38)!)
    }
    until("mounted fields") { find("code") != nil }
    guard let field = host.views[find("subject")!] as? SceneTextField,
      let area = (host.views[find("note")!] as? SceneTextAreaScroll)?.textArea,
      let secure = host.views[find("code")!] as? SceneSecureTextField
    else { fatalError("missing editors") }
    func contentBox(_ phase: Int) {
      window.layoutIfNeeded()
      let inset = phase == 1
      let rect = field.cell!.drawingRect(forBounds: field.bounds)
      guard !field.isBezeled, !field.isBordered, !field.drawsBackground,
        rect.minX == (inset ? 19 : 0), rect.maxX == field.bounds.width - (inset ? 7 : 0),
        abs(rect.midY - field.bounds.midY - (inset ? 2 : 0)) <= 0.5
      else {
        fatalError("subject box \(phase) \(rect) in \(field.bounds), bezel \(field.isBezeled)")
      }
      guard let scroll = area.enclosingScrollView, scroll.borderType == .noBorder,
        !scroll.drawsBackground, let container = area.textContainer,
        container.lineFragmentPadding == 0,
        area.textContainerOrigin == NSPoint(x: inset ? 15 : 0, y: inset ? 3 : 8),
        container.size.width == area.bounds.width - (inset ? 20 : 0)
      else {
        fatalError(
          "message box \(phase) \(area.textContainerOrigin), width \(area.textContainer?.size.width ?? -1) of \(area.bounds.width)"
        )
      }
    }
    contentBox(0)
    guard let prompt = area.subviews.compactMap({ $0 as? NSTextField }).first,
      prompt.stringValue == "Write a message", prompt.frame.origin == area.textContainerOrigin,
      prompt.frame.width == area.bounds.width
    else { fatalError("message placeholder missed its content box") }
    precondition(window.makeFirstResponder(host))
    window.becomeKey()
    window.resignKey()
    RunLoop.main.run(until: Date().addingTimeInterval(0.15))
    guard window.fieldEditor(false, for: nil) == nil, text("events") == "" else {
      fatalError("an inactive window prepared its field editor")
    }
    window.becomeKey()
    RunLoop.main.run(until: Date().addingTimeInterval(0.01))
    precondition(window.fieldEditor(false, for: nil) == nil, "editor prepared during first display")
    // Repeated list keys cross the initial preparation deadline. A
    // run-loop wait between two keys is still part of the interaction.
    for _ in 0..<6 {
      key()
      events += "j"
      RunLoop.main.run(until: Date().addingTimeInterval(0.025))
      precondition(window.fieldEditor(false, for: nil) == nil, "editor prepared during list input")
    }
    until("list keys before editing") { text("events") == events }
    let rows = find("rows")!
    for offset in [40, 80, 120, 80, 40, 0] {
      precondition(scriptAppScroll(host, rows, Double(offset)))
      RunLoop.main.run(until: Date().addingTimeInterval(0.025))
      precondition(window.fieldEditor(false, for: nil) == nil, "editor prepared during scrolling")
    }
    precondition(scriptAppScrollSettle(host, rows))
    until("prepare the shared editor at idle") { window.fieldEditor(false, for: nil) != nil }
    guard let prepared = window.fieldEditor(false, for: nil) as? NSTextView,
      prepared.window == nil, prepared.delegate == nil, prepared.string.isEmpty,
      prepared.selectedRange() == NSRange(location: 0, length: 0),
      window.firstResponder === host, field.currentEditor() == nil, text("events") == events
    else { fatalError("editor preparation started editing") }
    press("start")
    expect("F")
    guard let editor = field.activeEditor, editor === prepared else {
      fatalError("did not reuse the window editor")
    }
    func checkEditor(_ input: NSTextField, _ editing: NSTextView, inset: CGFloat) {
      window.layoutIfNeeded()
      let bounds = input.convert(editing.visibleRect, from: editing)
      guard abs(bounds.minX - inset) <= 0.5, abs(bounds.maxX - (input.bounds.maxX - inset)) <= 0.5
      else { fatalError("editor moved to \(bounds), expected inset \(inset) in \(input.bounds)") }
    }
    func checkCaret(_ editor: NSTextView, _ rgba: UInt32) {
      guard editor.insertionPointColor == packedNSColor(rgba) else {
        fatalError(
          "caret \(String(describing: editor.insertionPointColor)), expected \(packedNSColor(rgba))"
        )
      }
    }
    checkEditor(field, editor, inset: 0)
    checkCaret(editor, 0xed18_18ff)
    guard field.focusRingType == .none, field.cell?.focusRingType == NSFocusRingType.none,
      secure.focusRingType == .default
    else { fatalError("outline must suppress only the authored control's focus ring") }
    // Mirror a change made through the native editor's Substitutions menu.
    precondition(editor.isAutomaticQuoteSubstitutionEnabled)
    editor.isAutomaticQuoteSubstitutionEnabled = false
    editor.insertText("x", replacementRange: NSRange(location: 0, length: 0))
    host.refreshAllAppearances()
    guard !editor.isAutomaticQuoteSubstitutionEnabled else {
      fatalError("a field refresh reset the user's quote setting")
    }
    let original = field.fieldHints
    field.fieldHints = MacFieldHints(
      placeholder: "Subject", coloured: 0, light: 0, dark: 0, secure: 0, multiple: 0,
      correctionOff: 0, spellingOff: 0, substitutionsOff: 2)
    precondition(
      !editor.isAutomaticDashSubstitutionEnabled && !editor.isAutomaticQuoteSubstitutionEnabled)
    field.fieldHints = original
    precondition(
      editor.isAutomaticDashSubstitutionEnabled && !editor.isAutomaticQuoteSubstitutionEnabled)
    guard editor.string == "x", text("saved-subject") == "" else {
      fatalError("refresh replaced or committed the single-line draft: \(editor.string)")
    }
    press("finish")
    until("return to list") { window.firstResponder === host }
    key()
    expect("CBj")
    precondition(text("saved-subject") == "x")
    guard window.makeFirstResponder(area) else { fatalError("focus note") }
    expect("F")
    guard area.focusRingType == .none,
      area.enclosingScrollView?.focusRingType == NSFocusRingType.none,
      field.focusRingType == .none
    else { fatalError("focus or refresh restored a suppressed ring") }
    let initialAppearance = window.appearance
    window.appearance = NSAppearance(named: .darkAqua)
    host.refreshAllAppearances()
    checkCaret(area, 0xbbff_aaff)
    window.appearance = NSAppearance(named: .aqua)
    host.refreshAllAppearances()
    checkCaret(area, 0x187c_35ff)
    window.appearance = initialAppearance
    host.refreshAllAppearances()
    precondition(area.isAutomaticTextReplacementEnabled)
    area.isAutomaticTextReplacementEnabled = false
    area.insertText("海🌊", replacementRange: NSRange(location: 0, length: 0))
    host.refreshAllAppearances()
    guard !area.isAutomaticTextReplacementEnabled else {
      fatalError("a text area refresh reset the user's replacement setting")
    }
    guard area.string == "海🌊", text("saved-note") == "" else { fatalError("lost multiline draft") }
    guard window.makeFirstResponder(secure) else { fatalError("focus secure field") }
    expect("CBF")
    precondition(text("saved-note") == "海🌊")
    guard let hidden = secure.currentEditor() as? NSTextView else { fatalError("missing editor") }
    guard let cell = secure.cell as? NSSecureTextFieldCell, cell.echosBullets,
      !secure.isBezeled
    else { fatalError("bare password field lost its secure cell") }
    checkEditor(secure, hidden, inset: 7)
    checkCaret(hidden, 0xfb71_25ff)
    hidden.insertText("7", replacementRange: NSRange(location: 0, length: 0))
    host.refreshAllAppearances()
    guard secure.stringValue == "7" else { fatalError("lost secure draft") }
    guard window.makeFirstResponder(host) else { fatalError("blur secure field") }
    key()
    expect("CBj")
    guard window.makeFirstResponder(field) else { fatalError("refocus") }
    expect("F")
    guard window.makeFirstResponder(host) else { fatalError("blur unchanged field") }
    expect("B")
    press("start")
    expect("F")
    guard let value = field.activeEditor else { fatalError("refocus subject") }
    precondition(
      value.isAutomaticQuoteSubstitutionEnabled, "shared editor retained the old override")
    value.insertText("order", replacementRange: NSRange(location: 0, length: 1))
    value.setSelectedRange(NSRange(location: 1, length: 2))
    window.resignKey()
    window.becomeKey()
    RunLoop.main.run(until: Date().addingTimeInterval(0.15))
    precondition(field.activeEditor === value && value.string == "order")
    press("start")
    host.refreshAllAppearances()
    precondition(value.selectedRange() == NSRange(location: 1, length: 2))
    value.keyDown(
      with: NSEvent.keyEvent(
        with: .keyDown, location: .zero, modifierFlags: [],
        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
        context: nil, characters: "\r", charactersIgnoringModifiers: "\r", isARepeat: false,
        keyCode: 36)!)
    until("submit must read the committed value") { text("submitted") == "order" }
    guard window.makeFirstResponder(host) else { fatalError("blur after submit") }
    expect("CSB")
    guard window.makeFirstResponder(area) else { fatalError("refocus note") }
    expect("F")
    let end = NSRange(location: area.string.utf16.count, length: 0)
    area.setMarkedText("あ", selectedRange: NSRange(location: 1, length: 0), replacementRange: end)
    host.refreshAllAppearances()
    precondition(area.hasMarkedText() && !host.commitActiveFieldDraft())
    precondition(text("saved-note") == "海🌊")
    area.insertText("愛", replacementRange: area.markedRange())
    host.refreshAllAppearances()
    precondition(host.commitActiveFieldDraft())
    expect("C")
    precondition(text("saved-note") == "海🌊愛")
    guard window.makeFirstResponder(host) else { fatalError("blur after review") }
    expect("B")
    guard let copies = host.views[find("copies")!] as? NSTokenField,
      window.makeFirstResponder(copies), let copy = copies.currentEditor() as? NSTextView
    else { fatalError("focus recipients") }
    expect("F")
    checkCaret(copy, 0xcc22_88ff)
    let spelling = copy.isContinuousSpellCheckingEnabled
    copy.isContinuousSpellCheckingEnabled = !spelling
    copy.insertText("list@example.test", replacementRange: copy.selectedRange())
    host.refreshAllAppearances()
    guard copy.isContinuousSpellCheckingEnabled != spelling else {
      fatalError("a recipient refresh reset the user's spelling setting")
    }
    precondition(text("saved-copies") == "" && copy.string == "list@example.test")
    precondition(host.commitActiveFieldDraft())
    expect("C")
    precondition(text("saved-copies") == "list@example.test")
    guard window.makeFirstResponder(host) else { fatalError("blur recipients") }
    expect("B")
    key()
    expect("j")
    guard let step = host.views[find("step")!],
      let option = host.views[find("option")!] as? SceneControlView,
      let inner = host.views[find("inner")!] as? SceneControlView,
      let query = host.views[find("query")!] as? SceneTextField,
      let size = host.views[find("size")!]
    else { fatalError("missing Tab controls") }
    guard option.focusRingType == .exterior, inner.focusRingType == .none,
      query.focusRingType == .default
    else { fatalError("outline leaked between controls") }
    syncMacFocusRing(inner, 0)
    precondition(inner.focusRingType == .exterior, "recycled button lost its ring")
    syncMacFocusRing(inner, host.snapshot!.node(inner.nodeId)!.flags)
    precondition(inner.focusRingType == .none)
    guard query.isBezeled, query.bezelStyle == .roundedBezel else {
      fatalError("plain field lost its native rounded bezel")
    }
    func order(_ phase: Int) {
      if phase < 3 { contentBox(phase) }
      host.rebuildKeyViewLoopIfNeeded()
      var expected = [step]
      if phase != 1 { expected.append(option) }
      if phase != 3 { expected.append(inner) }
      if phase != 3 && phase != 9 { expected.append(query) }
      if phase != 5 { expected.append(size) }
      expected.append(field)
      if phase != 7 { expected.append(area) }
      expected.append(secure)
      for (index, pair) in zip(expected, expected.dropFirst()).enumerated() {
        guard pair.0.nextKeyView === pair.1, pair.1.previousKeyView === pair.0 else {
          fatalError("wrong Tab order at step \(phase), link \(index)")
        }
      }
      guard option.acceptsFirstResponder == (phase != 1),
        inner.acceptsFirstResponder == (phase != 3), query.isEnabled == (phase != 3),
        query.isEditable == (phase != 3 && phase != 9)
      else { fatalError("native controls retained stale availability at step \(phase)") }
    }
    order(0)
    let rebuilds = host.keyLoopRebuildCount
    key()
    expect("j")
    order(0)
    precondition(host.keyLoopRebuildCount == rebuilds, "typing invalidated Tab order")
    for phase in [1, 2, 3, 4, 5, 6, 7, 8, 9, 0] {
      let before = host.keyLoopRebuildCount
      press("step")
      until("step \(phase)") { text("current") == "Step \(phase)" }
      precondition(host.keyLoopRebuildCount == before, "eager Tab work")
      if phase == 5 {
        window.selectKeyView(preceding: field)
        guard let findEditor = query.currentEditor() as? NSTextView else {
          fatalError("Shift-Tab missed Find")
        }
        guard findEditor === prepared, findEditor.insertionPointColor == .textInsertionPointColor
        else { fatalError("the shared editor retained another field's caret") }
      } else if phase == 7 {
        window.selectKeyView(following: field)
        guard secure.currentEditor() != nil else { fatalError("Tab missed secure field") }
      } else {
        window.selectKeyView(following: field)
        guard window.firstResponder === area else { fatalError("Tab missed note") }
      }
      precondition(window.makeFirstResponder(host))
      precondition(host.keyLoopRebuildCount == before + 1)
      order(phase)
      precondition(host.keyLoopRebuildCount == before + 1)
    }
    if !window.isKeyWindow { window.becomeKey() }
    precondition(window.makeFirstResponder(host))
    func stroke(_ name: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = []) -> NSEvent {
      NSEvent.keyEvent(
        with: .keyDown, location: .zero, modifierFlags: flags,
        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
        context: nil, characters: name, charactersIgnoringModifiers: name, isARepeat: false,
        keyCode: code)!
    }
    precondition(host.performKeyEquivalent(with: stroke("k", 40, .command)))
    if macCoreOffMain {
      window.sendEvent(stroke("n", 45))
      window.sendEvent(stroke("o", 31))
      let select = stroke("a", 0, .command)
      precondition(window.performKeyEquivalent(with: select), "Select All escaped the focus change")
    }
    window.sendEvent(stroke("i", 34))
    window.sendEvent(stroke("n", 45))
    until("typing immediately after the shortcut") {
      field.activeEditor?.string.hasSuffix("in") == true
    }
    guard field.activeEditor?.string == "in" else {
      fatalError("Select All missed queued text: \(field.activeEditor?.string ?? "no editor")")
    }
    precondition(window.makeFirstResponder(host))
    until("committed subject") { text("saved-subject") == "in" }
    // Ordinary key handlers can also request focus without publishing a new scene.
    window.sendEvent(stroke("/", 44))
    window.sendEvent(stroke("n", 45))
    window.sendEvent(stroke("o", 31))
    until("typing after a key handler requested focus") { field.activeEditor?.string == "no" }
    precondition(window.makeFirstResponder(host))
    until("committed new subject") { text("saved-subject") == "no" }
    // A shortcut without a focus command must return input to the list exactly once.
    precondition(host.performKeyEquivalent(with: stroke("u", 32, .command)))
    window.sendEvent(stroke("a", 0))
    window.sendEvent(stroke("b", 11))
    until("list keys after shortcut") {
      text("current") == "Step 1" && text("events")?.hasSuffix("ab") == true
    }
    if macCoreOffMain {
      precondition(host.performKeyEquivalent(with: stroke("u", 32, .command)))
      window.sendEvent(stroke("x", 7))
      window.resignKey()
      window.becomeKey()
      until("canceled shortcut") { text("current") == "Step 2" }
      window.sendEvent(stroke("j", 38))
      until("discard keys on window change") { text("events")?.hasSuffix("abj") == true }
    }
    // The destination does not exist when AppKit receives the first key.
    precondition(find("filter") == nil)
    let beforeShortcuts = text("events")!
    precondition(host.performKeyEquivalent(with: stroke("u", 32, .command)))
    window.sendEvent(stroke("j", 38))
    precondition(host.performKeyEquivalent(with: stroke("l", 37, .command)))
    window.sendEvent(stroke("i", 34))
    window.sendEvent(stroke("n", 45))
    until("newly mounted filter") {
      text("filter-value") == "in" && text("events") == beforeShortcuts + "j"
    }
    guard let filter = host.views[find("filter")!] as? SceneTextField,
      let editing = filter.activeEditor
    else { fatalError("missing painted filter") }
    checkEditor(filter, editing, inset: 11)
    checkCaret(editing, 0xcc22_88ff)
    editing.insertText("x", replacementRange: NSRange(location: 2, length: 0))
    until("update padding during typing") { text("filter-value") == "inx" }
    checkEditor(filter, editing, inset: 17)
    checkCaret(editing, 0x5773_dfff)
    guard filter.activeEditor === editing,
      editing.selectedRange() == NSRange(location: 3, length: 0)
    else { fatalError("updating the active box lost the insertion point") }
    editing.insertText("", replacementRange: NSRange(location: 2, length: 1))
    until("restore padding during typing") { text("filter-value") == "in" }
    checkEditor(filter, editing, inset: 11)
    checkCaret(editing, 0xcc22_88ff)
    func mark(_ view: NSTextView, _ value: String) {
      let end = NSRange(location: view.string.utf16.count, length: 0)
      let caret = NSRange(location: value.utf16.count, length: 0)
      view.setMarkedText("か", selectedRange: NSRange(location: 1, length: 0), replacementRange: end)
      view.setMarkedText(value, selectedRange: caret, replacementRange: view.markedRange())
      let range = view.markedRange()
      host.refreshAllAppearances()
      guard view.hasMarkedText(), view.markedRange() == range,
        (view.string as NSString).substring(with: range) == value, !host.commitActiveFieldDraft()
      else { fatalError("a refresh disturbed composition") }
    }
    guard let draft = (host.views[find("draft")!] as? SceneTextAreaScroll)?.textArea,
      window.makeFirstResponder(draft)
    else { fatalError("focus draft") }
    let prior = text("events")!
    mark(draft, "海")
    guard text("draft-value") == "", text("events") == prior else {
      fatalError("unconfirmed text reached the app")
    }
    guard window.makeFirstResponder(host) else { fatalError("blur draft") }
    until("blur draft") { text("events")?.last == "B" }
    guard text("events") == prior + "IB", text("draft-value") == "海", draft.string == "海",
      !draft.hasMarkedText()
    else {
      fatalError(
        "blur lost or repeated the edit, UI \(draft.string), app \(text("draft-value") ?? "-")")
    }
    guard window.makeFirstResponder(draft) else { fatalError("refocus draft") }
    mark(draft, "風")
    guard host.performKeyEquivalent(with: stroke("j", 38, .command)) else {
      fatalError("missing review shortcut")
    }
    until("review draft") { text("reviewed") != "" }
    guard text("reviewed") == "海風|in", text("events") == prior + "IBI",
      window.firstResponder === draft, !draft.hasMarkedText()
    else { fatalError("review read stale text \(text("reviewed") ?? "-")") }
    guard window.makeFirstResponder(filter), let input = filter.activeEditor else {
      fatalError("refocus filter")
    }
    mark(input, "語")
    guard
      !filter.control(
        filter, textView: input, doCommandBy: #selector(NSResponder.insertNewline(_:))),
      input.hasMarkedText(), text("filter-value") == "in"
    else { fatalError("Return submitted marked text") }
    guard host.performKeyEquivalent(with: stroke("j", 38, .command)) else {
      fatalError("missing filter review shortcut")
    }
    until("review filter") { text("reviewed") != "海風|in" }
    guard text("reviewed") == "海風|in語", !input.hasMarkedText(), filter.activeEditor === input
    else { fatalError("review missed the single line edit") }
    // The edit disables the command. Use a second shortcut as a barrier
    // so a late worker press cannot make this check pass accidentally.
    let priorStep = text("current")
    mark(input, "止")
    guard host.performKeyEquivalent(with: stroke("j", 38, .command)),
      host.performKeyEquivalent(with: stroke("u", 32, .command))
    else { fatalError("missing review or step shortcut") }
    until("disable review") { text("filter-value") == "in語止" && text("current") != priorStep }
    guard text("reviewed") == "海風|in語", !input.hasMarkedText()
    else { fatalError("review ran after the edit disabled it") }
    // Two spellings of the same glyph compare equal in Swift. The app
    // must receive exactly what the editor committed and vice versa.
    let combined = "\u{e9}"
    let split = "e\u{301}"
    guard window.makeFirstResponder(host) else { fatalError("leave filter") }
    func resetFields() {
      press("reset")
      until("reset fields") { text("saved-subject")?.utf8.elementsEqual(combined.utf8) == true }
      guard field.stringValue.utf8.elementsEqual(combined.utf8) else {
        fatalError("subject refresh")
      }
      guard area.string.utf8.elementsEqual(combined.utf8) else { fatalError("note refresh") }
      guard secure.stringValue.utf8.elementsEqual(combined.utf8) else {
        fatalError("secure refresh")
      }
      let address = (copies.objectValue as? [String])?.first
      guard address?.utf8.elementsEqual((combined + "@example.test").utf8) == true else {
        fatalError("token refresh")
      }
    }
    resetFields()
    events = text("events")!
    func replace(_ control: NSView, _ replacement: String) {
      guard window.makeFirstResponder(control),
        let editor = window.firstResponder as? NSTextView
      else { fatalError("focus for replacement") }
      expect("F")
      editor.insertText(
        replacement, replacementRange: NSRange(location: 0, length: editor.string.utf16.count))
      guard editor.string.utf8.elementsEqual(replacement.utf8) else {
        fatalError("editor changed spelling")
      }
    }
    replace(field, split)
    guard let subjectEditor = field.activeEditor,
      field.control(
        field, textView: subjectEditor, doCommandBy: #selector(NSResponder.insertNewline(_:)))
    else { fatalError("submit subject") }
    until("submit replacement") { text("submitted") != "order" }
    guard text("submitted")?.utf8.elementsEqual(split.utf8) == true else {
      fatalError("submitted stale bytes \(Array((text("submitted") ?? "").utf8))")
    }
    guard window.makeFirstResponder(host) else { fatalError("leave subject") }
    expect("CSB")
    replace(area, split)
    guard window.makeFirstResponder(host) else { fatalError("leave note") }
    expect("CB")
    guard text("saved-note")?.utf8.elementsEqual(split.utf8) == true else {
      fatalError("lost saved-note spelling")
    }
    replace(secure, split)
    guard window.makeFirstResponder(host) else { fatalError("leave secure field") }
    expect("CB")
    guard text("code")?.utf8.elementsEqual(split.utf8) == true else {
      fatalError("lost code spelling")
    }
    let address = split + "@example.test"
    replace(copies, address)
    guard window.makeFirstResponder(host) else { fatalError("leave copies") }
    expect("CB")
    guard text("saved-copies")?.utf8.elementsEqual(address.utf8) == true else {
      fatalError("lost saved-copies spelling")
    }
    resetFields()
    func recent(_ prefix: String, _ index: Int) -> [String] {
      copies.delegate?.tokenField?(
        copies, completionsForSubstring: prefix, indexOfToken: index,
        indexOfSelectedItem: nil) as? [String] ?? []
    }
    guard window.makeFirstResponder(copies), let tokens = copies.currentEditor() as? NSTextView
    else { fatalError("return to copies") }
    guard recent("é@", 0).first?.utf8.elementsEqual(address.utf8) == true else {
      fatalError("refresh learned an address the user never entered")
    }
    tokens.selectAll(nil)
    tokens.insertText("team-typo@example.test", replacementRange: tokens.selectedRange())
    let draftSuggestions = recent("team", 0)
    tokens.selectAll(nil)
    tokens.deleteBackward(nil)
    guard recent("team", 0).isEmpty && draftSuggestions.isEmpty else {
      fatalError("completion learned an abandoned draft")
    }
    let red = "team-red@example.test"
    let blue = "team-blue@example.test"
    let green = "team-green@example.test"
    tokens.insertText(red + "; " + blue, replacementRange: tokens.selectedRange())
    tokens.insertNewline(nil)
    tokens.setSelectedRange(NSRange(location: 0, length: 0))
    tokens.insertText(green, replacementRange: tokens.selectedRange())
    tokens.insertText(",", replacementRange: tokens.selectedRange())
    guard copies.objectValue as? [String] == [green, red, blue],
      recent("team", 3).isEmpty, recent("TEAM", 0) == [green]
    else { fatalError("suggested a recipient from another position") }
    guard window.makeFirstResponder(host) else { fatalError("leave team") }
    until("team addresses") { text("saved-copies") == [green, red, blue].joined(separator: ", ") }
    guard window.makeFirstResponder(copies), let again = copies.currentEditor() as? NSTextView
    else { fatalError("return for completions") }
    again.selectAll(nil)
    again.deleteBackward(nil)
    let ordered = recent("team", 0)
    guard ordered == [green, blue, red] else {
      fatalError("blur changed the order of recent addresses \(ordered)")
    }
    let last = "team-last@example.test"
    again.insertText(blue, replacementRange: again.selectedRange())
    again.insertNewline(nil)
    again.setSelectedRange(NSRange(location: 0, length: 0))
    again.insertText(last, replacementRange: again.selectedRange())
    guard window.makeFirstResponder(host) else { fatalError("commit last on blur") }
    until("last recipient") { text("saved-copies") == last + ", " + blue }
    guard window.makeFirstResponder(copies), let review = copies.currentEditor() as? NSTextView
    else { fatalError("review recent addresses") }
    review.selectAll(nil)
    review.deleteBackward(nil)
    guard recent("team", 0) == [last, blue, green, red] else {
      fatalError("blur failed to remember only the unfinished recipient")
    }
    guard window.makeFirstResponder(host) else { fatalError("leave copies after review") }
    until("clear copies") { text("saved-copies") == "" }
    let typed = "海@example.test"
    func composeRecipient(updates: [String], expected: String) {
      guard window.makeFirstResponder(copies), let editor = copies.currentEditor() as? NSTextView
      else { fatalError("compose recipient") }
      mark(editor, typed)
      let range = editor.markedRange()
      for value in updates {
        guard host.deliverFieldText(nodeId: find("copies")!, value: value) else {
          fatalError("update recipients during composition")
        }
        until("refresh copies") { text("saved-copies") == value }
        guard editor.markedRange() == range,
          (editor.string as NSString).substring(with: range) == typed
        else { fatalError("refresh interrupted recipient composition") }
      }
      guard window.makeFirstResponder(host) else { fatalError("leave composing recipient") }
      guard copies.objectValue as? [String] == [expected] else {
        fatalError("expected \(expected) after blur, got \(String(describing: copies.objectValue))")
      }
      until("commit composed recipient") {
        text("saved-copies") == expected && text("events")?.last == "B"
      }
    }
    composeRecipient(updates: ["withdrawn@example.test", ""], expected: typed)
    composeRecipient(updates: ["kept@example.test"], expected: "kept@example.test")
    guard !draft.subviews.contains(where: { $0 is NSTextField }) else {
      fatalError("a draft without a placeholder mounted a label")
    }
    let noteSpelling = area.isContinuousSpellCheckingEnabled
    guard let scroll = draft.enclosingScrollView, let parent = scroll.superview,
      draft.isContinuousSpellCheckingEnabled
    else { fatalError("draft lost spelling on blur") }
    scroll.removeFromSuperview()
    parent.addSubview(scroll)
    guard draft.isContinuousSpellCheckingEnabled else {
      fatalError("moving the draft stopped spelling")
    }
    guard let to = host.views[find("draft-to")!] as? NSTokenField,
      window.makeFirstResponder(to), let addressEditor = to.currentEditor() as? NSTextView
    else { fatalError("focus draft recipients") }
    guard let cell = to.cell as? NSTokenFieldCell, !to.isBezeled, !to.isBordered,
      !to.drawsBackground, to.layer?.borderWidth == 1, to.layer?.cornerRadius == 6,
      to.layer?.backgroundColor == packedNSColor(0xeaf2_ffff).cgColor,
      to.textColor == packedNSColor(0x1837_5aff),
      let hint = to.placeholderAttributedString, hint.string == "To",
      hint.attribute(.foregroundColor, at: 0, effectiveRange: nil) as? NSColor
        == packedNSColor(0x365a_b7ff)
    else { fatalError("recipient field ignored its border, colors or placeholder") }
    precondition(cell.drawingRect(forBounds: to.bounds).minX == 10)
    checkEditor(to, addressEditor, inset: 10)
    addressEditor.insertText(red, replacementRange: addressEditor.selectedRange())
    until("draft address") { text("addresses") == red }
    checkEditor(to, addressEditor, inset: 14)
    guard to.currentEditor() === addressEditor, addressEditor.string == red,
      addressEditor.selectedRange() == NSRange(location: red.utf16.count, length: 0)
    else { fatalError("insetting the recipient editor committed its draft or lost the selection") }
    addressEditor.insertNewline(nil)
    precondition(
      addressEditor.attributedString().attribute(.attachment, at: 0, effectiveRange: nil) != nil)
    guard window.makeFirstResponder(host) else { fatalError("leave draft address") }
    press("open-filter")
    until("close draft") { find("draft") == nil }
    guard scroll.documentView == nil, (to.objectValue as? [String])?.isEmpty == true,
      to.delegate == nil, to.target == nil
    else { fatalError("detached controls still own draft state") }
    guard !draft.isContinuousSpellCheckingEnabled,
      area.isContinuousSpellCheckingEnabled == noteSpelling
    else { fatalError("text checking survived draft removal or changed another editor") }
    press("open-filter")
    until("new draft") { find("draft") != nil }
    guard let fresh = (host.views[find("draft")!] as? SceneTextAreaScroll)?.textArea,
      fresh !== draft, fresh.isContinuousSpellCheckingEnabled, fresh.string == draft.string
    else { fatalError("reopened draft lost text or spelling") }
    guard fresh.enclosingScrollView === scroll, draft.enclosingScrollView == nil,
      fresh.selectedRange().location == 0, !fresh.editorUndo.canUndo
    else { fatalError("expected the same scroll view around a clean editor") }
    guard host.views[find("draft-to")!] === to, window.makeFirstResponder(to),
      let entered = to.currentEditor() as? NSTextView, entered.string.isEmpty,
      entered.selectedRange() == NSRange(location: 0, length: 0), text("addresses") == ""
    else { fatalError("expected a reused token field with no prior draft") }
    let standard = NSTokenField(frame: to.bounds)
    guard to.isBezeled, to.bezelStyle == standard.bezelStyle,
      to.drawsBackground == standard.drawsBackground,
      to.layer?.borderWidth == 0, to.layer?.cornerRadius == 0,
      to.layer?.backgroundColor == nil, to.textColor == .labelColor,
      to.placeholderAttributedString == nil, (to.placeholderString ?? "").isEmpty
    else { fatalError("recipient field kept the previous draft's appearance") }
    // The app replaces the recipients. Before AppKit takes that revision, the
    // user begins an address in the same field.
    if macCoreOffMain {
      guard let session = host.session, let snapshot = host.snapshot, let id = find("reset"),
        let button = snapshot.node(id)
      else { fatalError("missing reset command") }
      let target = ExactSceneTarget(
        revision: snapshot.header.revision, node: id, generation: button.generation)
      precondition(postAppPress(session, target, snapshot))
      // Take without pumping the main run loop, which would apply the reset.
      let deadline = Date().addingTimeInterval(4)
      let reset: Revision
      while true {
        if let raw = exact_session_take(session) {
          reset = Revision(raw)
          break
        }
        precondition(Date() < deadline, "missing recipient reset")
        Thread.sleep(forTimeInterval: 0.001)
      }
      entered.insertText(green, replacementRange: entered.selectedRange())
      try! host.apply(reset)
      precondition(text("addresses") == "older@example.test")
      precondition(entered.string == green, "the older frame rewrote the draft")
      var ack = ExactSceneAcknowledgement(
        session: reset.header.session, revision: reset.header.revision,
        generation: reset.header.generation)
      precondition(acknowledgeAppRevision(host, session, &ack))
    } else {
      entered.insertText(green, replacementRange: entered.selectedRange())
    }
    until("new recipient reached the new draft") { text("addresses") == green }
    guard to.currentEditor() === entered, entered.string == green,
      entered.selectedRange() == NSRange(location: green.utf16.count, length: 0)
    else { fatalError("a previous update turned the unfinished recipient into a token") }
    entered.insertText("x", replacementRange: entered.selectedRange())
    until("continue typing the recipient") { text("addresses") == green + "x" }
    press("reset")
    until("replace settled recipients") { text("addresses") == "older@example.test" }
    guard to.objectValue as? [String] == ["older@example.test"] else {
      fatalError("the app could not replace the settled address")
    }
    guard window.makeFirstResponder(fresh) else { fatalError("edit new draft") }
    fresh.selectAll(nil)
    fresh.deleteBackward(nil)
    until("show new placeholder") { text("draft-value") == "" }
    guard let label = fresh.subviews.compactMap({ $0 as? NSTextField }).first,
      !label.isHidden, label.stringValue == "New message"
    else { fatalError("missing placeholder after reopening the editor") }
    print("Checked field transitions and Tab order, worker=\(macCoreOffMain)")
  }
}
