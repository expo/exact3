import UIKit

// The shared registry needs these types to compile its other hooks.
enum ScreenController {}
enum Revision {}
enum ExactSceneNode {}
enum ExactSceneEntry {}
enum Snapshot {
  func subtree(_: [UInt32]) -> [UInt32] { switch self {} }
  func text(_: UInt32) -> String { switch self {} }
}
enum SessionView {
  var snapshot: Snapshot? { switch self {} }
  func platformFont(_: UInt32) -> UIFont { UIFont.preferredFont(forTextStyle: .body) }
}
