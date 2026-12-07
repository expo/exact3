import UIKit

#if FIELD_CHANGE && (CAPTURED_SHOWN || CANVAS_FIELD_EVENTS)
  struct FieldChangeDraft {
    let original: String?
    let owner: ShownTarget?
    var capture = FieldCapture()
    var heldCapture: FieldCapture? { owner == nil ? nil : capture }
  }
#endif
enum FieldCompletionBoundary {
  case begin
  case edit(FieldCapture)
  case end, selection, cancel, maySettleInput, returnKey
  case assignment
}
extension SessionView {
  @discardableResult @inline(__always)
  func fieldCompletion<T>(_ field: T, _ boundary: FieldCompletionBoundary) -> Bool { false }
  @inline(__always)
  func cancelFieldCompletion<T>(_ id: T) -> Bool { false }
  @inline(__always)
  func fieldCompletionInputsDrained<T>(_ remaining: T) {}
  @inline(__always)
  func fieldCompletionInputSettled<T>(_ id: T) {}
}
extension SessionView: UITextFieldDelegate {
  #if CANVAS_FIELD_EVENTS || FIELD_KEYS || (FIELD_CHANGE && CAPTURED_SHOWN)
    func textFieldDidBeginEditing(_ field: UITextField) {
      #if FIELD_CHANGE && (CAPTURED_SHOWN || CANVAS_FIELD_EVENTS)
        beginFieldChange(field)
      #endif
      #if FIELD_KEYS
        (field.window as? KeyWindow)?.editing = field
      #endif
      #if CANVAS_FIELD_EVENTS
        fieldFocus(field, .focus)
      #endif
    }
  #endif
  #if CANVAS_FIELD_EVENTS || FIELD_KEYS || FIELD_INPUT || ACCEPTANCE
    func textFieldDidEndEditing(_ field: UITextField) {
      if seeded("field-forgets-pending-on-blur") { dirtyFields[UInt32(clamping: field.tag)] = nil }
      #if FIELD_KEYS
        let id = UInt32(clamping: field.tag)
        heldKeys = heldKeys.filter { $0.value != id }
        if let window = field.window as? KeyWindow, window.editing === field {
          window.editing = nil
        }
      #endif
      #if CANVAS_FIELD_EVENTS
        fieldFocus(field, .blur)
      #endif
    }
  #endif
  #if CANVAS_FIELD_EVENTS
    private func fieldFocus(_ field: UITextField, _ kind: SceneNativeEvent) {
      let id = UInt32(clamping: field.tag)
      guard views[id] === field, let snapshot, let node = snapshot.node(id),
        !snapshot.inert(id), node.flags & SceneFlag.disabled == 0
      else { return }
      #if FIELD_POLICY
        let listener = kind == .focus ? SceneFlag.fieldFocus : SceneFlag.fieldBlur
        if node.flags & SceneFlag.fieldPolicy != 0 && node.flags & listener == 0 { return }
      #endif
      if kind == .focus && seeded("field-drops-authored-focus") { return }
      if let target = snapshot.nativeTarget(id) { nativeInput(target, kind) }
    }
  #endif
  func installField(_ field: UITextField) {
    field.delegate = self
    if listensToFieldEdits() {
      field.addTarget(self, action: #selector(edit(_:)), for: .editingChanged)
    }
    #if FIELD_CHANGE && (CAPTURED_SHOWN || CANVAS_FIELD_EVENTS)
      field.addTarget(self, action: #selector(finishFieldChange(_:)), for: .editingDidEnd)
    #endif
  }
  #if FIELD_CHANGE && (CAPTURED_SHOWN || CANVAS_FIELD_EVENTS)
    private func beginFieldChange(_ field: UITextField) {
      let id = UInt32(clamping: field.tag)
      guard views[id] === field, let node = snapshot?.node(id),
        node.flags & SceneFlag.fieldChange != 0
      else { return }
      if fieldCompletion(field, .begin) || node.flags & SceneFlag.fieldInput != 0 { return }
      changeDrafts[id] = FieldChangeDraft(original: readField(id, field), owner: nil)
    }
    @objc private func finishFieldChange(_ field: UITextField) {
      let id = UInt32(clamping: field.tag)
      guard views[id] === field, !fieldCompletion(field, .end),
        let draft = changeDrafts.removeValue(forKey: id),
        let owner = draft.owner,
        !seeded("field-drops-change")
      else { return }
      let value = readField(id, field)
      if draft.original?.utf8.elementsEqual(value.utf8) == true
        && !seeded("field-reports-reverted-change")
      {
        settleFields()
        return
      }
      dirtyFields[id] = value
      deliverText(owner, value, capture: draft.capture)
    }
    func cancelFieldChange(_ id: UInt32) {
      if cancelFieldCompletion(id) {
        changeDrafts[id] = nil
        clearCompositionCapture(id)
        return
      }
      if changeDrafts.removeValue(forKey: id)?.owner != nil { dirtyFields[id] = .some(nil) }
      clearCompositionCapture(id)
    }
    private func discardFieldDraft(_ id: UInt32, retainingCapture: Bool) {
      if let draft = changeDrafts.removeValue(forKey: id), retainingCapture,
        let capture = draft.heldCapture
      {
        retainCompositionCapture(id, capture)
      }
    }
  #endif
  #if FIELD_POLICY
    private func permitsEdit(_ flags: UInt32) -> Bool {
      if flags & SceneFlag.fieldPolicy == 0 || seeded("field-ignores-policy") { return true }
      return flags & SceneFlag.fieldReadonly == 0
        && flags & (SceneFlag.fieldEditable | SceneFlag.fieldInput | SceneFlag.fieldChange) != 0
    }
    func permitsFieldEdit(_ field: UITextField, continuingComposition: Bool = false) -> Bool {
      let id = UInt32(clamping: field.tag)
      guard views[id] === field, let snapshot, let node = snapshot.node(id),
        !snapshot.inert(id), node.flags & SceneFlag.disabled == 0
      else { return false }
      return (continuingComposition && field.markedTextRange != nil) || permitsEdit(node.flags)
    }
    func textField(
      _ field: UITextField, shouldChangeCharactersIn _: NSRange, replacementString _: String
    ) -> Bool {
      permitsFieldEdit(field, continuingComposition: true)
    }
  #endif
  func retireField(_ id: UInt32, _ field: UITextField) {
    fieldValues[id] = nil
    dirtyFields[id] = nil
    composingFields[id] = nil
    clearUnpostedFieldCapture(field)
    #if FIELD_CHANGE && (CAPTURED_SHOWN || CANVAS_FIELD_EVENTS)
      fieldCompletion(field, .cancel)
      changeDrafts[id] = nil
    #endif
    #if FIELD_KEYS
      heldKeys = heldKeys.filter { $0.value != id }
    #endif
    #if DEVELOPMENT
      privateFieldCaptures.remove(id)
    #endif
    if field.isSecureTextEntry { field.text = nil }
  }
  func resetRecycledInput(_ id: UInt32, _ view: UIView) {
    guard let field = view as? UITextField else { return }
    let composing = field.markedTextRange != nil
    retireField(id, field)
    if !composing { field.text = nil }
  }
  private func readField(_ id: UInt32, _ field: UITextField) -> String {
    worked("field-read", id)
    return field.text ?? ""
  }
  private func writeField(_ id: UInt32, _ field: UITextField, _ live: String, _ value: String) {
    guard
      live != value || (seeded("field-compares-live-bytes") && !live.utf8.elementsEqual(value.utf8))
    else { return }
    worked("field-write", id)
    if fieldCompletion(field, .cancel) { discardFieldDraft(id, retainingCapture: false) }
    field.text = value
    clearUnpostedFieldCapture(field)
    #if DEVELOPMENT
      privateFieldCaptures.remove(id)
    #endif
  }
  func fieldEditsQueued(_ session: UnsafeMutableRawPointer) -> Set<UInt32> {
    var queued = Set<UInt32>()
    for id in dirtyFields.keys {
      worked("field-answer", id)
      if let generation = snapshot?.node(id)?.generation,
        exact_session_field_edit_queued(session, id, generation),
        !seeded("field-writes-own-echo")
      {
        queued.insert(id)
      }
    }
    return queued
  }
  func settleFields() {
    if let session { settleFields(fieldEditsQueued(session)) }
  }
  func settleFields(_ queued: Set<UInt32>) {
    guard acknowledgement == nil else { return }
    #if DEVELOPMENT
      if seeded("field-extra-work") || seeded("field-erases-undelivered") {
        for (id, value) in fieldValues {
          guard let field = views[id] as? UITextField else { continue }
          if seeded("field-extra-work") {
            worked("field-answer", id)
            _ = readField(id, field)
          } else if field.markedTextRange == nil {
            writeField(id, field, readField(id, field), value)
          }
        }
      }
    #endif
    for (id, delivered) in dirtyFields where !queued.contains(id) {
      settleField(id, delivered)
      fieldCompletionInputSettled(id)
    }
  }
  private func settleField(_ id: UInt32, _ delivered: String?) {
    worked("field-settle", id)
    guard let field = views[id] as? UITextField else { return }
    if field.markedTextRange != nil {
      if delivered != nil { dirtyFields[id] = nil }
      return
    }
    #if FIELD_CHANGE && (CAPTURED_SHOWN || CANVAS_FIELD_EVENTS)
      guard changeDrafts[id]?.owner == nil || fieldCompletion(field, .maySettleInput) else {
        return
      }
    #endif
    dirtyFields[id] = nil
    settleFieldDelivery(id, field)
    guard let value = fieldValues[id], !seeded("field-keeps-rejected") || delivered == nil else {
      return
    }
    let live = readField(id, field)
    if seeded("field-erases-newer") && live == value { dirtyFields[id] = .some(live) }
    guard
      delivered?.utf8.elementsEqual(live.utf8) != false
        || seeded("field-erases-newer")
    else { return }
    writeField(id, field, live, value)
  }
  func textFieldDidChangeSelection(_ field: UITextField) {
    let id = UInt32(clamping: field.tag)
    fieldCompletion(field, .selection)
    guard composingFields[id] != nil, views[id] === field, field.markedTextRange == nil else {
      return
    }
    // Let UIKit finish sending the candidate before applying a held write.
    let writesDuringSelection = seeded("field-writes-during-selection")
    let finish = { [weak self] in
      guard let self, self.views[id] === field, field.markedTextRange == nil,
        let composition = self.composingFields.removeValue(forKey: id)
      else { return }
      if self.dirtyFields[id] == nil {
        self.dirtyFields[id] = .some(writesDuringSelection ? nil : composition.settlementText)
      }
      self.holdUnpostedFieldCapture(id, field, composition)
      self.settleFields()
    }
    if writesDuringSelection {
      finish()
      return
    }
    DispatchQueue.main.async { finish() }
  }
  // FieldSubmit supplies the UITextField overload when the plan selects it.
  @inline(__always) private func updateFieldAccessory<T>(_ field: T, refreshing: Bool) -> Bool {
    false
  }
  func fieldFace(_ id: UInt32) {
    guard let snapshot = snapshot, let node = snapshot.node(id),
      let field = views[id] as? UITextField
    else { return }
    var traitsChanged = false
    #if NATIVE_HINTS
      if let r: ExactSceneFieldHints = snapshot.row(id, .fieldhints) {
        let value = stringBytes { count in
          exact_snapshot_side_text(snapshot.raw, SceneTable.fieldhints.rawValue, UInt64(id), count)
        }
        let previousContent = field.textContentType
        let previousSecure = field.isSecureTextEntry
        let wasTraits = [
          field.keyboardType.rawValue, field.returnKeyType.rawValue,
          field.autocapitalizationType.rawValue, field.autocorrectionType.rawValue,
          field.spellCheckingType.rawValue,
        ]
        field.attributedPlaceholder = nil
        field.placeholder = seeded("field-placeholder") ? "wrong" : value
        if r.coloured != 0 && !seeded("field-placeholder-colour") {
          field.attributedPlaceholder = NSAttributedString(
            string: value, attributes: [.foregroundColor: packedControlColour(r.light, r.dark)])
        }
        field.autocapitalizationType =
          seeded("field-capitalization") ? .none : field_capitalization(r.capitalization)
        field.inputView = r.keyboard == 1 ? UIView(frame: .zero) : nil
        field.keyboardType = seeded("field-keyboard") ? .phonePad : field_keyboard(r.keyboard)
        field.returnKeyType = seeded("field-return") ? .go : field_returnkey(r.returnkey)
        field.textContentType = seeded("field-content") ? .URL : fieldContent(r.content)
        field.autocorrectionType =
          r.correction_off != 0 && !seeded("field-correction") ? .no : .default
        field.spellCheckingType = r.spelling_off != 0 ? .no : .default
        field.isSecureTextEntry = r.secure != 0
        traitsChanged =
          field.isFirstResponder
          && (previousContent != field.textContentType || previousSecure != field.isSecureTextEntry
            || wasTraits != [
              field.keyboardType.rawValue, field.returnKeyType.rawValue,
              field.autocapitalizationType.rawValue, field.autocorrectionType.rawValue,
              field.spellCheckingType.rawValue,
            ])
      }
    #endif
    if updateFieldAccessory(field, refreshing: true) || traitsChanged { field.reloadInputViews() }
    field.adjustsFontForContentSizeCategory = snapshot.font(id) == nil
    field.font = platformFont(id)
    #if TEXT_STYLES
      field.textAlignment =
        textStyle(id).map { $0.alignment == 0 ? .natural : textAlignment($0.alignment - 1) }
        ?? .natural
    #endif
    #if TYPOGRAPHY
      switch writingDirection(id) {
      case .rightToLeft: field.semanticContentAttribute = .forceRightToLeft
      case .leftToRight: field.semanticContentAttribute = .forceLeftToRight
      default: field.semanticContentAttribute = .unspecified
      }
    #endif
    let ink: ExactSceneTextColour? = snapshot.row(id, .textcolour)
    field.textColor = ink.map { packedControlColour($0.light, $0.dark) } ?? .label
    if seeded("field-drops-marked") { field.unmarkText() }
    var readsValue = true
    #if FIELD_POLICY
      readsValue =
        node.flags & SceneFlag.fieldPolicy == 0
        || node.flags & (SceneFlag.fieldLiteral | SceneFlag.fieldComputed) != 0
    #endif
    if readsValue {
      let value = snapshot.text(id)
      let previous = fieldValues[id]
      if previous?.utf8.elementsEqual(value.utf8) != true
        && !(previous != nil && seeded("field-skips-bound-change"))
      {
        fieldValues[id] = value
        let replacesDraft = !fieldCompletion(field, .assignment)
        if field.markedTextRange != nil {
          let postponed =
            composingFields[id]?.candidate?.utf8.elementsEqual(value.utf8) != true
            && !seeded("field-drops-postponed")
          if postponed {
            composingFields[id, default: FieldComposition()].atAssignment = readField(id, field)
          }
          if replacesDraft { discardFieldDraft(id, retainingCapture: postponed) }
        } else {
          if replacesDraft { discardFieldDraft(id, retainingCapture: false) }
          if dirtyFields[id] != nil {
            dirtyFields[id] = .some(nil)
          } else {
            writeField(id, field, readField(id, field), value)
          }
        }
      }
    }
    if seeded("field-resets-selection") {
      field.selectedTextRange = field.textRange(
        from: field.beginningOfDocument, to: field.beginningOfDocument)
    }
    if seeded("field-loses-responder") { field.resignFirstResponder() }
  }
  @objc func edit(_ field: UITextField) {
    let id = UInt32(clamping: field.tag)
    guard let snapshot, views[id] === field, let n = snapshot.node(id) else { return }
    var allowed =
      !snapshot.inert(id) && n.flags & SceneFlag.disabled == 0 && n.flags & SceneFlag.editable != 0
    #if FIELD_POLICY
      allowed = allowed && permitsEdit(n.flags)
    #endif
    var target = ExactSceneTarget(
      revision: snapshot.header.revision, node: id,
      generation: seeded("field-target-generation-zero") ? 0 : n.generation)
    guard let session else {
      #if DEVELOPMENT
        if allowed && !seeded("field-receipt-needs-session") { textSink?(target) }
      #endif
      return
    }
    if !allowed && seeded("field-ignores-disabled") { return }
    #if DEVELOPMENT
      if allowed && field.isSecureTextEntry {
        privateFieldCaptures.insert(id)
      } else if allowed {
        privateFieldCaptures.remove(id)
      }
    #endif
    #if FIELD_POLICY
      if allowed && n.flags & SceneFlag.fieldPolicy != 0 && n.flags & SceneFlag.fieldInput == 0 {
        #if FIELD_CHANGE && (CAPTURED_SHOWN || CANVAS_FIELD_EVENTS)
          var postponedCapture = FieldCapture()
          if n.flags & SceneFlag.fieldChange != 0,
            let atAssignment = composingFields[id]?.atAssignment
          {
            if atAssignment.utf8.elementsEqual(readField(id, field).utf8) {
              if field.markedTextRange == nil { textFieldDidChangeSelection(field) }
              if !seeded("field-repeats-composition-end") { return }
            } else {
              postponedCapture = compositionCapture(id, extending: postponedCapture)
              composingFields[id] = nil
            }
          }
          if n.flags & SceneFlag.fieldChange != 0 && !field.isEditing
            && !seeded("field-awaits-inactive-blur"), let owner = snapshot.shown(target)
          {
            let value = readField(id, field)
            let capture = changeDrafts.removeValue(forKey: id)?.heldCapture
            dirtyFields[id] = value
            deliverText(owner, value, capture: capture ?? postponedCapture.extending(field))
          } else if n.flags & SceneFlag.fieldChange != 0 {
            if let draft = changeDrafts[id], draft.owner != nil {
              let capture = draft.capture.extending(field)
              if capture.isSecure && !draft.capture.isSecure {
                changeDrafts[id]?.capture = capture
              }
            } else if let owner = snapshot.shown(target) {
              let original = changeDrafts[id]?.original ?? fieldValues[id]
              changeDrafts[id] = FieldChangeDraft(
                original: original, owner: owner, capture: postponedCapture.extending(field))
            }
          }
        #endif
        return
      }
    #endif
    worked("field-edit-read", id)
    let marked = field.markedTextRange != nil
    let delivered = field.text ?? ""
    var capture = FieldCapture.editing(field, allowed: allowed, marked: marked)
    let composition = composingFields[id]
    let composing = marked || composition != nil
    if composing { capture = compositionCapture(id, extending: capture) }
    if allowed || marked { fieldCompletion(field, .edit(capture)) }
    if composing {
      let repeated = composition?.settlementText?.utf8.elementsEqual(delivered.utf8) == true
      if repeated { retainCompositionCapture(id, capture) }
      if !repeated { composingFields[id] = fieldComposition(delivered, capture) }
      if !marked { textFieldDidChangeSelection(field) }
      if repeated && !seeded("field-repeats-composition-end") { return }
    }
    if !marked || fieldValues[id] != nil { dirtyFields[id] = delivered }
    guard allowed else {
      settleFields()
      return
    }
    #if DEVELOPMENT
      textSink?(target)
      #if RESIDENT
        hostWitness.delivered()
      #endif
    #endif
    deliverFieldInput(session, target, delivered, capture)
  }
  #if CAPTURED_SHOWN || CANVAS_FIELD_EVENTS
    @discardableResult func deliverText(
      _ shown: ShownTarget, _ value: String, capture: FieldCapture
    ) -> Bool {
      guard let session else { return false }
      var target = shown.target
      var queued = false
      let accepted = Array(value.utf8).withUnsafeBufferPointer {
        postFieldText(
          session, &target, shown.authority.raw, $0.baseAddress, $0.count, capture, &queued)
      }
      if !accepted { refuse(sessionError()) }
      if queued {
        consumeQueuedFieldCapture(target.node, capture)
        rememberFieldDelivery(target.node, value)
        runPosted(shown: true)
      }
      if !queued && postedRuns == 0 { settleFields() }
      return queued
    }
  #endif
}
