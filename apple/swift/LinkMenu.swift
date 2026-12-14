import UIKit

@MainActor
final class LinkMenu: UIContextMenuInteraction {
  // Two different links can produce identical visible actions. The menu
  // opened last owns those actions even when neither aim changed a row.
  private static let token = NSObject()
  private static func begin(_ host: SessionView) -> NSObject {
    let opening = NSObject()
    objc_setAssociatedObject(
      host, Unmanaged.passUnretained(token).toOpaque(), opening, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    return opening
  }

  let id: UInt32
  let generation: UInt32

  init(_ host: SessionView, _ node: ExactSceneNode) {
    id = node.node
    generation = node.generation
    super.init(delegate: host)
  }

  // UIKit can defer the provider past a new opening or a recycled link.
  // Capture its identity at configuration, then use the same check before
  // posting the context action, reading the menu and selecting an action.
  typealias Provider = (@escaping ([UIMenuElement]) -> Void) -> Void

  func provider(_ host: SessionView) -> Provider? {
    guard let scene = host.snapshot, let menu = source(host) else { return nil }
    let before = scene.header
    let destination = scene.hrefValue(id)
    let opening = LinkMenu.begin(host)
    let valid: @MainActor (Snapshot) -> Bool = { [weak host, weak self, weak opening] live in
      guard opening != nil, let host, let self, let root = self.source(host) else { return false }
      return before.session == live.header.session && before.generation == live.header.generation
        && live.hrefValue(self.id) == destination && root.node == menu.node
        && root.generation == menu.generation
    }
    return { [weak host, weak self] complete in
      guard let host, let self, let current = host.snapshot, host.acknowledgement == nil,
        valid(current), let target = current.nativeTarget(self.id),
        host.postNativeInput(target, .contextmenu)
      else {
        complete([])
        return
      }
      // A repeated aim may succeed without changing any row.
      host.runPosted(shown: true) { [weak host] delivered in
        guard delivered, let host, let applied = host.snapshot, valid(applied) else {
          complete([])
          return
        }
        complete(menuElements(host, applied, menu, valid: valid))
      }
    }
  }

  func source(_ host: SessionView) -> ExactSceneNode? {
    guard let control = view as? UIControl, control.window != nil, control.isEnabled,
      host.views[id] === control, let snapshot = host.snapshot,
      snapshot.acceptsTarget(id, generation: generation),
      let binding: ExactSceneContextMenu = snapshot.row(id, .contextmenu)
    else { return nil }
    return snapshot.node(binding.target)
  }
}

@MainActor
func bindLinkMenu(_ host: SessionView, _ view: UIView, _ node: ExactSceneNode?) {
  guard view is UIControl else { return }
  let current = view.interactions.first { $0 is LinkMenu } as? LinkMenu
  guard let node, let scene = host.snapshot,
    scene.row(node.node, .contextmenu) as ExactSceneContextMenu? != nil
  else {
    if let current { view.removeInteraction(current) }
    return
  }
  if let current {
    if current.id == node.node && current.generation == node.generation && current.delegate === host
    {
      return
    }
    view.removeInteraction(current)
  }
  view.addInteraction(LinkMenu(host, node))
}

extension SessionView: UIContextMenuInteractionDelegate {
  func contextMenuInteraction(
    _ interaction: UIContextMenuInteraction, configurationForMenuAtLocation location: CGPoint
  ) -> UIContextMenuConfiguration? {
    guard let link = interaction as? LinkMenu, let provider = link.provider(self) else {
      return nil
    }
    return UIContextMenuConfiguration(identifier: nil, previewProvider: nil) { _ in
      let deferred = UIDeferredMenuElement.uncached { complete in provider(complete) }
      return UIMenu(children: [deferred])
    }
  }
}
