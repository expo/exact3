import UIKit

@available(iOS 17.0, *)
extension UIView {
  /// The flat automation list without the views UIKit already reaches through a scroll view in it.
  func automationList(_ elements: [Any]) -> [Any] {
    /// How UIKit comes to a view's subviews: not at all, by plain descent, through a scroll view,
    /// or through a scroll view and then only by the element list of a view beneath it.
    enum Descent {
      case outside, native, scroll
      case list(Set<ObjectIdentifier>)
    }
    let listed = Set(elements.compactMap { ($0 as? UIView).map(ObjectIdentifier.init) })
    var paths: [ObjectIdentifier: Descent] = [:]

    func reaches(_ path: Descent, _ view: UIView) -> Bool {
      switch path {
      case .scroll: return true
      case .list(let members): return members.contains(ObjectIdentifier(view))
      case .outside, .native: return false
      }
    }

    func descent(through view: UIView) -> Descent {
      if view === self { return .outside }
      let key = ObjectIdentifier(view)
      if let path = paths[key] { return path }
      let parent = view.superview.map { descent(through: $0) } ?? .outside
      let reached = reaches(parent, view)
      let path: Descent
      if view.accessibilityElementsHidden || view.isHidden {
        path = .outside
      } else if view is UIScrollView {
        // A scroll view answers with an element list the host did not install, so its list is not read.
        var entered = reached || listed.contains(key)
        if case .native = parent { entered = true }
        path = entered ? .scroll : .outside
      } else if let own = view.automationElements ?? view.accessibilityElements {
        let members = Set(own.compactMap { ($0 as? UIView).map(ObjectIdentifier.init) })
        path = reached ? .list(members) : .outside
      } else if case .list = parent {
        path = reached ? .scroll : parent
      } else if case .outside = parent {
        path = listed.contains(key) ? .native : .outside
      } else {
        path = parent
      }
      paths[key] = path
      return path
    }

    return elements.filter {
      guard let view = $0 as? UIView, let parent = view.superview else { return true }
      return !reaches(descent(through: parent), view)
    }
  }
}
