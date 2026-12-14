import UIKit

// The system preference is independent of a local colour-scheme override.
// These are the low five bits of plan analysis's viewport Preferences.
@MainActor
func viewportPreferences(_ view: SessionView) -> UInt32 {
  let traits = view.window?.windowScene?.traitCollection ?? view.traitCollection
  var bits: UInt32 = 0
  if UIAccessibility.isReduceMotionEnabled { bits |= 1 }
  if UIAccessibility.isReduceTransparencyEnabled { bits |= 2 }
  if traits.accessibilityContrast == .high { bits |= 4 }
  if traits.userInterfaceStyle == .dark { bits |= 16 }
  return bits
}

@MainActor
func observeViewportPreferences(_ view: SessionView, active: Bool) {
  let center = NotificationCenter.default
  for name in [
    UIAccessibility.reduceMotionStatusDidChangeNotification,
    UIAccessibility.reduceTransparencyStatusDidChangeNotification,
    UIAccessibility.darkerSystemColorsStatusDidChangeNotification,
  ] {
    if active {
      center.addObserver(
        view, selector: #selector(SessionView.preferenceChanged(_:)), name: name, object: nil)
    } else {
      center.removeObserver(view, name: name, object: nil)
    }
  }
}

extension SessionView {
  @objc fileprivate func preferenceChanged(_ note: Notification) {
    scheduleViewportUpdate()
  }
}
