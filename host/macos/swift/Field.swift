import AppKit
import Foundation

/// Single-line (`NSTextField` / `NSSecureTextField`) and multiline (`NSTextView`) inputs on macOS
/// implementing Exact 2's battle-tested AppKit editor lessons (`Traps 12, 13, 14, 15, 18`):
/// - Never overrides `draw(_:)` on `FieldEditor` or `SceneTextAreaView` (stays on TextKit 2).
/// - Tracks `currentEditor()?.hasMarkedText()` on `NSTextField`'s shared field editor and holds
///   controlled `value` updates in `pendingValue` until IME composition ends.
/// - Implements explicit `undo:` / `redo:` on multiline `SceneTextAreaView` backed by its own
///   `UndoManager` so ⌘Z never hits the empty `NSWindow` undo manager.
/// - Never touches `field.alignment` / `placeholderString` while `currentEditor() != nil` without
///   preserving editing state, and clamps selection ranges after `makeFirstResponder`.

/// Custom cell snapping single-line baseline to backing pixels so focus does not shift text
/// upward by 0.5–1 pt on Retina displays (`Exact2 #3902`, `Trap 13`).
final class SceneTextFieldCell: NSTextFieldCell {
  private func snappedTextRect(forBounds rect: NSRect) -> NSRect {
    let scale = controlView?.window?.backingScaleFactor ?? 2.0
    let textH = cellSize(forBounds: NSRect(x: 0, y: 0, width: max(1, rect.width), height: 1000))
      .height
    let y = floor(((rect.height - textH) * 0.5) * scale + 0.5) / scale
    return NSRect(
      x: rect.minX + 12, y: max(rect.minY, y), width: max(0, rect.width - 24), height: textH)
  }

  override func drawingRect(forBounds rect: NSRect) -> NSRect {
    isBezeled || isBordered ? super.drawingRect(forBounds: rect) : snappedTextRect(forBounds: rect)
  }

  override func edit(
    withFrame rect: NSRect, in controlView: NSView, editor textObj: NSText, delegate: Any?,
    event: NSEvent?
  ) {
    let target = (isBezeled || isBordered) ? rect : snappedTextRect(forBounds: rect)
    super.edit(
      withFrame: target, in: controlView, editor: textObj, delegate: delegate, event: event)
  }

  override func select(
    withFrame rect: NSRect, in controlView: NSView, editor textObj: NSText, delegate: Any?,
    start selStart: Int, length selLength: Int
  ) {
    let target = (isBezeled || isBordered) ? rect : snappedTextRect(forBounds: rect)
    super.select(
      withFrame: target, in: controlView, editor: textObj, delegate: delegate,
      start: selStart, length: selLength)
  }
}

final class SceneTextField: NSTextField, NSTextFieldDelegate {
  let nodeId: UInt32
  weak var host: SessionView?
  var isReadOnly = false
  var writingValue = false
  var leavingFocus = false
  var pendingValue: String?
  var lastAuthoredValue: String = ""
  var changeOnly = false
  var editingStartValue: String = ""
  var correctionOff = false
  var spellingOff = false
  private var deferredAlignment: NSTextAlignment?

  init(nodeId: UInt32, frame: NSRect = .zero) {
    self.nodeId = nodeId
    super.init(frame: frame)
    cell = SceneTextFieldCell(textCell: "")
    isEditable = true
    isSelectable = true
    isBezeled = true
    bezelStyle = .roundedBezel
    drawsBackground = true
    usesSingleLineMode = true
    lineBreakMode = .byTruncatingTail
    focusRingType = .default
    delegate = self
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneTextField programmatically")
  }

  var activeEditor: NSTextView? {
    leavingFocus ? nil : (currentEditor() as? NSTextView)
  }

  var isComposing: Bool {
    activeEditor?.hasMarkedText() == true
  }

  func applyControlledValue(_ value: String) {
    if isComposing {
      pendingValue = value
      return
    }
    pendingValue = nil
    guard value != lastAuthoredValue else { return }
    lastAuthoredValue = value
    if let editor = activeEditor {
      if editor.string == value { return }
      let prevSel = editor.selectedRange()
      writingValue = true
      editor.string = value
      let clampedLoc = min(prevSel.location, (value as NSString).length)
      let clampedLen = min(prevSel.length, (value as NSString).length - clampedLoc)
      editor.setSelectedRange(NSRange(location: clampedLoc, length: max(0, clampedLen)))
      writingValue = false
    } else if stringValue != value {
      writingValue = true
      stringValue = value
      writingValue = false
    }
  }

  func applyAlignmentSafely(_ align: NSTextAlignment) {
    if let editor = activeEditor {
      editor.alignment = align
      deferredAlignment = align
    } else if alignment != align {
      alignment = align
    }
  }

  func applyPlaceholder(_ text: String, colour: NSColor?) {
    if !text.isEmpty {
      let resolved: NSColor
      if let colour {
        resolved = colour
      } else if !isBezeled && !isBordered {
        // Unbezeled custom-styled `NSTextField` renders plain `placeholderString` at near-full
        // foreground contrast; supply a muted adaptive placeholder colour matching `SceneTextAreaView`
        // (`Wave 4b B5`).
        let dark = host?.isDarkAppearance ?? macViewIsDark(self)
        resolved =
          dark
          ? NSColor(srgbRed: 0.62, green: 0.65, blue: 0.71, alpha: 0.78)
          : NSColor(srgbRed: 0.45, green: 0.47, blue: 0.52, alpha: 0.78)
      } else {
        if placeholderAttributedString != nil { placeholderAttributedString = nil }
        if placeholderString != text { placeholderString = text }
        return
      }
      let attrs: [NSAttributedString.Key: Any] = [
        .foregroundColor: resolved,
        .font: font ?? NSFont.systemFont(ofSize: NSFont.systemFontSize),
      ]
      let next = NSAttributedString(string: text, attributes: attrs)
      if placeholderAttributedString != next { placeholderAttributedString = next }
    } else {
      if placeholderAttributedString != nil { placeholderAttributedString = nil }
      if placeholderString != "" { placeholderString = "" }
    }
  }

  func applyEditorSubstitutionHints(to editor: NSTextView) {
    let allowCorrection = !correctionOff
    let allowSpelling = !spellingOff
    editor.isAutomaticTextReplacementEnabled = allowCorrection
    editor.isAutomaticQuoteSubstitutionEnabled = allowCorrection
    editor.isAutomaticDashSubstitutionEnabled = allowCorrection
    editor.isAutomaticSpellingCorrectionEnabled = allowCorrection && allowSpelling
    editor.isContinuousSpellCheckingEnabled = allowSpelling
  }

  func controlTextDidBeginEditing(_ obj: Notification) {
    if let editor = currentEditor() as? NSTextView {
      applyEditorSubstitutionHints(to: editor)
    }
    editingStartValue = activeEditor?.string ?? stringValue
    host?.flushPendingFocusOut()
    host?.deliverFieldFocus(nodeId: nodeId, focused: true)
  }

  func controlTextDidChange(_ obj: Notification) {
    guard !writingValue else { return }
    if isComposing { return }
    // User committed or typed live text; drop any older deferred controlled value from composition.
    pendingValue = nil
    let current = activeEditor?.string ?? stringValue
    lastAuthoredValue = current
    if !changeOnly {
      host?.deliverFieldText(nodeId: nodeId, value: current)
    }
  }

  func controlTextDidEndEditing(_ obj: Notification) {
    if let editor = currentEditor() as? NSTextView, editor.hasMarkedText() {
      // Discard marked text BEFORE unmarkText to prevent double-commit (`Exact2 Trap 15`).
      writingValue = true
      editor.inputContext?.discardMarkedText()
      if editor.hasMarkedText() { editor.unmarkText() }
      writingValue = false
    }
    leavingFocus = true
    let finalText = stringValue
    leavingFocus = false
    if let pending = pendingValue {
      pendingValue = nil
      applyControlledValue(pending)
    } else if changeOnly {
      if finalText != editingStartValue {
        lastAuthoredValue = finalText
        host?.deliverFieldText(nodeId: nodeId, value: finalText)
      }
    } else if finalText != lastAuthoredValue {
      lastAuthoredValue = finalText
      host?.deliverFieldText(nodeId: nodeId, value: finalText)
    }
    if let align = deferredAlignment {
      deferredAlignment = nil
      DispatchQueue.main.async { [weak self] in
        if let self, self.currentEditor() == nil { self.alignment = align }
      }
    }
    host?.noteFieldBlur(nodeId)
  }

  func control(_ control: NSControl, textView: NSTextView, doCommandBy sel: Selector) -> Bool {
    if sel == #selector(NSResponder.insertNewline(_:)) {
      if textView.hasMarkedText() { return false }
      host?.deliverFieldSubmit(nodeId: nodeId)
      return true
    }
    return false
  }
}

/// Multiline `textarea` backed by `NSScrollView` + `NSTextView` on TextKit 2 (never overrides
/// `draw(_:)`) with its own per-editor `UndoManager` and explicit `undo:`/`redo:` (`Exact2 Trap 14`).
final class SceneTextAreaView: NSTextView {
  let nodeId: UInt32
  weak var host: SessionView?
  let editorUndo = UndoManager()
  var writingValue = false
  var pendingValue: String?
  var lastAuthoredValue: String = ""
  var changeOnly = false
  var editingStartValue: String = ""
  private let placeholderField = NSTextField(labelWithString: "")

  /// Construct on macOS 14+ TextKit 2 (`NSTextLayoutManager` + `NSTextContentStorage`, NEVER
  /// touching `.layoutManager` or overriding `draw(_:)`; `Exact2 Trap 12`).
  init(nodeId: UInt32, frame: NSRect) {
    self.nodeId = nodeId
    let textLayoutManager = NSTextLayoutManager()
    let textContentStorage = NSTextContentStorage()
    textContentStorage.addTextLayoutManager(textLayoutManager)
    let container = NSTextContainer(size: NSSize(width: max(1, frame.width), height: 10_000_000))
    container.widthTracksTextView = true
    textLayoutManager.textContainer = container
    super.init(frame: frame, textContainer: container)
    isRichText = false
    allowsUndo = true
    isEditable = true
    isSelectable = true
    drawsBackground = false
    textContainerInset = NSSize(width: 6, height: 6)
    isVerticallyResizable = true
    isHorizontallyResizable = false
    autoresizingMask = [.width]
    placeholderField.setAccessibilityElement(false)
    placeholderField.isEditable = false
    placeholderField.isSelectable = false
    placeholderField.isBordered = false
    placeholderField.drawsBackground = false
    placeholderField.textColor = .placeholderTextColor
    placeholderField.lineBreakMode = .byWordWrapping
    placeholderField.maximumNumberOfLines = 0
    placeholderField.isHidden = true
    addSubview(placeholderField)
  }

  func applyPlaceholder(_ text: String, colour: NSColor?) {
    if placeholderField.stringValue != text { placeholderField.stringValue = text }
    let dark =
      superview != nil ? macViewIsDark(self) : (host?.isDarkAppearance ?? macViewIsDark(self))
    let resolved =
      colour
      ?? (dark
        ? NSColor(srgbRed: 0.62, green: 0.65, blue: 0.71, alpha: 0.85)
        : NSColor(srgbRed: 0.45, green: 0.47, blue: 0.52, alpha: 0.85))
    placeholderField.textColor = resolved
    placeholderField.font = font ?? NSFont.systemFont(ofSize: NSFont.systemFontSize)
    syncPlaceholderVisibility()
  }

  func applySubstitutionHints(correctionOff: Bool, spellingOff: Bool) {
    let allowCorrection = !correctionOff
    let allowSpelling = !spellingOff
    isAutomaticTextReplacementEnabled = allowCorrection
    isAutomaticQuoteSubstitutionEnabled = allowCorrection
    isAutomaticDashSubstitutionEnabled = allowCorrection
    isAutomaticSpellingCorrectionEnabled = allowCorrection && allowSpelling
    isContinuousSpellCheckingEnabled = allowSpelling
  }

  func syncPlaceholderVisibility() {
    let show = string.isEmpty && !placeholderField.stringValue.isEmpty
    if placeholderField.isHidden != !show { placeholderField.isHidden = !show }
    if show {
      let padX = textContainerInset.width + (textContainer?.lineFragmentPadding ?? 5)
      let padY = textContainerInset.height
      // Use enclosing clip view width when `NSTextView` itself hasn't grown yet so placeholder
      // text never collapses to 20pt wide during first-frame or empty-state transitions (`Wave 2 B4`).
      let hostW = enclosingScrollView?.contentView.bounds.width ?? bounds.width
      let hostH = enclosingScrollView?.contentView.bounds.height ?? bounds.height
      let availW = max(40, max(bounds.width, hostW) - padX * 2)
      let availH = max(24, max(bounds.height, hostH) - padY * 2)
      placeholderField.frame = NSRect(x: padX, y: padY, width: availW, height: availH)
    }
  }

  override func layout() {
    super.layout()
    syncPlaceholderVisibility()
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneTextAreaView programmatically")
  }

  override var undoManager: UndoManager? { editorUndo }

  private var acceptsHistory: Bool { isEditable && !hasMarkedText() && !writingValue }

  override func performKeyEquivalent(with event: NSEvent) -> Bool {
    let modifiers = event.modifierFlags.intersection([.command, .shift, .option, .control])
    guard modifiers == .command || modifiers == [.command, .shift],
      event.charactersIgnoringModifiers?.lowercased() == "z"
    else { return super.performKeyEquivalent(with: event) }
    // A window can ask every child about a key equivalent. Only the focused editor may consume it.
    guard let window, window.firstResponder === self,
      NSApp.keyWindow == nil || NSApp.keyWindow === window,
      event.window == nil || event.window === window, acceptsHistory
    else { return false }
    if modifiers.contains(.shift) {
      guard editorUndo.canRedo else { return false }
      redo(nil)
    } else {
      guard editorUndo.canUndo else { return false }
      undo(nil)
    }
    return true
  }

  override func keyDown(with event: NSEvent) {
    let modifiers = event.modifierFlags.intersection([.command, .shift, .option, .control])
    if event.keyCode == 48 && (modifiers == .control || modifiers == [.control, .shift]) {
      if modifiers.contains(.shift) {
        window?.selectKeyView(preceding: self)
      } else {
        window?.selectKeyView(following: self)
      }
      return
    }
    super.keyDown(with: event)
  }

  private func applyHistory(_ apply: () -> Void) {
    // TextKit can mutate the storage without calling didChangeText. Publish once either way.
    writingValue = true
    apply()
    writingValue = false
    syncPlaceholderVisibility()
    publishEdit()
  }

  @objc func undo(_ sender: Any?) {
    if acceptsHistory && editorUndo.canUndo { applyHistory(editorUndo.undo) }
  }

  @objc func redo(_ sender: Any?) {
    if acceptsHistory && editorUndo.canRedo { applyHistory(editorUndo.redo) }
  }

  override func validateUserInterfaceItem(_ item: any NSValidatedUserInterfaceItem) -> Bool {
    if item.action == #selector(undo(_:)) { return acceptsHistory && editorUndo.canUndo }
    if item.action == #selector(redo(_:)) { return acceptsHistory && editorUndo.canRedo }
    return super.validateUserInterfaceItem(item)
  }

  func applyControlledValue(_ value: String) {
    if hasMarkedText() {
      pendingValue = value
      return
    }
    pendingValue = nil
    guard value != lastAuthoredValue else { return }
    lastAuthoredValue = value
    if string == value {
      syncPlaceholderVisibility()
      return
    }
    let prev = selectedRange()
    // A reused editor can now represent a different note. A normal edit echo returned above.
    breakUndoCoalescing()
    editorUndo.removeAllActions()
    editingStartValue = value
    writingValue = true
    string = value
    let len = (value as NSString).length
    let loc = min(prev.location, len)
    setSelectedRange(NSRange(location: loc, length: min(prev.length, len - loc)))
    writingValue = false
    syncPlaceholderVisibility()
  }

  override func didChangeText() {
    super.didChangeText()
    syncPlaceholderVisibility()
    guard !writingValue, !hasMarkedText() else { return }
    publishEdit()
  }

  private func publishEdit() {
    pendingValue = nil
    lastAuthoredValue = string
    if !changeOnly {
      host?.deliverFieldText(nodeId: nodeId, value: string)
    }
  }

  override func becomeFirstResponder() -> Bool {
    let ok = super.becomeFirstResponder()
    if ok {
      editingStartValue = string
      host?.flushPendingFocusOut()
      host?.deliverFieldFocus(nodeId: nodeId, focused: true)
    }
    return ok
  }

  override func resignFirstResponder() -> Bool {
    if hasMarkedText() {
      writingValue = true
      inputContext?.discardMarkedText()
      if hasMarkedText() { unmarkText() }
      writingValue = false
    }
    let ok = super.resignFirstResponder()
    if ok {
      if let pending = pendingValue {
        pendingValue = nil
        applyControlledValue(pending)
      } else if changeOnly && string != editingStartValue {
        lastAuthoredValue = string
        host?.deliverFieldText(nodeId: nodeId, value: string)
      }
      host?.noteFieldBlur(nodeId)
    }
    return ok
  }
}

final class SceneTextAreaScroll: NSScrollView {
  let textArea: SceneTextAreaView

  init(nodeId: UInt32, frame: NSRect = .zero) {
    self.textArea = SceneTextAreaView(nodeId: nodeId, frame: frame)
    super.init(frame: frame)
    wantsLayer = true
    drawsBackground = true
    backgroundColor = .textBackgroundColor
    borderType = .bezelBorder
    hasVerticalScroller = true
    autohidesScrollers = true
    documentView = textArea
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneTextAreaScroll programmatically")
  }

  override func layout() {
    super.layout()
    let clipSize = contentView.bounds.size
    if clipSize.width > 0 && clipSize.height > 0 {
      textArea.minSize = NSSize(width: 0, height: clipSize.height)
    }
    if clipSize.width > 0
      && (textArea.frame.width != clipSize.width || textArea.frame.height < clipSize.height)
    {
      textArea.setFrameSize(
        NSSize(width: clipSize.width, height: max(clipSize.height, textArea.frame.height)))
    }
    textArea.syncPlaceholderVisibility()
  }
}

final class SceneSecureTextField: NSSecureTextField, NSTextFieldDelegate {
  let nodeId: UInt32
  weak var host: SessionView?
  var writingValue = false
  var lastAuthoredValue: String = ""
  var changeOnly = false
  var editingStartValue: String = ""

  init(nodeId: UInt32, frame: NSRect = .zero) {
    self.nodeId = nodeId
    super.init(frame: frame)
    isEditable = true
    isSelectable = true
    isBezeled = true
    bezelStyle = .roundedBezel
    drawsBackground = true
    usesSingleLineMode = true
    delegate = self
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneSecureTextField programmatically")
  }

  func applyControlledValue(_ value: String) {
    guard value != lastAuthoredValue else { return }
    lastAuthoredValue = value
    if stringValue != value {
      writingValue = true
      stringValue = value
      writingValue = false
    }
  }

  func applyPlaceholder(_ text: String, colour: NSColor?) {
    if !text.isEmpty {
      let resolved: NSColor
      if let colour {
        resolved = colour
      } else if !isBezeled && !isBordered {
        // Unbezeled custom-styled `NSTextField` renders plain `placeholderString` at near-full
        // foreground contrast; supply a muted adaptive placeholder colour matching `SceneTextAreaView`
        // (`Wave 4b B5`).
        let dark = host?.isDarkAppearance ?? macViewIsDark(self)
        resolved =
          dark
          ? NSColor(srgbRed: 0.62, green: 0.65, blue: 0.71, alpha: 0.78)
          : NSColor(srgbRed: 0.45, green: 0.47, blue: 0.52, alpha: 0.78)
      } else {
        if placeholderAttributedString != nil { placeholderAttributedString = nil }
        if placeholderString != text { placeholderString = text }
        return
      }
      let attrs: [NSAttributedString.Key: Any] = [
        .foregroundColor: resolved,
        .font: font ?? NSFont.systemFont(ofSize: NSFont.systemFontSize),
      ]
      let next = NSAttributedString(string: text, attributes: attrs)
      if placeholderAttributedString != next { placeholderAttributedString = next }
    } else {
      if placeholderAttributedString != nil { placeholderAttributedString = nil }
      if placeholderString != "" { placeholderString = "" }
    }
  }

  func controlTextDidBeginEditing(_ obj: Notification) {
    editingStartValue = currentEditor()?.string ?? stringValue
    host?.flushPendingFocusOut()
    host?.deliverFieldFocus(nodeId: nodeId, focused: true)
  }

  func controlTextDidChange(_ obj: Notification) {
    guard !writingValue else { return }
    let current = currentEditor()?.string ?? stringValue
    lastAuthoredValue = current
    if !changeOnly {
      host?.deliverFieldText(nodeId: nodeId, value: current)
    }
  }

  func controlTextDidEndEditing(_ obj: Notification) {
    let finalText = stringValue
    if changeOnly && finalText != editingStartValue {
      lastAuthoredValue = finalText
      host?.deliverFieldText(nodeId: nodeId, value: finalText)
    }
    host?.noteFieldBlur(nodeId)
  }

  func control(_ control: NSControl, textView: NSTextView, doCommandBy sel: Selector) -> Bool {
    if sel == #selector(NSResponder.insertNewline(_:)) {
      host?.deliverFieldSubmit(nodeId: nodeId)
      return true
    }
    return false
  }
}

extension SessionView {
  func deliverFieldFocus(nodeId: UInt32, focused: Bool) {
    guard let session, let snapshot, let node = snapshot.node(nodeId), !snapshot.inert(nodeId),
      node.flags & SceneFlag.disabled == 0
    else { return }
    let flag = focused ? SceneFlag.fieldFocus : SceneFlag.fieldBlur
    guard (node.flags & SceneFlag.fieldPolicy) == 0 || (node.flags & flag) != 0 else { return }
    let target = ExactSceneTarget(
      revision: snapshot.header.revision, node: nodeId, generation: node.generation)
    // Native event wire: focus = 4, blur = 5 (matching scene native_events).
    if postAppNativeEvent(session, target, focused ? 4 : 5, "", snapshot) {
      take()
    }
  }

  func deliverFieldText(nodeId: UInt32, value: String) {
    guard let session, let snapshot, let node = snapshot.node(nodeId), !snapshot.inert(nodeId),
      node.flags & SceneFlag.disabled == 0
    else { return }
    flushPendingFocusOut()
    let target = ExactSceneTarget(
      revision: snapshot.header.revision, node: nodeId, generation: node.generation)
    if postAppText(session, target, value, snapshot) {
      take()
    }
  }

  func deliverFieldSubmit(nodeId: UInt32) {
    guard let session, let snapshot, let node = snapshot.node(nodeId), !snapshot.inert(nodeId),
      node.flags & SceneFlag.disabled == 0
    else { return }
    flushPendingFocusOut()
    let target = ExactSceneTarget(
      revision: snapshot.header.revision, node: nodeId, generation: node.generation)
    if postAppFieldSubmit(session, target, snapshot) {
      take()
    }
  }

  func noteFieldBlur(_ nodeId: UInt32) {
    pendingFocusOutNode = nodeId
  }
}

/// AppKit installs one shared NSTextView while editing single-line fields. The first
/// responder covers both that editor and a multiline field without scanning any views.
func macWorkspaceComposing(_ host: SessionView) -> Bool {
  (host.window?.firstResponder as? NSTextView)?.hasMarkedText() == true
}
