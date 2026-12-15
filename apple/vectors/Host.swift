import ExactVectors
// The app owns its baked records. A session decodes each reached record once;
// repeated list rows share CGPaths and keep one small layer set per view.
import UIKit

final class VectorCatalogue {
  private(set) var records: [UInt32: VectorRecord] = [:]
  private(set) var templates: [String: VectorRecord] = [:]
  #if canImport(UIKit) && IMAGES
    fileprivate lazy var templateCache = NSCache<NSString, UIImage>()
  #endif
  #if VECTOR_ACCEPTANCE
    private(set) var decodes = 0
  #endif
  init(_ data: Data) throws {
    var at = 0
    func word() throws -> UInt32 {
      guard at + 4 <= data.count else { throw VectorRecordError.truncated }
      defer { at += 4 }
      return data.withUnsafeBytes {
        UInt32(littleEndian: $0.loadUnaligned(fromByteOffset: at, as: UInt32.self))
      }
    }
    let count = try word()
    for _ in 0..<count {
      let site = try word()
      let length = Int(try word())
      guard at + length <= data.count, records[site] == nil else {
        throw VectorRecordError.truncated
      }
      if length == 0 {
        guard let record = records[try word()] else { throw VectorRecordError.truncated }
        records[site] = record
        continue
      }
      let (record, end) = try VectorRecord.decode(data, range: at..<at + length)
      guard end == at + length else { throw VectorRecordError.truncated }
      records[site] = record
      at += length
      #if VECTOR_ACCEPTANCE
        decodes += 1
      #endif
    }
    if at < data.count {
      let entries = try word()
      guard entries > 0 else { throw VectorRecordError.truncated }
      for _ in 0..<entries {
        let size = Int(try word())
        guard size > 0, at + size <= data.count,
          let name = String(data: data[at..<at + size], encoding: .utf8),
          templates[name] == nil
        else { throw VectorRecordError.truncated }
        at += size
        let length = Int(try word())
        guard at + length <= data.count else { throw VectorRecordError.truncated }
        let (record, end) = try VectorRecord.decode(data, range: at..<at + length)
        guard end == at + length, record.rows.isEmpty, !record.nodes.isEmpty,
          record.nodes.allSatisfy({ $0.shape != nil && $0.parent == nil && $0.transform == nil })
        else { throw VectorRecordError.truncated }
        templates[name] = record
        at = end
      }
    }
    guard at == data.count else { throw VectorRecordError.truncated }
  }
}
final class SceneVectorView: UIView {
  struct RuntimeOverlayKey: Equatable {
    let gradTop: UInt32
    let gradBottom: UInt32
    let targets: [ChartScrubTarget]
    let title: String?
  }
  var interactiveScrub = false {
    didSet { super.isUserInteractionEnabled = interactiveScrub }
  }
  override var isUserInteractionEnabled: Bool {
    get { interactiveScrub }
    set { super.isUserInteractionEnabled = interactiveScrub }
  }
  var vector: VectorView?
  var site: UInt32?
  var runtimeWire: Data?
  var runtimeOverlay: RuntimeOverlayKey?
  var current: [UInt32] = []
  var paints: [(UInt32, UInt32, UInt32)] = []
  override func layoutSubviews() {
    super.layoutSubviews()
    vector?.frame = bounds
  }
  func resetRecycledVector() {
    vector?.onScrub = nil
    vector?.removeFromSuperview()
    vector = nil
    site = nil
    runtimeWire = nil
    runtimeOverlay = nil
    interactiveScrub = false
    current = []
    paints = []
  }
}
#if IMAGES
  extension VectorCatalogue {
    @MainActor func templateImage(_ key: String, points: CGFloat, scale: CGFloat) -> UIImage? {
      guard let record = templates[key], let bounds = record.viewBox else { return nil }
      let pixels = max(1, min(2048, ceil(points * scale)))
      let cacheKey = "\(pixels)/\(scale)/\(key)" as NSString
      if let image = templateCache.object(forKey: cacheKey) { return image }
      let factor = pixels / (scale * max(bounds.width, bounds.height))
      let size = CGSize(width: bounds.width * factor, height: bounds.height * factor)
      let format = UIGraphicsImageRendererFormat()
      format.scale = scale
      let image = UIGraphicsImageRenderer(size: size, format: format).image { renderer in
        let context = renderer.cgContext
        context.concatenate(record.viewBoxTransform(size))
        for node in record.nodes {
          guard let shape = node.shape else { continue }
          context.addPath(shape.path)
          context.fillPath(using: shape.evenOdd ? .evenOdd : .winding)
        }
      }.withRenderingMode(.alwaysTemplate)
      templateCache.totalCostLimit = 4 * 1024 * 1024
      templateCache.setObject(image, forKey: cacheKey, cost: Int(pixels * pixels) * 4)
      return image
    }
  }
#endif
extension SessionView {
  func resetRecycledVector(_ id: UInt32, _ view: UIView) {
    (view as? SceneVectorView)?.resetRecycledVector()
  }
  func loadVectorsIfNeeded() throws {
    if vectorCatalogue == nil { try loadVectors() }
  }
  func loadVectors() throws {
    guard let url = Bundle.main.url(forResource: "vectors", withExtension: "bin") else {
      throw NSError(domain: "embed the baked vector catalogue; rebuild the app", code: 1)
    }
    vectorCatalogue = try VectorCatalogue(Data(contentsOf: url))
  }
  func vectorRoots(_ ids: [UInt32]) -> Set<UInt32> {
    guard let snapshot = snapshot else { return [] }
    return Set(
      ids.compactMap { id in
        var at = Int64(id)
        while at >= 0 {
          if snapshot.node(at)?.kind == SceneKind.svg.rawValue { return UInt32(at) }
          at = snapshot.parent(UInt32(at))
        }
        return nil
      })
  }
  func vectorFace(_ id: UInt32) {
    guard let snapshot = snapshot, let view = views[id] as? SceneVectorView,
      let row: ExactSceneVectorPaint = snapshot.row(id, .vectorpaint),
      let record = vectorCatalogue?.records[row.site]
    else { return }
    if view.site != row.site {
      view.vector?.removeFromSuperview()
      let vector = VectorView(record: record)
      vector.isUserInteractionEnabled = false
      vector.isAccessibilityElement = false
      vector.accessibilityElementsHidden = true
      view.addSubview(vector)
      view.vector = vector
      view.site = row.site
      view.paints = []
      vector.frame = view.bounds
    }
    guard let vector = view.vector else { return }
    #if VECTOR_ACCEPTANCE
      if seeded("vector-extra-work") {
        vector.textColor = .magenta
        view.current = []
      }
    #endif
    let current = [row.current, row.light, row.dark]
    if view.current != current {
      view.current = current
      vector.textColor = row.current == 0 ? .label : vectorColour(row.light, row.dark)
    }
    let values: [UInt32: ExactSceneVectorPaint] = Dictionary(
      uniqueKeysWithValues: snapshot.subtree([id]).compactMap { n in
        (snapshot.row(n, .vectorpaint) as ExactSceneVectorPaint?).map { ($0.site - row.site, $0) }
      })
    for (index, binding) in record.rows.enumerated() {
      guard let value = values[binding.site] else {
        preconditionFailure("a vector row has no instance; publish its static subtree")
      }
      if let node = record.boundShapes[index] {
        if index == view.paints.count { view.paints.append((0, 0, 0)) }
        if binding.what == 3 {
          let wire = stringBytes {
            exact_snapshot_side_text(
              snapshot.raw, SceneTable.vectorpaint.rawValue, UInt64(value.node), $0)
          }
          vector.setPath(node, wire: wire)
        } else {
          let scalar =
            binding.what == 4
            ? value.radius : (binding.what == 5 ? value.stroke_width : value.stroke_opacity)
          vector.setMetric(index, value: CGFloat(scalar))
        }
        continue
      }
      let paint =
        binding.what == 0
        ? (value.fill, value.fill_light, value.fill_dark)
        : binding.what == 1
          ? (value.stroke, value.stroke_light, value.stroke_dark)
          : (value.current, value.light, value.dark)
      if index < view.paints.count, view.paints[index] == paint { continue }
      if index == view.paints.count {
        view.paints.append(paint)
      } else {
        view.paints[index] = paint
      }
      vector.setRow(index, color: paint.0 == 0 ? .label : vectorColour(paint.1, paint.2))
    }
  }
  func runtimeVectorFace(
    _ id: UInt32,
    wire: Data,
    gradTop: UInt32,
    gradBottom: UInt32,
    targets: [ChartScrubTarget],
    title: String?
  ) {
    guard let view = views[id] as? SceneVectorView else { return }
    let overlayKey = SceneVectorView.RuntimeOverlayKey(
      gradTop: gradTop, gradBottom: gradBottom, targets: targets, title: title)
    let wireChanged = view.runtimeWire != wire || view.vector == nil
    let overlayChanged = view.runtimeOverlay != overlayKey
    if wireChanged {
      guard let record = try? VectorRecord.decodeRuntime(wire) else {
        view.resetRecycledVector()
        return
      }
      if let existing = view.vector {
        existing.update(record: record)
      } else {
        let vector = VectorView(record: record)
        vector.frame = view.bounds
        view.addSubview(vector)
        view.vector = vector
      }
      view.site = nil
      view.runtimeWire = wire
    }
    if wireChanged || overlayChanged, let vector = view.vector {
      let top = gradTop == 0 ? nil : vectorColour(gradTop, gradTop)
      let bottom = gradBottom == 0 ? nil : vectorColour(gradBottom, gradBottom)
      vector.configureChartOverlay(
        gradientTop: top, gradientBottom: bottom, targets: targets, title: title)
      view.interactiveScrub = !targets.isEmpty
      view.runtimeOverlay = overlayKey
    }
  }
  func vectorColour(_ light: UInt32, _ dark: UInt32) -> UIColor {
    UIColor { traits in
      let value = traits.userInterfaceStyle == .dark ? dark : light
      return UIColor(
        red: CGFloat(value >> 24 & 255) / 255, green: CGFloat(value >> 16 & 255) / 255,
        blue: CGFloat(value >> 8 & 255) / 255, alpha: CGFloat(value & 255) / 255)
    }
  }
}
#if VECTOR_ACCEPTANCE
  extension SessionView {
    func vectorAccessibilitySeed(_ view: UIView) {
      guard view is SceneVectorView else { return }
      if seeded("vector-name") && view.isAccessibilityElement { view.accessibilityLabel = "Wrong" }
      if seeded("vector-decorative") && !view.isAccessibilityElement {
        view.isAccessibilityElement = true
      }
    }
  }
#endif
