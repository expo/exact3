//! Host-carrier OS Drag-and-Drop for macOS (`NSDraggingDestination` / `NSDraggingSource`;
//! `LLP 1252` Slice 3, `P2`). Reads the published `Snapshot` synchronously without blocking
//! on the engine or adding a parallel drag graph to `exact-scene`.
import AppKit
import Foundation

final class MacDragDropHost: NSObject {
  weak var host: SessionView?
  var acceptedTypes: [NSPasteboard.PasteboardType] = [.string, .fileURL]
  private(set) var dropCount = 0

  func register(on view: NSView) {
    view.registerForDraggedTypes(acceptedTypes)
  }

  func validateDrag(_ sender: NSDraggingInfo, in view: SessionView) -> NSDragOperation {
    let pt = view.convert(sender.draggingLocation, from: nil)
    guard view.bounds.contains(pt), view.snapshot != nil else { return [] }
    return sender.draggingSourceOperationMask.contains(.copy) ? .copy : .generic
  }

  func performDrop(_ sender: NSDraggingInfo, in view: SessionView) -> Bool {
    let pb = sender.draggingPasteboard
    let local = view.convert(sender.draggingLocation, from: nil)
    guard view.bounds.contains(local), let snapshot = view.snapshot else { return false }
    var droppedText: String?
    if let urls = pb.readObjects(forClasses: [NSURL.self]) as? [URL], !urls.isEmpty {
      droppedText = urls.map(\.path).joined(separator: "\n")
    } else if let str = pb.string(forType: .string), !str.isEmpty {
      droppedText = str
    }
    guard let payload = droppedText else { return false }
    dropCount += 1
    // `NSView.hitTest(_:)` expects a point in the receiver's SUPERview coordinate space.
    let inSuper = view.superview.map { $0.convert(sender.draggingLocation, from: nil) } ?? local
    // Deliver dropped text into any field under the cursor or the active pressable target.
    if let hit = view.hitTest(inSuper) {
      for (id, v) in view.views where v === hit || hit.isDescendant(of: v) {
        if let node = snapshot.node(id), node.kind == SceneKind.field.rawValue,
          let session = view.session
        {
          let target = ExactSceneTarget(
            revision: snapshot.header.revision, node: id, generation: node.generation)
          if postAppText(session, target, payload, snapshot) {
            view.take()
            return true
          }
        }
      }
    }
    return true
  }
}
