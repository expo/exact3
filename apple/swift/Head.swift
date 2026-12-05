import UIKit

extension SessionView {
  func updateDocumentTitle(
    whole: Bool,
    rootsChanged: Bool,
    reordered: [UInt32],
    revision: Revision
  ) {
    let metadataChanged = revision.removals.contains { removal in
      [SceneTable.node, .entry, .documenttitle].contains { $0.rawValue == removal.table }
    }
    if whole || rootsChanged || !reordered.isEmpty || !revision.entries.isEmpty
      || !revision.titles.isEmpty || metadataChanged
    {
      presentDocumentTitle()
    }
  }

  func presentDocumentTitle() {
    guard let snapshot, let scene = window?.windowScene,
      let screen = window?.rootViewController as? ScreenController,
      screen.sessions.first === self
    else { return }
    var count = 0
    let title = exact_snapshot_title(snapshot.raw, &count).map {
      String(decoding: UnsafeBufferPointer(start: $0, count: count), as: UTF8.self)
    }
    // https://developer.apple.com/documentation/uikit/uiscene/title
    if scene.title != title { scene.title = title }
  }
}
