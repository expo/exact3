import UIKit

final class LinkTextControl: UIControl {
  let label = UILabel()
  override func layoutSubviews() {
    super.layoutSubviews()
    if label.superview == nil { addSubview(label) }
    label.frame = bounds
  }
}
extension SessionView {
  @discardableResult func followHref(_ id: UInt32) -> Bool {
    guard let s = snapshot, let r: ExactSceneHref = s.row(id, .href) else { return false }
    let destination = stringBytes {
      exact_snapshot_side_text(s.raw, SceneTable.href.rawValue, UInt64(id), $0)
    }
    if r.external == 0 {
      if let target = s.nativeTarget(id) { nativeInput(target, .navigate, value: destination) }
    } else {
      guard let url = URL(string: destination) else {
        refuse("href is not a URL; include its scheme")
        return true
      }
      UIApplication.shared.open(url, options: [:]) { [weak self] opened in
        guard let self = self else { return }
        if !opened { self.refuse("external href was refused; use a URL the system can open") }
        self.notifyExternalHrefCompleted(destination, opened)
      }
    }
    return true
  }
  func hrefFace(_ id: UInt32) {
    guard let control = views[id] as? LinkTextControl, let s = snapshot else { return }
    clearAttributedForTypography(self, control.label)
    control.label.text = s.text(id)
    control.label.numberOfLines = 0
    control.label.font = platformFont(id)
    let colour: ExactSceneTextColour? = s.row(id, .textcolour)
    control.label.textColor = colour.map { packedControlColour($0.light, $0.dark) } ?? .link
    styleText(control.label, id)
    control.setNeedsLayout()
  }
}
@inline(__always)
private func clearAttributedForTypography<T: UIView>(_: T, _: UILabel) {}
