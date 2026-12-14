import AppKit

/// All assignments, including native writes, pass through these setters.
/// A plain control in a list can then reset and rebind without asking
/// AppKit for selection and value on every scroll.
class MacChoiceBox: SceneBoxView {
  private var selected = false
  private var number: NSNumber?
  private var otherValue = false

  override func setAccessibilitySelected(_ value: Bool) {
    selected = value
    super.setAccessibilitySelected(value)
  }

  override func setAccessibilityValue(_ value: Any?) {
    number = value as? NSNumber
    otherValue = value != nil && number == nil
    super.setAccessibilityValue(value)
  }

  func applyChoice(selected next: Bool, value: NSNumber?) {
    if selected != next { setAccessibilitySelected(next) }
    if otherValue || number != value { setAccessibilityValue(value) }
  }

  override func resetForRecycle(newId: UInt32) {
    super.resetForRecycle(newId: newId)
    applyChoice(selected: false, value: nil)
  }
}

/// A false value is meaningful for a radio button. An ordinary push button
/// has no value. Clear both properties when a view takes on another role.
@MainActor func syncMacChoice(_ view: SceneControlView, _ snapshot: Snapshot) {
  let id = view.nodeId
  let authored: ExactSceneAuthored? = snapshot.row(id, .authored)
  let on = ((authored?.state ?? 0) & macChoiceMask) != 0
  let role = snapshot.role(id)
  let hasValue = on || role == .radio || role == .checkbox || role == .tab
  view.applyChoice(selected: on, value: hasValue ? NSNumber(value: on) : nil)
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
