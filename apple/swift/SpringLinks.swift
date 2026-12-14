import UIKit

@MainActor
final class SpringLink: NSObject, UISpringLoadedInteractionBehavior {
  weak var host: SessionView?
  let id: UInt32
  let generation: UInt32
  let destination: String

  init(_ host: SessionView, _ node: ExactSceneNode, _ destination: String) {
    self.host = host
    id = node.node
    generation = node.generation
    self.destination = destination
  }

  func target(_ interaction: UISpringLoadedInteraction, at point: CGPoint) -> UIControl? {
    guard let host, let scene = host.snapshot,
      let row: ExactSceneHref = scene.row(id, .href), row.springload != 0, row.external == 0,
      scene.hrefValue(id).utf8.elementsEqual(destination.utf8)
    else { return nil }
    return host.linkAtPoint(interaction.view, point, id, generation)
  }

  func shouldAllow(
    _ interaction: UISpringLoadedInteraction, with context: UISpringLoadedInteractionContext
  ) -> Bool {
    guard let window = interaction.view?.window else { return false }
    return target(interaction, at: context.location(in: window)) != nil
  }

  func activate(_ interaction: UISpringLoadedInteraction, at point: CGPoint) {
    guard target(interaction, at: point) != nil else { return }
    _ = host?.followHref(id)
  }
}

@MainActor
func bindSpringLink(_ host: SessionView, _ view: UIView, _ node: ExactSceneNode?) {
  guard view is UIControl else { return }
  let existing = view.interactions.lazy.compactMap { $0 as? UISpringLoadedInteraction }
    .first { $0.interactionBehavior is SpringLink }
  guard let node, let scene = host.snapshot,
    let row: ExactSceneHref = scene.row(node.node, .href), row.springload != 0, row.external == 0
  else {
    if let existing { view.removeInteraction(existing) }
    return
  }
  let destination = scene.hrefValue(node.node)
  if let existing, let binding = existing.interactionBehavior as? SpringLink {
    if binding.id == node.node && binding.generation == node.generation
      && binding.destination.utf8.elementsEqual(destination.utf8) && binding.host === host
    {
      return
    }
    view.removeInteraction(existing)
  }
  let binding = SpringLink(host, node, destination)
  let interaction = UISpringLoadedInteraction(interactionBehavior: binding, interactionEffect: nil)
  {
    interaction, context in
    guard let window = interaction.view?.window else { return }
    binding.activate(interaction, at: context.location(in: window))
  }
  view.addInteraction(interaction)
}
