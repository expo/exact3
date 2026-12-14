import UIKit

extension SessionView {
  func collectAutofocus(
    _ node: ExactSceneNode, replacing old: ExactSceneNode?, into ids: inout [UInt32]
  ) {
    if node.flags & SceneFlag.autofocus != 0, node.kind == SceneKind.field.rawValue,
      old?.generation != node.generation || old?.kind != node.kind
    {
      ids.append(node.node)
    }
  }

  func applyAutofocus(_ ids: [UInt32], owner: UnsafeMutableRawPointer) {
    guard !ids.isEmpty, session == owner, let window, window.isKeyWindow,
      KeyboardHost.firstResponder(in: window) == nil
    else { return }
    for id in ids {
      if focusEditor(id) { return }
    }
  }
}
