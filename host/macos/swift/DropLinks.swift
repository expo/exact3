import AppKit

@MainActor
func isLocalDropHit(_ box: SceneBoxView) -> Bool {
  guard LocalLinkTransfer.hitOwner.get() != nil, let host = box.enclosingSessionView() else {
    return false
  }
  return LocalLinkTransfer.takesHit(host, box.nodeId)
}

extension SessionView {
  // AppKit supplies window coordinates. Conversion through the actual views
  // accounts for flipped coordinates, enclosing scroll views and the toolbar.
  func localLinkDrop(_ sender: NSDraggingInfo, commit: Bool) -> Bool? {
    guard !retired, let session, let scene = snapshot,
      let source = sender.draggingSource as? LinkSource, let item = source.localTransfer,
      sender.draggingSourceOperationMask.contains(.copy)
    else { return nil }
    let point = sender.draggingLocation
    var hit = LocalLinkTransfer.hitOwner.withValue(ObjectIdentifier(self)) {
      contentHit(at: point)
    }
    while let current = hit, current !== self {
      if macFieldNodeId(current) != nil { return nil }
      let owner =
        (current as? SceneBoxView)?.nodeId
        ?? macScrollDocumentContainer(current).flatMap(macScrollDocumentNode)
      if let id = owner, views[id] === current,
        scene.row(id, .droptarget) as ExactSceneDropTarget? != nil
      {
        let local = current.convert(point, from: nil)
        let bounds = current.bounds
        guard let node = scene.node(id), bounds.contains(local), item.accepted(by: id, in: scene)
        else { return false }
        if !commit { return true }
        let target = ExactSceneTarget(
          revision: scene.header.revision, node: id, generation: node.generation)
        let offset = NSPoint(
          x: local.x - bounds.minX,
          y: current.isFlipped ? local.y - bounds.minY : bounds.maxY - local.y)
        let wire = item.dropValue(client: convert(point, from: nil), offset: offset)
        guard postAppNativeEvent(session, target, SceneNativeEvent.localdrop.rawValue, wire, scene)
        else { return false }
        take()
        return true
      }
      hit = current.superview
    }
    return nil
  }
}
