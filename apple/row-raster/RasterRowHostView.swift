import CoreGraphics
import QuartzCore
import UIKit

/// Row-local hit target for a pressable node inside a rasterized row (`LLP 1238.000` Slice 2).
struct RowRasterHitRect {
  let rect: CGRect
  let node: UInt32
  let generation: UInt32
}

private let rasterDisabledActions: [String: CAAction] = [
  "position": NSNull(), "bounds": NSNull(), "frame": NSNull(), "contents": NSNull(),
  "contentsScale": NSNull(), "opaque": NSNull(), "onOrderIn": NSNull(), "onOrderOut": NSNull(),
]

/// Host view mounting a pre-rasterized list row `CGImage` (`LLP 1238.000` D3, `LLP 1250.002`).
final class RasterRowHostView: UIView {
  private var hitRects: [RowRasterHitRect] = []
  private var onTap: ((RowRasterHitRect) -> Void)?
  private var tapRecognizer: UITapGestureRecognizer?

  override init(frame: CGRect) {
    super.init(frame: frame)
    isUserInteractionEnabled = false
    isOpaque = false
    isAccessibilityElement = false
    accessibilityElementsHidden = true
    insetsLayoutMarginsFromSafeArea = false
    layer.contentsGravity = .resize
    layer.actions = rasterDisabledActions
  }

  override var canBecomeFocused: Bool { false }
  override var preferredFocusEnvironments: [any UIFocusEnvironment] { [] }

  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

  func install(
    image: CGImage,
    scale: CGFloat,
    frame: CGRect,
    isOpaque: Bool = false,
    hitRects: [RowRasterHitRect] = [],
    onTap: ((RowRasterHitRect) -> Void)? = nil
  ) {
    if self.frame != frame { self.frame = frame }
    self.hitRects = hitRects
    self.onTap = onTap
    if self.isOpaque != isOpaque {
      self.isOpaque = isOpaque
      layer.isOpaque = isOpaque
    }
    if layer.contentsScale != scale { layer.contentsScale = scale }
    layer.contents = image
    let interactive = !hitRects.isEmpty
    if isUserInteractionEnabled != interactive { isUserInteractionEnabled = interactive }
    if interactive && tapRecognizer == nil {
      let tap = UITapGestureRecognizer(target: self, action: #selector(handleConfirmedTap(_:)))
      tap.cancelsTouchesInView = false
      tap.delaysTouchesBegan = false
      addGestureRecognizer(tap)
      tapRecognizer = tap
    }
    tapRecognizer?.isEnabled = interactive
  }

  func clearForReuse() {
    layer.contents = nil
    hitRects.removeAll(keepingCapacity: true)
    onTap = nil
    isUserInteractionEnabled = false
    tapRecognizer?.isEnabled = false
  }

  override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
    guard !hitRects.isEmpty else { return false }
    return hitRects.contains { $0.rect.contains(point) }
  }

  @objc private func handleConfirmedTap(_ recognizer: UITapGestureRecognizer) {
    guard recognizer.state == .ended, let onTap else { return }
    let loc = recognizer.location(in: self)
    if let hit = hitRects.last(where: { $0.rect.contains(loc) }) {
      onTap(hit)
    }
  }
}

/// Pending asset/remote image warm request captured for an eligible rasterized row.
struct RowRasterPendingAsset {
  let nodeId: UInt32
  let nodeGeneration: UInt32
  let kind: UInt32
  let name: String
  let pixels: CGSize
  let fit: UInt32
  let scale: CGFloat
  let mode: RowRasterImageContentMode
  let cornerRadius: CGFloat
}

extension RowRasterHost {
  func cancelWarmAssets(_ rowId: UInt32, view: SessionView) {
    guard let tickets = warmingAssets.removeValue(forKey: rowId) else { return }
    for (key, ticket) in tickets {
      rowRasterCancelAsset(view, key, ticket)
    }
  }

  func rebalanceWarmAssetPriorities(view: SessionView, scroll: UIScrollView) {
    guard let scene = view.snapshot, scroll.bounds.height > 0 else { return }
    let scrollId = UInt32(clamping: scroll.tag)
    let port = scroll.bounds.height
    let visMin = scroll.contentOffset.y - 40
    let visMax = scroll.contentOffset.y + port + 40
    for (rowId, tickets) in warmingAssets {
      guard scene.parent(rowId) == Int64(scrollId), let rowNode = scene.node(rowId) else {
        continue
      }
      let onScreen = rowNode.frame.maxY >= visMin && rowNode.frame.minY <= visMax
      for (key, ticket) in tickets {
        rowRasterUpdateAssetPriority(view, key, ticket, onScreen: onScreen)
      }
    }
  }

  func flushDeferredAssetRepaints(view: SessionView, scroll: UIScrollView) {
    guard let scene = view.snapshot, scroll.bounds.height > 0 else { return }
    let scrollId = UInt32(clamping: scroll.tag)
    let port = scroll.bounds.height
    let visMin = scroll.contentOffset.y - port * 0.5
    let visMax = scroll.contentOffset.y + port * 1.5
    let vel = currentScrollVelocity(scrollId)
    var ready: [(rowId: UInt32, nodeGeneration: UInt32)] = []
    for (rowId, entry) in deferredAssetRepaints where entry.scrollId == scrollId {
      guard let rowNode = scene.node(rowId),
        rowNode.generation == entry.nodeGeneration,
        activeTiles[rowId]?.nodeGeneration == entry.nodeGeneration
      else {
        deferredAssetRepaints.removeValue(forKey: rowId)
        continue
      }
      if vel >= 10_000 { continue }
      if rowNode.frame.maxY >= visMin && rowNode.frame.minY <= visMax {
        ready.append((rowId, entry.nodeGeneration))
      }
    }
    guard !ready.isEmpty else { return }
    let scale = currentScale(view)
    for item in ready {
      if repaintTileAfterWarm(
        rowId: item.rowId, nodeGeneration: item.nodeGeneration, view: view, scene: scene,
        scale: scale)
      {
        deferredAssetRepaints.removeValue(forKey: item.rowId)
      }
    }
  }

  @discardableResult
  func repaintTileAfterWarm(
    rowId: UInt32,
    nodeGeneration: UInt32,
    view: SessionView,
    scene: Snapshot,
    scale: CGFloat
  ) -> Bool {
    guard let rowNode = scene.node(rowId),
      rowNode.generation == nodeGeneration,
      activeTiles[rowId]?.nodeGeneration == nodeGeneration,
      let fresh = captureRowIfEligible(
        rowId: rowId, rowNode: rowNode, view: view, snapshot: scene, scale: scale)
    else { return true }
    if fresh.snapshot.key == activeTiles[rowId]?.key {
      if !fresh.pendingAssets.isEmpty && warmingAssets[rowId] == nil {
        scheduleAssetWarm(
          rowId: rowId, nodeGeneration: nodeGeneration, pendingAssets: fresh.pendingAssets,
          view: view)
      }
      return true
    }
    if fresh.pendingAssets.isEmpty {
      warmDecodedImages.removeValue(forKey: rowId)
    }
    if let cached = shelf.cachedImage(for: fresh.snapshot.key) {
      installTile(
        rowId: rowId, nodeGeneration: nodeGeneration, snapshotKey: fresh.snapshot.key,
        isOpaque: fresh.snapshot.isOpaque, image: cached, scale: scale,
        subtree: fresh.subtree, hitRects: fresh.hitRects, decodedImages: fresh.decodedImages,
        view: view, scene: scene)
      if !fresh.pendingAssets.isEmpty && warmingAssets[rowId] == nil {
        scheduleAssetWarm(
          rowId: rowId, nodeGeneration: nodeGeneration, pendingAssets: fresh.pendingAssets,
          view: view)
      }
      return true
    }
    if enqueueRaster(rowId: rowId, nodeGeneration: nodeGeneration, captured: fresh) {
      return true
    }
    // Shared-key `.alreadyInFlight` or budget refusal: stay pending so the next scroll/completion
    // pass picks up the cached tile instead of stranding the placeholder.
    return false
  }

  func scheduleAssetWarm(
    rowId: UInt32,
    nodeGeneration: UInt32,
    pendingAssets: [RowRasterPendingAsset],
    view: SessionView
  ) {
    guard !pendingAssets.isEmpty else { return }
    cancelWarmAssets(rowId, view: view)
    let onScreen: Bool
    let skipRemoteLookahead: Bool
    let scrollVel: CGFloat
    if let scene = view.snapshot, let rowNode = scene.node(rowId) {
      let scrollId = scene.parent(rowId)
      if scrollId >= 0, let scroll = view.views[UInt32(scrollId)] as? UIScrollView,
        scroll.bounds.height > 0
      {
        onScreen = !isFarOffscreen(rowFrame: rowNode.frame, scroll: scroll)
        scrollVel = currentScrollVelocity(UInt32(scrollId))
        skipRemoteLookahead = (!onScreen && scrollVel >= 1_500) || scrollVel >= 10_000
      } else {
        onScreen = true
        scrollVel = 0
        skipRemoteLookahead = false
      }
    } else {
      onScreen = true
      scrollVel = 0
      skipRemoteLookahead = false
    }
    // Sort larger images (e.g. hero photos) before small thumbnails so visible hero regions
    // claim HTTP socket slots first under high-latency / choppy networks.
    let orderedAssets =
      pendingAssets.count > 1
      ? pendingAssets.sorted {
        ($0.pixels.width * $0.pixels.height) > ($1.pixels.width * $1.pixels.height)
      }
      : pendingAssets
    var deferredRemote = false
    var tickets: [(NSString, UUID)] = []
    for asset in orderedAssets {
      if skipRemoteLookahead && asset.kind == 0 {
        deferredRemote = true
        continue
      }
      let handle = rowRasterWarmAsset(view, asset, onScreen: onScreen) {
        [weak self, weak view] cgImage in
        guard let self, let view, let scene = view.snapshot,
          let rowNode = scene.node(rowId), rowNode.generation == nodeGeneration,
          self.activeTiles[rowId]?.nodeGeneration == nodeGeneration
        else { return }
        // Retain the decoded CGImage on the row even if `ImageLoader.decoded` skipped caching
        // (e.g., > decodedLimit) or later evicted it under memory pressure.
        if let cgImage {
          var perRow = self.warmDecodedImages[rowId] ?? [:]
          perRow[asset.nodeId] = (
            generation: asset.nodeGeneration, cgImage: cgImage, mode: asset.mode,
            radius: asset.cornerRadius
          )
          self.warmDecodedImages[rowId] = perRow
          self.reportedNaturalSizes[asset.nodeId] = asset.nodeGeneration
        }
        // Defer repaint if the row is currently more than half a viewport away (avoiding
        // off-screen double-rasterization at 96k pt/s), but record it so scrolling back into
        // view paints the completed image rather than stranding the placeholder.
        let scrollId = scene.parent(rowId)
        if scrollId >= 0, let scroll = view.views[UInt32(scrollId)] as? UIScrollView,
          scroll.bounds.height > 0
        {
          let port = scroll.bounds.height
          let visMin = scroll.contentOffset.y - port * 0.5
          let visMax = scroll.contentOffset.y + port * 1.5
          if rowNode.frame.maxY < visMin || rowNode.frame.minY > visMax {
            self.deferredAssetRepaints[rowId] = (UInt32(scrollId), nodeGeneration)
            return
          }
        }
        let scale = self.currentScale(view)
        if self.repaintTileAfterWarm(
          rowId: rowId, nodeGeneration: nodeGeneration, view: view, scene: scene, scale: scale)
        {
          self.deferredAssetRepaints.removeValue(forKey: rowId)
        } else if scrollId >= 0 {
          self.deferredAssetRepaints[rowId] = (UInt32(scrollId), nodeGeneration)
        }
      }
      if let handle { tickets.append(handle) }
    }
    if !tickets.isEmpty { warmingAssets[rowId] = tickets }
    if deferredRemote, let scene = view.snapshot {
      let scrollId = scene.parent(rowId)
      if scrollId >= 0 {
        deferredAssetRepaints[rowId] = (UInt32(scrollId), nodeGeneration)
      }
    }
  }

  func retryDeferredMatchingKey(
    _ key: RowRasterKey, view: SessionView, scene: Snapshot
  ) {
    guard !deferredAssetRepaints.isEmpty else { return }
    let scale = currentScale(view)
    for (rowId, entry) in Array(deferredAssetRepaints) {
      if repaintTileAfterWarm(
        rowId: rowId, nodeGeneration: entry.nodeGeneration, view: view, scene: scene, scale: scale)
      {
        deferredAssetRepaints.removeValue(forKey: rowId)
      }
    }
  }
}

@inline(__always)
private func rowRasterWarmAsset<T: UIView>(
  _: T, _: RowRasterPendingAsset, onScreen _: Bool, _: @escaping (CGImage?) -> Void
) -> (NSString, UUID)? { nil }

@inline(__always)
private func rowRasterUpdateAssetPriority<T: UIView>(
  _: T, _: NSString, _: UUID, onScreen _: Bool
) {}

@inline(__always)
private func rowRasterCancelAsset<T: UIView>(_: T, _: NSString, _: UUID) {}
