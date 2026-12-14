import UIKit

extension FoldHost {
  static func hingeInteraction(_ changed: @escaping (Bool?) -> Void) -> UIInteraction? { nil }
  static func divisions(of view: UIView) -> [(frame: CGRect, active: Bool)]? { nil }
  static func verticalBarEdgeRaw(of view: UIView) -> Int { 0 }
}
