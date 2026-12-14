import UIKit

extension SessionView {
  @inline(__always) func testIdentifier(_ id: UInt32) -> String? { nil }
  @inline(__always) func updateTestIdentifier(_ id: UInt32) {}
  @inline(__always) func syncTestIdentifiers(_ session: UnsafeMutableRawPointer) {}
  @inline(__always) func projectBackTestIdentifier(_ id: UInt32, native: Bool) {}
  @inline(__always) func identifiedContainer(
    _ id: UInt32, forAutomation: Bool, children: () -> [Any]
  ) -> [Any]? { nil }
  @inline(__always) func setAutomationElements(
    _ container: NSObject, _ children: @autoclosure () -> [Any]?, modal: NSObject? = nil
  ) {}
  @inline(__always) func setContainerElements(
    _ container: NSObject, _ children: [Any]?, forAutomation: Bool, modal: NSObject? = nil
  ) {
    container.accessibilityElements = children
  }
}
