import AppKit

/// Keep the last assignment, including direct writes, so applying a row never has
/// to ask AppKit for the identifier it just set.
class SceneIdentifiedView: NSView {
  private var assignedIdentifier: String?
  var axIdentifier: String { assignedIdentifier ?? "" }

  override func setAccessibilityIdentifier(_ value: String?) {
    assignedIdentifier = value
    super.setAccessibilityIdentifier(value)
  }

  func syncMacIdentifier(_ identifier: String) {
    if let assignedIdentifier, assignedIdentifier.utf8.elementsEqual(identifier.utf8) { return }
    setAccessibilityIdentifier(identifier)
  }
}
