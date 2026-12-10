import AppKit
import QuartzCore

/// Layer-backed box view (`wantsUpdateLayer = true` for uniform backgrounds, borders, and continuous
/// corner radii so AppKit allocates zero backing bitmaps on ordinary boxes; `LLP 1252` D3.4).
class SceneBoxView: NSView {
  let nodeId: UInt32
  var paint: ExactScenePaint?
  var hasAuthoredPaint: Bool = false
  var pointerEventsNone: Bool = false
  var isDisabled: Bool = false
  var isPressable: Bool = false
  var isFocusableNode: Bool = false
  var axRole: NSAccessibility.Role = .group
  var axLabel: String = ""
  var axIdentifier: String = ""
  var axEnabled: Bool = true
  private var lastAxHash: Int = 0
  private var borderLayer: CAShapeLayer?
  private var clipMaskLayer: CAShapeLayer?

  init(nodeId: UInt32, frame: NSRect = .zero) {
    self.nodeId = nodeId
    super.init(frame: frame)
    wantsLayer = true
    layerContentsRedrawPolicy = .onSetNeedsDisplay
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneBoxView programmatically")
  }

  override var isFlipped: Bool { true }
  override var wantsUpdateLayer: Bool { true }
  override var acceptsFirstResponder: Bool { isFocusableNode && !isDisabled }

  override func updateLayer() {
    guard let layer else { return }
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    defer { CATransaction.commit() }
    let dark = effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
    guard hasAuthoredPaint, let p = paint else {
      layer.backgroundColor = nil
      layer.borderWidth = 0
      layer.borderColor = nil
      layer.cornerRadius = 0
      borderLayer?.removeFromSuperlayer()
      borderLayer = nil
      return
    }
    let bg = dark ? p.background_dark : p.background_light
    layer.backgroundColor = (bg & 255) == 0 ? nil : packedNSColor(bg).cgColor

    let uniformRadius =
      p.top_left_x == p.top_right_x && p.top_right_x == p.bottom_right_x
      && p.bottom_right_x == p.bottom_left_x && p.top_left_x == p.top_left_y
      && p.top_right_x == p.top_right_y && p.bottom_right_x == p.bottom_right_y
      && p.bottom_left_x == p.bottom_left_y
    if uniformRadius {
      layer.cornerRadius = CGFloat(p.top_left_x)
      layer.cornerCurve = .continuous
    } else {
      layer.cornerRadius = 0
    }

    let uniformWidth = p.top == p.right && p.right == p.bottom && p.bottom == p.left
    let tl = dark ? p.top_dark : p.top_light
    let rl = dark ? p.right_dark : p.right_light
    let bl = dark ? p.bottom_dark : p.bottom_light
    let ll = dark ? p.left_dark : p.left_light
    let uniformColor = tl == rl && rl == bl && bl == ll

    if uniformWidth && uniformColor && p.top > 0 {
      borderLayer?.removeFromSuperlayer()
      borderLayer = nil
      layer.borderWidth = CGFloat(p.top)
      layer.borderColor = packedNSColor(tl).cgColor
    } else if p.top > 0 || p.right > 0 || p.bottom > 0 || p.left > 0 {
      layer.borderWidth = 0
      layer.borderColor = nil
      let shape = borderLayer ?? CAShapeLayer()
      shape.frame = bounds
      shape.fillColor = nil
      let strokeWidth = max(max(p.top, p.right), max(p.bottom, p.left))
      let strokeRGBA = [tl, rl, bl, ll].first(where: { ($0 & 255) != 0 }) ?? tl
      shape.lineWidth = CGFloat(strokeWidth)
      shape.strokeColor = packedNSColor(strokeRGBA).cgColor
      shape.path = CGPath(
        rect: bounds.insetBy(dx: CGFloat(strokeWidth) / 2, dy: CGFloat(strokeWidth) / 2),
        transform: nil)
      if let scale = window?.backingScaleFactor { shape.contentsScale = scale }
      if shape.superlayer !== layer { layer.addSublayer(shape) }
      borderLayer = shape
    } else {
      layer.borderWidth = 0
      layer.borderColor = nil
      borderLayer?.removeFromSuperlayer()
      borderLayer = nil
    }
  }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    needsDisplay = true
  }

  override func viewDidChangeBackingProperties() {
    super.viewDidChangeBackingProperties()
    if let scale = window?.backingScaleFactor {
      layer?.contentsScale = scale
      borderLayer?.contentsScale = scale
      clipMaskLayer?.contentsScale = scale
    }
  }

  func applyClip(_ clip: ExactSceneClipRect?) {
    guard let layer else { return }
    if let c = clip {
      layer.masksToBounds = true
      let mask = clipMaskLayer ?? CAShapeLayer()
      mask.frame = bounds
      mask.path = CGPath(
        rect: CGRect(
          x: CGFloat(c.x), y: CGFloat(c.y), width: CGFloat(c.width), height: CGFloat(c.height)),
        transform: nil)
      if let scale = window?.backingScaleFactor { mask.contentsScale = scale }
      layer.mask = mask
      clipMaskLayer = mask
    } else if clipMaskLayer != nil {
      layer.mask = nil
      clipMaskLayer = nil
    }
  }

  /// Write-diffed accessibility update to avoid redundant AppKit AX notifications (`LLP 1252` D3).
  func syncAccessibility(
    role: NSAccessibility.Role, label: String, identifier: String, enabled: Bool
  ) {
    var hasher = Hasher()
    hasher.combine(role.rawValue)
    hasher.combine(label)
    hasher.combine(identifier)
    hasher.combine(enabled)
    let h = hasher.finalize()
    if h == lastAxHash { return }
    lastAxHash = h
    axRole = role
    axLabel = label
    axIdentifier = identifier
    axEnabled = enabled
    setAccessibilityRole(role)
    setAccessibilityLabel(label.isEmpty ? nil : label)
    setAccessibilityIdentifier(identifier)
    setAccessibilityEnabled(enabled)
  }

  override func isAccessibilityElement() -> Bool {
    isPressable || axRole == .button || axRole == .checkBox || axRole == .radioButton
      || !axLabel.isEmpty
  }

  override func accessibilityPerformPress() -> Bool {
    guard isPressable && !isDisabled else { return false }
    if let host = enclosingSessionView() {
      return host.performAccessiblePress(nodeId)
    }
    return false
  }

  func enclosingSessionView() -> SessionView? {
    var cur: NSView? = superview
    while let v = cur {
      if let s = v as? SessionView { return s }
      cur = v.superview
    }
    return nil
  }

  override func hitTest(_ point: NSPoint) -> NSView? {
    guard !isHidden, alphaValue > 0.001 else { return nil }
    let local = convert(point, from: superview)
    // CSS `pointer-events: none` skips this view itself while still allowing descendants
    // with `pointer-events: auto` to receive hits (`apps/apple-appearance`).
    if !(layer?.masksToBounds ?? false) || bounds.contains(local) {
      for child in subviews.reversed() {
        if let hit = child.hitTest(local) { return hit }
      }
    }
    guard !pointerEventsNone, bounds.contains(local), isPressable, !isDisabled else { return nil }
    return self
  }
}

/// Interactive pressable control (`Kind::Pressable` / `Kind::Button`). Never installs per-node
/// tracking areas or cursor rects; hover/cursor come from `SessionView`'s single root tracker.
final class SceneControlView: SceneBoxView {
  var onPress: (() -> Void)?
  private var pressed = false

  override init(nodeId: UInt32, frame: NSRect = .zero) {
    super.init(nodeId: nodeId, frame: frame)
    isPressable = true
    isFocusableNode = true
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneControlView programmatically")
  }

  override func mouseDown(with event: NSEvent) {
    guard !isDisabled && !pointerEventsNone else { return }
    enclosingSessionView()?.flushPendingFocusOut()
    pressed = true
    needsDisplay = true
  }

  override func mouseUp(with event: NSEvent) {
    let wasPressed = pressed
    pressed = false
    needsDisplay = true
    guard wasPressed, !isDisabled, !pointerEventsNone else { return }
    let local = convert(event.locationInWindow, from: nil)
    if bounds.contains(local) {
      onPress?()
    }
  }

  override func keyDown(with event: NSEvent) {
    guard !isDisabled else {
      super.keyDown(with: event)
      return
    }
    // Space (49) or Return (36) activates a focused button natively.
    if event.keyCode == 49 || event.keyCode == 36 {
      enclosingSessionView()?.flushPendingFocusOut()
      onPress?()
      return
    }
    super.keyDown(with: event)
  }
}

/// Flipped document view inside `SceneScrollView`.
final class FlippedDocumentView: NSView {
  override var isFlipped: Bool { true }
}

/// Basic flipped `NSScrollView` for Slice 1a (`apps/apple-appearance` and `apps/apple-text`),
/// ready for Slice 1b quiet-band caching and virtualized `RowRecycle`.
final class SceneScrollView: NSScrollView {
  let nodeId: UInt32
  let flippedDoc = FlippedDocumentView(frame: .zero)
  var snapAxis: UInt32 = 0
  var snapOffsets: [CGFloat] = []

  init(nodeId: UInt32, frame: NSRect = .zero) {
    self.nodeId = nodeId
    super.init(frame: frame)
    wantsLayer = true
    drawsBackground = false
    borderType = .noBorder
    hasVerticalScroller = true
    hasHorizontalScroller = true
    autohidesScrollers = true
    scrollerStyle = .overlay
    flippedDoc.wantsLayer = true
    documentView = flippedDoc
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneScrollView programmatically")
  }

  override class var isCompatibleWithResponsiveScrolling: Bool { true }

  func updateExtent(_ size: CGSize) {
    let target = CGSize(
      width: max(bounds.width, size.width), height: max(bounds.height, size.height))
    if flippedDoc.frame.size != target {
      flippedDoc.frame = CGRect(origin: .zero, size: target)
    }
  }
}
