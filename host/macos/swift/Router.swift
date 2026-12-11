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
    // Group by `(outlet, column)` so adaptive split routes keep BOTH `column=0` (primary list)
    // and `column=1` (detail/empty placeholder) visible simultaneously (`Wave 6f P0-1`).
    struct SlotKey: Hashable {
      let outlet: UInt32
      let column: UInt32
    }
    var bySlot: [SlotKey: [ExactSceneEntry]] = [:]
    for e in entries where e.modal_group == 0 {
      if tabbed && entryPresentedStack(e) == 0 { continue }
      bySlot[SlotKey(outlet: e.outlet, column: e.column), default: []].append(e)
    }
    for (_, group) in bySlot {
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
    let tabbed = entries.contains { entryPresentedStack($0) != 0 }
    // Compute per-column horizontal offsets when an outlet has multiple active split columns
    // (`column=0` at x=0, `column=1` at x=col0.width, `column=2` at x=col0.width+col1.width)
    // because `splits.rs` sets each pane to `left: 0` with its column width (`Wave 6f P0-1`).
    var colOffsets: [UInt32: CGFloat] = [:]
    var activeByOutlet: [UInt32: [ExactSceneEntry]] = [:]
    for e in entries where e.modal_group == 0 && e.node != 0 && active.contains(e.node) {
      if tabbed && entryPresentedStack(e) == 0 { continue }
      activeByOutlet[e.outlet, default: []].append(e)
    }
    for (_, group) in activeByOutlet where group.count > 1 {
      let sorted = group.sorted { $0.column < $1.column }
      var x: CGFloat = 0
      for e in sorted {
        colOffsets[e.node] = x
        if let n = snapshot.node(e.node) {
          x += CGFloat(n.width)
        }
      }
    }
    for e in entries where e.node != 0 {
      guard let view = views[e.node] else { continue }
      let hide = !active.contains(e.node)
      if view.isHidden != hide {
        view.isHidden = hide
      }
      if !hide, let colX = colOffsets[e.node], abs(view.frame.origin.x - colX) > 0.5 {
        var f = view.frame
        f.origin.x = colX
        view.frame = f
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
