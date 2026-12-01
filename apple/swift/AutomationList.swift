import UIKit

@available(iOS 17.0, *)
extension SessionView {
  func rootAutomationList(_ elements: [Any]) -> [Any] {
    enum Descent {
      case outside
      case subviews
      case scene
      case list(Set<ObjectIdentifier>)

      func includes(_ view: UIView) -> Bool {
        switch self {
        case .outside: return false
        case .subviews, .scene: return true
        case .list(let members): return members.contains(ObjectIdentifier(view))
        }
      }
    }

    let listed = Set(elements.compactMap { ($0 as? UIView).map(ObjectIdentifier.init) })
    guard !listed.isEmpty else { return elements }
    var paths: [ObjectIdentifier: Descent] = [:]

    func descent(through view: UIView) -> Descent {
      if view === self { return .outside }
      let key = ObjectIdentifier(view)
      if let path = paths[key] { return path }
      let parent = view.superview.map { descent(through: $0) } ?? .outside
      let path: Descent
      if case .scene = parent {
        path = .scene
      } else if view.isHidden || view.accessibilityElementsHidden {
        path = .outside
      } else if parent.includes(view) || listed.contains(key) {
        if isSceneContentPublisher(view) {
          // UIKit asks the scene publisher for its subtree. Reading its list here would build it.
          path = .scene
        } else if view is UIScrollView {
          path = .subviews
        } else if let own = view.automationElements,
          !own.isEmpty
            || view.accessibilityContainerType != .none
            || view.accessibilityTraits.contains(.tabBar)
        {
          path = .list(Set(own.compactMap { ($0 as? NSObject).map(ObjectIdentifier.init) }))
        } else if let own = view.accessibilityElements {
          path = .list(Set(own.compactMap { ($0 as? NSObject).map(ObjectIdentifier.init) }))
        } else {
          // UIKit returns an empty automation list by default and descends ordinary containers.
          path = view.isAccessibilityElement ? .outside : .subviews
        }
      } else {
        // A stored list can reach a descendant without visiting its intervening views.
        path = parent
      }
      paths[key] = path
      return path
    }

    return elements.filter { element in
      if let view = element as? UIView, let parent = view.superview {
        return !descent(through: parent).includes(view)
      }
      guard let element = element as? UIAccessibilityElement else { return true }
      var container = element.accessibilityContainer
      while let enclosing = container as? UIAccessibilityElement {
        container = enclosing.accessibilityContainer
      }
      guard let view = container as? UIView else { return true }
      switch descent(through: view) {
      case .scene: return false
      case .list(let members): return !members.contains(ObjectIdentifier(element))
      case .outside, .subviews: return true
      }
    }
  }
}
