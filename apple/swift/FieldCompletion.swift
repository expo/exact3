import UIKit

private let bothFieldReaders = SceneFlag.fieldInput | SceneFlag.fieldChange

private final class PendingFieldCompletion {
  weak var field: UITextField?
  weak var queue: FieldCompletionQueue?
  var draft: FieldChangeDraft?
  var value: String?
  var submits: Int
  var ended: Bool

  init(
    _ field: UITextField, queue: FieldCompletionQueue, draft: FieldChangeDraft?, submit: Bool,
    ended: Bool
  ) {
    self.field = field
    self.queue = queue
    self.draft = draft
    self.submits = submit ? 1 : 0
    self.ended = ended
  }
}

private final class FieldCompletionQueue {
  var editing: PendingFieldCompletion?
  var awaitingText: [PendingFieldCompletion] = []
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
}

extension SessionView {
  private var fieldCompletions: FieldCompletions? {
    objc_getAssociatedObject(self, FieldCompletions.key) as? FieldCompletions
  }

  func cancelFieldCompletion(_ id: UInt32) -> Bool {
    guard let field = views[id] as? UITextField else { return false }
    return fieldCompletion(field, .cancel)
  }

  @discardableResult
  func fieldCompletion(_ field: UITextField, _ boundary: FieldCompletionBoundary) -> Bool {
    let id = UInt32(clamping: field.tag)
    if case .cancel = boundary {
      if views[id] === field { fieldCompletions?.pending[id] = nil }
    }
    guard views[id] === field, let snapshot, let node = snapshot.node(id),
      node.flags & bothFieldReaders == bothFieldReaders
    else { return false }

    switch boundary {
    case .begin, .edit:
      guard !snapshot.inert(id), node.flags & SceneFlag.disabled == 0 else { return true }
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
          if let queue = fieldCompletions?.pending[id], let pending = queue.editing {
            if pending.value == nil { pending.draft = changeDrafts[id] }
            queue.editing = nil
          }
          original = field.text ?? ""
          capture = FieldCapture().extending(field)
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
      guard !snapshot.inert(id), node.flags & SceneFlag.disabled == 0 else { return true }
      let ended: Bool
      if case .end = boundary { ended = true } else { ended = false }
      if node.flags & SceneFlag.fieldReadonly != 0 || node.flags & SceneFlag.editable == 0 {
        return ended
      }
      let submit = !ended && node.flags & SceneFlag.fieldSubmit != 0
      requestFieldCompletion(field, id, submit: submit, ended: ended)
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

  private func requestFieldCompletion(_ field: UITextField, _ id: UInt32, submit: Bool, ended: Bool)
  {
    guard changeDrafts[id]?.owner != nil || submit else { return }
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
    if let pending = queue.editing {
      if submit { pending.submits += 1 }
      pending.ended = pending.ended || ended
    } else {
      let pending = PendingFieldCompletion(
        field, queue: queue, draft: changeDrafts[id], submit: submit, ended: ended)
      queue.editing = pending
      queue.awaitingText.append(pending)
      queue.outstanding += 1
    }
    if field.markedTextRange == nil { readyFieldCompletions(field, id, queue, state) }
  }

  private func readyFieldCompletions(
    _ field: UITextField, _ id: UInt32, _ queue: FieldCompletionQueue, _ state: FieldCompletions
  ) {
    let waiting = queue.awaitingText
    guard !waiting.isEmpty else { return }
    queue.awaitingText = []
    let value = field.text ?? ""
    for pending in waiting {
      if queue.editing === pending { pending.draft = changeDrafts[id] }
      if pending.submits != 0 {
        guard let snapshot, let node = snapshot.node(id),
          let shown = snapshot.shown(
            ExactSceneTarget(
              revision: snapshot.header.revision, node: id, generation: node.generation)),
          settleReturnFieldInput(
            field, value, shown, flags: node.flags, capture: pending.draft?.heldCapture)
        else {
          _ = queue.remove(pending)
          if queue.outstanding == 0 { state.pending[id] = nil }
          continue
        }
      }
      pending.value = value
      state.ready.append(pending)
    }
    DispatchQueue.main.async { [weak self] in self?.flushFieldCompletions(state) }
  }

  func fieldCompletionAcknowledged(_ accepted: Bool) {
    guard let state = fieldCompletions else { return }
    if accepted {
      flushFieldCompletions(state)
    } else {
      state.pending.removeAll()
      state.ready.removeAll()
    }
  }

  func fieldCompletionInputsDrained(_ remaining: Int) {
    if remaining == 0, let state = fieldCompletions { flushFieldCompletions(state) }
  }

  func fieldCompletionDidRun(_ accepted: Bool) {
    guard let state = fieldCompletions, let running = state.running else { return }
    state.running = nil
    running(accepted)
  }

  private func flushFieldCompletions(_ state: FieldCompletions) {
    guard acknowledgement == nil, postedRuns == 0 else { return }
    while let pending = state.ready.first {
      let field = pending.field
      let id = field.map { UInt32(clamping: $0.tag) }
      let queue = pending.queue
      let current = queue != nil && id.map { state.pending[$0] === queue } == true
      // A run can finish while take is still blocked by an earlier acknowledgement.
      // Its publication must settle the editor before an observation can use the draft.
      if current, let id, dirtyFields[id] != nil { return }
      state.ready.removeFirst()
      if state.ready.isEmpty { state.ready = [] }
      guard current, let field, let id, let queue, let value = pending.value else { continue }
      worked("field-completion", id)
      guard let session, let snapshot, let node = snapshot.node(id), views[id] === field,
        !snapshot.inert(id), node.flags & (SceneFlag.disabled | SceneFlag.fieldReadonly) == 0,
        node.flags & bothFieldReaders == bothFieldReaders,
        let shown = snapshot.shown(
          ExactSceneTarget(
            revision: snapshot.header.revision, node: id, generation: node.generation))
      else {
        _ = queue.remove(pending)
        if queue.outstanding == 0 { state.pending[id] = nil }
        continue
      }
      let draft = pending.draft
      let finish: (Bool) -> Void = { [weak self, weak field, weak state, weak queue] accepted in
        guard let self, let field, let state, let queue, self.views[id] === field,
          state.pending[id] === queue
        else { return }
        let ownsDraft = queue.remove(pending)
        if queue.outstanding == 0 { state.pending[id] = nil }
        guard accepted else { return }
        if ownsDraft, let draft {
          let capture = self.changeDrafts[id]?.capture ?? draft.capture
          self.changeDrafts[id] =
            pending.ended
            ? nil
            : FieldChangeDraft(original: value, owner: draft.owner, capture: capture)
        }
        for _ in 0..<pending.submits { self.deliverFieldSubmit(shown) }
      }
      if let draft, let owner = draft.owner, let original = draft.original,
        !original.utf8.elementsEqual(value.utf8)
      {
        guard owner.target.generation == node.generation else {
          finish(false)
          continue
        }
        var target = shown.target
        let interaction = state.interaction &+ 1
        var queued = false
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
            offset, $0.baseAddress, $0.count, draft.capture.isSecure, &queued)
        }
        if !accepted { refuse(sessionError()) }
        guard queued else {
          finish(false)
          continue
        }
        state.interaction = interaction
        state.running = finish
        runPosted(shown: true)
        return
      }
      finish(true)
      if postedRuns != 0 { return }
    }
  }

  @inline(__always) private func deliverFieldSubmit<T>(_ shown: T) {}
  @inline(__always) private func settleReturnFieldInput<T>(
    _ field: T, _ value: String, _ shown: ShownTarget, flags: UInt32, capture: FieldCapture?
  ) -> Bool { false }
}
