import AppKit
import Foundation

/// The platform can ask about a drag many times without dropping. Resolve just the hit
/// chain against the latest publication, and read the pasteboard payload only on drop.
@MainActor
final class MacDragDropHost {
  weak var host: SessionView?
  private let acceptedTypes: [NSPasteboard.PasteboardType] = [.string, .fileURL]
  private(set) var dropCount = 0

  func register(on view: NSView) {
    view.registerForDraggedTypes(acceptedTypes)
  }

  private func target(_ sender: NSDraggingInfo, in view: SessionView) -> ExactSceneTarget? {
    let local = view.convert(sender.draggingLocation, from: nil)
    guard view.bounds.contains(local), view.session != nil, let snapshot = view.snapshot,
      sender.draggingSourceOperationMask.contains(.copy),
      sender.draggingPasteboard.availableType(from: acceptedTypes) != nil
    else { return nil }
    let inSuper = view.superview.map { $0.convert(sender.draggingLocation, from: nil) } ?? local
    var hit = view.hitTest(inSuper)
    while let current = hit, current !== view {
      let id: UInt32
      if let field = current as? SceneTextField, field.isEditable, field.isEnabled,
        !field.isComposing
      {
        id = field.nodeId
      } else if let area = current as? SceneTextAreaScroll, area.textArea.isEditable,
        !area.textArea.hasMarkedText()
      {
        id = area.textArea.nodeId
      } else {
        hit = current.superview
        continue
      }
      guard view.views[id] === current, !current.isHiddenOrHasHiddenAncestor,
        let node = snapshot.node(id), node.kind == SceneKind.field.rawValue,
        node.flags & (SceneFlag.disabled | SceneFlag.fieldReadonly) == 0,
        !snapshot.inert(id), snapshot.acceptsTarget(id, generation: node.generation)
      else { return nil }
      return ExactSceneTarget(
        revision: snapshot.header.revision, node: id, generation: node.generation)
    }
    return nil
  }

  func validateDrag(_ sender: NSDraggingInfo, in view: SessionView) -> NSDragOperation {
    target(sender, in: view) == nil ? [] : .copy
  }

  func performDrop(_ sender: NSDraggingInfo, in view: SessionView) -> Bool {
    guard let original = target(sender, in: view), let control = view.views[original.node] else {
      return false
    }
    let pb = sender.draggingPasteboard
    let text: String?
    if let urls = pb.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true])
      as? [URL],
      !urls.isEmpty
    {
      text = urls.map(\.path).joined(separator: "\n")
    } else {
      text = pb.string(forType: .string)
    }
    // Both the pasteboard provider and a focus change can reenter the session.
    func currentTarget() -> ExactSceneTarget? {
      guard let current = target(sender, in: view),
        current.node == original.node, current.generation == original.generation,
        view.views[current.node] === control
      else { return nil }
      return current
    }
    guard currentTarget() != nil, let text, !text.isEmpty else { return false }
    let field = control as? SceneTextField
    let area = (control as? SceneTextAreaScroll)?.textArea
    guard let responder = area as NSView? ?? field,
      let window = view.window, window.makeFirstResponder(responder),
      let editor = area ?? field?.activeEditor, !editor.hasMarkedText()
    else { return false }
    let point = editor.convert(sender.draggingLocation, from: nil)
    let index = editor.characterIndexForInsertion(at: point)
    let merged = MacDrop.inserting(text, into: editor.string, at: index)
    return MacDrop.commit(currentTarget(), text: merged) { target, value in
      guard let snapshot = view.snapshot, let session = view.session,
        postAppText(session, target, value, snapshot)
      else { return false }
      // Record one undoable native insertion only after the session accepts the complete value.
      // Suppress the normal edit callback because that would post the same change twice.
      field?.writingValue = true
      area?.writingValue = true
      editor.allowsUndo = true
      editor.breakUndoCoalescing()
      editor.insertText(text, replacementRange: NSRange(location: index, length: 0))
      editor.breakUndoCoalescing()
      field?.writingValue = false
      area?.writingValue = false
      field?.lastAuthoredValue = editor.string
      area?.lastAuthoredValue = editor.string
      field?.editingStartValue = editor.string
      area?.editingStartValue = editor.string
      dropCount += 1
      view.take()
      return true
    }
  }
}
