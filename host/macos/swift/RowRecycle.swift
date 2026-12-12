import AppKit
import QuartzCore

/// Virtualized list row subtree view recycling driven by `revision.replaces` (`LLP 1251.000`,
/// `LLP 1252` Slice 1b). Disabled automatically while VoiceOver or Switch Control is active
/// (`Exact2 Trap 9`), and bumps a monotonic `incarnation` on every adopted view so stale async
/// callbacks never act on the entering row.
typealias MacRowRecyclePlan = [(old: UInt32, new: UInt32)]
typealias MacRecycledViews = [(new: UInt32, view: NSView)]

extension SessionView {
  var rowRecycleAllowed: Bool {
    !NSWorkspace.shared.isVoiceOverEnabled && !NSWorkspace.shared.isSwitchControlEnabled
  }

  func prepareMacRowRecycle(_ snapshot: Snapshot, _ revision: Revision, _ removed: [UInt32])
    -> MacRowRecyclePlan
  {
    guard rowRecycleAllowed, revision.header.whole == 0,
      !revision.replaces.isEmpty, !removed.isEmpty
    else { return [] }
    let gone = Set(removed)
    var rows: [UInt32: ExactSceneNode] = [:]
    rows.reserveCapacity(revision.nodes.count)
    for n in revision.nodes where rows.updateValue(n, forKey: n.node) != nil { return [] }
    let shapeFlags: UInt32 =
      SceneFlag.pressable | SceneFlag.scrolls | SceneFlag.nativeHover | SceneFlag.fieldMultiline
    func revChildren(_ n: ExactSceneNode) -> Slice<UnsafeBufferPointer<UInt32>>? {
      let start = Int(n.children_offset)
      let end = start + Int(n.children_count)
      return end <= revision.children.count ? revision.children[start..<end] : nil
    }
    var seenOld = Set<UInt32>()
    var seenNew = Set<UInt32>()
    var result: MacRowRecyclePlan = []

    func matches(_ old: UInt32, _ new: UInt32) -> ExactSceneNode? {
      guard !seenOld.contains(old), !seenNew.contains(new), gone.contains(old),
        let a = snapshot.node(old), let b = rows[new],
        a.kind == b.kind, a.tier == b.tier, (a.flags ^ b.flags) & shapeFlags == 0
      else { return nil }
      if a.kind == SceneKind.field.rawValue { return nil }
      if let e = snapshot.node(new), !(gone.contains(new) && e.generation != b.generation) {
        return nil
      }
      return b
    }

    func walk(_ old: UInt32, _ new: UInt32) {
      guard let b = matches(old, new), let newKids = revChildren(b) else { return }
      seenOld.insert(old)
      seenNew.insert(new)
      result.append((old, new))
      let oldKids = snapshot.children(old)
      var i = 0
      for y in newKids {
        if let idx = (i..<oldKids.count).first(where: { matches(oldKids[$0], y) != nil }) {
          walk(oldKids[idx], y)
          i = idx + 1
        }
      }
    }

    for pair in revision.replaces { walk(pair.from, pair.node) }
    return result
  }

  func detachMacRecycledViews(_ plan: MacRowRecyclePlan) -> MacRecycledViews {
    guard !plan.isEmpty else { return [] }
    var detached: MacRecycledViews = []
    detached.reserveCapacity(plan.count)
    for (old, new) in plan {
      if hoveredNode == old { hoveredNode = nil }
      if pendingFocusOutNode == old { pendingFocusOutNode = nil }
      guard let view = views.removeValue(forKey: old) else { continue }
      resetRecycledMacView(view, oldId: old, newId: new)
      detached.append((new, view))
    }
    return detached
  }

  func adoptMacRecycledViews(_ detached: MacRecycledViews) {
    for (new, view) in detached {
      views[new] = view
      recycledViewCount += 1
    }
  }

  private func resetRecycledMacView(_ view: NSView, oldId: UInt32, newId: UInt32) {
    view.alphaValue = 1
    view.isHidden = false
    view.appearance = nil
    view.setAccessibilityIdentifier("")
    if let box = view as? SceneBoxView {
      box.resetForRecycle(newId: newId)
    } else if let text = view as? SceneTextView {
      text.resetForRecycle()
    } else if isMacGlyphTextView(view) {
      resetRecycledMacGlyphText(view)
    } else if isMacImageView(view) {
      resetRecycledMacImage(view, newId: newId)
    } else if isMacVectorView(view) {
      resetRecycledMacVector(view, newId: newId)
    } else if isMacVideoView(view) {
      resetRecycledMacVideo(view, newId: newId)
    } else if isMacScrollView(view) {
      resetRecycledMacScroll(view, oldId: oldId, newId: newId, host: self)
    } else if isMacFormControlView(view) {
      resetRecycledMacFormControl(view, newId: newId)
    }
    retireAppBoxShadow(self, oldId)
  }
}

// Only immutable glyph pixels are shared. Each row still owns its layer,
// accessibility label, hit testing and selection state.
@MainActor final class MacRowImages {
  private struct Key: Hashable {
    let label: MacLabel
    let ink: CGColor
    let size: CGSize
    let scale: CGFloat
  }

  private var images: [Key: CGImage] = [:]
  private var order: [Key] = []
  private var oldest = 0

  func image(
    _ label: MacLabel, _ ink: CGColor, _ size: CGSize, _ scale: CGFloat, _ draw: () -> CGImage?
  ) -> CGImage? {
    let key = Key(label: label, ink: ink, size: size, scale: scale)
    if let image = images[key] { return image }
    guard let image = draw() else { return nil }
    // At most 2 MiB per scroll view. Large paragraphs bypass the cache.
    if image.bytesPerRow * image.height <= 65536 {
      if order.count < 32 {
        order.append(key)
      } else {
        images.removeValue(forKey: order[oldest])
        order[oldest] = key
        oldest = (oldest + 1) % order.count
      }
      images[key] = image
    }
    return image
  }
}
