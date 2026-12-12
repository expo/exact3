import UIKit

/// Whether `host` can present a modal now: its view is in a window, it is in no presentation
/// or dismissal, and it presents nothing. Otherwise UIKit declines the presentation and runs no
/// completion.
@MainActor func canPresentModal(from host: UIViewController) -> Bool {
  host.viewIfLoaded?.window != nil && !host.isBeingPresented && !host.isBeingDismissed
    && host.presentedViewController == nil
}

/// How long a presentation blocked by a transition with no coordinator waits before it is
/// tried again, so the wait does not spin the main queue.
let modalRetryDelay: TimeInterval = 0.05

/// Presents `modal` from `host` when `host` can present and `modal` is presented nowhere,
/// answering whether UIKit took it. Otherwise nothing is presented and `retry` runs once what
/// blocks it ends: after the transition its coordinator runs, or after `modalRetryDelay` when
/// one of them is mid-transition without a coordinator that takes the completion. A host
/// outside a window, or one presenting a controller that is in no transition, schedules
/// nothing: its caller retries when the host enters a window or the presented controller is
/// dismissed.
@MainActor func presentModal(
  _ modal: UIViewController, from host: UIViewController,
  retry: @escaping @MainActor () -> Void
) -> Bool {
  if canPresentModal(from: host), modal.presentingViewController == nil {
    host.present(modal, animated: false)
    if modal.presentingViewController != nil { return true }
  }
  let presented = host.presentedViewController
  let coordinator =
    host.transitionCoordinator ?? presented?.transitionCoordinator ?? modal.transitionCoordinator
  if let coordinator,
    coordinator.animate(
      alongsideTransition: nil, completion: { _ in DispatchQueue.main.async { retry() } })
  {
    return false
  }
  let moving = [host, presented, modal].contains {
    $0?.isBeingPresented == true || $0?.isBeingDismissed == true
  }
  if coordinator != nil || moving {
    DispatchQueue.main.asyncAfter(deadline: .now() + modalRetryDelay) { retry() }
  }
  return false
}

/// The modal groups a session presents, in order, each with its navigation controller and
/// outlet. A group is recorded only once UIKit presents it, above the group before it.
@MainActor final class ModalChain {
  var navigation: [UInt32: UINavigationController] = [:]
  var outlets: [UInt32: UInt32] = [:]
  var order: [UInt32] = []
  var reportedBounds: [UInt32: CGSize] = [:]
  var boundsUpdatePending = false

  /// A fullscreen presentation detaches the presenter's view from its window.
  var presentedWindow: UIWindow? {
    for group in order.reversed() {
      if let window = navigation[group]?.viewIfLoaded?.window { return window }
    }
    return nil
  }

  /// The group whose navigation controller is `controller`.
  func group(of controller: UIViewController?) -> UInt32? {
    navigation.first { $0.value === controller }?.key
  }

  /// Dismisses and forgets every group not in `desired`, the topmost first.
  func retire(keeping desired: Set<UInt32>) {
    for group in order.reversed() where !desired.contains(group) {
      if let nav = navigation.removeValue(forKey: group) {
        nav.setViewControllers([], animated: false)
        // Its presenter dismisses the group with every controller above it. Asked of the group
        // while it presents another, UIKit would dismiss only that one and leave the group.
        nav.presentingViewController?.dismiss(animated: false)
      }
      outlets.removeValue(forKey: group)
      reportedBounds.removeValue(forKey: group)
    }
    order.removeAll { !desired.contains($0) }
  }

  /// The recorded groups UIKit presents above `presenter`, in order, up to the first that is
  /// being dismissed.
  func shown(above presenter: UIViewController?) -> [UInt32] {
    var shown: [UInt32] = []
    var top = presenter?.presentedViewController
    while let controller = top, !controller.isBeingDismissed, let group = group(of: controller) {
      shown.append(group)
      top = controller.presentedViewController
    }
    return shown
  }

  /// Whether a group of `desired` is not yet presented in its place above `presenter`.
  func waiting(_ desired: [UInt32], above presenter: UIViewController?) -> Bool {
    shown(above: presenter) != desired
  }

  /// Presents `desired` in order above `presenter`, each group from the one before it, with
  /// the navigation controller `make(index, registered)` returns. The first group presented
  /// out of that order is dismissed, with every group above it, so the order is presented
  /// once the dismissal ends. A group UIKit does not take is forgotten and waits, with the
  /// groups after it; `retry` runs when what blocks it ends.
  func present(
    _ desired: [(group: UInt32, outlet: UInt32)], above presenter: UIViewController?,
    make: (Int, UINavigationController?) -> UINavigationController,
    retry: @escaping @MainActor () -> Void
  ) {
    let shown = shown(above: presenter)
    let kept = zip(shown, desired).prefix { $0.0 == $0.1.group }.count
    if kept < shown.count {
      navigation[shown[kept]]?.presentingViewController?.dismiss(animated: false)
      for group in shown[kept...] { reportedBounds.removeValue(forKey: group) }
    }
    var next: [UInt32] = []
    var host = presenter
    for (index, item) in desired.enumerated() {
      let registered = navigation[item.group]
      let nav = make(index, registered)
      if index >= kept {
        guard let host, presentModal(nav, from: host, retry: retry) else {
          if registered != nil {
            navigation.removeValue(forKey: item.group)
            outlets.removeValue(forKey: item.group)
            reportedBounds.removeValue(forKey: item.group)
          }
          nav.setViewControllers([], animated: false)
          next += desired[(index + 1)...].map(\.group).filter { navigation[$0] != nil }
          break
        }
      }
      navigation[item.group] = nav
      outlets[item.group] = item.outlet
      host = nav
      next.append(item.group)
    }
    order = next
  }
}
