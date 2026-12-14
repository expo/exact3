import AppKit
import Foundation

/// Entries are keyed by visit. A route needs a view even when its root has no
/// paint, so AppKit can hide every descendant while retaining local state.
final class AppRouteRoots {
  private var nodes = Set<UInt32>()

  func contains(_ node: UInt32) -> Bool { nodes.contains(node) }

  @MainActor func update(
    _ host: SessionView, _ snapshot: Snapshot, _ revision: Revision
  ) -> Set<UInt32> {
    guard
      revision.header.whole != 0 || !revision.entries.isEmpty
        || revision.removals.contains(where: { $0.table == SceneTable.entry.rawValue })
    else { return [] }
    let next = Set(snapshot.entries.map(\.node).filter { $0 != 0 })
    let changed = nodes.symmetricDifference(next)
    nodes = next
    for id in changed where !next.contains(id) {
      host.views[id]?.isHidden = false
    }
    return changed
  }
}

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
      let transform = macRouteTransform(snapshot, e.node, view.bounds.size)
      let hide = !active.contains(e.node) || transform.hidden
      if view.isHidden != hide {
        view.isHidden = hide
      }
      if !hide, let colX = colOffsets[e.node] {
        let x = colX + transform.x
        if abs(view.frame.origin.x - x) > 0.5 {
          view.setFrameOrigin(NSPoint(x: x, y: view.frame.origin.y))
        }
      }
    }
  }

  func performNavigationBack() -> Bool {
    guard let session else { return false }
    let button = appToolbarBack(self)
    let generation = button.flatMap { snapshot?.node($0.id)?.generation }
    flushPendingFocusOut()
    guard self.session == session else { return false }
    if let button {
      guard let generation, let current = appToolbarBack(self), current.id == button.id,
        current.enabled, snapshot?.node(button.id)?.generation == generation
      else { return false }
      // Confirming marked text can disable or remove Back. A worker may
      // publish that change later, so this invocation only confirms the edit.
      guard prepareAppBackEdit(self) else { return false }
      if finishAppFieldComposition(self) { return true }
    }
    guard postAppBack(session) else { return false }
    take()
    return true
  }
}
