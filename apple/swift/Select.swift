import UIKit

/// Native UIKit pop-up button presenting `<select>` (`SceneKind.select`) via `UIMenu` (`P9`).
final class SceneSelect: UIButton {
  weak var host: SessionView?
  var selectedValue: String = ""
  private let indicator = UIImageView(
    image: UIImage(
      systemName: "chevron.up.chevron.down",
      withConfiguration: UIImage.SymbolConfiguration(pointSize: 12)))

  override func layoutSubviews() {
    super.layoutSubviews()
    indicator.isHidden = menu == nil
    guard !indicator.isHidden else { return }
    if indicator.superview == nil { addSubview(indicator) }
    indicator.tintColor = .secondaryLabel
    indicator.sizeToFit()
    let rtl = effectiveUserInterfaceLayoutDirection == .rightToLeft
    let inset: CGFloat = 12
    let width = indicator.bounds.width
    indicator.center = CGPoint(
      x: rtl ? inset + width / 2 : bounds.width - inset - width / 2, y: bounds.midY)
    titleLabel?.textAlignment = .natural
    titleLabel?.frame = CGRect(
      x: rtl ? inset + width + 4 : inset, y: 0,
      width: max(0, bounds.width - 2 * inset - width - 4), height: bounds.height)
  }
}

extension SessionView {
  func resetRecycledSelect(_ view: UIView) {
    guard let select = view as? SceneSelect else { return }
    (select.menu, select.showsMenuAsPrimaryAction, select.selectedValue) = (nil, false, "")
    select.setTitle(nil, for: .normal)
    if select.configuration != nil { select.configuration = nil }
  }

  func syncSelectFace(_ id: UInt32) {
    guard let snapshot, let select = views[id] as? SceneSelect, let node = snapshot.node(id) else {
      return
    }
    let current = snapshot.text(id)
    select.selectedValue = current
    var options: [(label: String, value: String)] = []
    for child in snapshot.children(id) {
      let (label, explicit) = (snapshot.text(child), snapshot.name(child))
      let value = explicit.isEmpty ? label : explicit
      if !label.isEmpty || !value.isEmpty {
        options.append((label: label.isEmpty ? value : label, value: value))
      }
    }
    let chosen =
      options.first(where: { $0.value == current })?.label
      ?? (current.isEmpty ? options.first?.label ?? "" : current)
    select.setTitle(chosen, for: .normal)
    let size = snapshot.font(id)
    let body = UIFont.preferredFont(forTextStyle: .body, compatibleWith: traitCollection)
    select.titleLabel?.adjustsFontForContentSizeCategory = size == nil
    select.titleLabel?.font = size.map { body.withSize(CGFloat($0)) } ?? body
    select.titleLabel?.lineBreakMode = .byTruncatingTail
    let ink: ExactSceneTextColour? = snapshot.row(id, .textcolour)
    select.setTitleColor(ink.map { packedControlColour($0.light, $0.dark) } ?? .label, for: .normal)
    select.isEnabled = node.flags & SceneFlag.disabled == 0
    if options.isEmpty {
      (select.menu, select.showsMenuAsPrimaryAction) = (nil, false)
    } else {
      let actions = options.map { opt in
        UIAction(title: opt.label, state: opt.value == current ? .on : .off) { [weak self] _ in
          self?.deliverSelectValue(id, opt.value)
        }
      }
      (select.menu, select.showsMenuAsPrimaryAction) = (UIMenu(children: actions), true)
    }
  }
}
