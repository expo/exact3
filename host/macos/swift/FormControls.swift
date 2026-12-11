import AppKit
import Foundation

/// Opt-in native AppKit form controls (`Select`, `Checkbox`, `Switch`, `Range`, `LLP 1258.001` D1).
/// Compiled and linked strictly when a plan declares one of these controls (`P9`: `+0 B` on `apps/hello`).

private let macNativeEventControlInput: UInt32 = 19
private let macNativeEventControlChange: UInt32 = 20

private func postMacControlValue(
  host: SessionView?, nodeId: UInt32, value: String, emitInput: Bool, emitChange: Bool
) {
  guard let host, let session = host.session, let snapshot = host.snapshot,
    let node = snapshot.node(nodeId)
  else { return }
  let target = ExactSceneTarget(
    revision: snapshot.header.revision, node: nodeId, generation: node.generation)
  if emitInput {
    _ = postAppNativeEvent(session, target, macNativeEventControlInput, value, snapshot)
  }
  if emitChange {
    _ = postAppNativeEvent(session, target, macNativeEventControlChange, value, snapshot)
  }
  host.take()
}

/// Native macOS `<select>` backed by `NSPopUpButton` (`Kind::Select`, `LLP 1258.001` D1).
@MainActor
final class SceneSelectView: NSView {
  var nodeId: UInt32
  weak var host: SessionView?
  let popup = NSPopUpButton(frame: .zero, pullsDown: false)
  private var optionValues: [String] = []
  private var optionTitles: [String] = []
  private var syncing = false

  init(nodeId: UInt32, frame: NSRect) {
    self.nodeId = nodeId
    super.init(frame: frame)
    wantsLayer = true
    popup.target = self
    popup.action = #selector(selectionChanged(_:))
    addSubview(popup)
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneSelectView programmatically")
  }

  override var isFlipped: Bool { true }

  override func layout() {
    super.layout()
    popup.frame = bounds
  }

  func resetForRecycle(newId: UInt32) {
    nodeId = newId
    optionValues.removeAll(keepingCapacity: true)
    optionTitles.removeAll(keepingCapacity: true)
    popup.removeAllItems()
  }

  func configure(
    options: [(title: String, value: String)],
    selectedValue: String,
    disabled: Bool,
    label: String,
    testId: String?
  ) {
    syncing = true
    defer { syncing = false }
    let titles = options.map(\.title)
    let values = options.map(\.value)
    if titles != optionTitles || values != optionValues {
      optionTitles = titles
      optionValues = values
      popup.removeAllItems()
      for title in titles {
        popup.addItem(withTitle: title)
      }
    }
    if let idx = values.firstIndex(of: selectedValue) {
      popup.selectItem(at: idx)
    } else if !values.isEmpty {
      popup.selectItem(at: 0)
    }
    popup.isEnabled = !disabled
    alphaValue = disabled ? 0.45 : 1.0
    popup.setAccessibilityLabel(label)
    setAccessibilityIdentifier(testId ?? "")
    popup.setAccessibilityIdentifier(testId ?? "")
  }

  func selectValueFromScript(_ value: String) -> Bool {
    guard let idx = optionValues.firstIndex(of: value) else { return false }
    popup.selectItem(at: idx)
    postMacControlValue(
      host: host, nodeId: nodeId, value: value, emitInput: true, emitChange: true)
    return true
  }

  @objc private func selectionChanged(_ sender: NSPopUpButton) {
    guard !syncing else { return }
    let idx = sender.indexOfSelectedItem
    guard idx >= 0 && idx < optionValues.count else { return }
    let chosen = optionValues[idx]
    postMacControlValue(
      host: host, nodeId: nodeId, value: chosen, emitInput: true, emitChange: true)
  }
}

/// Native macOS `<input type="checkbox">` backed by `NSButton(checkboxWithTitle:)` (`Kind::Checkbox`).
@MainActor
final class SceneCheckboxView: NSView {
  var nodeId: UInt32
  weak var host: SessionView?
  let button = NSButton(checkboxWithTitle: "", target: nil, action: nil)
  private var syncing = false

  init(nodeId: UInt32, frame: NSRect) {
    self.nodeId = nodeId
    super.init(frame: frame)
    wantsLayer = true
    button.target = self
    button.action = #selector(toggled(_:))
    button.allowsMixedState = true
    addSubview(button)
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneCheckboxView programmatically")
  }

  override var isFlipped: Bool { true }

  override func layout() {
    super.layout()
    button.frame = bounds
  }

  func resetForRecycle(newId: UInt32) {
    nodeId = newId
    button.state = .off
  }

  func configure(
    checked: Bool,
    indeterminate: Bool,
    disabled: Bool,
    label: String,
    testId: String?
  ) {
    syncing = true
    defer { syncing = false }
    button.title = ""
    button.state = indeterminate ? .mixed : (checked ? .on : .off)
    button.isEnabled = !disabled
    alphaValue = disabled ? 0.45 : 1.0
    button.setAccessibilityLabel(label)
    setAccessibilityIdentifier(testId ?? "")
    button.setAccessibilityIdentifier(testId ?? "")
  }

  func toggleFromScript() {
    let next = button.state != .on
    button.state = next ? .on : .off
    postMacControlValue(
      host: host, nodeId: nodeId, value: next ? "true" : "false", emitInput: true, emitChange: true)
  }

  @objc private func toggled(_ sender: NSButton) {
    guard !syncing else { return }
    let next = sender.state == .on
    postMacControlValue(
      host: host, nodeId: nodeId, value: next ? "true" : "false", emitInput: true, emitChange: true)
  }
}

/// Native macOS `<switch>` backed by `NSSwitch` (`Kind::Switch`).
@MainActor
final class SceneSwitchView: NSView {
  var nodeId: UInt32
  weak var host: SessionView?
  let toggle = NSSwitch(frame: .zero)
  private var syncing = false

  init(nodeId: UInt32, frame: NSRect) {
    self.nodeId = nodeId
    super.init(frame: frame)
    wantsLayer = true
    toggle.target = self
    toggle.action = #selector(toggled(_:))
    addSubview(toggle)
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneSwitchView programmatically")
  }

  override var isFlipped: Bool { true }

  override func layout() {
    super.layout()
    let sz = toggle.intrinsicContentSize
    let x = max(0, (bounds.width - sz.width) * 0.5)
    let y = max(0, (bounds.height - sz.height) * 0.5)
    toggle.frame = NSRect(x: x, y: y, width: sz.width, height: sz.height)
  }

  func resetForRecycle(newId: UInt32) {
    nodeId = newId
    toggle.state = .off
  }

  func configure(checked: Bool, disabled: Bool, label: String, testId: String?) {
    syncing = true
    defer { syncing = false }
    toggle.state = checked ? .on : .off
    toggle.isEnabled = !disabled
    alphaValue = disabled ? 0.45 : 1.0
    toggle.setAccessibilityLabel(label)
    setAccessibilityIdentifier(testId ?? "")
    toggle.setAccessibilityIdentifier(testId ?? "")
  }

  func toggleFromScript() {
    let next = toggle.state != .on
    toggle.state = next ? .on : .off
    postMacControlValue(
      host: host, nodeId: nodeId, value: next ? "true" : "false", emitInput: true, emitChange: true)
  }

  @objc private func toggled(_ sender: NSSwitch) {
    guard !syncing else { return }
    let next = sender.state == .on
    postMacControlValue(
      host: host, nodeId: nodeId, value: next ? "true" : "false", emitInput: true, emitChange: true)
  }
}

/// Native macOS `<input type="range">` backed by `NSSlider` (`Kind::Range`).
@MainActor
final class SceneRangeView: NSView {
  var nodeId: UInt32
  weak var host: SessionView?
  let slider = NSSlider(frame: .zero)
  private var stepValue: Double = 1.0
  private var syncing = false

  init(nodeId: UInt32, frame: NSRect) {
    self.nodeId = nodeId
    super.init(frame: frame)
    wantsLayer = true
    slider.isContinuous = true
    slider.target = self
    slider.action = #selector(sliderChanged(_:))
    addSubview(slider)
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneRangeView programmatically")
  }

  override var isFlipped: Bool { true }

  override func layout() {
    super.layout()
    slider.frame = bounds
  }

  func resetForRecycle(newId: UInt32) {
    nodeId = newId
    slider.minValue = 0
    slider.maxValue = 100
    slider.doubleValue = 50
  }

  func configure(
    value: Double,
    min: Double,
    max: Double,
    step: Double,
    disabled: Bool,
    label: String,
    testId: String?
  ) {
    syncing = true
    defer { syncing = false }
    stepValue = step
    slider.minValue = min
    slider.maxValue = Swift.max(min, max)
    slider.doubleValue = Swift.min(slider.maxValue, Swift.max(min, value))
    slider.isEnabled = !disabled
    alphaValue = disabled ? 0.45 : 1.0
    slider.setAccessibilityLabel(label)
    setAccessibilityIdentifier(testId ?? "")
    slider.setAccessibilityIdentifier(testId ?? "")
  }

  func setValueFromScript(_ raw: String) -> Bool {
    guard let parsed = Double(raw.trimmingCharacters(in: .whitespaces)), parsed.isFinite else {
      return false
    }
    let snapped = snap(parsed)
    slider.doubleValue = snapped
    postMacControlValue(
      host: host, nodeId: nodeId, value: formatNumber(snapped), emitInput: true, emitChange: true)
    return true
  }

  private func snap(_ raw: Double) -> Double {
    let clamped = Swift.min(slider.maxValue, Swift.max(slider.minValue, raw))
    guard stepValue > 0 else { return clamped }
    var v = slider.minValue + floor((clamped - slider.minValue) / stepValue + 0.5) * stepValue
    if v > slider.maxValue { v -= stepValue }
    return Swift.min(slider.maxValue, Swift.max(slider.minValue, (v * 1e9).rounded() / 1e9))
  }

  private func formatNumber(_ v: Double) -> String {
    if v.rounded() == v && abs(v) < 1e12 {
      return String(Int64(v))
    }
    return String(v)
  }

  @objc private func sliderChanged(_ sender: NSSlider) {
    guard !syncing else { return }
    let snapped = snap(sender.doubleValue)
    let eventType = NSApp.currentEvent?.type
    let isCommit = eventType == .leftMouseUp || eventType == .keyDown || eventType == nil
    postMacControlValue(
      host: host, nodeId: nodeId, value: formatNumber(snapped), emitInput: true,
      emitChange: isCommit)
  }
}
