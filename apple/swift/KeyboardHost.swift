import ObjectiveC
import UIKit

/// Opt-in controller-owned software keyboard observer (`P9`, `P11`, `P12`).
///
/// Linked only into plans that mount text fields, read keyboard height, or host native views.
/// Attached to `ScreenController` via associated object so apps without keyboard resizing
/// link zero observer code and carry zero stored properties.
@MainActor
final class KeyboardHost: NSObject {
  private weak var controller: ScreenController?
  private var observedFrame: CGRect?
  private var laidOutMinY: CGFloat?

  @inline(__always)
  private static func assocKey() -> UnsafeRawPointer {
    UnsafeRawPointer(Unmanaged.passUnretained(KeyboardHost.self as AnyObject).toOpaque())
  }

  private static func attached(to controller: ScreenController) -> KeyboardHost? {
    objc_getAssociatedObject(controller, assocKey()) as? KeyboardHost
  }

  static func ensure(on controller: ScreenController) {
    guard attached(to: controller) == nil else { return }
    let host = KeyboardHost(controller: controller)
    objc_setAssociatedObject(controller, assocKey(), host, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }

  static func recordLayout(on controller: ScreenController, base: CGRect, minY: CGFloat?) {
    if base.width > 0 && base.height > 0 {
      attached(to: controller)?.laidOutMinY = minY
    }
  }

  private init(controller: ScreenController) {
    self.controller = controller
    super.init()
    let center = NotificationCenter.default
    let selector = #selector(handleKeyboard(_:))
    center.addObserver(
      self, selector: selector, name: UIResponder.keyboardWillChangeFrameNotification, object: nil)
    center.addObserver(
      self, selector: selector, name: UIResponder.keyboardWillShowNotification, object: nil)
    center.addObserver(
      self, selector: selector, name: UIResponder.keyboardWillHideNotification, object: nil)
  }

  deinit {
    NotificationCenter.default.removeObserver(self)
  }

  @objc private func handleKeyboard(_ notification: NSNotification) {
    let rect: CGRect
    if notification.name == UIResponder.keyboardWillHideNotification {
      // Explicit `.zero` overrides any lagging `keyboardLayoutGuide.layoutFrame` during dismissal.
      rect = .zero
    } else {
      guard
        let end = (notification.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? NSValue)?
          .cgRectValue
      else { return }
      rect =
        (end.origin.x + end.origin.y + end.size.width + end.size.height).isFinite ? end : .zero
    }
    observedFrame = rect
    guard let controller, controller.isViewLoaded else { return }
    guard openKeyboardMinY(in: controller.view) != laidOutMinY else { return }
    controller.view.setNeedsLayout()
    if controller.view.window != nil { controller.view.layoutIfNeeded() }
  }

  static func overlapRect(in host: UIView) -> CGRect? {
    var at: UIResponder? = host.next
    var controller: ScreenController?
    while let responder = at {
      if let found = responder as? ScreenController {
        controller = found
        break
      }
      at = responder.next
    }
    guard let screenRect = controller.flatMap({ attached(to: $0)?.observedFrame }) else {
      return nil
    }
    guard !screenRect.isEmpty else { return .zero }
    let local: CGRect
    if let space = host.window?.screen.coordinateSpace {
      local = host.convert(screenRect, from: space)
    } else {
      local = host.convert(screenRect, from: nil)
    }
    // A floating keyboard may cross the bottom of a smaller window. Only
    // a keyboard spanning its usable width creates a shared bottom inset.
    let safe = host.bounds.inset(by: host.safeAreaInsets)
    guard (local.origin.x + local.origin.y + local.size.width + local.size.height).isFinite,
      local.minX <= safe.minX + 1, local.maxX >= safe.maxX - 1,
      local.maxY >= host.bounds.maxY - 1
    else { return .zero }
    let overlap = host.bounds.intersection(local)
    return overlap.isNull || overlap.isEmpty ? .zero : overlap
  }
}
