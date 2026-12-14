import UIKit

@MainActor
func bindLinkDestination(_ host: SessionView, _ view: UIView) {
  view.addInteraction(UIDropInteraction(delegate: host))
}

#if APPEARANCE
  // A drop uses the frontmost hit. Only a touch can give a control
  // behind a scroll surface first refusal over a pan.
  func resolvingLocalDrop(_ view: UIView) -> Bool {
    LocalLinkTransfer.hitOwner.get() != nil
  }

  // nil keeps ordinary hit testing. A clipped receiver must let the window
  // continue to the sibling visible through its mask.
  func localDropHit(_ view: UIView, clipped: Bool) -> Bool? {
    guard resolvingLocalDrop(view) else { return nil }
    if clipped { return false }
    guard let box = view as? SceneBox, let host = box.host,
      LocalLinkTransfer.takesHit(host, UInt32(clamping: box.tag))
    else { return nil }
    #if VISUAL_STYLE
      return cssCanReceive(box)
    #else
      return true
    #endif
  }
#endif

extension SessionView: UIDropInteractionDelegate {
  private func localItem(_ session: UIDropSession) -> LocalLinkTransfer? {
    guard session.localDragSession != nil, session.items.count == 1 else { return nil }
    return session.items.first?.localObject as? LocalLinkTransfer
  }

  func dropInteraction(_ interaction: UIDropInteraction, canHandle session: UIDropSession) -> Bool {
    localItem(session) != nil
  }

  private func localTarget(_ interaction: UIDropInteraction, _ session: UIDropSession)
    -> (UInt32, UIView, LocalLinkTransfer)?
  {
    guard let root = interaction.view, let window = root.window, let item = localItem(session),
      let scene = snapshot
    else { return nil }
    let point = session.location(in: window)
    var hit = LocalLinkTransfer.hitOwner.withValue(ObjectIdentifier(self)) {
      window.hitTest(point, with: nil)
    }
    guard hit?.isDescendant(of: root) == true else { return nil }
    while let view = hit {
      if view is UITextField || view is UITextView { return nil }
      let id = UInt32(clamping: view.tag)
      if views[id] === view, scene.row(id, .droptarget) as ExactSceneDropTarget? != nil {
        guard item.accepted(by: id, in: scene),
          view.bounds.contains(view.convert(point, from: window))
        else { return nil }
        return (id, view, item)
      }
      if view === root { break }
      hit = view.superview
    }
    return nil
  }

  func dropInteraction(_ interaction: UIDropInteraction, sessionDidUpdate session: UIDropSession)
    -> UIDropProposal
  {
    UIDropProposal(operation: localTarget(interaction, session) == nil ? .forbidden : .copy)
  }

  func dropInteraction(_ interaction: UIDropInteraction, performDrop session: UIDropSession) {
    guard let (id, view, item) = localTarget(interaction, session),
      let target = snapshot?.nativeTarget(id)
    else { return }
    let local = session.location(in: view)
    let offset = CGPoint(x: local.x - view.bounds.minX, y: local.y - view.bounds.minY)
    let wire = item.dropValue(client: session.location(in: self), offset: offset)
    nativeInput(target, .localdrop, value: wire)
  }
}
