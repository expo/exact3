import AppKit
import Foundation

final class Revision: SceneRevision {
  let raw: UnsafeMutableRawPointer
  var header: ExactSceneHeader { exact_revision_header(raw).pointee }
  init(_ raw: UnsafeMutableRawPointer) { self.raw = raw }
  deinit { exact_revision_release(raw) }
  func rows(_ array: SceneArray, _ count: inout Int) -> UnsafeRawPointer? {
    exact_revision_rows(raw, array.rawValue, &count)
  }
}

func stringBytes(_ read: (UnsafeMutablePointer<Int>) -> UnsafePointer<UInt8>?) -> String {
  var count = 0
  guard let ptr = read(&count), count > 0 else { return "" }
  return String(decoding: UnsafeBufferPointer(start: ptr, count: count), as: UTF8.self)
}

#if CAPTURED_SHOWN
  final class ShownAuthority {
    let raw: OpaquePointer
    init(_ raw: OpaquePointer) { self.raw = raw }
    deinit { exact_shown_identity_release(raw) }
  }
#endif

final class Snapshot {
  #if CAPTURED_SHOWN
    var authority: ShownAuthority?
  #endif
  let raw = exact_snapshot_create()!
  deinit { exact_snapshot_free(raw) }

  var header: ExactSceneHeader { exact_snapshot_header(raw).pointee }

  var order: [UInt32] {
    var count = 0
    guard let ptr = exact_snapshot_order(raw, &count), count > 0 else { return [] }
    return Array(UnsafeBufferPointer(start: ptr, count: count))
  }

  var all: [UInt32] {
    var count = 0
    guard let ptr = exact_snapshot_all(raw, &count), count > 0 else { return [] }
    return Array(UnsafeBufferPointer(start: ptr, count: count))
  }

  var entries: [ExactSceneEntry] {
    var count = 0
    guard let ptr = exact_snapshot_entries(raw, &count), count > 0 else { return [] }
    return Array(UnsafeBufferPointer(start: ptr, count: count))
  }

  var hasModal: Bool { exact_snapshot_has_modal(raw) }

  func scrollExtent(_ id: UInt32) -> CGSize {
    var w: Float = 0
    var h: Float = 0
    exact_snapshot_scroll_extent(raw, id, &w, &h)
    return CGSize(width: CGFloat(w), height: CGFloat(h))
  }

  func node<T: BinaryInteger>(_ id: T) -> ExactSceneNode? {
    guard let id = UInt32(exactly: id) else { return nil }
    return exact_snapshot_node(raw, id)?.pointee
  }

  func parent<T: BinaryInteger>(_ id: T) -> Int64 {
    exact_snapshot_parent(raw, UInt32(id))
  }

  func children(_ id: UInt32) -> [UInt32] {
    var count = 0
    guard let ptr = exact_snapshot_children(raw, id, &count), count > 0 else { return [] }
    return Array(UnsafeBufferPointer(start: ptr, count: count))
  }

  func subtree(_ roots: [UInt32]) -> [UInt32] {
    var stack = Array(roots.reversed())
    var seen = Set<UInt32>()
    var result: [UInt32] = []
    while let id = stack.popLast() {
      if node(id) != nil && seen.insert(id).inserted {
        result.append(id)
        stack.append(contentsOf: children(id).reversed())
      }
    }
    return result
  }

  func text(_ id: UInt32) -> String { stringBytes { exact_snapshot_text(raw, id, $0) } }
  func name(_ id: UInt32) -> String { stringBytes { exact_snapshot_name(raw, id, $0) } }
  func role(_ id: UInt32) -> SceneRole {
    SceneRole(rawValue: exact_snapshot_role(raw, id)) ?? .none
  }
  func inert(_ id: UInt32) -> Bool { exact_snapshot_inert(raw, id) }
  func acceptsTarget(_ id: UInt32, generation: UInt32) -> Bool {
    exact_snapshot_accepts_target(raw, id, generation)
  }
  func isAccessibilityHidden(_ id: UInt32) -> Bool {
    if inert(id) { return true }
    var at = Int64(id)
    while at >= 0 {
      let cur = UInt32(at)
      if let auth: ExactSceneAuthored = row(cur, .authored), (auth.state & (1 << 4)) != 0 {
        return true
      }
      at = parent(cur)
    }
    return false
  }
  func font(_ id: UInt32) -> Float? { exact_snapshot_font(raw, id)?.pointee.size }

  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? {
    exact_snapshot_row(raw, table.rawValue, UInt64(id))?.assumingMemoryBound(to: T.self).pointee
  }

  func tier(_ n: ExactSceneNode) -> SceneTier {
    let base = n.tier { table in
      guard let ptr = exact_snapshot_row(raw, table.rawValue, UInt64(n.node)) else {
        return false
      }
      if table == .paintorder {
        let r = ptr.assumingMemoryBound(to: ExactScenePaintOrder.self).pointee
        return r.rank != 1 || r.isolated != 0
      }
      return true
    }
    if base != .view && n.kind == SceneKind.box.rawValue {
      if macTabContainer(self, n.node) || macHasTitle(self, n.node) { return .view }
      if exact_snapshot_row(raw, SceneTable.cliprect.rawValue, UInt64(n.node)) != nil {
        return .view
      }
    }
    return base
  }

  func apply(_ revision: Revision) throws {
    guard exact_snapshot_apply(raw, revision.raw) else {
      throw NSError(domain: stringBytes { exact_snapshot_error(raw, $0) }, code: 1)
    }
  }
}
