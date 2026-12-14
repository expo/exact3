import AppKit

// Only committed addresses from this window participate in completion.
@MainActor private final class MacRecipients {
  private(set) var addresses: [String] = []
  var idle: [SceneRecipientField] = []

  static func store(in host: SessionView) -> MacRecipients {
    let fields = host.fieldViews
    if let store = fields.recipients as? MacRecipients { return store }
    let store = MacRecipients()
    fields.recipients = store
    return store
  }

  func remember(_ entries: [String]) {
    for address in entries where address.utf8.count <= 320 && address.contains("@") {
      addresses.removeAll { $0.caseInsensitiveCompare(address) == .orderedSame }
      addresses.insert(address, at: 0)
      if addresses.count > 64 { addresses.removeLast() }
    }
  }
}

private final class SceneRecipientCell: NSTokenFieldCell, MacInsetCell {
  var edges = NSEdgeInsets()
  override func drawingRect(forBounds rect: NSRect) -> NSRect {
    let box = contentRect(rect)
    return isBezeled || isBordered ? super.drawingRect(forBounds: box) : box
  }

  override func edit(
    withFrame rect: NSRect, in controlView: NSView, editor textObj: NSText, delegate: Any?,
    event: NSEvent?
  ) {
    let target = contentRect(rect)
    super.edit(
      withFrame: target, in: controlView, editor: textObj, delegate: delegate, event: event)
  }

  override func select(
    withFrame rect: NSRect, in controlView: NSView, editor textObj: NSText, delegate: Any?,
    start selStart: Int, length selLength: Int
  ) {
    let target = contentRect(rect)
    super.select(
      withFrame: target, in: controlView, editor: textObj, delegate: delegate,
      start: selStart, length: selLength)
  }
}

final class SceneRecipientField: NSTokenField, NSTokenFieldDelegate, MacDraftEditor {
  private(set) var nodeId: UInt32
  private weak var host: SessionView?
  private weak var history: MacRecipients?
  private var writingSettings = MacWritingSettings(nil) {
    didSet { writingSettings.apply(to: editor, replacing: oldValue) }
  }
  private var authored = ""
  private var published = ""
  private var deferredValue: String?
  private var writing = false
  private var echoes: [String] = []
  var changeOnly = false

  static func mount(_ id: UInt32, in host: SessionView) -> (NSView, Bool) {
    let parked = MacRecipients.store(in: host).idle.popLast()
    parked?.prepareForReuse()
    let field = parked ?? SceneRecipientField(nodeId: id)
    field.nodeId = id
    field.host = host
    field.delegate = field
    field.target = field
    field.action = #selector(submitAddresses)
    return (field, parked != nil)
  }

  private init(nodeId: UInt32) {
    self.nodeId = nodeId
    super.init(frame: .zero)
    cell = SceneRecipientCell(textCell: "")
    isBezeled = true
    drawsBackground = true
    tokenizingCharacterSet = CharacterSet(charactersIn: ",;\r\n")
    isSelectable = true
    usesSingleLineMode = true
    lineBreakMode = .byClipping
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneRecipientField programmatically")
  }

  private var editor: NSTextView? { currentEditor() as? NSTextView }

  override func viewDidMoveToSuperview() {
    super.viewDidMoveToSuperview()
    guard superview == nil, let host, host.views[nodeId] !== self,
      host.session != nil, currentEditor() == nil
    else { return }
    // Keep enough detached controls for To, Cc and Bcc. Never carry
    // addresses, worker echoes or a completion policy into another draft.
    let store = MacRecipients.store(in: host)
    guard store.idle.count < 3 else { return }
    self.host = nil
    history = nil
    delegate = nil
    target = nil
    action = nil
    nextKeyView = nil
    echoes.removeAll()
    deferredValue = nil
    authored = ""
    published = ""
    objectValue = [String]()
    placeholderString = nil
    appearance = nil
    setAccessibilityLabel(nil)
    setAccessibilityIdentifier("")
    store.idle.append(self)
  }

  override func layout() {
    super.layout()
    alignMacEditor()
  }

  override func becomeFirstResponder() -> Bool {
    let focused = super.becomeFirstResponder()
    if focused {
      writingSettings.apply(to: editor)
      host?.deliverFieldFocus(nodeId: nodeId, focused: true)
    }
    return focused
  }

  func configure(_ snapshot: Snapshot, hints: MacFieldHints?) {
    guard let host else { return }
    writingSettings = MacWritingSettings(hints)
    // Email defaults to the email content type. autocomplete="off" clears it.
    if let row: ExactSceneFieldHints = snapshot.row(nodeId, .fieldhints), row.content != 0 {
      history = MacRecipients.store(in: host)
    } else {
      history = nil
    }
    applyValue(snapshot.text(nodeId))
  }

  private func split(_ value: String) -> [String] {
    value.components(separatedBy: tokenizingCharacterSet)
      .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
  }

  private var entries: [String] { objectValue as? [String] ?? [] }

  private func applyValue(_ value: String) {
    deferredValue = nil
    // The worker can echo several earlier drafts while the caret is already
    // inside the next address. Assigning objectValue would tokenize that draft.
    if let seen = echoes.lastIndex(where: { sameMacFieldValue($0, value) }) {
      authored = value
      echoes.removeFirst(seen + 1)
      return
    }
    guard !sameMacFieldValue(value, authored) else { return }
    if editor?.hasMarkedText() == true {
      deferredValue = value
      return
    }
    authored = value
    echoes.removeAll()
    let addresses = split(value)
    published = addresses.joined(separator: ", ")
    writing = true
    objectValue = addresses
    writing = false
  }

  @discardableResult
  func commitDraft(to host: SessionView, id: UInt32) -> Bool {
    guard id == nodeId, host.views[nodeId] === self else { return false }
    let value = entries.flatMap(split).joined(separator: ", ")
    guard !sameMacFieldValue(value, published) else { return true }
    let previous = published
    published = value
    echoes.append(value)
    if echoes.count > 32 { echoes.removeFirst() }
    if host.deliverFieldText(nodeId: nodeId, value: value) { return true }
    if let last = echoes.last, sameMacFieldValue(last, value) {
      published = previous
      echoes.removeLast()
    }
    return false
  }

  // NSTokenField consumes Return to finish a pending token before sending its action.
  @objc private func submitAddresses() {
    guard let host, host.views[nodeId] === self else { return }
    host.deliverFieldSubmit(nodeId: nodeId)
  }

  func control(_ control: NSControl, textView: NSTextView, doCommandBy sel: Selector) -> Bool {
    host?.prepareFieldTraversal(sel, editor: textView)
    return false
  }

  func controlTextDidBeginEditing(_ notification: Notification) {
    host?.deliverFieldFocus(nodeId: nodeId, focused: true)
  }

  func controlTextDidChange(_ notification: Notification) {
    guard !writing, editor?.hasMarkedText() != true else { return }
    deferredValue = nil
    if !changeOnly, let host { commitDraft(to: host, id: nodeId) }
  }

  func controlTextDidEndEditing(_ notification: Notification) {
    if let editor, editor.hasMarkedText() {
      writing = true
      editor.finishMacComposition()
      writing = false
    }
    if let deferredValue {
      applyValue(deferredValue)
    } else {
      // AppKit reports attachments through shouldAdd. On blur it can leave
      // the final edit as plain text between existing tokens.
      if let history, let content = editor?.attributedString() {
        let text = content.string as NSString
        content.enumerateAttribute(.attachment, in: NSRange(location: 0, length: content.length)) {
          token, range, _ in
          if token == nil { history.remember(self.split(text.substring(with: range))) }
        }
      }
      if let host { commitDraft(to: host, id: nodeId) }
    }
    host?.noteFieldBlur(nodeId)
  }

  func tokenField(_ field: NSTokenField, shouldAdd tokens: [Any], at index: Int) -> [Any] {
    let addresses = tokens.compactMap { $0 as? String }.flatMap(split)
    if !writing { history?.remember(addresses) }
    return addresses
  }

  func tokenField(_ field: NSTokenField, editingStringForRepresentedObject object: Any) -> String? {
    object as? String
  }

  func tokenField(
    _ field: NSTokenField, completionsForSubstring substring: String,
    indexOfToken index: Int, indexOfSelectedItem selected: UnsafeMutablePointer<Int>?
  ) -> [Any]? {
    let prefix = substring.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    guard let history, !prefix.isEmpty else { return nil }
    let used = Set(
      entries.enumerated().compactMap { $0.offset == index ? nil : $0.element.lowercased() })
    let matches = history.addresses.filter {
      $0.lowercased().hasPrefix(prefix) && !used.contains($0.lowercased())
    }
    selected?.pointee = -1
    return matches.isEmpty ? nil : matches
  }
}
