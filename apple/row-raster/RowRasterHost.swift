import CoreGraphics
import ObjectiveC
import QuartzCore
import UIKit

/// Row-local hit target for a pressable node inside a rasterized row (`LLP 1238.000` Slice 2).
struct RowRasterHitRect {
  let rect: CGRect
  let node: UInt32
  let generation: UInt32
}

/// Host view mounting a pre-rasterized list row `CGImage` (`LLP 1238.000` D3 & Slice 2).
/// When `hitRects` is empty, `isUserInteractionEnabled = false` so touches pass straight to the
/// parent `UIScrollView` (`Style.swift:36`). When `hitRects` is non-empty, `point(inside:with:)`
/// checks only the committed hit rects (zero view mutation inside `hitTest`), and a confirmed tap
/// dispatches through `SessionView.dispatchPress` after scroll-pan disambiguation.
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
    layer.contentsGravity = .resize
  }

  required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

  func install(
    image: CGImage,
    scale: CGFloat,
    frame: CGRect,
    hitRects: [RowRasterHitRect] = [],
    onTap: ((RowRasterHitRect) -> Void)? = nil
  ) {
    self.frame = frame
    self.hitRects = hitRects
    self.onTap = onTap
    layer.contentsScale = scale
    layer.contents = image
    let interactive = !hitRects.isEmpty
    isUserInteractionEnabled = interactive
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
    // Reverse order: innermost / last-painted pressable node wins over outer card container.
    if let hit = hitRects.last(where: { $0.rect.contains(loc) }) {
      onTap(hit)
    }
  }
}

private final class RowRasterAssocKey {
  static let token = RowRasterAssocKey()
}

/// Session-owned off-main list-row raster coordinator (`P12`, `LLP 1238.000` D1–D3).
/// Attached to `SessionView` via associated object so non-list apps carry 0 stored properties (`P9`).
final class RowRasterHost {
  private struct ActiveTile {
    let key: RowRasterKey
    let nodeGeneration: UInt32
    let view: RasterRowHostView
    let subtree: [UInt32]
    let decodedImages:
      [UInt32: (
        generation: UInt32, cgImage: CGImage, mode: RowRasterImageContentMode, radius: CGFloat
      )]
  }

  private weak var owner: SessionView?
  private let shelf: RowRasterShelf
  private let queue: DispatchQueue
  private var activeTiles: [UInt32: ActiveTile] = [:]
  private var viewPool: [RasterRowHostView] = []
  private var lastTraitSignature: Int = 0
  private var memoryObserver: NSObjectProtocol?

  private static let allowedTableRawValues: Set<UInt32> = [
    SceneTable.node.rawValue,
    SceneTable.text.rawValue,
    SceneTable.label.rawValue,
    SceneTable.authored.rawValue,
    SceneTable.font.rawValue,
    SceneTable.paint.rawValue,
    SceneTable.textcolour.rawValue,
  ]

  private static let disqualifiedFlags: UInt32 =
    SceneFlag.editable | SceneFlag.focusable | SceneFlag.scrolls
    | SceneFlag.nativeHover | SceneFlag.authoredInert | SceneFlag.layoutRtl

  private init(owner: SessionView) {
    self.owner = owner
    let screenWidth = owner.window?.windowScene?.screen.bounds.width ?? UIScreen.main.bounds.width
    let budget = screenWidth >= 700 ? 96 * 1024 * 1024 : 48 * 1024 * 1024
    self.shelf = RowRasterShelf(sessionId: owner.identity, maxBytes: budget)
    // Coordinate shared memory budget with ImageLoader (`LLP 1240.003` D4): when RowRasterHost
    // owns a 48 MiB phone shelf (96 MiB iPad), cap decoded image RAM to 16 MiB (32 MiB iPad) so
    // the combined decoded image + row-raster memory footprint stays bounded.
    coordinateImageDecodedBudget(
      owner, limitBytes: screenWidth >= 700 ? 32 * 1024 * 1024 : 16 * 1024 * 1024)
    self.queue = DispatchQueue(
      label: "exact.row-raster.\(owner.identity)",
      qos: .userInitiated,
      attributes: .concurrent
    )
    self.memoryObserver = NotificationCenter.default.addObserver(
      forName: UIApplication.didReceiveMemoryWarningNotification,
      object: nil,
      queue: .main
    ) { [weak self] _ in
      guard let self else { return }
      self.shelf.handleMemoryWarning()
      if let owner = self.owner { trimImageDecodedCache(owner, to: 0) }
    }
  }

  deinit {
    if let memoryObserver { NotificationCenter.default.removeObserver(memoryObserver) }
    shelf.teardown()
  }

  private static func assocKey() -> UnsafeRawPointer {
    UnsafeRawPointer(Unmanaged.passUnretained(RowRasterAssocKey.token).toOpaque())
  }

  static func attached(to view: SessionView) -> RowRasterHost? {
    objc_getAssociatedObject(view, assocKey()) as? RowRasterHost
  }

  static func ensure(on view: SessionView) -> RowRasterHost {
    if let existing = attached(to: view) { return existing }
    let host = RowRasterHost(owner: view)
    objc_setAssociatedObject(view, assocKey(), host, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    return host
  }

  static func detach(from view: SessionView) {
    guard let host = attached(to: view) else { return }
    host.teardown()
    objc_setAssociatedObject(view, assocKey(), nil, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }

  static func setScrolling(_ view: SessionView, scrolling: Bool) {
    guard let host = attached(to: view) else { return }
    host.shelf.isScrolling = scrolling
    if !scrolling {
      host.shelf.trimRestingTo(targetBytes: host.shelf.maxBytes / 4)
    }
  }

  static func prepareApply(
    _ view: SessionView,
    snapshot: Snapshot,
    touched: Set<UInt32>,
    removed: [UInt32]
  ) -> (skipped: Set<UInt32>, restored: [UInt32]) {
    let host = ensure(on: view)
    return host.prepareApply(view: view, snapshot: snapshot, touched: touched, removed: removed)
  }

  static func finishApply(_ view: SessionView, snapshot: Snapshot) {
    attached(to: view)?.repositionActiveTiles(view: view, snapshot: snapshot)
  }

  private func teardown() {
    if let memoryObserver {
      NotificationCenter.default.removeObserver(memoryObserver)
      self.memoryObserver = nil
    }
    for (_, tile) in activeTiles {
      tile.view.clearForReuse()
      tile.view.removeFromSuperview()
    }
    activeTiles.removeAll()
    viewPool.removeAll()
    shelf.teardown()
  }

  private func syncTraitEnvironment(_ view: SessionView) {
    let style = view.traitCollection.userInterfaceStyle.rawValue
    let content = view.traitCollection.preferredContentSizeCategory.rawValue.hashValue
    let scale = Int((currentScale(view) * 100).rounded())
    var h = Hasher()
    h.combine(style)
    h.combine(content)
    h.combine(scale)
    let sig = h.finalize()
    if lastTraitSignature != 0 && lastTraitSignature != sig {
      shelf.advanceEnvironmentEpoch()
    }
    lastTraitSignature = sig
  }

  private func currentScale(_ view: SessionView) -> CGFloat {
    max(1, view.window?.windowScene?.screen.scale ?? UIScreen.main.scale)
  }

  private func prepareApply(
    view: SessionView,
    snapshot: Snapshot,
    touched: Set<UInt32>,
    removed: [UInt32]
  ) -> (skipped: Set<UInt32>, restored: [UInt32]) {
    syncTraitEnvironment(view)
    var skipped = Set<UInt32>()
    var restored: [UInt32] = []

    // Retire tiles whose row or descendant was removed.
    let removedSet = Set(removed)
    for (rowId, tile) in activeTiles {
      if removedSet.contains(rowId) || snapshot.node(rowId) == nil
        || tile.subtree.contains(where: { removedSet.contains($0) })
      {
        let oldSubtree = retireTile(rowId)
        for id in oldSubtree where snapshot.node(id) != nil { restored.append(id) }
      }
    }

    // Collect candidate list rows affected by this revision.
    var candidateRows = Set<UInt32>()
    for id in touched {
      if let rowId = enclosingListRow(id, in: snapshot, view: view) {
        candidateRows.insert(rowId)
      }
    }
    for rowId in activeTiles.keys {
      candidateRows.insert(rowId)
    }
    guard !candidateRows.isEmpty else { return (skipped, restored) }

    let scale = currentScale(view)
    for rowId in candidateRows {
      guard let rowNode = snapshot.node(rowId) else {
        _ = retireTile(rowId)
        continue
      }
      guard
        let captured = captureRowIfEligible(
          rowId: rowId, rowNode: rowNode, view: view, snapshot: snapshot, scale: scale)
      else {
        // Row became ineligible: synchronously retire tile and restore native projection.
        let oldSubtree = retireTile(rowId)
        for id in oldSubtree where snapshot.node(id) != nil { restored.append(id) }
        continue
      }
      if let existing = activeTiles[rowId], existing.key == captured.snapshot.key,
        existing.nodeGeneration == rowNode.generation
      {
        skipped.formUnion(captured.subtree)
        continue
      }
      if let cached = shelf.cachedImage(for: captured.snapshot.key) {
        installTile(
          rowId: rowId,
          nodeGeneration: rowNode.generation,
          snapshotKey: captured.snapshot.key,
          image: cached,
          scale: scale,
          subtree: captured.subtree,
          hitRects: captured.hitRects,
          decodedImages: captured.decodedImages,
          view: view,
          scene: snapshot
        )
        skipped.formUnion(captured.subtree)
      } else {
        // Stale installed tile must be retired and native views restored before acknowledgement.
        if activeTiles[rowId] != nil {
          let oldSubtree = retireTile(rowId)
          for id in oldSubtree where snapshot.node(id) != nil { restored.append(id) }
          restored.append(contentsOf: captured.subtree)
        }
        enqueueRaster(rowId: rowId, nodeGeneration: rowNode.generation, captured: captured)
      }
    }
    return (skipped, restored)
  }

  private func enclosingListRow(_ id: UInt32, in snapshot: Snapshot, view: SessionView) -> UInt32? {
    var current = id
    var guardSteps = 0
    while guardSteps < 64 {
      guardSteps += 1
      let parentRaw = snapshot.parent(current)
      guard parentRaw >= 0 else { return nil }
      let parentId = UInt32(parentRaw)
      if let parentNode = snapshot.node(parentId),
        parentNode.flags & SceneFlag.scrolls != 0 || view.views[parentId] is UIScrollView
      {
        return current
      }
      current = parentId
    }
    return nil
  }

  private struct CapturedRow {
    let snapshot: RowRasterSnapshot
    let subtree: [UInt32]
    let hitRects: [RowRasterHitRect]
    let decodedImages:
      [UInt32: (
        generation: UInt32, cgImage: CGImage, mode: RowRasterImageContentMode, radius: CGFloat
      )]
  }

  private func captureRowIfEligible(
    rowId: UInt32,
    rowNode: ExactSceneNode,
    view: SessionView,
    snapshot: Snapshot,
    scale: CGFloat
  ) -> CapturedRow? {
    let rowW = CGFloat(rowNode.width)
    let rowH = CGFloat(rowNode.height)
    guard rowW > 0, rowH > 0 else { return nil }
    let widthPx = Int32(ceil(rowW * scale))
    let heightPx = Int32(ceil(rowH * scale))
    guard widthPx > 0, heightPx > 0 else { return nil }

    let dark = view.traitCollection.userInterfaceStyle == .dark
    let priorImages = activeTiles[rowId]?.decodedImages
    var subtree: [UInt32] = []
    var items: [RowRasterDrawItem] = []
    var hitRects: [RowRasterHitRect] = []
    var decodedImages:
      [UInt32: (
        generation: UInt32, cgImage: CGImage, mode: RowRasterImageContentMode, radius: CGFloat
      )] = [:]
    var digest: UInt64 = 14_695_981_039_346_656_037
    func mix(_ value: UInt64) {
      digest ^= value
      digest = digest &* 1_099_511_628_211
    }

    var stack: [(UInt32, CGPoint)] = [(rowId, .zero)]
    while let (id, origin) = stack.popLast() {
      guard let n = snapshot.node(id) else { return nil }
      let isBox = n.kind == SceneKind.box.rawValue
      let isText = n.kind == SceneKind.text.rawValue
      let resolvedImage: (cgImage: CGImage, mode: RowRasterImageContentMode, radius: CGFloat)?
      if !isBox && !isText {
        if let iv = view.views[id] as? UIImageView,
          let uiImg = iv.image,
          !uiImg.isSymbolImage,
          uiImg.renderingMode != .alwaysTemplate,
          iv.layer.mask == nil,
          let cg = uiImg.cgImage
        {
          let mode: RowRasterImageContentMode =
            iv.contentMode == .scaleAspectFit
            ? .aspectFit : (iv.contentMode == .scaleAspectFill ? .aspectFill : .fill)
          resolvedImage = (cg, mode, iv.layer.cornerRadius)
        } else if let held = priorImages?[id], held.generation == n.generation {
          resolvedImage = (held.cgImage, held.mode, held.radius)
        } else {
          resolvedImage = nil
        }
      } else {
        resolvedImage = nil
      }
      let isDecodedImage = resolvedImage != nil
      guard isBox || isText || isDecodedImage else { return nil }
      guard n.flags & Self.disqualifiedFlags == 0 else { return nil }
      guard !hasDisqualifyingSideTable(id, in: snapshot, allowImageTables: isDecodedImage) else {
        return nil
      }

      subtree.append(id)
      let rect = CGRect(
        x: origin.x + (id == rowId ? 0 : CGFloat(n.x)),
        y: origin.y + (id == rowId ? 0 : CGFloat(n.y)),
        width: CGFloat(n.width),
        height: CGFloat(n.height)
      )
      mix(UInt64(n.kind))
      mix(UInt64(rect.origin.x.bitPattern))
      mix(UInt64(rect.origin.y.bitPattern))
      mix(UInt64(rect.size.width.bitPattern))
      mix(UInt64(rect.size.height.bitPattern))

      if n.flags & SceneFlag.pressable != 0 && n.flags & SceneFlag.disabled == 0 {
        hitRects.append(RowRasterHitRect(rect: rect, node: id, generation: n.generation))
        mix(UInt64(id) << 32 | UInt64(n.generation))
      }

      if let p: ExactScenePaint = snapshot.row(id, .paint) {
        let uniformBorders = p.top == p.right && p.top == p.bottom && p.top == p.left
        let uniformRadii =
          p.top_left_x == p.top_left_y && p.top_left_x == p.top_right_x
          && p.top_left_x == p.bottom_right_x && p.top_left_x == p.bottom_left_x
          && p.top_right_x == p.top_right_y && p.bottom_right_x == p.bottom_right_y
          && p.bottom_left_x == p.bottom_left_y
        guard uniformBorders && uniformRadii else { return nil }
        let bgRaw = dark ? p.background_dark : p.background_light
        let borderRaw = dark ? p.top_dark : p.top_light
        let fill = bgRaw == 0 ? nil : unpackRGBA(bgRaw)
        let border = p.top > 0 && borderRaw != 0 ? unpackRGBA(borderRaw) : nil
        mix(UInt64(bgRaw))
        mix(UInt64(borderRaw))
        mix(UInt64(p.top.bitPattern))
        mix(UInt64(p.top_left_x.bitPattern))
        if fill != nil || border != nil {
          items.append(
            .box(
              rect: rect,
              fill: fill,
              borderColor: border,
              borderWidth: CGFloat(max(0, p.top)),
              cornerRadius: CGFloat(max(0, p.top_left_x))
            )
          )
        }
      }

      if let img = resolvedImage {
        decodedImages[id] = (n.generation, img.cgImage, img.mode, img.radius)
        mix(UInt64(bitPattern: Int64(ObjectIdentifier(img.cgImage).hashValue)))
        mix(UInt64(img.cgImage.width) << 32 | UInt64(img.cgImage.height))
        mix(UInt64(img.mode.rawValue))
        mix(UInt64(img.radius.bitPattern))
        items.append(
          .image(rect: rect, cgImage: img.cgImage, cornerRadius: img.radius, contentMode: img.mode)
        )
      }

      if isText {
        let text = snapshot.text(id)
        let fontSize = CGFloat(snapshot.font(id) ?? view.font)
        let inkRow: ExactSceneTextColour? = snapshot.row(id, .textcolour)
        let inkRaw = inkRow.map { dark ? $0.dark : $0.light } ?? (dark ? 0xFFFF_FFFF : 0x0000_00FF)
        let color = unpackRGBA(inkRaw)
        mix(UInt64(inkRaw))
        mix(UInt64(fontSize.bitPattern))
        for b in text.utf8 { mix(UInt64(b)) }
        items.append(.text(rect: rect, text: text, fontSize: fontSize, bold: false, color: color))
      }

      let kids = snapshot.children(id)
      for child in kids.reversed() {
        stack.append((child, rect.origin))
      }
    }

    guard !items.isEmpty else { return nil }
    let key = RowRasterKey(
      contentDigest: digest,
      envEpoch: shelf.envEpoch,
      widthPx: widthPx,
      heightPx: heightPx
    )
    let rasterSnap = RowRasterSnapshot(
      key: key,
      sizePt: CGSize(width: rowW, height: rowH),
      scale: scale,
      isOpaque: false,
      items: items
    )
    return CapturedRow(
      snapshot: rasterSnap,
      subtree: subtree,
      hitRects: hitRects,
      decodedImages: decodedImages
    )
  }

  private func hasDisqualifyingSideTable(
    _ id: UInt32, in snapshot: Snapshot, allowImageTables: Bool
  ) -> Bool {
    // ImageSource (14) and ImageStyle (15) in scene/tables/scene.json (may be pruned when IMAGES is off).
    let imgSource: UInt32 = 14
    let imgStyle: UInt32 = 15
    for tableId in UInt32(0)..<UInt32(48) {
      if Self.allowedTableRawValues.contains(tableId) { continue }
      if allowImageTables && (tableId == imgSource || tableId == imgStyle) { continue }
      if exact_snapshot_row(snapshot.raw, tableId, UInt64(id)) != nil {
        return true
      }
    }
    return false
  }

  private func unpackRGBA(_ packed: UInt32) -> RowRasterRGBA {
    RowRasterRGBA(
      r: CGFloat((packed >> 24) & 0xFF) / 255.0,
      g: CGFloat((packed >> 16) & 0xFF) / 255.0,
      b: CGFloat((packed >> 8) & 0xFF) / 255.0,
      a: CGFloat(packed & 0xFF) / 255.0
    )
  }

  private func installTile(
    rowId: UInt32,
    nodeGeneration: UInt32,
    snapshotKey: RowRasterKey,
    image: CGImage,
    scale: CGFloat,
    subtree: [UInt32],
    hitRects: [RowRasterHitRect],
    decodedImages: [UInt32: (
      generation: UInt32, cgImage: CGImage, mode: RowRasterImageContentMode, radius: CGFloat
    )],
    view: SessionView,
    scene: Snapshot
  ) {
    if let old = activeTiles[rowId] {
      shelf.unpin(old.key)
      old.view.clearForReuse()
      old.view.removeFromSuperview()
      if viewPool.count < 64 { viewPool.append(old.view) }
      activeTiles.removeValue(forKey: rowId)
    }
    // Remove native descendant views/layers so SessionView avoids UILabel/UIImageView commit;
    // Accessibility.swift / baseAccessibility projects per-descendant elements from Snapshot.
    for descId in subtree {
      if view.views[descId] != nil {
        view.remove(descId)
      }
    }
    let hostView = viewPool.popLast() ?? RasterRowHostView(frame: .zero)
    let placed = view.placement(rowId)
    let parent = placed?.0 ?? view
    let frame = placed?.1 ?? scene.node(rowId)?.frame ?? .zero
    hostView.install(
      image: image,
      scale: scale,
      frame: frame,
      hitRects: hitRects,
      onTap: hitRects.isEmpty
        ? nil
        : { [weak view] hit in
          guard let view, let current = view.snapshot,
            let node = current.node(hit.node),
            node.generation == hit.generation,
            !current.inert(node.node),
            node.flags & SceneFlag.disabled == 0
          else { return }
          view.dispatchPress(node.node, generation: node.generation, snapshot: current)
        }
    )
    if hostView.superview !== parent {
      parent.addSubview(hostView)
    }
    shelf.pin(snapshotKey)
    activeTiles[rowId] = ActiveTile(
      key: snapshotKey,
      nodeGeneration: nodeGeneration,
      view: hostView,
      subtree: subtree,
      decodedImages: decodedImages
    )
  }

  @discardableResult
  private func retireTile(_ rowId: UInt32) -> [UInt32] {
    guard let tile = activeTiles.removeValue(forKey: rowId) else { return [] }
    shelf.unpin(tile.key)
    tile.view.clearForReuse()
    tile.view.removeFromSuperview()
    if viewPool.count < 64 { viewPool.append(tile.view) }
    return tile.subtree
  }

  private func repositionActiveTiles(view: SessionView, snapshot: Snapshot) {
    for (rowId, tile) in activeTiles {
      guard let (parent, frame) = view.placement(rowId) else {
        retireTile(rowId)
        continue
      }
      if tile.view.superview !== parent {
        parent.addSubview(tile.view)
      }
      if tile.view.frame != frame {
        tile.view.frame = frame
      }
    }
  }

  private func enqueueRaster(rowId: UInt32, nodeGeneration: UInt32, captured: CapturedRow) {
    let admission = shelf.reserve(
      node: rowId,
      nodeGeneration: nodeGeneration,
      key: captured.snapshot.key
    )
    guard case .admitted(let stamp) = admission else { return }
    queue.async { [weak self] in
      let image = RowRasterPainter.render(captured.snapshot)
      DispatchQueue.main.async {
        guard let self, let owner = self.owner, let scene = owner.snapshot else { return }
        let currentGen = scene.node(rowId)?.generation
        let admitted = self.shelf.finishWorker(
          stamp: stamp,
          image: image,
          currentNodeGeneration: currentGen
        )
        guard admitted, let image, currentGen == nodeGeneration else { return }
        // Re-verify row still matches digest before host-local presentation swap.
        guard let rowNode = scene.node(rowId),
          let fresh = self.captureRowIfEligible(
            rowId: rowId,
            rowNode: rowNode,
            view: owner,
            snapshot: scene,
            scale: captured.snapshot.scale
          ),
          fresh.snapshot.key == stamp.key
        else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        self.installTile(
          rowId: rowId,
          nodeGeneration: nodeGeneration,
          snapshotKey: stamp.key,
          image: image,
          scale: captured.snapshot.scale,
          subtree: fresh.subtree,
          hitRects: fresh.hitRects,
          decodedImages: fresh.decodedImages,
          view: owner,
          scene: scene
        )
        CATransaction.commit()
      }
    }
  }
}

// Generic fallbacks when the product does not link `IMAGES` (`P9`). Concrete overloads in
// `Links.swift` outrank these when both `row_raster` and `images` are enabled (`LLP 1240.003` D4).
@inline(__always)
private func coordinateImageDecodedBudget<T: UIView>(_: T, limitBytes: Int) {}

@inline(__always)
private func trimImageDecodedCache<T: UIView>(_: T, to targetBytes: Int) {}
