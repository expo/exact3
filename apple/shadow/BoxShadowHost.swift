import ObjectiveC
import UIKit

private final class ShadowHostAssocKey {
  static let token = ShadowHostAssocKey()
}

/// Opt-in UIKit outer `box-shadow` presenter (`P9` opt-in link unit, `P12` session-scoped via
/// associated object on `SessionView`).
///
/// Renders `Table::BoxShadow` rows onto dedicated `CALayer` shadow carriers placed directly behind
/// the target view or paint layer so `masksToBounds` / corner-clip masks on the target never clip
/// its outer shadow, and non-shadow apps link zero shadow symbols (`0 B` on `apps/hello`).
@MainActor
final class BoxShadowHost {
  private var layers: [UInt32: CALayer] = [:]

  private static func assocKey() -> UnsafeRawPointer {
    UnsafeRawPointer(Unmanaged.passUnretained(ShadowHostAssocKey.token).toOpaque())
  }

  static func attached(to view: SessionView) -> BoxShadowHost? {
    objc_getAssociatedObject(view, assocKey()) as? BoxShadowHost
  }

  static func ensure(on view: SessionView) -> BoxShadowHost {
    if let existing = attached(to: view) { return existing }
    let host = BoxShadowHost()
    objc_setAssociatedObject(view, assocKey(), host, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    return host
  }

  static func detach(from view: SessionView) {
    guard let host = attached(to: view) else { return }
    for layer in host.layers.values {
      layer.removeFromSuperlayer()
    }
    host.layers.removeAll()
    objc_setAssociatedObject(view, assocKey(), nil, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }

  func sync(_ id: UInt32, on session: SessionView) {
    guard let snapshot = session.snapshot, let node = snapshot.node(id),
      let row: ExactSceneBoxShadow = snapshot.row(id, .boxshadow)
    else {
      retire(id)
      return
    }
    let layer = layers[id] ?? CALayer()
    suppressLayerActions(layer)
    layers[id] = layer

    let frame = session.placement(id)?.1 ?? node.frame
    let z = CGFloat((snapshot.row(id, .paintorder) as ExactScenePaintOrder?)?.rank ?? 0)
    session.frameLayer(layer, frame)
    if let view = session.views[id] {
      if !CATransform3DEqualToTransform(layer.transform, view.layer.transform) {
        layer.transform = view.layer.transform
      }
    }
    if layer.zPosition != z { layer.zPosition = z }
    layer.backgroundColor = nil
    layer.masksToBounds = false

    let color = session.packedColour(row.light, row.dark)
    var alpha: CGFloat = 0
    color.getRed(nil, green: nil, blue: nil, alpha: &alpha)
    let opaque = color.withAlphaComponent(1).cgColor
    layer.shadowColor = opaque
    layer.shadowOpacity = Float(max(0, min(1, alpha)))
    layer.shadowOffset = CGSize(width: CGFloat(row.offset_x), height: CGFloat(row.offset_y))
    // CSS blur radius is roughly 2x Core Animation's Gaussian sigma (`shadowRadius`).
    layer.shadowRadius = CGFloat(max(0, row.blur)) * 0.5

    let spread = CGFloat(row.spread)
    let shadowBounds = CGRect(origin: .zero, size: frame.size).insetBy(dx: -spread, dy: -spread)
    let corner = maxCornerRadius(snapshot.row(id, .paint), for: shadowBounds.size, spread: spread)
    layer.shadowPath = UIBezierPath(roundedRect: shadowBounds, cornerRadius: corner).cgPath

    if let paintLayer = session.layers[id], let parent = paintLayer.superlayer {
      session.placeLayer(layer, below: paintLayer, in: parent)
    } else if let view = session.views[id], let parent = view.layer.superlayer {
      session.placeLayer(layer, below: view.layer, in: parent)
    } else if let (target, _) = session.placement(id) {
      if layer.superlayer !== target.layer {
        target.layer.insertSublayer(layer, at: 0)
      }
    }
  }

  func layer(for id: UInt32) -> CALayer? {
    layers[id]
  }

  func retire(_ id: UInt32) {
    layers.removeValue(forKey: id)?.removeFromSuperlayer()
  }

  func refreshAppearance(on session: SessionView) {
    for id in Array(layers.keys) {
      sync(id, on: session)
    }
  }

  private func maxCornerRadius(_ p: ExactScenePaint?, for size: CGSize, spread: CGFloat) -> CGFloat
  {
    guard let p else { return 0 }
    let base = max(
      CGFloat(max(0, p.top_left_x)),
      CGFloat(max(0, p.top_right_x)),
      CGFloat(max(0, p.bottom_right_x)),
      CGFloat(max(0, p.bottom_left_x))
    )
    if base <= 0 { return 0 }
    return min(max(0, base + spread), min(size.width, size.height) * 0.5)
  }
}

extension SessionView {
  func syncBoxShadow(_ id: UInt32) {
    if let snapshot, snapshot.row(id, .boxshadow) as ExactSceneBoxShadow? != nil {
      BoxShadowHost.ensure(on: self).sync(id, on: self)
    } else {
      BoxShadowHost.attached(to: self)?.retire(id)
    }
  }

  func retireBoxShadow(_ id: UInt32) {
    BoxShadowHost.attached(to: self)?.retire(id)
  }

  func refreshBoxShadowAppearance() {
    BoxShadowHost.attached(to: self)?.refreshAppearance(on: self)
  }

  func boxShadowLayer(_ id: UInt32) -> CALayer? {
    BoxShadowHost.attached(to: self)?.layer(for: id)
  }

  func detachBoxShadowHost() {
    BoxShadowHost.detach(from: self)
  }
}
