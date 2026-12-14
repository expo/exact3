import AppKit

@MainActor
func bindSpringLink(_ view: SceneControlView, _ node: ExactSceneNode, _ snapshot: Snapshot) {
  (view as? AppSceneControl)?.bind(node, snapshot)
}

final class AppSceneControl: SceneControlView, NSSpringLoadingDestination {
  private struct Link: Equatable {
    let generation: UInt32
    let destination: String

    static func == (lhs: Link, rhs: Link) -> Bool {
      lhs.generation == rhs.generation && lhs.destination.utf8.elementsEqual(rhs.destination.utf8)
    }
  }
  private var link: Link?
  private var activeSequence: Int?
  private var didActivate = false
  private var highlight: CALayer?

  override func resetForRecycle(newId: UInt32) {
    clearSpring()
    if link != nil { unregisterDraggedTypes() }
    link = nil
    super.resetForRecycle(newId: newId)
  }

  private func current(_ snapshot: Snapshot, _ node: ExactSceneNode) -> Link? {
    guard let row: ExactSceneHref = snapshot.row(nodeId, .href),
      row.external == 0, row.springload != 0, node.flags & SceneFlag.disabled == 0
    else { return nil }
    return Link(generation: node.generation, destination: appHrefValue(snapshot, nodeId))
  }

  func bind(_ node: ExactSceneNode, _ snapshot: Snapshot) {
    let next = current(snapshot, node)
    guard next != link else { return }
    clearSpring()
    if next == nil {
      unregisterDraggedTypes()
    } else if link == nil {
      registerForDraggedTypes([.string, .URL, .fileURL, .html, .png, .tiff])
    }
    link = next
  }

  private func clearSpring() {
    clearHighlight()
    activeSequence = nil
    didActivate = false
  }

  private func eligible(at point: NSPoint) -> Bool {
    guard let link, let host = enclosingSessionView(), !host.retired,
      host.views[nodeId] === self, let scene = host.snapshot, let node = scene.node(nodeId),
      scene.acceptsTarget(nodeId, generation: link.generation), !scene.inert(nodeId),
      current(scene, node) == link
    else { return false }
    return acceptsPointerPress(at: point)
  }

  func updateSpring(_ sequence: Int, at point: NSPoint) -> NSSpringLoadingOptions {
    guard eligible(at: point) else {
      clearSpring()
      return []
    }
    if activeSequence != sequence { clearSpring() }
    activeSequence = sequence
    return didActivate ? [] : .enabled
  }

  func activateSpring(_ sequence: Int, at point: NSPoint) {
    guard activeSequence == sequence, !didActivate else { return }
    defer {
      if activeSequence == sequence && !didActivate { clearSpring() }
    }
    guard eligible(at: point), let host = enclosingSessionView() else { return }
    _ = host.performAccessiblePress(nodeId) {
      // Committing a field can change the link without replacing its view.
      guard activeSequence == sequence, !didActivate, enclosingSessionView() === host,
        eligible(at: point)
      else { return false }
      didActivate = true
      clearHighlight()
      return true
    }
  }

  func springLoadingEntered(_ info: NSDraggingInfo) -> NSSpringLoadingOptions {
    clearSpring()
    return springLoadingUpdated(info)
  }

  func springLoadingUpdated(_ info: NSDraggingInfo) -> NSSpringLoadingOptions {
    let changed = activeSequence != info.draggingSequenceNumber
    let result = updateSpring(info.draggingSequenceNumber, at: info.draggingLocation)
    if changed && result.contains(.enabled) { info.resetSpringLoading() }
    return result
  }

  private func clearHighlight() {
    highlight?.removeFromSuperlayer()
    highlight = nil
  }

  func springLoadingHighlightChanged(_ info: NSDraggingInfo) {
    guard activeSequence == info.draggingSequenceNumber, !didActivate else { return }
    clearHighlight()
    guard info.springLoadingHighlight != .none, let layer else { return }
    let ring = CALayer()
    ring.frame = bounds
    ring.autoresizingMask = [.layerWidthSizable, .layerHeightSizable]
    ring.borderColor = NSColor.controlAccentColor.cgColor
    ring.borderWidth = info.springLoadingHighlight == .emphasized ? 3 : 1
    layer.addSublayer(ring)
    highlight = ring
  }

  func springLoadingActivated(_ activated: Bool, draggingInfo info: NSDraggingInfo) {
    if activated { activateSpring(info.draggingSequenceNumber, at: info.draggingLocation) }
  }

  func springLoadingExited(_ info: NSDraggingInfo) {
    if activeSequence == info.draggingSequenceNumber { clearSpring() }
  }

  // The spring destination registers its own dragged types and can receive
  // the drop instead of the window beneath it.
  override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
    draggingUpdated(sender)
  }

  override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation {
    enclosingSessionView()?.draggingUpdated(sender) ?? []
  }

  override func draggingExited(_ sender: NSDraggingInfo?) {
    enclosingSessionView()?.draggingExited(sender)
    super.draggingExited(sender)
  }

  override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
    enclosingSessionView()?.performDragOperation(sender) ?? false
  }

  override func draggingEnded(_ sender: NSDraggingInfo) {
    springLoadingExited(sender)
    super.draggingEnded(sender)
  }
}
