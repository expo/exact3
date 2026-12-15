import UIKit

// The face oracle is an independently constructed platform button on this OS.
func buttonChecks(_ host: SessionView, _ expected: Snapshot, _ id: UInt32) -> [String] {
  guard let button = host.views[id] as? UIButton else { return [] }
  let reference = UIButton(type: .system)
  let ids = expected.subtree([id])
  host.addSubview(reference)
  defer { reference.removeFromSuperview() }
  reference.frame = button.frame
  let captions = ids.compactMap { id -> (UInt32, String)? in
    let scalars = expected.text(id).unicodeScalars
    guard let start = scalars.firstIndex(where: { !$0.properties.isWhitespace }),
      let end = scalars.lastIndex(where: { !$0.properties.isWhitespace })
    else { return nil }
    return (id, String(scalars[start...end]))
  }
  let title = captions.first?.0
  let body = UIFont.preferredFont(forTextStyle: .body, compatibleWith: host.traitCollection)
  reference.setTitle(captions.map { $0.1 }.joined(separator: " "), for: .normal)
  reference.titleLabel?.font = expected.font(title ?? id).map { body.withSize(CGFloat($0)) } ?? body
  reference.titleLabel?.adjustsFontForContentSizeCategory = true
  let ink: ExactSceneTextColour? =
    title.flatMap { expected.row($0, .textcolour) } ?? expected.row(id, .textcolour)
  if let ink = ink { reference.setTitleColor(host.packedColour(ink.light, ink.dark), for: .normal) }
  reference.isEnabled = !expected.inert(id) && expected.node(id)!.flags & SceneFlag.disabled == 0
  var failures: [String] = []
  func pixels(_ view: UIView) -> Data {
    view.layoutIfNeeded()
    let format = UIGraphicsImageRendererFormat()
    format.scale = 1
    format.opaque = false
    return UIGraphicsImageRenderer(size: view.bounds.size, format: format).image {
      view.layer.render(in: $0.cgContext)
    }.pngData()!
  }
  // Scene children supply label content, not a second face or independent placement.
  let children = button.subviews.filter { host.views[UInt32(clamping: $0.tag)] === $0 }
  let hidden = children.map { $0.isHidden }
  children.forEach { $0.isHidden = true }
  defer {
    for (view, value) in zip(children, hidden) { view.isHidden = value }
    button.isHighlighted = false
  }
  for highlighted in [false, true] {
    button.isHighlighted = highlighted
    reference.isHighlighted = highlighted
    button.layoutIfNeeded()
    reference.layoutIfNeeded()
    if button.title(for: .normal) != reference.title(for: .normal)
      || button.titleLabel?.font != reference.titleLabel?.font || button.alpha != reference.alpha
      || !samePixels(pixels(button), pixels(reference))
    {
      failures.append(
        "button-face: node \(id) differs from UIKit in \(highlighted ? "highlighted" : "normal") state"
      )
    }
  }
  return failures
}
