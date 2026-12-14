import ObjectiveC
import UIKit

private final class FoldHostAssocKey {
  static let token = FoldHostAssocKey()
}

/// Opt-in session-owned foldable posture and layout-region sampler (`LLP 1245.000` S1; `P9`, `P12`).
///
/// Linked only into plans that read `exactViewport` fold/segments, `env(viewport-segment-*)`,
/// `env(-exact-*)`, or `route_splits`. Attached to `SessionView` via associated object so
/// non-fold apps carry zero stored properties and zero `#if` guards.
@MainActor
final class FoldHost {
  private weak var view: SessionView?
  private var installedInteraction: AnyObject?
  private var lastRegions = ExactLayoutRegions()
  private(set) var lastFold = FoldHost.continuousFold()
  private var lastKeyboardHeight: Float = 0
  private var lastVerticalBarEdgeRaw: Int = 0
  private var hasCommittedSample = false
  private var hingeFolded: Bool?
  private var displayedFold: ExactViewportFold?

  private static func assocKey() -> UnsafeRawPointer {
    UnsafeRawPointer(Unmanaged.passUnretained(FoldHostAssocKey.token).toOpaque())
  }

  static func attached(to view: SessionView) -> FoldHost? {
    objc_getAssociatedObject(view, assocKey()) as? FoldHost
  }

  @discardableResult
  static func ensure(on view: SessionView) -> FoldHost {
    if let existing = attached(to: view) { return existing }
    let host = FoldHost(view: view)
    objc_setAssociatedObject(view, assocKey(), host, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    return host
  }

  static func detach(from view: SessionView) {
    guard let host = attached(to: view) else { return }
    host.teardown()
    objc_setAssociatedObject(view, assocKey(), nil, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }

  private init(view: SessionView) {
    self.view = view
    // Sample the same system margins as the owning view controller from the first layout
    view.preservesSuperviewLayoutMargins = true
    installHingeObserver(on: view)
  }

  private func installHingeObserver(on view: SessionView) {
    if #available(iOS 27.1, *) {
      let interaction = UIHingeInteraction { [weak self] _, update in
        guard let self else { return }
        let folded: Bool?
        switch update.hinge?.status {
        case .partiallyOpen: folded = true
        case .fullyOpen, .closed: folded = false
        default: folded = nil
        }
        // Only posture enters the layout model. View layout reports geometry changes.
        if self.hingeFolded != folded {
          self.hingeFolded = folded
          self.view?.scheduleViewportUpdate()
        }
      }
      view.addInteraction(interaction)
      installedInteraction = interaction
    }
  }

  private func teardown() {
    if #available(iOS 27.1, *), let view,
      let interaction = installedInteraction as? UIHingeInteraction
    {
      view.removeInteraction(interaction)
    }
    installedInteraction = nil
    view = nil
  }

  static func continuousFold() -> ExactViewportFold {
    var fold = ExactViewportFold()
    fold.posture = 0
    fold.cols = 1
    fold.rows = 1
    fold.separating = false
    fold.segment_count = 0
    return fold
  }

  static func sampleRegions(of view: UIView) -> ExactLayoutRegions {
    var out = ExactLayoutRegions()
    if #available(iOS 26.0, *) {
      let saH = view.edgeInsets(for: .safeArea(cornerAdaptation: .horizontal))
      let saV = view.edgeInsets(for: .safeArea(cornerAdaptation: .vertical))
      let margins = view.edgeInsets(for: .margins())
      let marginsH = view.edgeInsets(for: .margins(cornerAdaptation: .horizontal))
      let marginsV = view.edgeInsets(for: .margins(cornerAdaptation: .vertical))
      let readable = view.edgeInsets(for: .readableContent())
      let readableH = view.edgeInsets(for: .readableContent(cornerAdaptation: .horizontal))
      let readableV = view.edgeInsets(for: .readableContent(cornerAdaptation: .vertical))
      out.present = true
      out.edges.0 = (Float(saV.top), Float(saH.right), Float(saV.bottom), Float(saH.left))
      out.edges.1 = (
        Float(margins.top), Float(margins.right), Float(margins.bottom), Float(margins.left)
      )
      out.edges.2 = (
        Float(marginsV.top), Float(marginsH.right), Float(marginsV.bottom), Float(marginsH.left)
      )
      out.edges.3 = (
        Float(readable.top), Float(readable.right), Float(readable.bottom), Float(readable.left)
      )
      out.edges.4 = (
        Float(readableV.top), Float(readableH.right), Float(readableV.bottom), Float(readableH.left)
      )
    } else {
      out.present = false
    }
    return out
  }

  /// Divide `bounds` against vertical/horizontal division hinge rects in view coordinates into a
  /// canonical row-major `ExactViewportFold` (`LLP 1245.000` S1).
  static func computeFold(
    bounds: CGRect,
    divisions: [(frame: CGRect, active: Bool)],
    hingeFolded: Bool?
  ) -> ExactViewportFold {
    let w = max(CGFloat(0), bounds.width)
    let h = max(CGFloat(0), bounds.height)
    guard w > 0, h > 0 else { return continuousFold() }
    var xSplit: (start: CGFloat, end: CGFloat, active: Bool)?
    var ySplit: (start: CGFloat, end: CGFloat, active: Bool)?
    for div in divisions {
      let f = div.frame
      guard f.origin.x.isFinite, f.origin.y.isFinite, f.width.isFinite, f.height.isFinite,
        f.width >= 0, f.height >= 0
      else { continue }
      let relX = f.minX - bounds.minX
      let relY = f.minY - bounds.minY
      let verticalCandidate =
        f.height >= h * 0.5 && relX > 0 && relX + f.width < w && f.width <= w * 0.5
      let horizontalCandidate =
        f.width >= w * 0.5 && relY > 0 && relY + f.height < h && f.height <= h * 0.5
      if verticalCandidate && (!horizontalCandidate || f.height >= f.width) {
        if xSplit == nil || (div.active && xSplit?.active == false) {
          xSplit = (relX, relX + f.width, div.active)
        }
      } else if horizontalCandidate {
        if ySplit == nil || (div.active && ySplit?.active == false) {
          ySplit = (relY, relY + f.height, div.active)
        }
      }
    }
    var xSpans: [(CGFloat, CGFloat)] = [(0, w)]
    var ySpans: [(CGFloat, CGFloat)] = [(0, h)]
    var hingeX: Float = 0
    var hingeW: Float = 0
    var hingeY: Float = 0
    var hingeH: Float = 0
    var activeDivision = false
    if let xs = xSplit, xs.start > 0, xs.end < w {
      xSpans = [(0, xs.start), (xs.end, w - xs.end)]
      hingeX = Float(xs.start)
      hingeW = Float(max(0, xs.end - xs.start))
      activeDivision = xs.active
    }
    if let ys = ySplit, ys.start > 0, ys.end < h {
      ySpans = [(0, ys.start), (ys.end, h - ys.end)]
      hingeY = Float(ys.start)
      hingeH = Float(max(0, ys.end - ys.start))
      activeDivision = activeDivision || ys.active
    }
    let cols = UInt8(xSpans.count)
    let rows = UInt8(ySpans.count)
    let total = Int(cols) * Int(rows)
    var fold = continuousFold()
    fold.cols = cols
    fold.rows = rows
    fold.hinge_x = hingeX
    fold.hinge_w = hingeW
    fold.hinge_y = hingeY
    fold.hinge_h = hingeH
    // UIKit can update division activity after the hinge callback. Resolve posture
    // and pane separation together so routes and content see the same transition.
    let folded = hingeFolded ?? activeDivision
    fold.posture = folded ? 1 : 0
    fold.separating = folded && total > 1
    if total > 1 {
      fold.segment_count = UInt8(total)
      var idx = 0
      for (ry, rh) in ySpans {
        for (rx, rw) in xSpans {
          let seg = ExactSegmentRect(
            x: Float(rx), y: Float(ry), width: Float(rw), height: Float(rh))
          switch idx {
          case 0: fold.segments.0 = seg
          case 1: fold.segments.1 = seg
          case 2: fold.segments.2 = seg
          case 3: fold.segments.3 = seg
          default: break
          }
          idx += 1
        }
      }
    }
    return fold
  }

  static func sampleFold(of view: UIView, hingeFolded: Bool?) -> ExactViewportFold {
    if #available(iOS 27.1, *) {
      let regions = view.reservedRegions(kind: .division, options: .includeInactive)
      let divisions = regions.map { (frame: $0.frame, active: $0.isActive) }
      return computeFold(bounds: view.bounds, divisions: divisions, hingeFolded: hingeFolded)
    }
    return continuousFold()
  }

  static func sampleKeyboardHeight(of view: UIView) -> Float {
    if let host = view.superview, let kbMinY = openKeyboardMinY(in: host),
      host.bounds.maxY.isFinite, kbMinY < host.bounds.maxY
    {
      return Float(max(0, host.bounds.maxY - kbMinY))
    }
    return 0
  }

  static func verticalBarEdgeRaw(of view: UIView) -> Int {
    if #available(iOS 27.1, *) {
      return view.traitCollection.verticalBarEdge.rawValue
    }
    return 0
  }

  private static func sameRegions(_ a: ExactLayoutRegions, _ b: ExactLayoutRegions) -> Bool {
    guard a.present == b.present else { return false }
    if !a.present { return true }
    return a.edges.0 == b.edges.0 && a.edges.1 == b.edges.1 && a.edges.2 == b.edges.2
      && a.edges.3 == b.edges.3 && a.edges.4 == b.edges.4
  }

  private static func sameSegment(_ a: ExactSegmentRect, _ b: ExactSegmentRect) -> Bool {
    a.x == b.x && a.y == b.y && a.width == b.width && a.height == b.height
  }

  private static func sameFold(_ a: ExactViewportFold, _ b: ExactViewportFold) -> Bool {
    a.posture == b.posture && a.cols == b.cols && a.rows == b.rows
      && a.separating == b.separating && a.hinge_x == b.hinge_x && a.hinge_w == b.hinge_w
      && a.hinge_y == b.hinge_y && a.hinge_h == b.hinge_h && a.segment_count == b.segment_count
      && sameSegment(a.segments.0, b.segments.0) && sameSegment(a.segments.1, b.segments.1)
      && sameSegment(a.segments.2, b.segments.2) && sameSegment(a.segments.3, b.segments.3)
  }

  func needsReport(for view: SessionView) -> Bool {
    guard hasCommittedSample else { return true }
    let regions = Self.sampleRegions(of: view)
    let fold = Self.sampleFold(of: view, hingeFolded: hingeFolded)
    let kb = Self.sampleKeyboardHeight(of: view)
    let barEdge = Self.verticalBarEdgeRaw(of: view)
    return !Self.sameRegions(regions, lastRegions) || !Self.sameFold(fold, lastFold)
      || kb != lastKeyboardHeight || barEdge != lastVerticalBarEdgeRaw
  }

  func sendSample(
    session: UnsafeMutableRawPointer,
    view: SessionView,
    size: CGSize,
    font: Float,
    insets: ExactSafeAreaInsets
  ) -> Int32 {
    let regions = Self.sampleRegions(of: view)
    let fold = Self.sampleFold(of: view, hingeFolded: hingeFolded)
    let kb = Self.sampleKeyboardHeight(of: view)
    let barEdge = Self.verticalBarEdgeRaw(of: view)
    var sample = ExactViewportSample(
      width: Float(size.width),
      height: Float(size.height),
      font: font,
      safe_area: insets,
      regions: regions,
      display_scale: Float(view.traitCollection.displayScale),
      keyboard_height: kb,
      fold: fold
    )
    let result = exact_session_resize_with_sample(session, &sample)
    if result >= 0 {
      lastRegions = regions
      lastFold = fold
      lastKeyboardHeight = kb
      lastVerticalBarEdgeRaw = barEdge
      hasCommittedSample = true
    }
    return result
  }

  // Compare presented layouts so coalesced updates and repeated angle samples
  // can't start a second animation. UIKit owns transitions between displays.
  func present(_ fold: ExactViewportFold) -> Bool {
    defer { displayedFold = fold }
    guard let previous = displayedFold else { return false }
    return previous.posture != fold.posture && previous.cols == fold.cols
      && previous.rows == fold.rows && fold.segment_count > 1
  }

  static func columnFrames(
    session: UnsafeMutableRawPointer?,
    activeCols: [UInt32],
    height: CGFloat
  ) -> [CGRect] {
    guard let session, !activeCols.isEmpty else { return [] }
    var buffer = [ExactColumnRect](repeating: ExactColumnRect(), count: 4)
    let count = buffer.withUnsafeMutableBufferPointer { ptr in
      exact_session_column_rects(session, ptr.baseAddress, ptr.count)
    }
    guard count >= activeCols.count else { return [] }
    var byColumn: [UInt32: CGRect] = [:]
    for i in 0..<count {
      let row = buffer[i]
      guard row.visible else { continue }
      byColumn[row.column] = CGRect(
        x: CGFloat(row.x_px), y: 0, width: CGFloat(row.width_px), height: height
      )
    }
    var frames: [CGRect] = []
    frames.reserveCapacity(activeCols.count)
    for col in activeCols {
      guard let frame = byColumn[col] else { return [] }
      frames.append(frame)
    }
    return frames
  }
}

@MainActor
func applyFoldLayout(
  _ view: SessionView, enabled: Bool, layout: () -> Void, paint: ((CALayer) -> Void) -> Void
) {
  guard let host = FoldHost.attached(to: view), host.present(host.lastFold),
    enabled, !UIAccessibility.isReduceMotionEnabled, #available(iOS 27.1, *)
  else { return layout() }

  animateFoldLayout(layout, paint: paint)
}

@available(iOS 27.1, *)
@MainActor
func animateFoldLayout(_ layout: () -> Void, paint: ((CALayer) -> Void) -> Void) {
  // Exact assigns frames directly. Set them inside one UIKit spring so each
  // control can animate its title, image and background with its bounds.
  let previous = UIView.areAnimationsEnabled
  UIView.setAnimationsEnabled(true)
  defer { UIView.setAnimationsEnabled(previous) }
  let duration = CATransaction.animationDuration()
  UIView.animate(
    springDuration: duration,
    options: [.beginFromCurrentState, .allowUserInteraction],
    animations: layout)

  // Standalone paint layers suppress implicit actions. Give them the same
  // spring, starting at the visible position if the hinge reverses.
  paint { layer in
    guard let visible = layer.presentation() else { return }
    func move(_ property: String, from value: Any) {
      let animation = CASpringAnimation(perceptualDuration: duration, bounce: 0)
      animation.keyPath = property
      animation.fromValue = value
      animation.duration = animation.settlingDuration
      layer.add(animation, forKey: "exact.fold." + property)
    }
    if visible.position != layer.position { move("position", from: visible.position) }
    if visible.bounds.size != layer.bounds.size { move("bounds.size", from: visible.bounds.size) }
  }
}
