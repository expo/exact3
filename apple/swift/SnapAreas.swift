// A snap area can move between scroll views without changing its node.
// Keep the last owner so a removal or move touches only its previous group.
struct SnapAreas {
  private var owner: [UInt32: UInt32] = [:]
  private var groups: [UInt32: [UInt32: ExactSceneSnapArea]] = [:]

  private mutating func remove(_ node: UInt32) {
    guard let id = owner.removeValue(forKey: node) else { return }
    groups[id]?.removeValue(forKey: node)
    if groups[id]?.isEmpty == true { groups.removeValue(forKey: id) }
  }

  mutating func apply(_ revision: Revision) {
    if revision.header.whole != 0 {
      self = Self()
    } else if !owner.isEmpty {
      for removal in revision.removals
      where removal.table == SceneTable.snaparea.rawValue
        || removal.table == SceneTable.node.rawValue
      {
        remove(UInt32(truncatingIfNeeded: removal.key))
      }
    }
    for area in revision.snapareas {
      if owner[area.node] != area.owner {
        remove(area.node)
        owner[area.node] = area.owner
      }
      groups[area.owner, default: [:]][area.node] = area
    }
  }

  // Visible edges and proposed position use the same coordinates as the host range.
  // The host supplies all three together when scrolling settles.
  func target(
    _ id: UInt32, _ port: ExactSceneSnapPort, _ proposed: CGPoint,
    range: CGRect, visible: CGRect
  ) -> CGPoint {
    guard let areas = groups[id] else { return proposed }
    func axis(_ vertical: Bool, _ projected: CGFloat) -> CGFloat {
      let bit: UInt32 = vertical ? 2 : 1
      let length = vertical ? visible.height : visible.width
      guard port.axes & bit != 0, length > 0 else { return projected }
      let edge = vertical ? visible.minY : visible.minX
      let low = vertical ? range.minY : range.minX
      let high = vertical ? range.maxY : range.maxX
      var nearest = projected
      var distance = CGFloat.infinity
      for area in areas.values {
        let align = vertical ? area.y_align : area.x_align
        guard align != 0 else { continue }
        let start = CGFloat(vertical ? area.y : area.x) - edge
        let excess = CGFloat(vertical ? area.height : area.width) - length
        let target: CGFloat
        if excess > 0 {
          // Any position showing only this oversized area is a valid stop.
          target = max(start, min(start + excess, projected))
        } else {
          switch align {
          case 1: target = start
          case 2: target = start + excess
          case 3: target = start + excess / 2
          default: continue
          }
        }
        let candidate = max(low, min(high, target))
        let delta = abs(candidate - projected)
        if delta < distance || (delta == distance && candidate < nearest) {
          nearest = candidate
          distance = delta
          if distance == 0 { break }
        }
      }
      return port.mandatory != 0 || distance <= length / 3 ? nearest : projected
    }
    return CGPoint(x: axis(false, proposed.x), y: axis(true, proposed.y))
  }
}
