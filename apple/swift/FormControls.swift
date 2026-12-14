import UIKit

final class SceneSlider: UISlider {
  var pendingGeneration: UInt32?
}

@MainActor func formControlType(_ session: SessionView, _ node: ExactSceneNode) -> UIView.Type? {
  switch node.kind {
  case SceneKind.switch.rawValue: return UISwitch.self
  case SceneKind.range.rawValue: return SceneSlider.self
  default: return nil
  }
}

extension SessionView {
  func installFormControl(_ view: UIView) -> Bool {
    if let toggle = view as? UISwitch {
      toggle.addTarget(self, action: #selector(toggleChanged), for: .valueChanged)
    } else if let slider = view as? SceneSlider {
      slider.addTarget(self, action: #selector(sliderMoved), for: .valueChanged)
      slider.addTarget(
        self, action: #selector(sliderEnded), for: [.touchUpInside, .touchUpOutside])
      slider.addTarget(self, action: #selector(sliderCancelled), for: .touchCancel)
    } else {
      return false
    }
    return true
  }

  func syncFormControl(_ id: UInt32) {
    guard let view = views[id], view is UISwitch || view is SceneSlider,
      let snapshot, let row: ExactSceneFormControl = snapshot.row(id, .formcontrol)
    else { return }
    if let toggle = view as? UISwitch {
      toggle.isOn = row.flags & 1 != 0
    } else if let slider = view as? SceneSlider {
      if slider.pendingGeneration != snapshot.node(id)?.generation {
        slider.pendingGeneration = nil
      }
      slider.minimumValue = row.min
      slider.maximumValue = row.max
      slider.value = row.value
    }
  }

  private func formTarget(_ sender: UIControl) -> NativeTarget? {
    let id = UInt32(sender.tag)
    guard sender.isEnabled, views[id] === sender, let snapshot, !snapshot.inert(id)
    else { return nil }
    return snapshot.nativeTarget(id)
  }

  @objc private func toggleChanged(_ sender: UISwitch) {
    guard let target = formTarget(sender) else { return }
    let value = String(sender.isOn)
    guard nativeInput(target, .controlinput, value: value),
      let current = formTarget(sender), current.target.generation == target.target.generation
    else { return }
    nativeInput(current, .controlchange, value: value)
  }

  @objc private func sliderMoved(_ sender: SceneSlider) {
    guard let target = formTarget(sender) else { return }
    sender.pendingGeneration = target.target.generation
    let value = String(sender.value)
    guard nativeInput(target, .controlinput, value: value) else {
      sender.pendingGeneration = nil
      return
    }
    // Accessibility adjustments have no touch-up event
    if !sender.isTracking { sliderEnded(sender) }
  }

  @objc private func sliderEnded(_ sender: SceneSlider) {
    let generation = sender.pendingGeneration
    sender.pendingGeneration = nil
    guard let target = formTarget(sender), target.target.generation == generation else { return }
    nativeInput(target, .controlchange, value: String(sender.value))
  }

  @objc private func sliderCancelled(_ sender: SceneSlider) {
    sender.pendingGeneration = nil
    syncFormControl(UInt32(sender.tag))
  }
}
