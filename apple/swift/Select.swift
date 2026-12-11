import UIKit

/// Native UIKit pop-up button presenting `<select>` (`SceneKind.select`) via `UIMenu`
/// (`P9`: compiled and linked only when the plan declares a `<select>`).
final class SceneSelect: UIButton {
  weak var host: SessionView?
  var selectedValue: String = ""
}

extension SessionView {
  func resetRecycledSelect(_ view: UIView) {
    guard let select = view as? SceneSelect else { return }
    select.menu = nil
    select.showsMenuAsPrimaryAction = false
    select.selectedValue = ""
    select.setTitle(nil, for: .normal)
    if select.configuration != nil { select.configuration = nil }
  }

  func syncSelectFace(_ id: UInt32) {
    guard let snapshot = snapshot, let select = views[id] as? SceneSelect,
      let node = snapshot.node(id)
    else { return }
    let current = snapshot.text(id)
    select.selectedValue = current
    var options: [(label: String, value: String)] = []
    for child in snapshot.children(id) {
      let label = snapshot.text(child)
      let explicitValue = snapshot.name(child)
      let value = explicitValue.isEmpty ? label : explicitValue
      if !label.isEmpty || !value.isEmpty {
        options.append((label: label.isEmpty ? value : label, value: value))
      }
    }
    let chosenLabel =
      options.first(where: { $0.value == current })?.label
      ?? (current.isEmpty ? options.first?.label ?? "" : current)
    select.setTitle(chosenLabel, for: .normal)
    let size = snapshot.font(id)
    let body = UIFont.preferredFont(forTextStyle: .body, compatibleWith: traitCollection)
    select.titleLabel?.adjustsFontForContentSizeCategory = size == nil
    select.titleLabel?.font = size.map { body.withSize(CGFloat($0)) } ?? body
    if let ink: ExactSceneTextColour = snapshot.row(id, .textcolour) {
      select.setTitleColor(packedControlColour(ink.light, ink.dark), for: .normal)
    }
    select.isEnabled = node.flags & SceneFlag.disabled == 0
    if !options.isEmpty {
      let actions = options.map { opt in
        UIAction(
          title: opt.label,
          state: opt.value == current ? .on : .off
        ) { [weak self] _ in
          self?.deliverSelectValue(id, opt.value)
        }
      }
      select.menu = UIMenu(children: actions)
      select.showsMenuAsPrimaryAction = true
    } else {
      select.menu = nil
      select.showsMenuAsPrimaryAction = false
    }
  }
}
