import UIKit

extension FoldHost {
  static func hingeInteraction(_ changed: @escaping (Bool?) -> Void) -> UIInteraction? {
    guard #available(iOS 27.1, *) else { return nil }
    return UIHingeInteraction { _, update in
      changed(update.hinge.map { $0.status == .partiallyOpen })
    }
  }

  static func divisions(of view: UIView) -> [(frame: CGRect, active: Bool)]? {
    guard #available(iOS 27.1, *) else { return nil }
    return view.reservedRegions(kind: .division, options: .includeInactive).map {
      ($0.frame, $0.isActive)
    }
  }

  static func verticalBarEdgeRaw(of view: UIView) -> Int {
    guard #available(iOS 27.1, *) else { return 0 }
    return view.traitCollection.verticalBarEdge.rawValue
  }
}
