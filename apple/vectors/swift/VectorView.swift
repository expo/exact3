// Draws a vector record into its bounds with Core Animation shape layers.
//
// One layer per record node: a group is a CALayer (its opacity composites
// the group as one, SVG 2 §13.6), a shape a CAShapeLayer with its path in
// user units. The viewBox transform sits on one root layer, so a stroke
// width in user units is scaled once, by the same transform as the path
// (non-uniform scales included). A colour change, from light to dark, the
// inherited text colour or a row, sets layer colours and redraws nothing.
import UIKit

#if canImport(Accessibility)
  import Accessibility
#endif

public struct ChartScrubTarget: Equatable {
  public let x: CGFloat
  public let y: CGFloat
  public let seriesIdx: UInt32
  public let pointIdx: UInt32
  public let label: String

  public init(x: CGFloat, y: CGFloat, seriesIdx: UInt32, pointIdx: UInt32, label: String) {
    self.x = x
    self.y = y
    self.seriesIdx = seriesIdx
    self.pointIdx = pointIdx
    self.label = label
  }

  public static func nearest(_ targets: [ChartScrubTarget], atX x: CGFloat) -> ChartScrubTarget? {
    guard !targets.isEmpty, x.isFinite else { return nil }
    var lo = 0
    var hi = targets.count
    while lo < hi {
      let mid = (lo + hi) >> 1
      if targets[mid].x < x { lo = mid + 1 } else { hi = mid }
    }
    if lo == 0 { return targets[0] }
    if lo >= targets.count { return targets[targets.count - 1] }
    let l = targets[lo - 1]
    let r = targets[lo]
    return abs(x - l.x) <= abs(r.x - x) ? l : r
  }
}

public final class VectorView: UIView {
  private var record: VectorRecord
  private let root = CALayer()
  private var layers: [CALayer] = []
  private var metricValues: [Int: CGFloat] = [:]
  private var pathWires: [Int: String] = [:]
  private var rowColors: [UIColor?]
  private var laidOutSize: CGSize?
  private var gradientLayer: CAGradientLayer?
  private var scrubReticle: CAShapeLayer?
  private var scrubRecognizer: UIPanGestureRecognizer?
  private var scrubTargets: [ChartScrubTarget] = []
  private var chartTitle: String?
  public var onScrub: ((ChartScrubTarget?) -> Void)?
  #if VECTOR_SEEDS
    public private(set) var geometryWrites = 0
    public private(set) var paintPasses = 0
    public private(set) var layerWrites = 0
    public var layerCount: Int { layers.count }
  #endif

  /// The inherited text colour, which `currentColor` reads.
  public var textColor: UIColor = .label {
    didSet { if !oldValue.isEqual(textColor) { repaint() } }
  }

  #if VECTOR_SEEDS
    /// A seeded mutation, set only by the trial's checks.
    static let seed: String = {
      if let value = ProcessInfo.processInfo.environment["VECTOR_SEED"] { return value }
      let args = CommandLine.arguments
      return args.firstIndex(of: "--vector-seed").flatMap {
        $0 + 1 < args.count ? args[$0 + 1] : nil
      } ?? ""
    }()
  #endif

  public init(record: VectorRecord) {
    self.record = record
    rowColors = Array(repeating: nil, count: record.rows.count)
    super.init(frame: .zero)
    clipsToBounds = true
    isOpaque = false
    root.anchorPoint = .zero
    layer.addSublayer(root)
    buildSublayers(for: record)
    updateAccessibility(for: record)
    repaint()
  }

  /// Update the displayed `VectorRecord` in place, reusing existing `CAShapeLayer`s inside
  /// `CATransaction.setDisableActions(true)` when the node structure matches (`LLP 1219.002` D2).
  public func update(record newRecord: VectorRecord) {
    let canReuse =
      newRecord.nodes.count == record.nodes.count
      && layers.count == newRecord.nodes.count
      && zip(record.nodes, newRecord.nodes).allSatisfy { oldNode, newNode in
        (oldNode.shape != nil) == (newNode.shape != nil) && oldNode.parent == newNode.parent
      }
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    if newRecord.rows.count != rowColors.count {
      rowColors = Array(repeating: nil, count: newRecord.rows.count)
    }
    pathWires.removeAll()
    metricValues.removeAll()
    self.record = newRecord
    if canReuse {
      for (node, layer) in zip(newRecord.nodes, layers) {
        applyGeometry(node, to: layer)
      }
    } else {
      for sub in root.sublayers ?? [] { sub.removeFromSuperlayer() }
      layers.removeAll(keepingCapacity: true)
      buildSublayers(for: newRecord)
    }
    if bounds.size != .zero {
      let t = newRecord.viewBoxTransform(bounds.size)
      root.setAffineTransform(t)
      if let grad = gradientLayer, let firstShape = layers.compactMap({ $0 as? CAShapeLayer }).first
      {
        grad.frame = bounds
        if let mask = grad.mask as? CAShapeLayer {
          mask.path = firstShape.path
          mask.setAffineTransform(t)
        }
      }
    }
    updateAccessibility(for: newRecord)
    CATransaction.commit()
    repaint()
  }

  private func buildSublayers(for rec: VectorRecord) {
    layers.reserveCapacity(rec.nodes.count)
    for node in rec.nodes {
      let l: CALayer = node.shape != nil ? CAShapeLayer() : CALayer()
      l.anchorPoint = .zero
      applyGeometry(node, to: l)
      (node.parent.map { layers[$0] } ?? root).addSublayer(l)
      layers.append(l)
    }
  }

  private func applyGeometry(_ node: VectorNode, to l: CALayer) {
    if let s = node.shape, let shape = l as? CAShapeLayer {
      shape.path = s.path
      shape.fillRule = s.evenOdd ? .evenOdd : .nonZero
      shape.lineWidth = s.width
      switch s.cap {
      case .round: shape.lineCap = .round
      case .square: shape.lineCap = .square
      default: shape.lineCap = .butt
      }
      switch s.join {
      case .round: shape.lineJoin = .round
      case .bevel: shape.lineJoin = .bevel
      default: shape.lineJoin = .miter
      }
      shape.miterLimit = s.miter
      #if VECTOR_SEEDS
        if Self.seed == "butt" { shape.lineCap = .butt }
        if Self.seed == "nonzero" { shape.fillRule = .nonZero }
      #endif
    }
    if let t = node.transform {
      l.setAffineTransform(t)
    } else {
      l.setAffineTransform(.identity)
    }
    l.opacity = node.opacity
  }

  private func updateAccessibility(for rec: VectorRecord) {
    if let label = rec.label {
      isAccessibilityElement = true
      accessibilityLabel = label
      accessibilityTraits = .image
    } else {
      isAccessibilityElement = false
      accessibilityElementsHidden = true
    }
  }

  @available(*, unavailable)
  public required init?(coder: NSCoder) { fatalError("VectorView is built from a record") }

  /// Update only the owning shape. The catalogue keeps a unit circle so
  /// its centre survives a transition through a zero radius.
  public func setMetric(_ index: Int, value: CGFloat) {
    guard let node = record.boundShapes[index], let layer = layers[node] as? CAShapeLayer,
      let shape = record.nodes[node].shape, metricValues[index] != value
    else { return }
    metricValues[index] = value
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    defer { CATransaction.commit() }
    switch record.rows[index].what {
    case 4:
      let box = shape.path.boundingBoxOfPath
      if value > 0 && max(abs(box.midX), abs(box.midY)) + value <= runtimeMaxCoord {
        let rect = CGRect(
          x: box.midX - value, y: box.midY - value, width: 2 * value, height: 2 * value)
        layer.path = CGPath(ellipseIn: rect, transform: nil)
      } else {
        layer.path = CGMutablePath()
      }
    case 5:
      let width = value >= 0 && value <= runtimeMaxStrokeWidth ? value : 0
      record.nodes[node].shape?.width = width
      layer.lineWidth = width
    case 6:
      let opacity = value.isFinite ? min(1, max(0, value)) : 0
      record.nodes[node].shape?.strokeOpacity = opacity
      layer.strokeColor = color(shape.stroke, opacity)
    default: break
    }
  }

  /// A missing or invalid outline must not leave the previous chart visible.
  public func setPath(_ node: Int, wire: String) {
    guard layers.indices.contains(node), let layer = layers[node] as? CAShapeLayer,
      pathWires[node] != wire
    else { return }
    pathWires[node] = wire
    let path: CGPath
    if let data = Data(base64Encoded: wire), let decoded = try? VectorRecord.decodeRuntime(data),
      decoded.nodes.count == 1, let shape = decoded.nodes[0].shape
    {
      path = shape.path
    } else {
      path = CGMutablePath()
    }
    record.nodes[node].shape?.path = path
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    layer.path = path
    CATransaction.commit()
  }

  /// Set a row's colour (a fill, stroke or `color` bound to state).
  public func setRow(_ index: Int, color: UIColor?) {
    guard rowColors[index] != color else { return }
    rowColors[index] = color
    repaint()
  }

  public override func traitCollectionDidChange(_ previous: UITraitCollection?) {
    super.traitCollectionDidChange(previous)
    #if VECTOR_SEEDS
      if Self.seed == "stale-theme" { return }
    #endif
    if previous?.userInterfaceStyle != traitCollection.userInterfaceStyle { repaint() }
  }

  public override func layoutSubviews() {
    super.layoutSubviews()
    guard laidOutSize != bounds.size else { return }
    laidOutSize = bounds.size
    #if VECTOR_SEEDS
      geometryWrites += 1
    #endif
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    var t = record.viewBoxTransform(bounds.size)
    #if VECTOR_SEEDS
      if Self.seed == "alignment" { t.tx += 3 }
    #endif
    root.setAffineTransform(t)
    #if VECTOR_SEEDS
      if Self.seed == "stroke-twice" {
        for (node, l) in zip(record.nodes, layers) {
          (l as? CAShapeLayer)?.lineWidth = (node.shape?.width ?? 0) * t.a
        }
      }
    #endif
    CATransaction.commit()
  }

  private func color(_ p: VectorPaint, _ alpha: CGFloat) -> CGColor? {
    let trait = traitCollection
    let dark = trait.userInterfaceStyle == .dark
    var c: UIColor?
    switch p {
    case .none: return nil
    case .current:
      c = textColor
      #if VECTOR_SEEDS
        if Self.seed == "current-light" {
          c = textColor.resolvedColor(with: UITraitCollection(userInterfaceStyle: .light))
        }
      #endif
    case .color(let light, let darkValue):
      let v = dark ? darkValue : light
      return CGColor(
        srgbRed: CGFloat(v >> 24) / 255, green: CGFloat((v >> 16) & 0xff) / 255,
        blue: CGFloat((v >> 8) & 0xff) / 255, alpha: CGFloat(v & 0xff) / 255 * alpha)
    case .row(let i): c = rowColors[i]
    }
    return c?.resolvedColor(with: trait).withAlphaComponent(
      (c?.resolvedColor(with: trait).cgColor.alpha ?? 1) * alpha
    ).cgColor
  }

  private func repaint() {
    #if VECTOR_SEEDS
      paintPasses += 1
    #endif
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    for (node, l) in zip(record.nodes, layers) {
      guard let s = node.shape, let shape = l as? CAShapeLayer else { continue }
      #if VECTOR_SEEDS
        layerWrites += 1
      #endif
      shape.fillColor = color(s.fill, s.fillOpacity)
      shape.strokeColor = color(s.stroke, s.strokeOpacity)
      #if VECTOR_SEEDS
        if Self.seed == "fill" && s.fill == .none { shape.fillColor = textColor.cgColor }
      #endif
    }
    CATransaction.commit()
  }

  /// Configure optional vertical gradient overlay and main-thread 120 Hz chart scrubber.
  /// Scrubbing reads `targets` in O(log P) on the UI thread with zero engine wakes (LLP 1172.012 E5).
  public func configureChartOverlay(
    gradientTop: UIColor?,
    gradientBottom: UIColor?,
    targets: [ChartScrubTarget],
    title: String?
  ) {
    chartTitle = title
    scrubTargets = targets.sorted { $0.x < $1.x || ($0.x == $1.x && $0.pointIdx < $1.pointIdx) }
    gradientLayer?.removeFromSuperlayer()
    gradientLayer = nil
    if let top = gradientTop, let bottom = gradientBottom,
      let firstShape = layers.compactMap({ $0 as? CAShapeLayer }).first
    {
      let grad = CAGradientLayer()
      grad.frame = bounds
      grad.colors = [top.cgColor, bottom.cgColor]
      grad.startPoint = CGPoint(x: 0.5, y: 0)
      grad.endPoint = CGPoint(x: 0.5, y: 1)
      let mask = CAShapeLayer()
      mask.path = firstShape.path
      mask.setAffineTransform(record.viewBoxTransform(bounds.size))
      grad.mask = mask
      layer.insertSublayer(grad, below: root)
      gradientLayer = grad
    }
    scrubReticle?.removeFromSuperlayer()
    scrubReticle = nil
    if !scrubTargets.isEmpty {
      isUserInteractionEnabled = true
      let reticle = CAShapeLayer()
      reticle.strokeColor = tintColor.cgColor
      reticle.lineWidth = 1
      reticle.isHidden = true
      layer.addSublayer(reticle)
      scrubReticle = reticle
      if scrubRecognizer == nil {
        let pan = UIPanGestureRecognizer(target: self, action: #selector(handleScrub(_:)))
        addGestureRecognizer(pan)
        scrubRecognizer = pan
      }
    } else if let pan = scrubRecognizer {
      removeGestureRecognizer(pan)
      scrubRecognizer = nil
      isUserInteractionEnabled = false
    }
  }

  @objc private func handleScrub(_ gesture: UIPanGestureRecognizer) {
    guard let reticle = scrubReticle else { return }
    if gesture.state == .ended || gesture.state == .cancelled {
      reticle.isHidden = true
      onScrub?(nil)
      return
    }
    let loc = gesture.location(in: self)
    let inv = record.viewBoxTransform(bounds.size).inverted()
    let userX = loc.applying(inv).x
    guard let target = ChartScrubTarget.nearest(scrubTargets, atX: userX) else { return }
    let vx = CGPoint(x: target.x, y: target.y).applying(record.viewBoxTransform(bounds.size)).x
    let p = CGMutablePath()
    p.move(to: CGPoint(x: vx, y: 0))
    p.addLine(to: CGPoint(x: vx, y: bounds.height))
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    reticle.path = p
    reticle.isHidden = false
    CATransaction.commit()
    onScrub?(target)
  }
}

#if canImport(Accessibility)
  @available(iOS 15.0, *)
  extension VectorView: AXChart {
    public var accessibilityChartDescriptor: AXChartDescriptor? {
      get {
        guard !scrubTargets.isEmpty else { return nil }
        let xs = scrubTargets.map { Double($0.x) }
        let ys = scrubTargets.map { Double($0.y) }
        let xAxis = AXNumericDataAxisDescriptor(
          title: "X",
          range: (xs.min() ?? 0)...(xs.max() ?? 1),
          gridlinePositions: []
        ) { "\(Int($0.rounded()))" }
        let yAxis = AXNumericDataAxisDescriptor(
          title: "Y",
          range: (ys.min() ?? 0)...(ys.max() ?? 1),
          gridlinePositions: []
        ) { String(format: "%.2f", $0) }
        let points = scrubTargets.map {
          AXDataPoint(x: Double($0.x), y: Double($0.y), label: $0.label)
        }
        let series = AXDataSeriesDescriptor(
          name: chartTitle ?? "Series", isContinuous: true, dataPoints: points)
        return AXChartDescriptor(
          title: chartTitle ?? record.label, summary: nil, xAxis: xAxis, yAxis: yAxis,
          series: [series])
      }
      set {}
    }
  }
#endif
