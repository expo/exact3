import UIKit

struct TestIdentifiers {
  #if RESIDENT
    let selected: Bool =
      ((try? loadBundledPlan()).map {
        $0.withUnsafeBytes {
          exact_session_plan_flags($0.bindMemory(to: UInt8.self).baseAddress, $0.count)
        }
      } ?? 0) & 16 != 0
  #endif
  var cursor: OpaquePointer?
  var slots: [UInt32: UInt32] = [:]
  var names: [UInt32: (slot: UInt32, value: String)] = [:]
}

extension SessionView {
  func testIdentifier(_ id: UInt32) -> String? { testIdentifiers.names[id]?.value }

  func adoptRecycledTestIdentifier(_ id: UInt32, _ view: UIView) {
    view.accessibilityIdentifier = testIdentifier(id)
  }

  func updateTestIdentifier(_ id: UInt32) {
    let identifier = testIdentifier(id)
    #if ALERTS
      dialogues.setTestIdentifier(id, identifier)
    #endif
    #if NAV_CHROME
      updateChromeBarItemTestIdentifier(id, identifier)
    #endif
    updateTabBarTestIdentifierHook(self, id, identifier)
    guard let view = views[id] else { return }
    guard view.accessibilityIdentifier != identifier else { return }
    view.accessibilityIdentifier = identifier
    if identifier == nil && snapshot?.role(id) == SceneRole.none {
      setContainerElements(view, nil, forAutomation: true)
    }
  }

  func syncTestIdentifiers(_ session: UnsafeMutableRawPointer) {
    #if RESIDENT
      guard testIdentifiers.selected else { return }
    #endif
    let cursor = exact_session_identifiers(
      session, testIdentifiers.cursor, Unmanaged.passUnretained(self).toOpaque()
    ) {
      context, slot, id, bytes, count in
      let host = Unmanaged<SessionView>.fromOpaque(context!).takeUnretainedValue()
      host.receiveTestIdentifier(slot, id, bytes, count)
    }
    testIdentifiers.cursor = cursor
  }
  private func receiveTestIdentifier(
    _ slot: UInt32, _ id: UInt32, _ bytes: UnsafePointer<UInt8>?, _ count: Int
  ) {
    let previous =
      bytes == nil
      ? testIdentifiers.slots.removeValue(forKey: slot)
      : testIdentifiers.slots.updateValue(id, forKey: slot)
    if let previous, previous != id || bytes == nil, testIdentifiers.names[previous]?.slot == slot {
      testIdentifiers.names[previous] = nil
      updateTestIdentifier(previous)
    }
    guard let bytes else { return }
    testIdentifiers.names[id] = (
      slot, String(decoding: UnsafeBufferPointer(start: bytes, count: count), as: UTF8.self)
    )
    updateTestIdentifier(id)
  }
  func setContainerElements(_ container: NSObject, _ children: [Any]?, forAutomation: Bool) {
    if !forAutomation {
      container.accessibilityElements = children
    } else if #available(iOS 17.0, *) {
      container.automationElements = children
    }
  }
  /// UIKit's automation tree can include a container without adding a VoiceOver stop.
  func identifiedContainer(_ id: UInt32, forAutomation: Bool, children: () -> [Any]) -> [Any]? {
    guard forAutomation, #available(iOS 17.0, *) else { return nil }
    guard let identifier = testIdentifier(id) else { return nil }
    if let view = views[id] { return [view] + children() }
    #if ACCESSIBILITY
      guard let element = accessObject(id) else { return nil }
    #else
      guard let (parent, frame) = placement(id) else { return nil }
      let element = UIAccessibilityElement(accessibilityContainer: parent)
      element.accessibilityFrameInContainerSpace = frame
    #endif
    element.accessibilityIdentifier = identifier
    element.accessibilityLabel = ""
    element.accessibilityTraits = []
    element.accessibilityValue = nil
    element.accessibilityContainerType = .none
    element.accessibilityViewIsModal = false
    element.accessibilityElements = nil
    element.automationElements = nil
    element.isAccessibilityElement = true
    return [element] + children()
  }
}
@inline(__always)
private func updateTabBarTestIdentifierHook<T: UIView>(_: T, _: UInt32, _: String?) {}
