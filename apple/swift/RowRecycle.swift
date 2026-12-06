import UIKit

typealias RowRecyclePlan = [(old: UInt32, new: UInt32)]
typealias RecycledViews = [(new: UInt32, view: UIView?, layer: CALayer?)]

extension SessionView {
  func prepareRowRecycle(_ snapshot: Snapshot, _ revision: Revision, _ removed: [UInt32])
    -> RowRecyclePlan
  {
    guard revision.header.whole == 0, !revision.replaces.isEmpty, !removed.isEmpty else {
      return []
    }
    let gone = Set(removed)
    var rows: [UInt32: ExactSceneNode] = [:]
    rows.reserveCapacity(revision.nodes.count)
    // Two records for one node: the snapshot refuses the revision before any view moves.
    for n in revision.nodes where rows.updateValue(n, forKey: n.node) != nil { return [] }
    let shapeFlags = rowRecycleShapeFlags()
    func children(_ n: ExactSceneNode) -> Slice<UnsafeBufferPointer<UInt32>>? {
      let start = Int(n.children_offset)
      let end = start + Int(n.children_count)
      return end <= revision.children.count ? revision.children[start..<end] : nil
    }
    var (seenOld, seenNew, result) = (Set<UInt32>(), Set<UInt32>(), RowRecyclePlan())
    func matches(_ old: UInt32, _ new: UInt32) -> ExactSceneNode? {
      guard !seenOld.contains(old), !seenNew.contains(new), gone.contains(old),
        let a = snapshot.node(old), let b = rows[new],
        a.kind == b.kind, a.tier == b.tier, (a.flags ^ b.flags) & shapeFlags == 0
      else { return nil }
      if let e = snapshot.node(new), !(gone.contains(new) && e.generation != b.generation) {
        return nil
      }
      return b
    }
    func walk(_ old: UInt32, _ new: UInt32) {
      guard let b = matches(old, new), let newChildren = children(b) else { return }
      seenOld.insert(old)
      seenNew.insert(new)
      result.append((old, new))
      let kids = snapshot.children(old)
      var i = 0
      for y in newChildren {
        if let idx = (i..<kids.count).first(where: { matches(kids[$0], y) != nil }) {
          walk(kids[idx], y)
          i = idx + 1
        }
      }
    }
    for pair in revision.replaces { walk(pair.from, pair.node) }
    return result
  }

  func detachRecycledViews(_ pairs: RowRecyclePlan) -> RecycledViews {
    guard !pairs.isEmpty else { return [] }
    var detached: RecycledViews = []
    detached.reserveCapacity(pairs.count)
    for (old, new) in pairs {
      var keptView: UIView?
      if let view = views[old] {
        views.removeValue(forKey: old)
        if let control = view as? UIControl {
          if control.isTracking { control.cancelTracking(with: nil) }
          control.isHighlighted = false
          control.isSelected = false
        }
        view.accessibilityIdentifier = nil
        view.accessibilityElements = nil
        if #available(iOS 17.0, *) { view.automationElements = nil }
        resetRecycledAccess(old, view)
        resetRecycledImage(old, view)
        resetRecycledHover(view)
        resetRecycledScroll(old, view)
        resetRecycledColourScope(old, view)
        resetRecycledButton(view)
        keptView = view
      }
      let keptLayer = detachRecycledLayer(old)
      if keptView != nil || keptLayer != nil {
        detached.append((new, keptView, keptLayer))
      }
    }
    return detached
  }

  func adoptRecycledViews(_ detached: RecycledViews) {
    for (new, view, layer) in detached {
      if let view {
        views[new] = view
        view.tag = Int(new)
        adoptRecycledTestIdentifier(new, view)
        worked("recycled", new)
      }
      if let layer { adoptRecycledLayer(new, layer) }
    }
  }
}
