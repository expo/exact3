import UIKit

@inline(__always)
private func nativeViewAutomation<T: UIView>(_: T, _ elements: [Any], candidates _: [Any]) -> [Any]
{ elements }

@available(iOS 17.0, *)
extension UIView {
  func rootAutomationList(_ elements: [Any], entered: Bool = false) -> [Any] {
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

    guard !elements.isEmpty else { return elements }
    let listed = Set(elements.compactMap { ($0 as? UIView).map(ObjectIdentifier.init) })
    var paths: [ObjectIdentifier: Descent] = [:]

    func descent(through view: UIView) -> Descent {
      if view === self { return entered ? .subviews : .outside }
      let key = ObjectIdentifier(view)
      if let path = paths[key] { return path }
      let parent = view.superview.map { descent(through: $0) } ?? .outside
      let path: Descent
      if case .scene = parent {
        path = .scene
      } else if isSceneContentPublisher(view) && !view.isDescendant(of: self) {
        // A presented modal, popover, or external SceneContent lives outside self;
        // UIKit always asks it directly for its subtree.
        path = .scene
      } else if view.isHidden || view.accessibilityElementsHidden {
        path = .outside
      } else if parent.includes(view) || listed.contains(key) {
        if isSceneContentPublisher(view) {
          // UIKit asks the scene publisher for its subtree. Reading its list here would build it.
          path = .scene
        } else if view is UIScrollView, !isSemanticContainer(view) {
          path = .subviews
        } else if let own = view.automationElements,
          !own.isEmpty || isSemanticContainer(view)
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

    let exposed = elements.filter { element in
      if let view = element as? UIView, let parent = view.superview {
        return !descent(through: parent).includes(view)
      }
      guard let element = element as? UIAccessibilityElement else { return true }
      guard let view = accessibilityContainerView(element) else { return true }
      switch descent(through: view) {
      case .scene: return false
      case .list(let members): return !members.contains(ObjectIdentifier(element))
      case .outside, .subviews: return true
      }
    }
    return nativeViewAutomation(self, exposed, candidates: elements)
  }

  fileprivate func isTraversedBySubviews(
    _ scope: UIView,
    stoppingAt boundary: UIView? = nil,
    publishes: @MainActor (UIView) -> Bool = { _ in false }
  ) -> Bool {
    var entered = false
    var current: UIView? = scope
    while let view = current {
      if view === self || view === boundary || isSceneContentPublisher(view) { return entered }
      if view.isHidden || view.accessibilityElementsHidden { return false }
      if view.isAccessibilityElement || isSemanticContainer(view) {
        return entered
      }
      if let id = view.accessibilityIdentifier, !id.isEmpty {
        entered = true
      } else if publishes(view) {
        entered = true
      }
      current = view.superview
    }
    return entered
  }
}

@MainActor
@inline(__always)
private func isSemanticContainer(_ view: UIView) -> Bool {
  switch view.accessibilityContainerType {
  case .semanticGroup, .landmark, .list, .dataTable:
    return true
  case .none:
    return view.accessibilityTraits.contains(.tabBar)
  @unknown default:
    // UIKit's accessibility bundle reports private container types (e.g. rawValue 12 on
    // plain UIScrollView) for views that still traverse subviews instead of an explicit list.
    return view.accessibilityTraits.contains(.tabBar)
  }
}

@available(iOS 17.0, *)
@MainActor
@inline(__always)
func containerAutomationList(_ view: UIView, _ elements: [Any]) -> [Any] {
  view.rootAutomationList(elements)
}

@available(iOS 17.0, *)
@MainActor
func viewlessAutomationList(
  _ root: UIView,
  _ container: NSObject,
  _ elements: [Any],
  modal: NSObject? = nil,
  publishes: @MainActor (UIView) -> Bool = { _ in false }
) -> [Any] {
  var isModal = false
  var current: Any? = container
  var seen = Set<ObjectIdentifier>()
  while let element = current as? UIAccessibilityElement,
    seen.insert(ObjectIdentifier(element)).inserted
  {
    if element.accessibilityViewIsModal { isModal = true }
    current = element.accessibilityContainer
  }
  let scope = current as? UIView ?? root
  let boundary =
    (modal as? UIView) ?? (modal as? UIAccessibilityElement).flatMap(accessibilityContainerView)
  let entered =
    isModal
    ? false
    : root.isTraversedBySubviews(scope, stoppingAt: boundary, publishes: publishes)
  return scope.rootAutomationList(elements, entered: entered)
}
