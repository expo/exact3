import UIKit

extension SessionView {
  func headingFont(_ id: UInt32) -> UIFont? {
    guard let h: ExactSceneHeading = snapshot?.row(id, .heading) else { return nil }
    #if TEXT_STYLES
      return .systemFont(ofSize: CGFloat(h.size), weight: textWeight(h.weight))
    #else
      return .systemFont(ofSize: CGFloat(h.size), weight: h.weight >= 600 ? .bold : .regular)
    #endif
  }
}
