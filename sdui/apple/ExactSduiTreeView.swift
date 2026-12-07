// Profile-split, keyed, 120 Hz native UIKit renderer for `ProjectedScene` (`LLP 1219.002` D2).
// Attached opt-in via `apple/tool/src/build/sdui.rs` (`P9`: 0 B on `hello`).
import ExactVectors
import Foundation
import UIKit

public enum ExactSduiProfile: String {
  case firstParty = "first_party"
  case sandboxed = "sandboxed"
}

public struct ExactSduiIslandHost {
  public let rootView: UIView
  public let slotContainer: UIStackView?

  public init(rootView: UIView, slotContainer: UIStackView? = nil) {
    self.rootView = rootView
    self.slotContainer = slotContainer
  }
}

public struct ExactSduiProjectedIsland: Decodable {
  public let component: String
  public let slot: String
}

public struct ExactSduiProjectedChart: Decodable {
  public let mark: UInt8
  public let seriesIdx: UInt16
}

public struct ExactSduiProjectedAction: Decodable {
  public let kind: String
  public let name: String?
  public let assignments: Int?
  public let emit: String?
}

public struct ExactSduiProjectedNode: Decodable {
  public let nodeIdx: UInt16
  public let parentIdx: UInt16?
  public let slot: UInt32
  public let tag: String
  public let style: UInt32?
  public let text: String?
  public let label: String?
  public let value: String?
  public let numberValue: Double?
  public let boolValue: Bool?
  public let placeholder: String?
  public let ariaLabel: String?
  public let boundCell: UInt16?
  public let min: Double?
  public let max: Double?
  public let step: Double?
  public let island: ExactSduiProjectedIsland?
  public let chart: ExactSduiProjectedChart?
  public let chartIndex: UInt32?
  public let action: ExactSduiProjectedAction?
}

public struct ExactSduiProjectedScene: Decodable {
  public let arenaId: UInt32
  public let profile: String
  public let skeletonId: String
  public let revision: UInt32
  public let nodes: [ExactSduiProjectedNode]
}

private final class ChartHostView: UIView {
  var vectorView: VectorView?
  let scrubLabel = UILabel()

  override init(frame: CGRect) {
    super.init(frame: frame)
    layer.cornerRadius = 10
    backgroundColor = .tertiarySystemBackground
    clipsToBounds = true
    scrubLabel.font = .monospacedSystemFont(ofSize: 11, weight: .regular)
    scrubLabel.textColor = .secondaryLabel
    scrubLabel.text = "Drag chart to scrub (120 Hz, 0 engine wakes)"
    scrubLabel.translatesAutoresizingMaskIntoConstraints = false
    addSubview(scrubLabel)
    NSLayoutConstraint.activate([
      heightAnchor.constraint(equalToConstant: 224),
      scrubLabel.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 8),
      scrubLabel.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -8),
      scrubLabel.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -4),
    ])
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) { fatalError() }

  func apply(record: VectorRecord) {
    if let existing = vectorView {
      existing.update(record: record)
      return
    }
    let vv = VectorView(record: record)
    vv.translatesAutoresizingMaskIntoConstraints = false
    vv.onScrub = { [weak self] target in
      if let target {
        self?.scrubLabel.text = "Scrubbing \(target.label) (0 engine wakes)"
      }
    }
    insertSubview(vv, belowSubview: scrubLabel)
    NSLayoutConstraint.activate([
      vv.topAnchor.constraint(equalTo: topAnchor, constant: 4),
      vv.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 4),
      vv.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -4),
      vv.bottomAnchor.constraint(equalTo: scrubLabel.topAnchor, constant: -4),
    ])
    vectorView = vv
  }
}

private final class LeafVectorOverlayView: UIView {
  private struct TextRun {
    let x: CGFloat
    let y: CGFloat
    let width: CGFloat
    let height: CGFloat
    let fontSizePt: CGFloat
    let bold: Bool
    let centered: Bool
    let text: String
  }

  private var vectorView: VectorView?
  private var runLabels: [UILabel] = []
  private var runs: [TextRun] = []
  private let fallbackLabel = UILabel()
  private var sceneSize = CGSize(width: 240, height: 64)
  private var heightConstraint: NSLayoutConstraint?

  override init(frame: CGRect) {
    super.init(frame: frame)
    layer.cornerRadius = 10
    backgroundColor = .secondarySystemBackground
    clipsToBounds = true
    fallbackLabel.numberOfLines = 0
    fallbackLabel.font = .monospacedSystemFont(ofSize: 13, weight: .regular)
    fallbackLabel.textColor = .secondaryLabel
    fallbackLabel.translatesAutoresizingMaskIntoConstraints = false
    fallbackLabel.isHidden = true
    addSubview(fallbackLabel)
    let hc = heightAnchor.constraint(equalToConstant: 72)
    hc.priority = .defaultHigh
    heightConstraint = hc
    NSLayoutConstraint.activate([
      hc,
      fallbackLabel.topAnchor.constraint(equalTo: topAnchor, constant: 8),
      fallbackLabel.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 10),
      fallbackLabel.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -10),
      fallbackLabel.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -8),
    ])
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) { fatalError() }

  func applyFallback(_ text: String) {
    vectorView?.isHidden = true
    for lbl in runLabels { lbl.removeFromSuperview() }
    runLabels.removeAll()
    runs.removeAll()
    fallbackLabel.isHidden = false
    if fallbackLabel.text != text { fallbackLabel.text = text }
    heightConstraint?.constant = 48
  }

  @discardableResult
  func apply(sdv1 data: Data) -> Bool {
    let bytes = [UInt8](data)
    guard bytes.count >= 18, bytes.count <= 65_536 else { return false }
    guard bytes[0] == 0x53, bytes[1] == 0x44, bytes[2] == 0x56, bytes[3] == 0x31 else {
      return false
    }
    var off = 4
    func rdF32() -> CGFloat? {
      guard off + 4 <= bytes.count else { return nil }
      let bits =
        UInt32(bytes[off])
        | (UInt32(bytes[off + 1]) << 8)
        | (UInt32(bytes[off + 2]) << 16)
        | (UInt32(bytes[off + 3]) << 24)
      off += 4
      let f = Float(bitPattern: bits)
      return f.isFinite ? CGFloat(f) : nil
    }
    func rdU16() -> Int? {
      guard off + 2 <= bytes.count else { return nil }
      let v = Int(bytes[off]) | (Int(bytes[off + 1]) << 8)
      off += 2
      return v
    }
    func rdU32() -> Int? {
      guard off + 4 <= bytes.count else { return nil }
      let v =
        UInt32(bytes[off])
        | (UInt32(bytes[off + 1]) << 8)
        | (UInt32(bytes[off + 2]) << 16)
        | (UInt32(bytes[off + 3]) << 24)
      off += 4
      return Int(v)
    }
    guard let w = rdF32(), let h = rdF32(), w > 0, h > 0, let vecLen = rdU32(),
      off + vecLen + 2 <= bytes.count
    else { return false }
    let vecData = Data(bytes[off..<(off + vecLen)])
    off += vecLen
    guard let record = try? VectorRecord.decodeRuntime(vecData) else { return false }
    guard let runCount = rdU16(), runCount <= 512 else { return false }
    var parsed: [TextRun] = []
    parsed.reserveCapacity(runCount)
    for _ in 0..<runCount {
      guard let rx = rdF32(), let ry = rdF32(), let rw = rdF32(), let rh = rdF32(),
        let fs = rdF32(), rw >= 0, rh >= 0, fs > 0, off < bytes.count
      else { return false }
      let flags = bytes[off]
      off += 1
      guard let tlen = rdU16(), off + tlen <= bytes.count else { return false }
      guard let txt = String(bytes: bytes[off..<(off + tlen)], encoding: .utf8) else {
        return false
      }
      off += tlen
      parsed.append(
        TextRun(
          x: rx, y: ry, width: rw, height: rh, fontSizePt: fs,
          bold: (flags & 1) != 0, centered: (flags & 2) != 0, text: txt
        ))
    }
    guard off == bytes.count else { return false }

    fallbackLabel.isHidden = true
    sceneSize = CGSize(width: w, height: h)
    runs = parsed
    if let existing = vectorView {
      existing.isHidden = false
      existing.update(record: record)
    } else {
      let vv = VectorView(record: record)
      vv.backgroundColor = .clear
      insertSubview(vv, at: 0)
      vectorView = vv
    }
    while runLabels.count > parsed.count {
      runLabels.removeLast().removeFromSuperview()
    }
    while runLabels.count < parsed.count {
      let lbl = UILabel()
      lbl.textColor = .label
      lbl.adjustsFontSizeToFitWidth = true
      lbl.minimumScaleFactor = 0.65
      addSubview(lbl)
      runLabels.append(lbl)
    }
    for (i, r) in parsed.enumerated() {
      let lbl = runLabels[i]
      lbl.text = r.text
      lbl.textAlignment = r.centered ? .center : .left
      lbl.font = UIFont.systemFont(
        ofSize: r.fontSizePt, weight: r.bold ? .semibold : .regular)
    }
    let availW = bounds.width > 1 ? bounds.width : 340
    let scale = min(1.0, availW / max(w, 1))
    heightConstraint?.constant = max(48, min(360, ceil(h * scale) + 12))
    setNeedsLayout()
    return true
  }

  override func layoutSubviews() {
    super.layoutSubviews()
    guard !runs.isEmpty || (vectorView?.isHidden == false) else { return }
    let pad: CGFloat = 6
    let availW = max(bounds.width - pad * 2, 1)
    let availH = max(bounds.height - pad * 2, 1)
    let scale = min(1.0, min(availW / max(sceneSize.width, 1), availH / max(sceneSize.height, 1)))
    let drawW = sceneSize.width * scale
    let drawH = sceneSize.height * scale
    let ox = pad + max(0, (availW - drawW) * 0.5)
    let oy = pad + max(0, (availH - drawH) * 0.5)
    vectorView?.frame = CGRect(x: ox, y: oy, width: drawW, height: drawH)
    for (i, r) in runs.enumerated() where i < runLabels.count {
      let lbl = runLabels[i]
      let rw = max(r.width * scale, 8)
      let rh = max(r.height * scale, r.fontSizePt * scale)
      lbl.font = UIFont.systemFont(
        ofSize: max(8, r.fontSizePt * scale), weight: r.bold ? .semibold : .regular)
      lbl.frame = CGRect(x: ox + r.x * scale, y: oy + r.y * scale, width: rw, height: rh)
    }
  }
}

private final class SwitchRowView: UIStackView {
  let titleLabel = UILabel()
  let toggle = UISwitch()

  override init(frame: CGRect) {
    super.init(frame: frame)
    axis = .horizontal
    alignment = .center
    spacing = 8
    titleLabel.numberOfLines = 0
    titleLabel.font = .preferredFont(forTextStyle: .body)
    addArrangedSubview(titleLabel)
    addArrangedSubview(toggle)
  }

  @available(*, unavailable)
  required init(coder: NSCoder) { fatalError() }
}

private final class KpiCardView: UIStackView {
  let titleLabel = UILabel()
  let valueLabel = UILabel()

  override init(frame: CGRect) {
    super.init(frame: frame)
    axis = .vertical
    spacing = 2
    isLayoutMarginsRelativeArrangement = true
    directionalLayoutMargins = NSDirectionalEdgeInsets(top: 8, leading: 10, bottom: 8, trailing: 10)
    layer.cornerRadius = 10
    titleLabel.font = .preferredFont(forTextStyle: .caption1)
    titleLabel.textColor = .secondaryLabel
    titleLabel.numberOfLines = 0
    valueLabel.font = .monospacedDigitSystemFont(ofSize: 22, weight: .bold)
    valueLabel.numberOfLines = 0
    addArrangedSubview(titleLabel)
    addArrangedSubview(valueLabel)
  }

  @available(*, unavailable)
  required init(coder: NSCoder) { fatalError() }
}

/// Reusable, profile-split, keyed UIKit renderer for Exact SDUI `ProjectedScene` trees.
public final class ExactSduiTreeView: UIView {
  public static let maxNodesSandboxed = 512
  public static let maxNodesFirstParty = 4096
  public static let maxNodes = 512
  public static let maxDepthSandboxed = 16
  public static let maxDepthFirstParty = 32

  private struct ChildKey: Equatable {
    let id: UInt16
    let tag: String
  }

  public let profile: ExactSduiProfile
  public let arenaId: UInt32
  private weak var bridge: ExactSduiSessionBridge?

  public var onServerAction: ((String, UIButton) -> Void)?
  public var onWidgetEvent: ((String, String) -> Void)?
  public var onOpenArtifact: ((UInt16) -> Void)?
  public var onSceneUpdated: ((ExactSduiProjectedScene) -> Void)?

  private let outerStack = UIStackView()
  private let errorBanner = UILabel()
  private let rootStack = UIStackView()
  private var viewsByNode: [UInt16: UIView] = [:]
  private var tagsByNode: [UInt16: String] = [:]
  private var childOrderByParent: [Int: [ChildKey]] = [:]
  private var islandBuilders: [String: () -> ExactSduiIslandHost] = [:]
  private var islandInstances: [String: ExactSduiIslandHost] = [:]
  private var buttonHandlers: [UInt16: (UIButton) -> Void] = [:]
  private var sliderHandlers: [UInt16: (Float) -> Void] = [:]
  private var switchHandlers: [UInt16: (Bool) -> Void] = [:]
  private var inputHandlers: [UInt16: (String) -> Void] = [:]
  private var currentSkeletonId: String = ""
  private var lastRevision: UInt32 = 0

  private var profileMaxNodes: Int {
    profile == .sandboxed ? Self.maxNodesSandboxed : Self.maxNodesFirstParty
  }

  public init(profile: ExactSduiProfile, bridge: ExactSduiSessionBridge, arenaId: UInt32) {
    self.profile = profile
    self.bridge = bridge
    self.arenaId = arenaId
    super.init(frame: .zero)
    outerStack.axis = .vertical
    outerStack.spacing = 8
    outerStack.translatesAutoresizingMaskIntoConstraints = false

    errorBanner.numberOfLines = 0
    errorBanner.font = .preferredFont(forTextStyle: .footnote)
    errorBanner.textColor = .systemRed
    errorBanner.isHidden = true

    rootStack.axis = .vertical
    rootStack.spacing = 10

    outerStack.addArrangedSubview(errorBanner)
    outerStack.addArrangedSubview(rootStack)
    addSubview(outerStack)
    NSLayoutConstraint.activate([
      outerStack.topAnchor.constraint(equalTo: topAnchor),
      outerStack.leadingAnchor.constraint(equalTo: leadingAnchor),
      outerStack.trailingAnchor.constraint(equalTo: trailingAnchor),
      outerStack.bottomAnchor.constraint(equalTo: bottomAnchor),
    ])
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) { fatalError("init(coder:) is unsupported") }

  public var skeletonId: String { currentSkeletonId }

  /// Register a persistent native Client Island builder for `.firstParty` scenes.
  public func registerIsland(
    component: String,
    slot: String,
    builder: @escaping () -> ExactSduiIslandHost
  ) {
    guard profile == .firstParty else { return }
    islandBuilders["\(component):\(slot)"] = builder
  }

  /// Pull the latest compact binary `PRJ1` full/delta projection for `arenaId` (`LLP 1220.000` D1).
  @discardableResult
  public func refreshFromBridge() -> Bool {
    guard let bridge else { return false }
    let since = currentSkeletonId.isEmpty ? 0 : lastRevision
    if let bin = bridge.copyArenaProjectedSceneBin(arenaId: arenaId, sinceRevision: since) {
      return render(projectedSceneBin: bin)
    }
    guard let data = bridge.copyArenaProjectedSceneJson(arenaId: arenaId) else {
      return false
    }
    return render(projectedSceneJson: data)
  }

  /// Decode and reconcile a compact binary `PRJ1` payload (`Full` or `Delta`, zero JSON parsing).
  @discardableResult
  public func render(projectedSceneBin data: Data) -> Bool {
    guard let (isDelta, scene) = Self.decodePrj1(data) else {
      showFallback("Malformed PRJ1 binary scene payload refused.")
      return false
    }
    if isDelta {
      return applyDelta(scene: scene)
    }
    return render(scene: scene)
  }

  /// Decode, validate against profile & structural ceilings, and reconcile `projectedSceneJson` in place.
  @discardableResult
  public func render(projectedSceneJson data: Data) -> Bool {
    guard let scene = try? JSONDecoder().decode(ExactSduiProjectedScene.self, from: data) else {
      showFallback("Malformed SDUI scene payload refused.")
      return false
    }
    return render(scene: scene)
  }

  private func applyDelta(scene: ExactSduiProjectedScene) -> Bool {
    guard scene.profile == profile.rawValue else {
      showFallback("Profile mismatch refused: expected \(profile.rawValue), got \(scene.profile).")
      return false
    }
    guard scene.nodes.count <= profileMaxNodes else {
      showFallback("Node budget exceeded (\(scene.nodes.count) > \(profileMaxNodes)).")
      return false
    }
    guard !currentSkeletonId.isEmpty, scene.skeletonId == currentSkeletonId else {
      lastRevision = 0
      if let bridge,
        let full = bridge.copyArenaProjectedSceneBin(arenaId: arenaId, sinceRevision: 0)
      {
        return render(projectedSceneBin: full)
      }
      return false
    }
    for node in scene.nodes {
      if profile == .sandboxed {
        if node.action?.kind == "server" || node.island != nil || node.tag == "component-island" {
          showFallback("Sandboxed widget attempted privileged FirstParty construct (\(node.tag)).")
          return false
        }
      }
      guard let view = viewsByNode[node.nodeIdx], tagsByNode[node.nodeIdx] == node.tag else {
        lastRevision = 0
        if let bridge,
          let full = bridge.copyArenaProjectedSceneBin(arenaId: arenaId, sinceRevision: 0)
        {
          return render(projectedSceneBin: full)
        }
        return false
      }
      updateView(view, with: node)
    }
    lastRevision = scene.revision
    onSceneUpdated?(scene)
    return true
  }

  @discardableResult
  public func render(scene: ExactSduiProjectedScene) -> Bool {
    if let reason = validate(scene: scene) {
      showFallback(reason)
      return false
    }
    currentSkeletonId = scene.skeletonId
    lastRevision = scene.revision

    let liveIds = Set(scene.nodes.map(\.nodeIdx))
    for oldId in Array(viewsByNode.keys) where !liveIds.contains(oldId) {
      if let v = viewsByNode.removeValue(forKey: oldId) {
        v.removeFromSuperview()
      }
      tagsByNode.removeValue(forKey: oldId)
      childOrderByParent.removeValue(forKey: Int(oldId))
      buttonHandlers.removeValue(forKey: oldId)
      sliderHandlers.removeValue(forKey: oldId)
      switchHandlers.removeValue(forKey: oldId)
      inputHandlers.removeValue(forKey: oldId)
    }

    var childrenByParent: [Int: [ChildKey]] = [:]
    for node in scene.nodes {
      let view = obtainView(for: node)
      updateView(view, with: node)
      let pKey = node.parentIdx.map { Int($0) } ?? -1
      childrenByParent[pKey, default: []].append(
        ChildKey(id: node.nodeIdx, tag: viewKey(for: node)))
    }

    reconcileChildren(parentKey: -1, container: rootStack, children: childrenByParent[-1] ?? [])
    for node in scene.nodes {
      let kids = childrenByParent[Int(node.nodeIdx)] ?? []
      if let container = childContainer(for: node) {
        reconcileChildren(parentKey: Int(node.nodeIdx), container: container, children: kids)
      }
    }
    onSceneUpdated?(scene)
    return true
  }

  private func validate(scene: ExactSduiProjectedScene) -> String? {
    guard scene.profile == profile.rawValue else {
      return "Profile mismatch refused: expected \(profile.rawValue), got \(scene.profile)."
    }
    guard scene.nodes.count <= profileMaxNodes else {
      return "Node budget exceeded (\(scene.nodes.count) > \(profileMaxNodes))."
    }
    let maxDepth = profile == .sandboxed ? Self.maxDepthSandboxed : Self.maxDepthFirstParty
    var byIdx: [UInt16: ExactSduiProjectedNode] = [:]
    for n in scene.nodes {
      if profile == .sandboxed {
        if n.action?.kind == "server" || n.island != nil || n.tag == "component-island" {
          return "Sandboxed widget attempted privileged FirstParty construct (\(n.tag))."
        }
      }
      byIdx[n.nodeIdx] = n
    }
    for n in scene.nodes {
      var depth = 0
      var cur = n.parentIdx
      var visited = Set<UInt16>([n.nodeIdx])
      while let p = cur {
        depth += 1
        if depth > maxDepth || !visited.insert(p).inserted {
          return "Tree depth/cycle limit exceeded (max \(maxDepth))."
        }
        cur = byIdx[p]?.parentIdx
      }
    }
    return nil
  }

  private func showErrorBanner(_ message: String) {
    errorBanner.text = message
    errorBanner.isHidden = false
  }

  private func clearErrorBanner() {
    if !errorBanner.isHidden {
      errorBanner.text = nil
      errorBanner.isHidden = true
    }
  }

  private func handleBridgeError(_ rc: Int32, context: String) {
    if rc == ExactSduiSessionBridge.errQuarantined {
      showFallback("Widget quarantined after repeated faults (rc=\(rc)).")
      return
    }
    showErrorBanner("\(context) (rc=\(rc)).")
    refreshFromBridge()
  }

  private func showFallback(_ message: String) {
    lastRevision = 0
    clearErrorBanner()
    for sub in rootStack.arrangedSubviews {
      rootStack.removeArrangedSubview(sub)
      sub.removeFromSuperview()
    }
    viewsByNode.removeAll()
    tagsByNode.removeAll()
    childOrderByParent.removeAll()
    let lbl = UILabel()
    lbl.numberOfLines = 0
    lbl.font = .preferredFont(forTextStyle: .footnote)
    lbl.textColor = .systemRed
    lbl.text = message
    rootStack.addArrangedSubview(lbl)
  }

  /// Only explicit wire containers (`column`, `row`, `card`, `grid`) and `component-island`
  /// slots accept projected children; compound leaf `UIStackView` subclasses (`SwitchRowView`,
  /// `KpiCardView`) must never be stripped by child reconciliation (`LLP 1222.002` D1).
  private func childContainer(for node: ExactSduiProjectedNode) -> UIStackView? {
    if node.tag == "component-island", let isl = node.island {
      return islandInstances["\(isl.component):\(isl.slot)"]?.slotContainer
    }
    switch node.tag {
    case "column", "row", "card", "grid":
      return viewsByNode[node.nodeIdx] as? UIStackView
    default:
      return nil
    }
  }

  private func reconcileChildren(parentKey: Int, container: UIStackView, children: [ChildKey]) {
    if childOrderByParent[parentKey] == children {
      return
    }
    childOrderByParent[parentKey] = children
    for sub in container.arrangedSubviews {
      container.removeArrangedSubview(sub)
      sub.removeFromSuperview()
    }
    for child in children {
      if let v = viewsByNode[child.id] {
        container.addArrangedSubview(v)
      }
    }
  }

  private func viewKey(for node: ExactSduiProjectedNode) -> String {
    if node.tag == "component-island", let isl = node.island {
      return "component-island:\(isl.component):\(isl.slot)"
    }
    return node.tag
  }

  private func obtainView(for node: ExactSduiProjectedNode) -> UIView {
    let vKey = viewKey(for: node)
    if let existing = viewsByNode[node.nodeIdx], tagsByNode[node.nodeIdx] == vKey {
      return existing
    }
    if let old = viewsByNode.removeValue(forKey: node.nodeIdx) {
      old.removeFromSuperview()
      // Replacing a view (including container kind swap) must force child reconciliation (`LLP 1222.002` D1).
      childOrderByParent.removeValue(forKey: Int(node.nodeIdx))
    }
    let idx = node.nodeIdx
    let view: UIView
    switch node.tag {
    case "column", "card", "grid":
      let st = UIStackView()
      st.axis = .vertical
      st.spacing = 8
      if node.tag == "card" {
        st.isLayoutMarginsRelativeArrangement = true
        st.directionalLayoutMargins = NSDirectionalEdgeInsets(
          top: 12, leading: 12, bottom: 12, trailing: 12)
        st.backgroundColor = .secondarySystemBackground
        st.layer.cornerRadius = 12
      }
      view = st
    case "row":
      let st = UIStackView()
      st.axis = .horizontal
      st.spacing = 8
      st.distribution = .fillEqually
      view = st
    case "kpi":
      view = KpiCardView()
    case "button":
      var cfg = UIButton.Configuration.tinted()
      cfg.title = node.label ?? node.text ?? "Action"
      let btn = UIButton(
        configuration: cfg,
        primaryAction: UIAction { [weak self] action in
          guard let self, let sender = action.sender as? UIButton else { return }
          self.buttonHandlers[idx]?(sender)
        }
      )
      view = btn
    case "slider":
      let slider = UISlider()
      slider.addAction(
        UIAction { [weak self, weak slider] _ in
          guard let self, let slider else { return }
          self.sliderHandlers[idx]?(slider.value)
        },
        for: .valueChanged
      )
      view = slider
    case "switch":
      let row = SwitchRowView()
      row.toggle.addAction(
        UIAction { [weak self, weak row] _ in
          guard let self, let row else { return }
          self.switchHandlers[idx]?(row.toggle.isOn)
        },
        for: .valueChanged
      )
      view = row
    case "input":
      let tf = UITextField()
      tf.borderStyle = .roundedRect
      tf.addAction(
        UIAction { [weak self, weak tf] _ in
          guard let self, let tf else { return }
          self.inputHandlers[idx]?(tf.text ?? "")
        },
        for: .editingChanged
      )
      view = tf
    case "chart":
      view = ChartHostView()
    case "math", "diagram":
      let leaf = LeafVectorOverlayView()
      leaf.accessibilityIdentifier = "sdui-leaf-\(node.tag)"
      view = leaf
    case "preview-card":
      var cfg = UIButton.Configuration.filled()
      cfg.title = node.label ?? node.text ?? "Open Preview"
      let btn = UIButton(
        configuration: cfg,
        primaryAction: UIAction { [weak self] _ in
          self?.onOpenArtifact?(idx)
        }
      )
      view = btn
    case "component-island":
      if profile == .firstParty, let isl = node.island {
        let key = "\(isl.component):\(isl.slot)"
        if let cached = islandInstances[key] {
          view = cached.rootView
        } else if let builder = islandBuilders[key] {
          let built = builder()
          islandInstances[key] = built
          view = built.rootView
        } else {
          let placeholder = UIStackView()
          placeholder.axis = .vertical
          placeholder.spacing = 6
          view = placeholder
        }
      } else {
        view = UIView()
      }
    default:
      let lbl = UILabel()
      lbl.numberOfLines = 0
      lbl.font = .preferredFont(forTextStyle: .body)
      view = lbl
    }
    viewsByNode[idx] = view
    tagsByNode[idx] = vKey
    return view
  }

  private func updateView(_ view: UIView, with node: ExactSduiProjectedNode) {
    let styleWord = node.style ?? 0
    switch node.tag {
    case "column", "row", "card", "grid":
      if let st = view as? UIStackView {
        applyStylePreset(styleWord, to: st, label: nil)
      }
    case "text", "deferred-slot":
      if let lbl = view as? UILabel {
        let content =
          (node.text?.isEmpty == false ? node.text : nil) ?? node.value ?? node.label ?? ""
        if lbl.text != content { lbl.text = content }
        applyStylePreset(styleWord, to: lbl, label: lbl)
      }
    case "kpi":
      if let kpi = view as? KpiCardView {
        kpi.titleLabel.text = node.label
        kpi.titleLabel.isHidden = (node.label ?? "").isEmpty
        let val = (node.value?.isEmpty == false ? node.value : nil) ?? node.text ?? "—"
        if kpi.valueLabel.text != val { kpi.valueLabel.text = val }
        applyStylePreset(styleWord, to: kpi, label: kpi.valueLabel)
      }
    case "button":
      if let btn = view as? UIButton {
        let title = node.label ?? node.text ?? "Action"
        if btn.configuration?.title != title {
          var cfg = btn.configuration ?? UIButton.Configuration.tinted()
          cfg.title = title
          btn.configuration = cfg
        }
        applyButtonStyle(styleWord, to: btn)
        let idx = node.nodeIdx
        if profile == .firstParty, node.action?.kind == "server" {
          buttonHandlers[idx] = { [weak self] sender in
            guard let self, let bridge = self.bridge else { return }
            let (rc, verified) = bridge.invokeServerAction(
              arenaId: self.arenaId, nodeIndex: UInt32(idx)
            )
            if rc == ExactSduiSessionBridge.ok, let verified {
              self.clearErrorBanner()
              self.onServerAction?(verified.name, sender)
            } else {
              self.handleBridgeError(rc, context: "Server action refused")
            }
          }
        } else if profile == .sandboxed {
          buttonHandlers[idx] = { [weak self] _ in
            guard let self, let bridge = self.bridge else { return }
            let rc = bridge.pressWidgetNode(
              arenaId: self.arenaId, nodeIndex: UInt32(idx), userGesture: true
            )
            if rc == ExactSduiSessionBridge.ok {
              self.clearErrorBanner()
              let (evRc, ev) = bridge.takeWidgetEvent(arenaId: self.arenaId)
              if evRc == ExactSduiSessionBridge.ok, let ev {
                self.onWidgetEvent?(ev.action, ev.payloadJson)
              }
              self.refreshFromBridge()
            } else {
              self.handleBridgeError(rc, context: "Widget action refused")
            }
          }
        }
      }
    case "slider":
      if let slider = view as? UISlider {
        let minV = Float(node.min ?? 0)
        let maxV = Float(node.max ?? 100)
        if slider.minimumValue != minV { slider.minimumValue = minV }
        if slider.maximumValue != maxV { slider.maximumValue = maxV }
        if !slider.isTracking, let num = node.numberValue {
          let target = Float(num)
          if abs(slider.value - target) > 1e-4 { slider.value = target }
        }
        if let cell = node.boundCell, profile == .sandboxed {
          let step = node.step ?? 0
          sliderHandlers[node.nodeIdx] = { [weak self] raw in
            guard let self, let bridge = self.bridge else { return }
            var v = Double(raw)
            if step > 0 { v = (v / step).rounded() * step }
            let rc = bridge.setWidgetNumberCell(arenaId: self.arenaId, cellIndex: cell, value: v)
            if rc == ExactSduiSessionBridge.ok {
              self.clearErrorBanner()
              self.refreshFromBridge()
            } else {
              self.handleBridgeError(rc, context: "Slider update refused")
            }
          }
        }
      }
    case "switch":
      if let row = view as? SwitchRowView {
        row.titleLabel.text = node.label ?? node.text ?? ""
        if let bv = node.boolValue, row.toggle.isOn != bv {
          row.toggle.isOn = bv
        }
        if let cell = node.boundCell, profile == .sandboxed {
          switchHandlers[node.nodeIdx] = { [weak self] on in
            guard let self, let bridge = self.bridge else { return }
            let rc = bridge.setWidgetBoolCell(arenaId: self.arenaId, cellIndex: cell, value: on)
            if rc == ExactSduiSessionBridge.ok {
              self.clearErrorBanner()
              self.refreshFromBridge()
            } else {
              self.handleBridgeError(rc, context: "Switch update refused")
            }
          }
        }
      }
    case "input":
      if let tf = view as? UITextField {
        tf.placeholder = node.placeholder ?? node.label
        let composing = tf.isFirstResponder && tf.markedTextRange != nil
        if !composing, let val = node.value, tf.text != val {
          tf.text = val
        }
        if let cell = node.boundCell, profile == .sandboxed {
          inputHandlers[node.nodeIdx] = { [weak self] txt in
            guard let self, let bridge = self.bridge else { return }
            let rc = bridge.setWidgetStringCell(arenaId: self.arenaId, cellIndex: cell, value: txt)
            if rc == ExactSduiSessionBridge.ok {
              self.clearErrorBanner()
              self.refreshFromBridge()
            } else {
              self.handleBridgeError(rc, context: "Input update refused")
            }
          }
        }
      }
    case "chart":
      if let host = view as? ChartHostView, let bridge {
        let ci = node.chartIndex ?? 0
        if let rec = try? bridge.lowerChartVector(
          arenaId: arenaId, chartIndex: ci, size: CGSize(width: 340, height: 200)
        ) {
          host.apply(record: rec)
        }
      }
    case "math", "diagram":
      if let leaf = view as? LeafVectorOverlayView {
        if let bridge,
          let sdv1 = bridge.copyArenaLeafScene(
            arenaId: arenaId, nodeIndex: UInt32(node.nodeIdx), fontSizePt: 17.0
          ),
          leaf.apply(sdv1: sdv1)
        {
          // Rendered natively via ExactVectors + positioned UILabels (`SDV1`).
        } else {
          let fallback =
            (node.text?.isEmpty == false ? node.text : nil)
            ?? (node.label?.isEmpty == false ? node.label : nil)
            ?? "[\(node.tag)]"
          leaf.applyFallback(fallback)
        }
      }
    default:
      break
    }
    if let aria = node.ariaLabel, !aria.isEmpty {
      view.accessibilityLabel = aria
    }
  }

  private func applyButtonStyle(_ word: UInt32, to btn: UIButton) {
    let surface = word & 0xF
    let tone = (word >> 4) & 0xF
    var cfg = btn.configuration ?? UIButton.Configuration.tinted()
    if surface == 3 {
      cfg.baseBackgroundColor = UIColor.systemBlue.withAlphaComponent(0.16)
      cfg.baseForegroundColor = .systemBlue
    } else if surface == 4 {
      cfg.baseBackgroundColor = UIColor.systemRed.withAlphaComponent(0.16)
      cfg.baseForegroundColor = .systemRed
    } else if surface == 5 {
      cfg.baseBackgroundColor = UIColor.systemGreen.withAlphaComponent(0.16)
      cfg.baseForegroundColor = .systemGreen
    }
    if tone == 2 {
      cfg.baseForegroundColor = .systemBlue
    } else if tone == 3 {
      cfg.baseForegroundColor = .systemGreen
    } else if tone == 5 {
      cfg.baseForegroundColor = .systemRed
    }
    btn.configuration = cfg
  }

  private func applyStylePreset(_ word: UInt32, to view: UIView, label: UILabel?) {
    guard word != 0 else { return }
    let surface = word & 0xF
    let tone = (word >> 4) & 0xF
    let emphasis = (word >> 8) & 0xF
    let padding = (word >> 12) & 0xF
    let gap = (word >> 16) & 0xF
    let align = (word >> 20) & 0xF
    let spaces: [CGFloat] = [0, 4, 8, 12, 16, 24]

    switch surface {
    case 1:
      view.backgroundColor = .secondarySystemBackground
      view.layer.cornerRadius = 12
    case 2:
      view.backgroundColor = .tertiarySystemFill
      view.layer.cornerRadius = 10
    case 3:
      view.backgroundColor = UIColor.systemBlue.withAlphaComponent(0.12)
      view.layer.cornerRadius = 10
    case 4:
      view.backgroundColor = UIColor.systemRed.withAlphaComponent(0.12)
      view.layer.cornerRadius = 10
    case 5:
      view.backgroundColor = UIColor.systemGreen.withAlphaComponent(0.12)
      view.layer.cornerRadius = 10
    case 6:
      view.backgroundColor = .clear
      view.layer.cornerRadius = 10
      view.layer.borderWidth = 1
      view.layer.borderColor = UIColor.separator.cgColor
    case 7:
      view.backgroundColor = .secondarySystemBackground
      view.layer.cornerRadius = 12
      view.layer.shadowOpacity = 0.08
      view.layer.shadowRadius = 6
      view.layer.shadowOffset = CGSize(width: 0, height: 2)
    default:
      break
    }

    if let stack = view as? UIStackView {
      if padding > 0 && Int(padding) < spaces.count {
        let p = spaces[Int(padding)]
        stack.isLayoutMarginsRelativeArrangement = true
        stack.directionalLayoutMargins = NSDirectionalEdgeInsets(
          top: p, leading: p, bottom: p, trailing: p
        )
      }
      if gap > 0 && Int(gap) < spaces.count {
        stack.spacing = spaces[Int(gap)]
      }
      switch align {
      case 1: stack.alignment = .leading
      case 2: stack.alignment = .center
      case 3: stack.alignment = .trailing
      default: stack.alignment = .fill
      }
    }

    if let lbl = label {
      switch tone {
      case 1: lbl.textColor = .secondaryLabel
      case 2: lbl.textColor = .systemBlue
      case 3: lbl.textColor = .systemGreen
      case 4: lbl.textColor = .systemOrange
      case 5: lbl.textColor = .systemRed
      case 6: lbl.textColor = .white
      default: lbl.textColor = .label
      }
      switch emphasis {
      case 1: lbl.font = .preferredFont(forTextStyle: .title3)
      case 2: lbl.font = .preferredFont(forTextStyle: .headline)
      case 3: lbl.font = .preferredFont(forTextStyle: .caption1)
      case 4: lbl.font = .monospacedDigitSystemFont(ofSize: 22, weight: .bold)
      case 5: lbl.font = .monospacedSystemFont(ofSize: 13, weight: .medium)
      case 6: lbl.font = .systemFont(ofSize: 15, weight: .semibold)
      default: lbl.font = .preferredFont(forTextStyle: .body)
      }
    }
  }

  /// Zero-JSON little-endian `PRJ1` binary projection decoder (`LLP 1220.000` D1).
  public static func decodePrj1(_ data: Data) -> (Bool, ExactSduiProjectedScene)? {
    let bytes = [UInt8](data)
    guard bytes.count >= 25,
      bytes[0] == 0x50, bytes[1] == 0x52, bytes[2] == 0x4A, bytes[3] == 0x31,
      bytes[4] == 1
    else { return nil }
    let isDelta: Bool
    switch bytes[5] {
    case 1: isDelta = false
    case 2: isDelta = true
    default: return nil
    }
    let profileStr: String
    switch bytes[6] {
    case 1: profileStr = "first_party"
    case 2: profileStr = "sandboxed"
    default: return nil
    }
    var cur = 7
    func u8() -> UInt8? {
      guard cur < bytes.count else { return nil }
      defer { cur += 1 }
      return bytes[cur]
    }
    func u16() -> UInt16? {
      guard cur + 2 <= bytes.count else { return nil }
      let v = UInt16(bytes[cur]) | (UInt16(bytes[cur + 1]) << 8)
      cur += 2
      return v
    }
    func u32() -> UInt32? {
      guard cur + 4 <= bytes.count else { return nil }
      let v =
        UInt32(bytes[cur])
        | (UInt32(bytes[cur + 1]) << 8)
        | (UInt32(bytes[cur + 2]) << 16)
        | (UInt32(bytes[cur + 3]) << 24)
      cur += 4
      return v
    }
    func u64() -> UInt64? {
      guard let lo = u32(), let hi = u32() else { return nil }
      return UInt64(lo) | (UInt64(hi) << 32)
    }
    func f64() -> Double? {
      guard let bits = u64() else { return nil }
      return Double(bitPattern: bits)
    }
    func str() -> String? {
      guard let len = u16() else { return nil }
      let n = Int(len)
      guard cur + n <= bytes.count else { return nil }
      let s = String(bytes: bytes[cur..<(cur + n)], encoding: .utf8)
      cur += n
      return s
    }
    func tagName(_ kind: UInt8) -> String? {
      switch kind {
      case 0: return "column"
      case 1: return "row"
      case 2: return "card"
      case 3: return "grid"
      case 4: return "text"
      case 5: return "kpi"
      case 6: return "button"
      case 7: return "slider"
      case 8: return "switch"
      case 9: return "input"
      case 10, 11, 12, 13: return nil
      case 14: return "chart"
      case 15: return "math"
      case 16: return "diagram"
      case 17: return "preview-card"
      case 128: return "component-island"
      case 129: return "deferred-slot"
      default: return nil
      }
    }

    let decodeMaxNodes =
      profileStr == "sandboxed" ? Self.maxNodesSandboxed : Self.maxNodesFirstParty
    guard let arenaId = u32(),
      let skelId = u64(),
      let revision = u32(),
      let count = u16(),
      Int(count) <= decodeMaxNodes
    else { return nil }

    var nodes: [ExactSduiProjectedNode] = []
    nodes.reserveCapacity(Int(count))
    for _ in 0..<Int(count) {
      guard let nodeIdx = u16(),
        let rawParent = u16(),
        let slot = u32(),
        let kindTag = u8(),
        let tag = tagName(kindTag),
        let styleWord = u32(),
        let flags = u32()
      else { return nil }
      guard (flags & ~UInt32((1 << 13) - 1)) == 0 else { return nil }
      let parentIdx: UInt16? = rawParent == UInt16.max ? nil : rawParent
      let text: String?
      if (flags & (1 << 0)) != 0 {
        guard let v = str() else { return nil }
        text = v
      } else {
        text = nil
      }
      let label: String?
      if (flags & (1 << 1)) != 0 {
        guard let v = str() else { return nil }
        label = v
      } else {
        label = nil
      }
      let value: String?
      if (flags & (1 << 2)) != 0 {
        guard let v = str() else { return nil }
        value = v
      } else {
        value = nil
      }
      let numberValue: Double?
      if (flags & (1 << 3)) != 0 {
        guard let v = f64() else { return nil }
        numberValue = v
      } else {
        numberValue = nil
      }
      let boolValue: Bool?
      if (flags & (1 << 4)) != 0 {
        guard let v = u8() else { return nil }
        boolValue = v != 0
      } else {
        boolValue = nil
      }
      let placeholder: String?
      if (flags & (1 << 5)) != 0 {
        guard let v = str() else { return nil }
        placeholder = v
      } else {
        placeholder = nil
      }
      let ariaLabel: String?
      if (flags & (1 << 6)) != 0 {
        guard let v = str() else { return nil }
        ariaLabel = v
      } else {
        ariaLabel = nil
      }
      let boundCell: UInt16?
      if (flags & (1 << 7)) != 0 {
        guard let v = u16() else { return nil }
        boundCell = v
      } else {
        boundCell = nil
      }
      let minV: Double?
      let maxV: Double?
      let stepV: Double?
      if (flags & (1 << 8)) != 0 {
        guard let a = f64(), let b = f64(), let c = f64() else { return nil }
        minV = a
        maxV = b
        stepV = c
      } else {
        minV = nil
        maxV = nil
        stepV = nil
      }
      let island: ExactSduiProjectedIsland?
      if (flags & (1 << 9)) != 0 {
        guard let comp = str(), let islSlot = str() else { return nil }
        island = ExactSduiProjectedIsland(component: comp, slot: islSlot)
      } else {
        island = nil
      }
      let chart: ExactSduiProjectedChart?
      let chartIndex: UInt32?
      if (flags & (1 << 10)) != 0 {
        guard let mark = u8(), let seriesIdx = u16(), let cidx = u32() else { return nil }
        chart = ExactSduiProjectedChart(mark: mark, seriesIdx: seriesIdx)
        chartIndex = cidx
      } else {
        chart = nil
        chartIndex = nil
      }
      let action: ExactSduiProjectedAction?
      if (flags & (1 << 11)) != 0 {
        guard let assigns = u16(), let emitStr = str() else { return nil }
        action = ExactSduiProjectedAction(
          kind: "local",
          name: nil,
          assignments: Int(assigns),
          emit: emitStr.isEmpty ? nil : emitStr
        )
      } else if (flags & (1 << 12)) != 0 {
        guard let name = str() else { return nil }
        action = ExactSduiProjectedAction(kind: "server", name: name, assignments: nil, emit: nil)
      } else {
        action = nil
      }
      nodes.append(
        ExactSduiProjectedNode(
          nodeIdx: nodeIdx,
          parentIdx: parentIdx,
          slot: slot,
          tag: tag,
          style: styleWord == 0 ? nil : styleWord,
          text: text,
          label: label,
          value: value,
          numberValue: numberValue,
          boolValue: boolValue,
          placeholder: placeholder,
          ariaLabel: ariaLabel,
          boundCell: boundCell,
          min: minV,
          max: maxV,
          step: stepV,
          island: island,
          chart: chart,
          chartIndex: chartIndex,
          action: action
        )
      )
    }
    guard cur == bytes.count else { return nil }
    return (
      isDelta,
      ExactSduiProjectedScene(
        arenaId: arenaId,
        profile: profileStr,
        skeletonId: String(skelId),
        revision: revision,
        nodes: nodes
      )
    )
  }
}
