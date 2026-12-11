import ObjectiveC
import UIKit

private final class TransformHostAssocKey {
  static let token = TransformHostAssocKey()
}

/// Opt-in UIKit compositor `translate` presenter (`P9` opt-in link unit, `P12` session-scoped via
/// associated object on `SessionView`).
///
/// Applies `Table::Transform` (`tx`, `ty`, `tx_pct`, `ty_pct`, `tz`) directly to `CALayer.transform`
/// inside a single batched `CATransaction.setDisableActions(true)` without touching `view.frame` or
/// triggering layout, and non-translate apps link zero symbols (`0 B` on `apps/hello`).
@MainActor
final class TransformHost {
  private var active: Set<UInt32> = []

  private static func assocKey() -> UnsafeRawPointer {
    UnsafeRawPointer(Unmanaged.passUnretained(TransformHostAssocKey.token).toOpaque())
  }

  static func attached(to view: SessionView) -> TransformHost? {
    objc_getAssociatedObject(view, assocKey()) as? TransformHost
  }

  static func ensure(on view: SessionView) -> TransformHost {
    if let existing = attached(to: view) { return existing }
    let host = TransformHost()
    objc_setAssociatedObject(view, assocKey(), host, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    return host
  }

  static func detach(from view: SessionView) {
    guard let host = attached(to: view) else { return }
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    for id in host.active {
      host.applyMatrix(CATransform3DIdentity, to: id, on: view)
    }
    CATransaction.commit()
    host.active.removeAll()
    objc_setAssociatedObject(view, assocKey(), nil, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }

  private func applyMatrix(_ matrix: CATransform3D, to id: UInt32, on session: SessionView) {
    if let view = session.views[id] {
      view.layer.transform = matrix
    }
    #if APPEARANCE
      if !session.layers.isEmpty, let paintLayer = session.layers[id] {
        paintLayer.transform = matrix
      }
    #endif
    if let shadowLayer = boxShadowLayerHook(session, id) {
      shadowLayer.transform = matrix
    }
  }

  /// Fast-path for pure 2D pixel translations with no shadow/paint layers: avoids per-node
  /// `Set<UInt32>` hashing, redundant `views[id]` lookups, and extra layer checks.
  private func applyPixelOnlyDelta(
    _ upserts: UnsafeBufferPointer<ExactSceneTransform>,
    on session: SessionView
  ) {
    let views = session.views
    #if APPEARANCE
      let hasPaintLayers = !session.layers.isEmpty
    #else
      let hasPaintLayers = false
    #endif
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    if !hasPaintLayers {
      for row in upserts {
        guard let view = views[row.node] else { continue }
        let dx = CGFloat(row.tx)
        let dy = CGFloat(row.ty)
        let dz = CGFloat(row.tz)
        if dx == 0 && dy == 0 && dz == 0 {
          view.layer.transform = CATransform3DIdentity
          active.remove(row.node)
        } else {
          view.layer.transform = CATransform3DMakeTranslation(dx, dy, dz)
          if !active.contains(row.node) { active.insert(row.node) }
        }
        if let shadowLayer = boxShadowLayerHook(session, row.node) {
          shadowLayer.transform = view.layer.transform
        }
      }
    } else {
      for row in upserts {
        applyRow(row, on: session)
      }
    }
    CATransaction.commit()
  }

  private func applyRow(_ row: ExactSceneTransform, on session: SessionView) {
    let id = row.node
    let dx: CGFloat
    let dy: CGFloat
    if row.tx_pct == 0 && row.ty_pct == 0 {
      dx = CGFloat(row.tx)
      dy = CGFloat(row.ty)
    } else {
      let bounds: CGSize
      if let view = session.views[id] {
        bounds = view.bounds.size
      } else if let n = session.snapshot?.node(id) {
        bounds = CGSize(width: CGFloat(n.width), height: CGFloat(n.height))
      } else {
        bounds = .zero
      }
      dx = CGFloat(row.tx) + CGFloat(row.tx_pct) * 0.01 * bounds.width
      dy = CGFloat(row.ty) + CGFloat(row.ty_pct) * 0.01 * bounds.height
    }
    let dz = CGFloat(row.tz)
    let matrix =
      (dx == 0 && dy == 0 && dz == 0)
      ? CATransform3DIdentity
      : CATransform3DMakeTranslation(dx, dy, dz)
    if dx == 0 && dy == 0 && dz == 0 {
      active.remove(id)
    } else {
      active.insert(id)
    }
    applyMatrix(matrix, to: id, on: session)
  }

  func sync(_ id: UInt32, on session: SessionView) {
    guard let snapshot = session.snapshot,
      let row: ExactSceneTransform = snapshot.row(id, .transform)
    else {
      if active.remove(id) != nil {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        applyMatrix(CATransform3DIdentity, to: id, on: session)
        CATransaction.commit()
      }
      return
    }
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    applyRow(row, on: session)
    CATransaction.commit()
  }

  func applyDelta(_ revision: SceneRevision, on session: SessionView) {
    let upserts = revision.transforms
    var removedIds: [UInt32] = []
    for r in revision.removals where r.table == SceneTable.transform.rawValue {
      removedIds.append(UInt32(truncatingIfNeeded: r.key))
    }
    guard !upserts.isEmpty || !removedIds.isEmpty else { return }
    if removedIds.isEmpty {
      var allPixel = true
      for row in upserts {
        if row.tx_pct != 0 || row.ty_pct != 0 {
          allPixel = false
          break
        }
      }
      if allPixel {
        applyPixelOnlyDelta(upserts, on: session)
        return
      }
    }
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    for id in removedIds {
      active.remove(id)
      applyMatrix(CATransform3DIdentity, to: id, on: session)
    }
    for row in upserts {
      applyRow(row, on: session)
    }
    CATransaction.commit()
  }

  func retire(_ id: UInt32, on session: SessionView) {
    if active.remove(id) != nil {
      CATransaction.begin()
      CATransaction.setDisableActions(true)
      applyMatrix(CATransform3DIdentity, to: id, on: session)
      CATransaction.commit()
    }
  }

  func resetRecycled(_ id: UInt32, _ view: UIView) {
    active.remove(id)
    if !CATransform3DIsIdentity(view.layer.transform) {
      CATransaction.begin()
      CATransaction.setDisableActions(true)
      view.layer.transform = CATransform3DIdentity
      CATransaction.commit()
    }
  }
}

extension SessionView {
  func tryApplyTransformOnly(_ revision: SceneRevision, tables: UInt64, whole: Bool) -> Bool {
    guard !whole,
      tables == (UInt64(1) << UInt64(SceneTable.transform.rawValue))
    else {
      return false
    }
    for row in revision.transforms {
      if views[row.node] == nil { return false }
    }
    for r in revision.removals where r.table == SceneTable.transform.rawValue {
      let id = UInt32(truncatingIfNeeded: r.key)
      if views[id] == nil { return false }
      if let n = snapshot?.node(id), snapshot?.tier(n) != .view { return false }
    }
    TransformHost.ensure(on: self).applyDelta(revision, on: self)
    return true
  }

  func applyTransformDelta(_ revision: SceneRevision) {
    if !revision.transforms.isEmpty
      || revision.removals.contains(where: { $0.table == SceneTable.transform.rawValue })
    {
      TransformHost.ensure(on: self).applyDelta(revision, on: self)
    }
  }

  func syncTransform(_ id: UInt32) {
    if let snapshot, snapshot.row(id, .transform) as ExactSceneTransform? != nil {
      TransformHost.ensure(on: self).sync(id, on: self)
    } else {
      TransformHost.attached(to: self)?.retire(id, on: self)
    }
  }

  func retireTransform(_ id: UInt32) {
    TransformHost.attached(to: self)?.retire(id, on: self)
  }

  func resetRecycledTransformView(_ id: UInt32, _ view: UIView) {
    TransformHost.attached(to: self)?.resetRecycled(id, view)
  }

  func detachTransformHost() {
    TransformHost.detach(from: self)
  }
}
