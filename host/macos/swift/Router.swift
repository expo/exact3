import AppKit
import Foundation

/// Route-stack & tab-entry presentation for macOS (`ExactSceneEntry` stacks, `outlet` visibility,
/// and Back / `⌘[` navigation; `LLP 1252` Slice 1c).
extension SessionView {
  func activeEntryNodes(in snapshot: Snapshot) -> Set<UInt32>? {
    let entries = snapshot.entries
    guard !entries.isEmpty else { return nil }
    let tabbed = entries.contains { entryPresentedStack($0) != 0 }
    var active = Set<UInt32>()
    var byOutlet: [UInt32: [ExactSceneEntry]] = [:]
    for e in entries where e.modal_group == 0 {
      if tabbed && entryPresentedStack(e) == 0 { continue }
      byOutlet[e.outlet, default: []].append(e)
    }
    for (_, group) in byOutlet {
      if let top = group.last, top.node != 0 {
        active.insert(top.node)
      }
    }
    // Also expose modal entry roots on top of the active stack.
    for e in entries where e.modal_group != 0 && e.node != 0 {
      if !tabbed || entryPresentedStack(e) != 0 {
        active.insert(e.node)
      }
    }
    return active
  }

  /// Sync hidden state of non-top entry subtrees so route pushes/tabs mount only the active screen
  /// while preserving offscreen tab state cleanly without detaching views (`Exact2 Trap 23`).
  func syncEntryVisibility(in snapshot: Snapshot) {
    let entries = snapshot.entries
    guard !entries.isEmpty else { return }
    let active = activeEntryNodes(in: snapshot) ?? []
    // Match iOS UINavigationController: each pushed/active route entry is opaque against the
    // window background if the author left its root box transparent, and non-top stack entries
    // stay hidden (`Wave 3a B2`).
    for e in entries where e.node != 0 {
      guard let view = views[e.node] else { continue }
      let hide = !active.contains(e.node)
      if view.isHidden != hide {
        view.isHidden = hide
      }
    }
  }

  func performNavigationBack() -> Bool {
    guard let session else { return false }
    flushPendingFocusOut()
    guard postAppBack(session) else { return false }
    take()
    return true
  }
}
