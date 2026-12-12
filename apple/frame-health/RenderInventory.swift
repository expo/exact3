// Adapted from expo/exact b7232e06 (MIT, see LICENSE)
#if canImport(UIKit)
  import QuartzCore
  import UIKit

  extension FrameSampler {
    /// Inspect the window once when recording stops. Content rows use the
    /// followed scroller's coordinates and fixed rows use window coordinates.
    /// The inventory describes the layers still mounted at that moment.
    static func renderInventory(in window: UIWindow, scroller: UIScrollView?) -> [String: Any] {
      var rows: [String: RenderRow] = [:]
      var order: [String] = []
      var mounted = 0
      var layers = 0
      var bounds = 0.0
      var tally: [String: (count: Int, pixels: Double)] = [:]
      let content = scroller?.layer
      let root = window.layer
      let scale = Double(window.traitCollection.displayScale)
      func walk(
        _ layer: CALayer, node: String, inContent: Bool, clip: CGRect, opacity: Float,
        inMaterial: Bool
      ) {
        // An animating layer's own presentation values, as the recorder reads them
        let read = layer.animationKeys()?.isEmpty == false ? layer.presentation() ?? layer : layer
        let shown = opacity * read.opacity
        guard !read.isHidden, shown > 0, layer.mask.map({ !$0.bounds.isEmpty }) ?? true else {
          return
        }
        mounted += 1
        let node = (layer.delegate as? UIView)?.accessibilityIdentifier ?? node
        let rect =
          read === layer
          ? layer.convert(layer.bounds, to: root)
          : read.convert(read.bounds, to: root.presentation() ?? root)
        let visible = rect.intersection(clip)
        let drawn = !visible.isNull && visible.width > 0 && visible.height > 0
        let effect = layer.delegate as? UIVisualEffectView
        let material = effect != nil && !inMaterial
        var kinds = [String]()
        if material { kinds.append("material") } else if !inMaterial { kinds += renderCosts(read) }
        if drawn {
          let pixels = Double(visible.width * visible.height) * scale * scale
          layers += 1
          bounds += pixels
          for kind in kinds where kind != "metal" {
            let held = tally[kind] ?? (0, 0)
            tally[kind] = (held.count + 1, held.pixels + pixels)
          }
        }
        if !kinds.isEmpty {
          let space = inContent ? content! : root
          let frame = read === layer ? layer.convert(layer.bounds, to: space) : rect
          if inContent || frame.intersects(window.bounds) {
            for kind in kinds {
              let place = inContent ? "content" : "fixed"
              let key = "\(kind) \(place) \(node)"
              if var row = rows[key] {
                row.top = min(row.top, frame.minY)
                row.bottom = max(row.bottom, frame.maxY)
                row.count += 1
                rows[key] = row
              } else {
                rows[key] = RenderRow(
                  kind: kind, place: place, node: node, top: frame.minY, bottom: frame.maxY,
                  count: 1)
                order.append(key)
              }
            }
          }
        }
        let inner = read.masksToBounds ? clip.intersection(rect) : clip
        // A material's own layers (its backdrop, tint and overlays) are the material; its content view is the app's
        let contentView = material ? effect?.contentView.layer : nil
        let atScroller = content != nil && layer === content
        for sublayer in layer.sublayers ?? [] {
          let childInContent =
            inContent || (atScroller && scroller.map { isScrolledChild(sublayer, of: $0) } == true)
          walk(
            sublayer, node: node, inContent: childInContent, clip: inner, opacity: shown,
            inMaterial: inMaterial || (material && sublayer !== contentView))
        }
      }
      walk(root, node: "", inContent: false, clip: window.bounds, opacity: 1, inMaterial: false)
      let kept = collapsed(order.compactMap { rows[$0] }).prefix(renderRowsKept)
      func count(_ kind: String) -> [Double] {
        [Double(tally[kind]?.count ?? 0), (tally[kind]?.pixels ?? 0).rounded()]
      }
      let hidden = ["backdrop": "unavailable", "portal": "unavailable"]
      return [
        "mounted": mounted, "layers": layers, "bounds": bounds.rounded(),
        "features": Dictionary(uniqueKeysWithValues: renderFeatures.map { ($0, count($0)) }),
        "private": hidden,
        "rows": kept.map {
          [
            $0.kind, $0.place, $0.node, ($0.top * 10).rounded() / 10,
            (($0.bottom - $0.top) * 10).rounded() / 10, $0.count,
          ] as [Any]
        },
      ]
    }

    struct RenderRow {
      let kind: String, place: String, node: String
      var top: Double, bottom: Double, count: Int
    }

    /// `rows`, fixed then by top, a kind more than `renderNodesKept` nodes have
    /// in one place (a mask on each paragraph of a screen's text) as one
    /// row of their span and count.
    static func collapsed(_ rows: [RenderRow]) -> [RenderRow] {
      var grouped: [String: [RenderRow]] = [:]
      for row in rows { grouped["\(row.kind) \(row.place)", default: []].append(row) }
      let merged = grouped.values.flatMap { group -> [RenderRow] in
        guard group.count > renderNodesKept, let first = group.first else { return group }
        return [
          RenderRow(
            kind: first.kind, place: first.place, node: "\(group.count) nodes",
            top: group.map(\.top).min() ?? 0,
            bottom: group.map(\.bottom).max() ?? 0, count: group.reduce(0) { $0 + $1.count })
        ]
      }
      // The fixed rows first, which every frame shows, then the content's down the scroller
      let order = { (row: RenderRow) in (row.place == "fixed" ? 0 : 1, row.top, row.kind) }
      return merged.sorted { order($0) < order($1) }
    }

    static let renderRowsKept = 40
    /// The nodes a kind keeps rows of in one place before it is one row
    static let renderNodesKept = 4
    /// The features the inventory counts, in the recorder's order (render.m)
    static let renderFeatures = [
      "mask", "group", "shadow", "corner", "filter", "rasterize", "material",
    ]

    /// The offscreen passes `layer` itself can need, and whether it is a Metal layer, outside any material.
    static func renderCosts(_ layer: CALayer) -> [String] {
      var kinds: [String] = []
      let sublayers = layer.sublayers?.isEmpty == false
      if layer is CAMetalLayer { kinds.append("metal") }
      if layer.mask != nil { kinds.append("mask") }
      if layer.opacity < 1, layer.allowsGroupOpacity, sublayers { kinds.append("group") }
      if layer.shadowOpacity > 0, layer.shadowPath == nil { kinds.append("shadow") }
      if layer.cornerRadius > 0, layer.masksToBounds, sublayers { kinds.append("corner") }
      // A compositing filter other than the normal blend mode (render.m's `blends`)
      let blends =
        layer.compositingFilter.map { ($0 as? String).map { $0 != "normalBlendMode" } ?? true }
        ?? false
      if layer.filters?.isEmpty == false || blends { kinds.append("filter") }
      if layer.shouldRasterize { kinds.append("rasterize") }
      return kinds
    }

    /// Whether a direct sublayer of `scroller` scrolls with its content rather than staying pinned to its port
    /// (UIKit's scroll edge effects, scroll indicators, a collection's background, a refresh control).
    private static func isScrolledChild(_ sublayer: CALayer, of scroller: UIScrollView) -> Bool {
      guard let view = sublayer.delegate as? UIView else { return true }
      #if !os(tvOS)
        if view is UIRefreshControl { return false }
      #endif
      if let collection = scroller as? UICollectionView {
        if view === collection.backgroundView { return false }
        return view is UICollectionReusableView || Bundle(for: type(of: view)) != uikitBundle
      }
      if let table = scroller as? UITableView {
        if view === table.backgroundView { return false }
        if view === table.tableHeaderView || view === table.tableFooterView { return true }
      }
      if Bundle(for: type(of: view)) != uikitBundle { return true }
      return type(of: view) == UIView.self || view is UIVisualEffectView || view is UIImageView
        || view is UILabel || view is UIControl || view is UIStackView || view is UIScrollView
        || view is UICollectionReusableView || view is UITableViewCell
        || view is UITableViewHeaderFooterView
    }
    private static let uikitBundle = Bundle(for: UIScrollView.self)

  }
#endif
