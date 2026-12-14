import AppKit
import CoreText
import Foundation

/// Native CoreText glyph renderer for Tier-2 inline text (`EXGL` v1–v3, `LLP 1186.003` D4) on macOS.
/// Decodes `ExglWire`, draws via `CTFontDrawGlyphs` using the current frame or session's fonts from
/// `macTier2FontRef`, supports mouse drag & double-click word selection, Copy / Select All,
/// BiDi cluster hit-testing, and session-scoped font/locale cache invalidation (`P12`).
final class MacGlyphTextView: NSView {
  weak var host: SessionView?
  private var wireString: String = ""
  private var lightInk: UInt32 = 0
  private var darkInk: UInt32 = 0
  private var hasAuthoredInk = false
  private(set) var decodedLines: [ExglWire.DecodedLine] = []
  private(set) var sourceText: String = ""
  private(set) var isRTL = false
  private(set) var selectedRange: Range<Int>? {
    didSet {
      if oldValue != selectedRange { needsDisplay = true }
    }
  }
  private var selectionAnchor: Int?
  var axHidden: Bool = false

  override init(frame: NSRect) {
    super.init(frame: frame)
    wantsLayer = true
    layerContentsRedrawPolicy = .onSetNeedsDisplay
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create MacGlyphTextView programmatically")
  }

  override var isFlipped: Bool { true }
  override var isOpaque: Bool { false }
  /// Static text never enters the Tab key-view loop (`LLP 1252` D3.1).
  override var acceptsFirstResponder: Bool { false }

  private var isInsidePressableControl: Bool {
    var cur = superview
    while let v = cur {
      if let box = v as? SceneBoxView, box.isPressable && !box.isDisabled { return true }
      cur = v.superview
    }
    return false
  }

  override func hitTest(_ point: NSPoint) -> NSView? {
    // Pass clicks through inside pressable controls (`apps/shop` ProductCard/MiniCard titles)
    // and when hidden or empty.
    guard !isHidden, !sourceText.isEmpty, !isInsidePressableControl else { return nil }
    return super.hitTest(point)
  }

  func resetForRecycle() {
    selectedRange = nil
    selectionAnchor = nil
    wireString = ""
    decodedLines = []
    sourceText = ""
    axHidden = false
    setAccessibilityIdentifier("")
    appearance = nil
  }

  func apply(wire: String, lightInk: UInt32, darkInk: UInt32, hasInk: Bool, host: SessionView) {
    self.host = host
    if wire == wireString && self.lightInk == lightInk && self.darkInk == darkInk
      && self.hasAuthoredInk == hasInk
    {
      return
    }
    let changed = wire != wireString
    wireString = wire
    self.lightInk = lightInk
    self.darkInk = darkInk
    self.hasAuthoredInk = hasInk
    if changed {
      let doc = ExglWire.decodeWire(wire)
      decodedLines = doc?.lines ?? []
      sourceText = doc?.sourceText ?? ""
      isRTL = doc?.isRTL ?? false
      if sourceText.isEmpty {
        selectedRange = nil
      } else if let sel = selectedRange, sel.upperBound > sourceText.utf8.count {
        selectedRange = nil
      }
    }
    needsDisplay = true
  }

  func hitTestCharacter(at point: CGPoint) -> Int? {
    guard !decodedLines.isEmpty, !sourceText.isEmpty else { return nil }
    var targetLine: ExglWire.DecodedLine?
    for line in decodedLines {
      if point.y >= line.originY && point.y <= line.originY + line.height {
        targetLine = line
        break
      }
    }
    if targetLine == nil {
      targetLine = point.y < decodedLines[0].originY ? decodedLines[0] : decodedLines.last
    }
    guard let line = targetLine else { return nil }
    struct GlyphBox {
      let lo: CGFloat
      let hi: CGFloat
      let s0: Int
      let s1: Int
    }
    var boxes: [GlyphBox] = []
    for run in line.runs {
      let n = min(
        run.positions.count,
        min(run.advances.count, min(run.sourceStarts.count, run.sourceEnds.count)))
      for i in 0..<n {
        let s0 = run.sourceStarts[i]
        let s1 = run.sourceEnds[i]
        guard s1 > s0 else { continue }
        let x0 = run.positions[i].x
        let x1 = x0 + run.advances[i]
        let lo = min(x0, x1)
        let hi = max(x0, x1)
        if hi > lo { boxes.append(GlyphBox(lo: lo, hi: hi, s0: s0, s1: s1)) }
      }
    }
    guard !boxes.isEmpty else { return nil }
    boxes.sort { $0.lo < $1.lo }
    func localRTL(_ idx: Int) -> Bool {
      if idx + 1 < boxes.count && boxes[idx + 1].s0 != boxes[idx].s0 {
        return boxes[idx + 1].s0 < boxes[idx].s0
      }
      if idx > 0 && boxes[idx - 1].s0 != boxes[idx].s0 {
        return boxes[idx - 1].s0 > boxes[idx].s0
      }
      return isRTL
    }
    if point.x <= boxes[0].lo { return localRTL(0) ? boxes[0].s1 : boxes[0].s0 }
    if let last = boxes.last, point.x >= last.hi {
      return localRTL(boxes.count - 1) ? last.s0 : last.s1
    }
    var best = 0
    var bestDist = CGFloat.greatestFiniteMagnitude
    for (idx, g) in boxes.enumerated() {
      if point.x >= g.lo && point.x <= g.hi {
        best = idx
        break
      }
      let d = point.x < g.lo ? g.lo - point.x : point.x - g.hi
      if d < bestDist {
        bestDist = d
        best = idx
      }
    }
    let g = boxes[best]
    let rightHalf = point.x >= (g.lo + g.hi) * 0.5
    return localRTL(best) ? (rightHalf ? g.s0 : g.s1) : (rightHalf ? g.s1 : g.s0)
  }

  func selectionRects(for range: Range<Int>) -> [CGRect] {
    guard !range.isEmpty, !decodedLines.isEmpty else { return [] }
    var rects: [CGRect] = []
    for line in decodedLines {
      var spans: [(CGFloat, CGFloat)] = []
      for run in line.runs {
        let n = min(
          run.positions.count,
          min(run.advances.count, min(run.sourceStarts.count, run.sourceEnds.count)))
        for i in 0..<n {
          let s0 = run.sourceStarts[i]
          let s1 = run.sourceEnds[i]
          if s1 > range.lowerBound && s0 < range.upperBound {
            let x0 = run.positions[i].x
            let x1 = x0 + run.advances[i]
            if max(x0, x1) > min(x0, x1) { spans.append((min(x0, x1), max(x0, x1))) }
          }
        }
      }
      guard !spans.isEmpty else { continue }
      spans.sort { $0.0 < $1.0 }
      var lo = spans[0].0
      var hi = spans[0].1
      for s in spans.dropFirst() {
        if s.0 <= hi + 1.0 {
          hi = max(hi, s.1)
        } else {
          rects.append(CGRect(x: lo, y: line.originY, width: hi - lo, height: line.height))
          lo = s.0
          hi = s.1
        }
      }
      rects.append(CGRect(x: lo, y: line.originY, width: hi - lo, height: line.height))
    }
    return rects
  }

  func selectedText() -> String? {
    guard let sel = selectedRange, !sel.isEmpty else { return nil }
    let utf8 = sourceText.utf8
    let lo = max(0, min(sel.lowerBound, utf8.count))
    let hi = max(lo, min(sel.upperBound, utf8.count))
    let sIdx = utf8.index(utf8.startIndex, offsetBy: lo)
    let eIdx = utf8.index(utf8.startIndex, offsetBy: hi)
    guard let s = String.Index(sIdx, within: sourceText),
      let e = String.Index(eIdx, within: sourceText), s < e
    else { return nil }
    return String(sourceText[s..<e])
  }

  override func mouseDown(with event: NSEvent) {
    let pt = convert(event.locationInWindow, from: nil)
    guard let offset = hitTestCharacter(at: pt) else {
      selectedRange = nil
      return
    }
    window?.makeFirstResponder(self)
    if event.clickCount >= 2 {
      selectedRange = 0..<sourceText.utf8.count
      selectionAnchor = nil
      return
    }
    selectionAnchor = offset
    selectedRange = nil
  }

  override func mouseDragged(with event: NSEvent) {
    guard let anchor = selectionAnchor else { return }
    let pt = convert(event.locationInWindow, from: nil)
    if let cur = hitTestCharacter(at: pt) {
      let lo = min(anchor, cur)
      let hi = max(anchor, cur)
      selectedRange = hi > lo ? lo..<hi : nil
    }
  }

  @objc func copy(_ sender: Any?) {
    guard let text = selectedText(), !text.isEmpty else { return }
    NSPasteboard.general.clearContents()
    NSPasteboard.general.setString(text, forType: .string)
  }

  override func selectAll(_ sender: Any?) {
    if !sourceText.isEmpty { selectedRange = 0..<sourceText.utf8.count }
  }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    needsDisplay = true
  }

  override func viewDidChangeBackingProperties() {
    super.viewDidChangeBackingProperties()
    if let scale = window?.backingScaleFactor { layer?.contentsScale = scale }
    needsDisplay = true
  }

  override func draw(_ dirtyRect: NSRect) {
    guard !decodedLines.isEmpty, let session = host?.session,
      let ctx = NSGraphicsContext.current?.cgContext
    else { return }
    if let sel = selectedRange {
      let rects = selectionRects(for: sel)
      if !rects.isEmpty {
        ctx.saveGState()
        ctx.setFillColor(NSColor.selectedTextBackgroundColor.cgColor)
        for r in rects { ctx.fill(r) }
        ctx.restoreGState()
      }
    }
    let dark = macViewIsDark(self)
    var inkCG: CGColor = NSColor.labelColor.cgColor
    effectiveAppearance.performAsCurrentDrawingAppearance {
      inkCG =
        hasAuthoredInk
        ? packedNSColor(dark ? darkInk : lightInk).cgColor : NSColor.labelColor.cgColor
    }
    ctx.saveGState()
    ctx.translateBy(x: 0, y: bounds.height)
    ctx.scaleBy(x: 1, y: -1)
    ctx.textMatrix = .identity
    var flipped: [CGPoint] = []
    for line in decodedLines {
      for run in line.runs where !run.glyphs.isEmpty {
        guard let rawFont = macTier2FontRef(session, run.faceIndex, run.sizeBits) else { continue }
        let ctFont = Unmanaged<CTFont>.fromOpaque(rawFont).takeUnretainedValue()
        ctx.setFillColor(run.colorRgba != 0 ? packedNSColor(run.colorRgba).cgColor : inkCG)
        flipped.removeAll(keepingCapacity: true)
        flipped.reserveCapacity(run.positions.count)
        for p in run.positions {
          flipped.append(CGPoint(x: p.x, y: bounds.height - p.y))
        }
        CTFontDrawGlyphs(ctFont, run.glyphs, flipped, run.glyphs.count, ctx)
        if run.decorations != 0 && !flipped.isEmpty {
          var minX = CGFloat.greatestFiniteMagnitude
          var maxX = -CGFloat.greatestFiniteMagnitude
          for i in 0..<run.positions.count {
            let x0 = run.positions[i].x
            let adv = i < run.advances.count ? run.advances[i] : 0
            minX = min(minX, min(x0, x0 + adv))
            maxX = max(maxX, max(x0, x0 + adv))
          }
          if maxX > minX {
            let fontSize = CGFloat(Float(bitPattern: run.sizeBits))
            let thickness = max(1.0, (fontSize / 16.0).rounded(.toNearestOrAwayFromZero))
            let baseY = bounds.height - (line.originY + line.baseline)
            if (run.decorations & 1) != 0 {
              ctx.fill(
                CGRect(
                  x: minX, y: baseY - max(1.8, fontSize * 0.12) - thickness * 0.5,
                  width: maxX - minX, height: thickness))
            }
            if (run.decorations & 2) != 0 {
              ctx.fill(
                CGRect(
                  x: minX, y: baseY + fontSize * 0.30 - thickness * 0.5,
                  width: maxX - minX, height: thickness))
            }
          }
        }
      }
    }
    ctx.restoreGState()
  }

  override func isAccessibilityElement() -> Bool { !axHidden }
  override func accessibilityRole() -> NSAccessibility.Role? { .staticText }
  override func accessibilityValue() -> Any? { sourceText }
  override func accessibilityLabel() -> String? { sourceText }
}
