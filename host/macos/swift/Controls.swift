import AppKit
import QuartzCore

/// Layer-backed box view (`wantsUpdateLayer = true` for uniform backgrounds, borders, and continuous
/// corner radii so AppKit allocates zero backing bitmaps on ordinary boxes; `LLP 1252` D3.4).
class SceneBoxView: SceneIdentifiedView {
  var nodeId: UInt32
  var incarnation: UInt64 = 1
  var backgroundTransition = MacBackground()
  var paint: ExactScenePaint?
  var hasAuthoredPaint: Bool = false
  var headerFace = MacHeaderFace()
  var pointerEventsNone: Bool = false
  var isDisabled: Bool = false
  var isPressable: Bool = false
  var isFocusableNode: Bool = false
  var axRole: NSAccessibility.Role = .group
  var axLabel: String = ""
  var axEnabled: Bool = true
  var axHidden: Bool = false
  private var hasAccessibilityState = false
  private var borderLayers: [CALayer] = []
  private var fillLayer: CALayer? {
    willSet {
      if let fillLayer, fillLayer !== newValue {
        backgroundTransition.detach()
        fillLayer.removeFromSuperlayer()
      }
    }
  }
  private var clipMaskLayer: CAShapeLayer?
  private var paintedBounds = CGRect.null
  var isHoveringNode: Bool = false
  var listensHover: Bool = false
  var pointerTarget = MacPointerTarget()
  var listensKey: Bool = false
  var listensContextMenu = false
  var hitSlop: NSEdgeInsets = NSEdgeInsets()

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
  /// Painted pressables in `.fullSizeContentView` titlebars must receive clicks instead of dragging
  /// the window (`Exact2 #4124`).
  override var mouseDownCanMoveWindow: Bool {
    var cur: NSView? = self
    while let box = cur as? SceneBoxView {
      if (box.isPressable || box.pointerTarget.listens) && !box.isDisabled { return false }
      cur = box.superview
    }
    return true
  }

  /// Bypass AppKit's sibling-searching `super.scrollWheel` inside scroll documents (`Exact2 Trap 1`).
  override func scrollWheel(with event: NSEvent) {
    if forwardBoxWheelToScrollOwner(self, event) { return }
    super.scrollWheel(with: event)
  }

  func resetForRecycle(newId: UInt32) {
    NativeGradient.clear(self)
    backgroundTransition.reset()
    nodeId = newId
    incarnation &+= 1
    paint = nil
    hasAuthoredPaint = false
    headerFace = MacHeaderFace()
    pointerEventsNone = false
    isDisabled = false
    isPressable = false
    isFocusableNode = false
    isHoveringNode = false
    listensHover = false
    pointerTarget = MacPointerTarget()
    listensKey = false
    listensContextMenu = false
    hitSlop = NSEdgeInsets()
    syncAccessibility(role: .group, label: "", identifier: "", enabled: true)
    if appearance != nil { appearance = nil }
    removeAppMaterialFromBox(self)
    applyClip(nil)
    clearBorderLayers()
    fillLayer = nil
    paintedBounds = .null
    layer?.mask = nil
    layer?.masksToBounds = false
    layer?.zPosition = 0
    layer?.shadowOpacity = 0
    layer?.shadowPath = nil
    needsDisplay = true
  }

  private func clearBorderLayers() {
    for sub in borderLayers { sub.removeFromSuperlayer() }
    borderLayers.removeAll(keepingCapacity: true)
  }

  private func suppress(_ l: CALayer) {
    l.actions = [
      "position": NSNull(), "bounds": NSNull(), "frame": NSNull(),
      "backgroundColor": NSNull(), "borderColor": NSNull(), "borderWidth": NSNull(),
      "cornerRadius": NSNull(), "path": NSNull(), "fillColor": NSNull(), "strokeColor": NSNull(),
      "mask": NSNull(), "opacity": NSNull(), "zPosition": NSNull(),
    ]
  }

  private static func roundedBoxPath(
    _ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat, _ raw: [(CGFloat, CGFloat)]
  ) -> CGPath {
    let f = min(
      1,
      w / max(0.001, max(raw[0].0 + raw[1].0, raw[3].0 + raw[2].0)),
      h / max(0.001, max(raw[0].1 + raw[3].1, raw[1].1 + raw[2].1)))
    let r = raw.map { ($0.0 * f, $0.1 * f) }
    let m: CGFloat = 1.0 - 0.552284749831
    let x1 = x + w
    let y1 = y + h
    let p = CGMutablePath()
    p.move(to: CGPoint(x: x + r[0].0, y: y))
    p.addLine(to: CGPoint(x: x1 - r[1].0, y: y))
    p.addCurve(
      to: CGPoint(x: x1, y: y + r[1].1),
      control1: CGPoint(x: x1 - r[1].0 * m, y: y),
      control2: CGPoint(x: x1, y: y + r[1].1 * m))
    p.addLine(to: CGPoint(x: x1, y: y1 - r[2].1))
    p.addCurve(
      to: CGPoint(x: x1 - r[2].0, y: y1),
      control1: CGPoint(x: x1, y: y1 - r[2].1 * m),
      control2: CGPoint(x: x1 - r[2].0 * m, y: y1))
    p.addLine(to: CGPoint(x: x + r[3].0, y: y1))
    p.addCurve(
      to: CGPoint(x: x, y: y1 - r[3].1),
      control1: CGPoint(x: x + r[3].0 * m, y: y1),
      control2: CGPoint(x: x, y: y1 - r[3].1 * m))
    p.addLine(to: CGPoint(x: x, y: y + r[0].1))
    p.addCurve(
      to: CGPoint(x: x + r[0].0, y: y),
      control1: CGPoint(x: x, y: y + r[0].1 * m),
      control2: CGPoint(x: x + r[0].0 * m, y: y))
    p.closeSubpath()
    return p
  }

  override func updateLayer() {
    guard let layer else { return }
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    let dark = macViewIsDark(self)
    paintedBounds = bounds
    defer {
      NativeGradient.current(self)?.paint(fillLayer ?? layer, dark: dark)
      backgroundTransition.painted(fillLayer ?? layer)
      CATransaction.commit()
    }
    guard hasAuthoredPaint, let p = paint else {
      layer.backgroundColor = headerFace.ground(dark)
      layer.borderWidth = 0
      layer.borderColor = nil
      layer.cornerRadius = 0
      fillLayer = nil
      clearBorderLayers()
      if clipMaskLayer == nil {
        layer.mask = nil
      }
      return
    }
    let scale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2.0
    let w = bounds.width
    let h = bounds.height
    let bg = dark ? p.background_dark : p.background_light
    let bgColor: CGColor? = (bg & 255) == 0 ? nil : packedNSColor(bg).cgColor

    let widths: [CGFloat] = [
      CGFloat(max(0, p.top)), CGFloat(max(0, p.right)),
      CGFloat(max(0, p.bottom)), CGFloat(max(0, p.left)),
    ]
    let (t, rt, b, l) = (widths[0], widths[1], widths[2], widths[3])
    let radii: [(CGFloat, CGFloat)] = [
      (CGFloat(max(0, p.top_left_x)), CGFloat(max(0, p.top_left_y))),
      (CGFloat(max(0, p.top_right_x)), CGFloat(max(0, p.top_right_y))),
      (CGFloat(max(0, p.bottom_right_x)), CGFloat(max(0, p.bottom_right_y))),
      (CGFloat(max(0, p.bottom_left_x)), CGFloat(max(0, p.bottom_left_y))),
    ]
    let sideRgba: [UInt32] = [
      dark ? p.top_dark : p.top_light,
      dark ? p.right_dark : p.right_light,
      dark ? p.bottom_dark : p.bottom_light,
      dark ? p.left_dark : p.left_light,
    ]
    let anyRadius = radii.contains { $0.0 > 0 || $0.1 > 0 }
    let maxRadius = radii.map { max($0.0, $0.1) }.max() ?? 0
    let uniformCircularRadii = radii.allSatisfy {
      $0.0 == $0.1 && ($0.0 == 0 || $0.0 == maxRadius)
    }
    let allFourSameRadius =
      uniformCircularRadii && radii.allSatisfy { $0.0 == maxRadius }
    let activeSides = widths.indices.filter { widths[$0] > 0 }
    let uniformWidth = t == rt && rt == b && b == l
    let uniformColor =
      activeSides.isEmpty || activeSides.allSatisfy { sideRgba[$0] == sideRgba[activeSides[0]] }
    let clips = layer.masksToBounds || clipMaskLayer != nil

    // Fast path 1: uniform circular corner radius & uniform border (zero extra shape layers).
    if allFourSameRadius && uniformWidth && uniformColor {
      clearBorderLayers()
      let clampedR = min(maxRadius, min(w, h) * 0.5)
      if clampedR > 0 && !clips {
        // Unclipped rounded box: paint fill+border on an underlying `fillLayer` so AppKit's
        // backing layer does not force `masksToBounds = true` on overflowing children (`Trap 20`).
        layer.backgroundColor = nil
        layer.borderWidth = 0
        layer.borderColor = nil
        layer.cornerRadius = 0
        let fill = (fillLayer != nil && !(fillLayer is CAShapeLayer)) ? fillLayer! : CALayer()
        suppress(fill)
        fill.frame = bounds
        fill.backgroundColor = bgColor
        fill.cornerRadius = clampedR
        fill.cornerCurve = .continuous
        fill.borderWidth = t
        fill.borderColor = t > 0 ? packedNSColor(sideRgba[0]).cgColor : nil
        fill.contentsScale = scale
        if fill.superlayer !== layer { layer.insertSublayer(fill, at: 0) }
        fillLayer = fill
      } else {
        fillLayer = nil
        layer.backgroundColor = bgColor
        layer.cornerRadius = clampedR
        layer.cornerCurve = .continuous
        layer.borderWidth = t
        layer.borderColor = t > 0 ? packedNSColor(sideRgba[0]).cgColor : nil
      }
      return
    }

    // General path: per-corner radii and/or per-side border widths/colours (exact CSS border geometry).
    layer.backgroundColor = nil
    layer.borderWidth = 0
    layer.borderColor = nil
    layer.cornerRadius = 0
    clearBorderLayers()

    // Background fill (with exact per-corner rounded path when any radius is nonzero).
    if bgColor != nil || backgroundTransition.active || NativeGradient.current(self) != nil, w > 0,
      h > 0
    {
      if anyRadius {
        let shape = (fillLayer as? CAShapeLayer) ?? CAShapeLayer()
        suppress(shape)
        shape.frame = bounds
        shape.contentsScale = scale
        shape.path = Self.roundedBoxPath(0, 0, w, h, radii)
        shape.fillColor = bgColor
        shape.strokeColor = nil
        if shape.superlayer !== layer { layer.insertSublayer(shape, at: 0) }
        fillLayer = shape
      } else {
        let fill = (fillLayer != nil && !(fillLayer is CAShapeLayer)) ? fillLayer! : CALayer()
        suppress(fill)
        fill.frame = bounds
        fill.backgroundColor = bgColor
        fill.cornerRadius = 0
        fill.borderWidth = 0
        fill.contentsScale = scale
        if fill.superlayer !== layer { layer.insertSublayer(fill, at: 0) }
        fillLayer = fill
      }
    } else {
      fillLayer = nil
    }

    guard !activeSides.isEmpty, w > 0, h > 0 else { return }

    // Fast path 2: square per-side borders (e.g. `border-bottom: 1px solid #e5e5ea`, dividers, tabs).
    if !anyRadius {
      let topH = min(t, max(0, h - b))
      let botH = min(b, max(0, h - t))
      let leftW = min(l, max(0, w - rt))
      let rightW = min(rt, max(0, w - l))
      let midH = max(0, h - topH - botH)
      let rects = [
        CGRect(x: 0, y: 0, width: w, height: topH),
        CGRect(x: w - rightW, y: topH, width: rightW, height: midH),
        CGRect(x: 0, y: h - botH, width: w, height: botH),
        CGRect(x: 0, y: topH, width: leftW, height: midH),
      ]
      for side in activeSides {
        let rgba = sideRgba[side]
        guard (rgba & 255) != 0, rects[side].width > 0, rects[side].height > 0 else { continue }
        let edge = CALayer()
        suppress(edge)
        edge.frame = rects[side]
        edge.backgroundColor = packedNSColor(rgba).cgColor
        edge.contentsScale = scale
        layer.addSublayer(edge)
        borderLayers.append(edge)
      }
      return
    }

    // Full path: rounded per-corner + per-side mitered border ring (matching `apple/swift/Style.swift`).
    let innerRadii: [(CGFloat, CGFloat)] = [
      (max(0, radii[0].0 - l), max(0, radii[0].1 - t)),
      (max(0, radii[1].0 - rt), max(0, radii[1].1 - t)),
      (max(0, radii[2].0 - rt), max(0, radii[2].1 - b)),
      (max(0, radii[3].0 - l), max(0, radii[3].1 - b)),
    ]
    let ring = CGMutablePath()
    ring.addPath(Self.roundedBoxPath(0, 0, w, h, radii))
    if w > l + rt && h > t + b {
      ring.addPath(Self.roundedBoxPath(l, t, w - l - rt, h - t - b, innerRadii))
    }
    if uniformColor {
      let rgba = sideRgba[activeSides[0]]
      if (rgba & 255) != 0 {
        let edge = CAShapeLayer()
        suppress(edge)
        edge.frame = bounds
        edge.contentsScale = scale
        edge.path = ring
        edge.fillRule = .evenOdd
        edge.fillColor = packedNSColor(rgba).cgColor
        layer.addSublayer(edge)
        borderLayers.append(edge)
      }
      return
    }
    let across = max(0.001, l + rt)
    let down = max(0.001, t + b)
    let fullRect = [
      CGPoint(x: 0, y: 0), CGPoint(x: w, y: 0), CGPoint(x: w, y: h), CGPoint(x: 0, y: h),
    ]
    let quads: [[CGPoint]] = [
      l + rt == 0
        ? fullRect
        : [
          CGPoint(x: 0, y: 0), CGPoint(x: w, y: 0), CGPoint(x: l * w / across, y: t * w / across),
        ],
      t + b == 0
        ? fullRect
        : [
          CGPoint(x: w, y: 0), CGPoint(x: w, y: h), CGPoint(x: w - rt * h / down, y: t * h / down),
        ],
      l + rt == 0
        ? fullRect
        : [
          CGPoint(x: w, y: h), CGPoint(x: 0, y: h),
          CGPoint(x: l * w / across, y: h - b * w / across),
        ],
      t + b == 0
        ? fullRect
        : [CGPoint(x: 0, y: h), CGPoint(x: 0, y: 0), CGPoint(x: l * h / down, y: t * h / down)],
    ]
    // A wedge reaches past the box's middle when it is wider than tall; clip each side layer to
    // its own opposite-band region matching iOS `apple/swift/Style.swift` (`Wave 4b B2`).
    let own: [CGRect] = [
      CGRect(x: 0, y: 0, width: w, height: max(0, h - b)),
      CGRect(x: min(l, w), y: 0, width: max(0, w - l), height: h),
      CGRect(x: 0, y: min(t, h), width: w, height: max(0, h - t)),
      CGRect(x: 0, y: 0, width: max(0, w - rt), height: h),
    ]
    for side in activeSides {
      let rgba = sideRgba[side]
      guard (rgba & 255) != 0 else { continue }
      let edge = CAShapeLayer()
      let wedgeMask = CAShapeLayer()
      suppress(edge)
      suppress(wedgeMask)
      let g = CGMutablePath()
      g.addLines(between: quads[side])
      g.closeSubpath()
      let clip = own[side]
      edge.frame = clip
      edge.bounds = clip
      edge.masksToBounds = true
      edge.contentsScale = scale
      edge.path = ring
      edge.fillRule = .evenOdd
      edge.fillColor = packedNSColor(rgba).cgColor
      wedgeMask.frame = clip
      wedgeMask.bounds = clip
      wedgeMask.contentsScale = scale
      wedgeMask.path = g
      edge.mask = wedgeMask
      layer.addSublayer(edge)
      borderLayers.append(edge)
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
      fillLayer?.contentsScale = scale
      for sub in borderLayers { sub.contentsScale = scale }
      clipMaskLayer?.contentsScale = scale
    }
  }

  func applyClip(_ clip: ExactSceneClipRect?) {
    guard let layer else { return }
    if let c = clip {
      layer.masksToBounds = true
      let mask = clipMaskLayer ?? CAShapeLayer()
      suppress(mask)
      mask.frame = bounds
      if let p = paint,
        p.top_left_x > 0 || p.top_right_x > 0 || p.bottom_right_x > 0 || p.bottom_left_x > 0
      {
        let radii: [(CGFloat, CGFloat)] = [
          (CGFloat(max(0, p.top_left_x - p.left)), CGFloat(max(0, p.top_left_y - p.top))),
          (CGFloat(max(0, p.top_right_x - p.right)), CGFloat(max(0, p.top_right_y - p.top))),
          (
            CGFloat(max(0, p.bottom_right_x - p.right)),
            CGFloat(max(0, p.bottom_right_y - p.bottom))
          ),
          (CGFloat(max(0, p.bottom_left_x - p.left)), CGFloat(max(0, p.bottom_left_y - p.bottom))),
        ]
        mask.path = Self.roundedBoxPath(
          CGFloat(c.x), CGFloat(c.y), CGFloat(c.width), CGFloat(c.height), radii)
      } else {
        mask.path = CGPath(
          rect: CGRect(
            x: CGFloat(c.x), y: CGFloat(c.y), width: CGFloat(c.width), height: CGFloat(c.height)),
          transform: nil)
      }
      if let scale = window?.backingScaleFactor { mask.contentsScale = scale }
      layer.mask = mask
      clipMaskLayer = mask
    } else if clipMaskLayer != nil {
      layer.mask = nil
      layer.masksToBounds = false
      clipMaskLayer = nil
    }
  }

  /// Write-diffed accessibility update to avoid redundant AppKit AX notifications (`LLP 1252` D3).
  func syncAccessibility(
    role: NSAccessibility.Role, label: String, identifier: String, enabled: Bool,
    hidden: Bool = false
  ) {
    let writeRole = !hasAccessibilityState || axRole != role
    let writeLabel = !hasAccessibilityState || !axLabel.utf8.elementsEqual(label.utf8)
    let writeEnabled = !hasAccessibilityState || axEnabled != enabled
    hasAccessibilityState = true
    axRole = role
    axLabel = label
    axEnabled = enabled
    axHidden = hidden
    if writeRole { setAccessibilityRole(role) }
    if writeLabel { setAccessibilityLabel(label.isEmpty ? nil : label) }
    syncMacIdentifier(identifier)
    if writeEnabled { setAccessibilityEnabled(enabled) }
  }

  override func isAccessibilityElement() -> Bool {
    guard !axHidden else { return false }
    return isPressable || axRole == .button || axRole == .checkBox || axRole == .radioButton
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
    if let parentWin = window?.sheetParent ?? window?.parent {
      if let s = parentWin.contentView as? SessionView { return s }
    }
    if let app = NSApp {
      for win in app.windows {
        if let s = win.contentView as? SessionView, s.views[nodeId] === self {
          return s
        }
      }
    }
    return nil
  }

  override func layout() {
    super.layout()
    // A scene clip can arrive before placement sets the new frame.
    if let mask = clipMaskLayer, mask.frame != bounds { mask.frame = bounds }
    if paintedBounds != bounds && (hasAuthoredPaint || NativeGradient.current(self) != nil) {
      needsDisplay = true
    }
  }

  var expandedHitBounds: CGRect {
    CGRect(
      x: bounds.minX - hitSlop.left, y: bounds.minY - hitSlop.top,
      width: bounds.width + hitSlop.left + hitSlop.right,
      height: bounds.height + hitSlop.top + hitSlop.bottom)
  }

  override func hitTest(_ point: NSPoint) -> NSView? {
    // CSS `opacity: 0` stays hittable; only `isHidden` stops traversal.
    guard !isHidden else { return nil }
    let local = convert(point, from: superview)
    let maskClipped: Bool = {
      guard let mask = clipMaskLayer, let path = mask.path else { return false }
      let ptInMask = layer?.convert(local, to: mask) ?? local
      return !path.contains(ptInMask)
    }()
    // CSS `pointer-events: none` skips this view itself while still allowing descendants
    // with `pointer-events: auto` to receive hits (`apps/apple-appearance`).
    if !maskClipped && (!(layer?.masksToBounds ?? false) || bounds.contains(local)) {
      let kids = (macGlassContent(self) ?? self).subviews
      if kids.count > 1 && kids.contains(where: { ($0.layer?.zPosition ?? 0) != 0 }) {
        let ordered = kids.enumerated().sorted { a, b in
          let za = a.element.layer?.zPosition ?? 0
          let zb = b.element.layer?.zPosition ?? 0
          return za == zb ? a.offset > b.offset : za > zb
        }
        for entry in ordered {
          if let hit = entry.element.hitTest(local) { return hit }
        }
      } else {
        for child in kids.reversed() {
          if let hit = child.hitTest(local) { return hit }
        }
      }
    }
    guard !maskClipped, !pointerEventsNone, expandedHitBounds.contains(local),
      isPressable || listensHover || pointerTarget.hits || headerFace.pinned
        || (listensContextMenu && appContextClick(self)) || isLocalDropHit(self), !isDisabled
    else { return nil }
    return self
  }
}

/// AppKit owns caption layout and highlighting. The enclosing control stays
/// the only hit target, responder and accessibility element.
final class MacButtonFace: NSView {
  let cell = NSButtonCell(textCell: "")
  var reported: (UInt32, UInt32, String, NSSize)?
  var selectedBezel = false
  var titleInk: ExactSceneTextColour?

  override func draw(_ dirtyRect: NSRect) { cell.draw(withFrame: bounds, in: self) }
  override func hitTest(_ point: NSPoint) -> NSView? { nil }
  override func isAccessibilityElement() -> Bool { false }
}

func macCaptionColor(_ light: UInt32, _ dark: UInt32) -> NSColor {
  NSColor(name: nil) { appearance in
    packedNSColor(appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? dark : light)
  }
}

/// Interactive pressable control (`Kind::Pressable` / `Kind::Button`). Never installs per-node
/// tracking areas or cursor rects; hover/cursor come from `SessionView`'s single root tracker.
class SceneControlView: MacChoiceBox {
  var onPress: (() -> Void)?
  private var pressed = false
  private var face: MacButtonFace?

  override init(nodeId: UInt32, frame: NSRect = .zero) {
    super.init(nodeId: nodeId, frame: frame)
    isPressable = true
    isFocusableNode = true
    focusRingType = .exterior
  }

  override var focusRingMaskBounds: NSRect { bounds }

  override func drawFocusRingMask() {
    NSBezierPath(roundedRect: bounds, xRadius: 5, yRadius: 5).fill()
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneControlView programmatically")
  }

  func applyNativeButton(
    title: String, font: NSFont, ink: ExactSceneTextColour?, drawBezel: Bool
  ) -> MacButtonFace {
    let selected = drawBezel && isAccessibilitySelected()
    let bordered = drawBezel && !selected
    if let face, face.selectedBezel == selected, face.cell.isBordered == bordered,
      face.cell.isHighlighted == pressed, face.cell.font == font,
      face.cell.title?.utf8.elementsEqual(title.utf8) == true,
      face.titleInk?.light == ink?.light, face.titleInk?.dark == ink?.dark
    {
      return face
    }
    let view = face ?? MacButtonFace(frame: bounds)
    if face == nil {
      view.autoresizingMask = [.width, .height]
      addSubview(view)
      face = view
    }
    let cell = view.cell
    cell.bezelStyle = .push
    view.selectedBezel = selected
    view.titleInk = ink
    cell.isBordered = bordered
    cell.lineBreakMode = .byTruncatingTail
    cell.font = font
    if let ink {
      cell.attributedTitle = NSAttributedString(
        string: title,
        attributes: [.font: font, .foregroundColor: macCaptionColor(ink.light, ink.dark)])
    } else {
      cell.title = title
    }
    cell.isHighlighted = pressed
    view.needsDisplay = true
    return view
  }

  func clearNativeButton() {
    face?.removeFromSuperview()
    face = nil
  }

  override func updateLayer() {
    super.updateLayer()
    guard let face else { return }
    if face.cell.isHighlighted != pressed {
      face.cell.isHighlighted = pressed
      face.needsDisplay = true
    }
    if face.selectedBezel, !hasAuthoredPaint, let layer {
      layer.cornerRadius = min(6, min(bounds.width, bounds.height) * 0.5)
      paintMacChoice(self, layer, pressed)
    }
  }

  func setPressed(_ value: Bool) {
    pressed = value
    needsDisplay = true
  }

  override func mouseDown(with event: NSEvent) {
    guard !isDisabled && !pointerEventsNone else { return }
    enclosingSessionView()?.flushPendingFocusOut()
    setPressed(true)
  }

  override func mouseUp(with event: NSEvent) {
    let wasPressed = pressed
    setPressed(false)
    if wasPressed && acceptsPointerPress(at: event.locationInWindow) {
      onPress?()
    }
  }

  override func keyDown(with event: NSEvent) {
    guard !isDisabled else {
      super.keyDown(with: event)
      return
    }
    let modifiers = event.modifierFlags.intersection([.command, .shift, .control, .option])
    if event.keyCode == 48 && (modifiers.isEmpty || modifiers == .shift) {
      if modifiers.contains(.shift) {
        window?.selectKeyView(preceding: self)
      } else {
        window?.selectKeyView(following: self)
      }
      return
    }
    if modifiers.isEmpty && (event.keyCode == 49 || event.keyCode == 36 || event.keyCode == 76) {
      enclosingSessionView()?.flushPendingFocusOut()
      onPress?()
      return
    }
    super.keyDown(with: event)
  }
  override func resetForRecycle(newId: UInt32) {
    super.resetForRecycle(newId: newId)
    bindDragLink(self, nil, nil)
    onPress = nil
    pressed = false
    clearNativeButton()
    isPressable = true
    isFocusableNode = true
  }
}

/// The box owns one accessible element for both the painted bar and the native spinner.
final class SceneProgressView: SceneBoxView {
  private let indicator = NSProgressIndicator(frame: .zero)
  private let trackLayer = CALayer()
  private let fillLayerBar = CALayer()
  private var progressFraction: Double?

  override init(nodeId: UInt32, frame: NSRect = .zero) {
    super.init(nodeId: nodeId, frame: frame)
    indicator.style = .spinning
    indicator.isIndeterminate = true
    indicator.setAccessibilityElement(false)
    addSubview(indicator)
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create SceneProgressView programmatically")
  }

  override func isAccessibilityElement() -> Bool { !axHidden }
  override func accessibilityMinValue() -> Any? { progressFraction == nil ? nil : 0.0 }
  override func accessibilityMaxValue() -> Any? { progressFraction == nil ? nil : 1.0 }

  func configureProgress(_ fraction: Double?) {
    let next = fraction.map { max(0, min(1, $0)) }
    if progressFraction != next {
      progressFraction = next
      setAccessibilityValue(next)
    }
    indicator.isHidden = next != nil
    if next == nil {
      indicator.startAnimation(nil)
    } else {
      indicator.stopAnimation(nil)
    }
    layoutIndicator()
    needsDisplay = true
  }

  private func layoutIndicator() {
    if let progressFraction {
      let h = max(4, min(bounds.height, 8))
      let y = floor((bounds.height - h) * 0.5)
      let r = h * 0.5
      let trackFrame = NSRect(x: 0, y: max(0, y), width: bounds.width, height: h)
      let fillW = max(0, bounds.width * CGFloat(progressFraction))
      CATransaction.begin()
      CATransaction.setDisableActions(true)
      trackLayer.frame = trackFrame
      trackLayer.cornerRadius = r
      fillLayerBar.frame = NSRect(x: 0, y: 0, width: fillW, height: h)
      fillLayerBar.cornerRadius = r
      CATransaction.commit()
    } else {
      let side = max(16, min(bounds.width, bounds.height))
      let x = floor((bounds.width - side) * 0.5)
      let y = floor((bounds.height - side) * 0.5)
      let target = NSRect(x: max(0, x), y: max(0, y), width: side, height: side)
      if indicator.frame != target { indicator.frame = target }
    }
  }

  override func updateLayer() {
    super.updateLayer()
    guard let layer else { return }
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    defer { CATransaction.commit() }
    if progressFraction != nil {
      let dark = macViewIsDark(self)
      if trackLayer.superlayer !== layer {
        layer.addSublayer(trackLayer)
      }
      if fillLayerBar.superlayer !== trackLayer {
        trackLayer.addSublayer(fillLayerBar)
      }
      trackLayer.masksToBounds = true
      trackLayer.backgroundColor =
        hasAuthoredPaint
        ? NSColor.clear.cgColor
        : (dark
          ? NSColor(white: 1, alpha: 0.16).cgColor
          : NSColor(white: 0, alpha: 0.10).cgColor)
      fillLayerBar.backgroundColor = NSColor.controlAccentColor.cgColor
      layoutIndicator()
    } else {
      trackLayer.removeFromSuperlayer()
    }
  }

  override func layout() {
    super.layout()
    layoutIndicator()
  }

  override func resetForRecycle(newId: UInt32) {
    super.resetForRecycle(newId: newId)
    indicator.stopAnimation(nil)
    trackLayer.removeFromSuperlayer()
    progressFraction = nil
    setAccessibilityValue(nil)
  }
}
