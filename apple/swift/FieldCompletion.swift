import UIKit

private let bothFieldReaders = SceneFlag.fieldInput | SceneFlag.fieldChange

private final class FieldCompletionStart {
  var value: String?
  init(_ value: String?) { self.value = value }
}

private final class PendingFieldCompletion {
  weak var field: (any TextInputView)?
  weak var queue: FieldCompletionQueue?
  let start: FieldCompletionStart
  var draft: FieldChangeDraft?
  var value: String?
  var returnGeneration: UInt32?
  var submits: Int
  var ended: Bool

  init(
    _ field: any TextInputView, queue: FieldCompletionQueue, start: FieldCompletionStart,
    draft: FieldChangeDraft?, returnGeneration: UInt32?, ended: Bool
  ) {
    self.field = field
    self.queue = queue
    self.start = start
    self.draft = draft
    self.returnGeneration = returnGeneration
    self.submits = returnGeneration == nil ? 0 : 1
    self.ended = ended
  }
}

private final class FieldCompletionQueue {
  var editing: PendingFieldCompletion?
  var start: FieldCompletionStart?
  var awaitingText: [PendingFieldCompletion] = []
  var ready: ArraySlice<PendingFieldCompletion> = []
  var scheduled = 0
  var finishingComposition = false
  var outstanding = 0

  func remove(_ pending: PendingFieldCompletion) -> Bool {
    let ownsDraft = editing === pending
    if ownsDraft { editing = nil }
    outstanding -= 1
    return ownsDraft
  }
}

private final class FieldCompletions {
  static let key = unsafeBitCast(FieldCompletions.self, to: UnsafeRawPointer.self)
  var pending: [UInt32: FieldCompletionQueue] = [:]
  var ready: ArraySlice<PendingFieldCompletion> = []
  var running: ((Bool) -> Void)?
  var interaction: UInt32 = 0
  var cursor = 0
}

extension SessionView {
  private var fieldCompletions: FieldCompletions? {
    objc_getAssociatedObject(self, FieldCompletions.key) as? FieldCompletions
  }

  func cancelFieldCompletion(_ id: UInt32) -> Bool {
    guard let field = views[id] as? any TextInputView else { return false }
    return fieldCompletion(field, .cancel)
  }

  @discardableResult
  func fieldCompletion(_ field: any TextInputView, _ boundary: FieldCompletionBoundary) -> Bool {
    let id = UInt32(clamping: field.tag)
    if case .cancel = boundary {
      if views[id] === field { fieldCompletions?.pending[id] = nil }
    }
    guard views[id] === field, let snapshot, let node = snapshot.node(id),
      node.flags & bothFieldReaders == bothFieldReaders
    else { return false }

    switch boundary {
    case .begin, .edit:
      guard !snapshot.fieldInert(id), node.flags & SceneFlag.disabled == 0 else { return true }
      if case .edit(let capture) = boundary, let draft = changeDrafts[id],
        draft.owner?.target.generation == node.generation
      {
        if capture.isSecure && !draft.capture.isSecure { changeDrafts[id]?.capture = capture }
      } else if let owner = snapshot.shown(
        ExactSceneTarget(revision: snapshot.header.revision, node: id, generation: node.generation))
      {
        let original: String
        let capture: FieldCapture
        if case .edit(let observed) = boundary {
          original = fieldValues[id] ?? ""
          capture = observed
        } else {
          if let queue = fieldCompletions?.pending[id] {
            if let pending = queue.editing, pending.value == nil {
              pending.draft = changeDrafts[id]
            }
            queue.editing = nil
            queue.start = nil
          }
          original = field.textInputText
          capture =
            (field as? UITextField).map { FieldCapture().extending($0) }
            ?? FieldCapture(isSecure: field.textInputIsSecure)
        }
        changeDrafts[id] = FieldChangeDraft(original: original, owner: owner, capture: capture)
      }
    case .assignment:
      // A taken value can echo an earlier edit while a later one waits. If the editor is
      // awaiting its answer, only a write that actually replaces its text ends the draft.
      if dirtyFields[id] != nil { return true }
      fieldCompletions?.pending[id] = nil
      return false
    case .end, .returnKey:
      guard !snapshot.fieldInert(id), node.flags & SceneFlag.disabled == 0 else { return true }
      let ended: Bool
      if case .end = boundary { ended = true } else { ended = false }
      if node.flags & SceneFlag.fieldReadonly != 0 || node.flags & SceneFlag.editable == 0 {
        return ended
      }
      let submit = !ended && field.markedTextRange == nil && node.flags & SceneFlag.fieldSubmit != 0
      requestFieldCompletion(
        field, id, returnGeneration: submit ? node.generation : nil, ended: ended)
    case .selection:
      if field.markedTextRange == nil,
        let state = fieldCompletions, let queue = state.pending[id], !queue.awaitingText.isEmpty,
        !queue.finishingComposition
      {
        queue.finishingComposition = true
        // UIKit can still send the final editingChanged after notifying selection.
        DispatchQueue.main.async { [weak self, weak field, weak queue] in
          queue?.finishingComposition = false
          guard let self, let field, let queue, field.markedTextRange == nil,
            state.pending[id] === queue
          else { return }
          self.readyFieldCompletions(field, id, queue, state)
        }
      }
    case .cancel, .maySettleInput:
      break
    }
    return true
  }

  private func requestFieldCompletion(
    _ field: any TextInputView, _ id: UInt32, returnGeneration: UInt32?, ended: Bool
  ) {
    guard changeDrafts[id]?.owner != nil || returnGeneration != nil else { return }
    let state: FieldCompletions
    if let current = fieldCompletions {
      state = current
    } else {
      state = FieldCompletions()
      objc_setAssociatedObject(
        self, FieldCompletions.key, state, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    }
    let queue = state.pending[id] ?? FieldCompletionQueue()
    state.pending[id] = queue
    if let pending = queue.editing,
      returnGeneration == nil || pending.returnGeneration == nil
        || pending.returnGeneration == returnGeneration,
      pending.value?.utf8.elementsEqual(field.textInputText.utf8) != false
    {
      if let returnGeneration {
        pending.returnGeneration = returnGeneration
        pending.submits += 1
      }
      pending.ended = pending.ended || ended
    } else {
      let start = queue.start ?? FieldCompletionStart(changeDrafts[id]?.original)
      queue.start = start
      let pending = PendingFieldCompletion(
        field, queue: queue, start: start, draft: changeDrafts[id],
        returnGeneration: returnGeneration, ended: ended)
      queue.editing = pending
      queue.awaitingText.append(pending)
      queue.outstanding += 1
    }
    if field.markedTextRange == nil { readyFieldCompletions(field, id, queue, state) }
  }

  private func readyFieldCompletions(
    _ field: any TextInputView, _ id: UInt32, _ queue: FieldCompletionQueue,
    _ state: FieldCompletions
  ) {
    let waiting = queue.awaitingText
    guard !waiting.isEmpty else { return }
    queue.awaitingText = []
    let value = field.textInputText
    for pending in waiting {
      if queue.editing === pending { pending.draft = changeDrafts[id] }
      let baseCapture = pending.draft?.capture ?? FieldCapture()
      let extended =
        (field as? UITextField).map { baseCapture.extending($0) }
        ?? FieldCapture(isSecure: baseCapture.isSecure || field.textInputIsSecure)
      let capture =
        (field as? UITextField).flatMap { unpostedFieldCapture($0, matching: value) }
        ?? compositionCapture(id, extending: extended)
      pending.draft?.capture = capture
      if pending.submits != 0 {
        guard let textField = field as? UITextField, let snapshot, let node = snapshot.node(id),
          node.generation == pending.returnGeneration,
          let shown = snapshot.shown(
            ExactSceneTarget(
              revision: snapshot.header.revision, node: id, generation: node.generation)),
          settleReturnFieldInput(
            textField, value, shown, flags: node.flags, capture: capture)
        else {
          _ = queue.remove(pending)
          if queue.outstanding == 0 { state.pending[id] = nil }
          continue
        }
      }
      pending.value = value
      queue.ready.append(pending)
      queue.scheduled += 1
      state.ready.append(pending)
    }
    if queue.scheduled != 0 {
      DispatchQueue.main.async { [weak self] in self?.flushFieldCompletions(state) }
    }
  }

  private func resumeFieldCompletion(
    _ id: UInt32, _ queue: FieldCompletionQueue, _ state: FieldCompletions
  ) -> Bool {
    guard dirtyFields[id] == nil, queue.scheduled == 0, let next = queue.ready.first else {
      return false
    }
    queue.scheduled = 1
    state.ready.append(next)
    return true
  }

  func fieldCompletionInputSettled(_ id: UInt32) {
    guard let state = fieldCompletions, let queue = state.pending[id],
      resumeFieldCompletion(id, queue, state)
    else { return }
    DispatchQueue.main.async { [weak self] in self?.flushFieldCompletions(state) }
  }

  func fieldCompletionAcknowledged(_ accepted: Bool) {
    guard !accepted, let state = fieldCompletions else { return }
    state.pending.removeAll()
    state.ready.removeAll()
    state.running = nil
  }

  func fieldCompletionInputsDrained(_ remaining: Int) {
    if remaining == 0, let state = fieldCompletions { flushFieldCompletions(state) }
  }

  func fieldCompletionDidRun(_ session: UnsafeMutableRawPointer, reported: Bool? = nil) {
    guard let state = fieldCompletions, let running = state.running else { return }
    let before = state.cursor
    let accepted = readFieldCompletion(session, state.interaction, &state.cursor, reported)
    countCompletionVerdictReads(state.cursor &- before)
    guard let accepted else { return }
    state.running = nil
    running(accepted)
  }

  private func flushFieldCompletions(_ state: FieldCompletions) {
    guard acknowledgement == nil, postedRuns == 0, state.running == nil else { return }
    while let scheduled = state.ready.popFirst() {
      if state.ready.isEmpty { state.ready = [] }
      guard let field = scheduled.field, let queue = scheduled.queue else { continue }
      let id = UInt32(clamping: field.tag)
      guard state.pending[id] === queue else { continue }
      queue.scheduled -= 1
      worked("field-completion-check", id)
      // The field may still have an earlier completion waiting for this edit.
      guard dirtyFields[id] == nil, let pending = queue.ready.popFirst(), let value = pending.value
      else { continue }
      if queue.ready.isEmpty { queue.ready = [] }
      _ = resumeFieldCompletion(id, queue, state)
      worked("field-completion", id)
      guard let session, let snapshot, let node = snapshot.node(id), views[id] === field,
        !snapshot.fieldInert(id), node.flags & SceneFlag.disabled == 0,
        node.flags & bothFieldReaders == bothFieldReaders,
        pending.returnGeneration == nil || pending.returnGeneration == node.generation,
        let shown = snapshot.shown(
          ExactSceneTarget(
            revision: snapshot.header.revision, node: id, generation: node.generation))
      else {
        _ = queue.remove(pending)
        if queue.outstanding == 0 { state.pending[id] = nil }
        continue
      }
      let draft = pending.draft
      let canSettle =
        node.flags & SceneFlag.fieldReadonly == 0 && node.flags & SceneFlag.editable != 0
      let finish: (Bool) -> Void = { [weak self, weak field, weak state, weak queue] accepted in
        guard let self, let field, let state, let queue, self.views[id] === field,
          state.pending[id] === queue
        else { return }
        let ownsDraft = queue.remove(pending)
        if queue.outstanding == 0 { state.pending[id] = nil }
        guard accepted else { return }
        if canSettle {
          pending.start.value = value
          if ownsDraft, let draft {
            let capture =
              draft.capture.isSecure
              ? draft.capture : self.changeDrafts[id]?.capture ?? draft.capture
            self.changeDrafts[id] =
              pending.ended
              ? nil
              : FieldChangeDraft(original: value, owner: draft.owner, capture: capture)
          }
        }
        if let generation = pending.returnGeneration, let current = self.snapshot,
          let node = current.node(id), node.generation == generation, !current.fieldInert(id),
          node.flags & SceneFlag.disabled == 0,
          let owner = current.shown(
            ExactSceneTarget(revision: current.header.revision, node: id, generation: generation))
        {
          for _ in 0..<pending.submits { self.deliverFieldSubmit(owner) }
        }
      }
      if canSettle, let draft, let owner = draft.owner, let original = pending.start.value,
        !original.utf8.elementsEqual(value.utf8)
      {
        guard owner.target.generation == node.generation else {
          finish(false)
          continue
        }
        var target = shown.target
        let interaction = state.interaction &+ 1
        var queued = false
        var cursor = 0
        let starting = original.utf8
        guard let offset = UInt32(exactly: starting.count) else {
          refuse("field starting text exceeds the observation arena")
          finish(false)
          continue
        }
        var arena = Array(starting)
        arena.append(contentsOf: value.utf8)
        let accepted = arena.withUnsafeBufferPointer {
          postFieldCompletion(
            session, &target, owner.authority.raw, snapshot.header.generation, interaction,
            offset, $0.baseAddress, $0.count, draft.capture.isSecure, &queued, &cursor)
        }
        if !accepted { refuse(sessionError()) }
        guard queued else {
          finish(false)
          continue
        }
        state.interaction = interaction
        state.cursor = cursor
        state.running = finish
        runPosted(shown: true)
        return
      }
      finish(true)
      if postedRuns != 0 { return }
    }
  }

  @inline(__always) private func deliverFieldSubmit<T>(_ shown: T) {}
  @inline(__always) private func countCompletionVerdictReads<T>(_ count: T) {}
  @inline(__always) private func settleReturnFieldInput<T>(
    _ field: T, _ value: String, _ shown: ShownTarget, flags: UInt32, capture: FieldCapture?
  ) -> Bool { false }
}
