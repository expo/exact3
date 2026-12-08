import CoreText
import UIKit

/// Native CoreText glyph renderer for Tier-2 inline text (`LLP 1186.003` D4).
///
/// Decodes `EXGL` v1 glyph-line payloads emitted by `exact-text` + `CoreTextShaper`
/// and draws each run directly with `CTFontDrawGlyphs` using the exact session-owned
/// `CTFont` handles (`P12`: zero process-wide caches).
final class GlyphTextView: UIView {
  struct GlyphRun {
    let faceIndex: UInt32
    let sizeBits: UInt32
    let glyphs: [CGGlyph]
    let positions: [CGPoint]
  }

  struct DecodedLine {
    let originX: CGFloat
    let originY: CGFloat
    let baseline: CGFloat
    let used: CGFloat
    let height: CGFloat
    let runs: [GlyphRun]
  }

  weak var host: SessionView?
  private var wireString: String = ""
  private var inkColor: UIColor = .label
  private(set) var decodedLines: [DecodedLine] = []

  override init(frame: CGRect) {
    super.init(frame: frame)
    backgroundColor = .clear
    isOpaque = false
    contentMode = .redraw
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create GlyphTextView programmatically")
  }

  static func packedColor(_ light: UInt32, _ dark: UInt32) -> UIColor {
    UIColor { traits in
      let n = traits.userInterfaceStyle == .dark ? dark : light
      return UIColor(
        red: CGFloat((n >> 24) & 255) / 255.0,
        green: CGFloat((n >> 16) & 255) / 255.0,
        blue: CGFloat((n >> 8) & 255) / 255.0,
        alpha: CGFloat(n & 255) / 255.0
      )
    }
  }

  func apply(wire: String, ink: UIColor, host: SessionView) {
    self.host = host
    if wire == wireString && ink == inkColor { return }
    let wireChanged = wire != wireString
    wireString = wire
    inkColor = ink
    if wireChanged {
      decodedLines = Self.decodeWire(wire)
    }
    setNeedsDisplay()
  }

  /// Line index containing `point` in view coordinates, for hit-testing over `LineRecord` bounds.
  func hitTestLine(at point: CGPoint) -> Int? {
    for (index, line) in decodedLines.enumerated() {
      let rect = CGRect(x: line.originX, y: line.originY, width: line.used, height: line.height)
      if rect.contains(point) { return index }
    }
    return nil
  }

  override func traitCollectionDidChange(_ previous: UITraitCollection?) {
    super.traitCollectionDidChange(previous)
    if traitCollection.hasDifferentColorAppearance(comparedTo: previous) {
      setNeedsDisplay()
    }
  }

  override func draw(_ rect: CGRect) {
    guard let ctx = UIGraphicsGetCurrentContext(), let session = host?.session else { return }
    Self.drawLines(
      decodedLines,
      in: ctx,
      session: session,
      originX: 0,
      originY: 0,
      canvasHeight: bounds.height,
      ink: inkColor.resolvedColor(with: traitCollection).cgColor
    )
  }

  static func drawLines(
    _ lines: [DecodedLine],
    in ctx: CGContext,
    session: UnsafeMutableRawPointer,
    originX: CGFloat,
    originY: CGFloat,
    canvasHeight: CGFloat,
    ink: CGColor
  ) {
    ctx.saveGState()
    ctx.setFillColor(ink)
    ctx.translateBy(x: 0, y: canvasHeight)
    ctx.scaleBy(x: 1, y: -1)
    ctx.textMatrix = .identity

    var flipped: [CGPoint] = []
    for line in lines {
      for run in line.runs where !run.glyphs.isEmpty {
        guard let rawFont = exact_session_font_ref(session, run.faceIndex, run.sizeBits) else {
          continue
        }
        let ctFont = Unmanaged<CTFont>.fromOpaque(rawFont).takeUnretainedValue()
        flipped.removeAll(keepingCapacity: true)
        flipped.reserveCapacity(run.positions.count)
        for p in run.positions {
          flipped.append(CGPoint(x: originX + p.x, y: canvasHeight - (originY + p.y)))
        }
        CTFontDrawGlyphs(ctFont, run.glyphs, flipped, run.glyphs.count, ctx)
      }
    }
    ctx.restoreGState()
  }

  static func decodeRawEXGL(
    _ buf: UnsafeRawBufferPointer,
    start: Int,
    length: Int
  ) -> [DecodedLine] {
    let endLimit = start + length
    guard start >= 0, length >= 12, endLimit <= buf.count else { return [] }
    if buf[start] != 0x45 || buf[start + 1] != 0x58 || buf[start + 2] != 0x47
      || buf[start + 3] != 0x4C
    {
      return []
    }
    var at = start + 4
    func readU16() -> UInt16? {
      guard at + 2 <= endLimit else { return nil }
      let v = UInt16(buf[at]) | (UInt16(buf[at + 1]) << 8)
      at += 2
      return v
    }
    func readU32() -> UInt32? {
      guard at + 4 <= endLimit else { return nil }
      let v =
        UInt32(buf[at])
        | (UInt32(buf[at + 1]) << 8)
        | (UInt32(buf[at + 2]) << 16)
        | (UInt32(buf[at + 3]) << 24)
      at += 4
      return v
    }
    func readF32() -> CGFloat? {
      readU32().map { CGFloat(Float(bitPattern: $0)) }
    }

    guard let version = readU16(), version == 1, readU16() != nil, let lineCount = readU32()
    else { return [] }
    var lines: [DecodedLine] = []
    lines.reserveCapacity(Int(lineCount))
    for _ in 0..<lineCount {
      guard
        let originX = readF32(),
        let originY = readF32(),
        let baseline = readF32(),
        let used = readF32(),
        let height = readF32(),
        let runCount = readU32()
      else { break }
      var runs: [GlyphRun] = []
      runs.reserveCapacity(Int(runCount))
      for _ in 0..<runCount {
        guard
          let faceIndex = readU32(),
          let sizeBits = readU32(),
          let glyphCount = readU32()
        else { break }
        var glyphs: [CGGlyph] = []
        var positions: [CGPoint] = []
        glyphs.reserveCapacity(Int(glyphCount))
        positions.reserveCapacity(Int(glyphCount))
        for _ in 0..<glyphCount {
          guard let gid = readU16(), let x = readF32(), let y = readF32() else { break }
          glyphs.append(CGGlyph(gid))
          positions.append(CGPoint(x: x, y: y))
        }
        runs.append(
          GlyphRun(
            faceIndex: faceIndex,
            sizeBits: sizeBits,
            glyphs: glyphs,
            positions: positions
          ))
      }
      lines.append(
        DecodedLine(
          originX: originX,
          originY: originY,
          baseline: baseline,
          used: used,
          height: height,
          runs: runs
        ))
    }
    return lines
  }

  private static func decodeWire(_ b64: String) -> [DecodedLine] {
    guard let data = Data(base64Encoded: b64) else { return [] }
    return data.withUnsafeBytes { decodeRawEXGL($0, start: 0, length: $0.count) }
  }
}

extension SessionView {
  func syncGlyphTextFace(_ id: UInt32) {
    guard let view = views[id] as? GlyphTextView, let s = snapshot else { return }
    let wire = stringBytes {
      exact_snapshot_side_text(s.raw, SceneTable.glyphlines.rawValue, UInt64(id), $0)
    }
    let ink: UIColor
    if let colour: ExactSceneTextColour = s.row(id, .textcolour) {
      ink = GlyphTextView.packedColor(colour.light, colour.dark)
    } else {
      ink = .label
    }
    view.apply(wire: wire, ink: ink, host: self)
    // Keep Contract scroll views locked to vertical scrolling when content fits horizontally.
    var cur: UIView? = view.superview
    while let ancestor = cur {
      if let scroll = ancestor as? UIScrollView {
        scroll.alwaysBounceHorizontal = false
        scroll.showsHorizontalScrollIndicator = false
        if scroll.contentSize.width > scroll.bounds.width && scroll.bounds.width > 0 {
          scroll.contentSize.width = scroll.bounds.width
        }
        break
      }
      cur = ancestor.superview
    }
    if let lab = subviews.first(where: { $0 is Tier2StressLabView }) {
      bringSubviewToFront(lab)
    }
  }

  func runTier2BenchIfRequested(_ raw: UnsafeMutableRawPointer) {
    if CommandLine.arguments.contains("--tier2-bench") {
      let json = stringBytes { exact_session_tier2_benchmark(raw, $0) }
      let line = "exact-tier2-bench \(json)\n"
      fputs(line, stdout)
      fflush(stdout)
      NSLog("%@", "exact-tier2-bench \(json)")
      return
    }
    DispatchQueue.main.async { [weak self] in
      guard let self else { return }
      if self.subviews.contains(where: { $0 is Tier2StressLabView }) { return }
      let lab = Tier2StressLabView(host: self)
      lab.frame = self.bounds
      lab.autoresizingMask = [.flexibleWidth, .flexibleHeight]
      lab.layer.zPosition = 1000
      self.addSubview(lab)
      self.bringSubviewToFront(lab)
    }
  }
}
