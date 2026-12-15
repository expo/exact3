import UIKit

final class InsetTextField: UITextField {
  var contentInsets = UIEdgeInsets.zero {
    didSet {
      if contentInsets != oldValue {
        setNeedsLayout()
        setNeedsDisplay()
      }
    }
  }

  private func contentBounds(_ bounds: CGRect) -> CGRect {
    CGRect(
      x: bounds.minX + contentInsets.left, y: bounds.minY + contentInsets.top,
      width: max(0, bounds.width - contentInsets.left - contentInsets.right),
      height: max(0, bounds.height - contentInsets.top - contentInsets.bottom))
  }

  // UIKit positions its placeholder through textRect(forBounds:).
  override func textRect(forBounds bounds: CGRect) -> CGRect {
    super.textRect(forBounds: contentBounds(bounds))
  }

  override func editingRect(forBounds bounds: CGRect) -> CGRect {
    super.editingRect(forBounds: contentBounds(bounds))
  }

}

extension SessionView {
  typealias PlatformTextField = InsetTextField

  func applyFieldInsets(_ field: UITextField, _ id: UInt32) {
    (field as? InsetTextField)?.contentInsets = fieldContentInsets(id)
  }

  func fieldContentInsets(_ id: UInt32) -> UIEdgeInsets {
    let edges: ExactSceneFieldInsets? = snapshot?.row(id, .fieldinsets)
    return edges.map {
      UIEdgeInsets(
        top: CGFloat($0.top), left: CGFloat($0.left),
        bottom: CGFloat($0.bottom), right: CGFloat($0.right))
    } ?? .zero
  }
}
