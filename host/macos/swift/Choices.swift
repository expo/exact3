import AppKit

/// A false value is meaningful for a radio button. An ordinary push button
/// has no value. Clear both properties when a view takes on another role.
@MainActor func syncMacChoice(_ view: SceneControlView, _ snapshot: Snapshot) {
  let id = view.nodeId
  let authored: ExactSceneAuthored? = snapshot.row(id, .authored)
  let on = ((authored?.state ?? 0) & macChoiceMask) != 0
  let role = snapshot.role(id)
  let hasValue = on || role == .radio || role == .checkbox || role == .tab
  if view.isAccessibilitySelected() != on { view.setAccessibilitySelected(on) }
  let next = hasValue ? NSNumber(value: on) : nil
  if (view.accessibilityValue() as? NSNumber) != next { view.setAccessibilityValue(next) }
}

/// Only the default bezel uses this indication. The thicker edge distinguishes
/// selection even when the system accent is gray.
@MainActor func paintMacChoice(_ view: SceneControlView, _ layer: CALayer, _ pressed: Bool) {
  guard view.isAccessibilitySelected() else { return }
  let accent = NSColor.controlAccentColor
  layer.backgroundColor = accent.withAlphaComponent(pressed ? 0.32 : 0.16).cgColor
  layer.borderColor = accent.cgColor
  layer.borderWidth = 2
}
