import CoreGraphics
import Foundation
import UIKit

enum SvgRenderer {
  static func render(uri: String) -> UIImage? {
    guard uri.hasPrefix("svg:") else { return nil }
    let jsonStr = String(uri.dropFirst(4))
    guard let data = jsonStr.data(using: .utf8),
      let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
      let vb = root["vb"] as? [NSNumber], vb.count == 4,
      let shapes = root["s"] as? [[String: Any]]
    else { return nil }

    let vbX = CGFloat(vb[0].doubleValue)
    let vbY = CGFloat(vb[1].doubleValue)
    let vbWRaw = CGFloat(vb[2].doubleValue)
    let vbHRaw = CGFloat(vb[3].doubleValue)
    guard vbX.isFinite, vbY.isFinite, vbWRaw.isFinite, vbHRaw.isFinite else { return nil }
    let vbW = max(vbWRaw, 1)
    let vbH = max(vbHRaw, 1)
    let outWRaw = CGFloat((root["w"] as? NSNumber)?.doubleValue ?? Double(vbW))
    let outHRaw = CGFloat((root["h"] as? NSNumber)?.doubleValue ?? Double(vbH))
    guard outWRaw.isFinite, outHRaw.isFinite else { return nil }
    let outW = min(max(outWRaw, 1), 2048)
    let outH = min(max(outHRaw, 1), 2048)

    let fmt = UIGraphicsImageRendererFormat()
    fmt.scale = 3.0
    fmt.opaque = false
    let renderer = UIGraphicsImageRenderer(size: CGSize(width: outW, height: outH), format: fmt)
    return renderer.image { ctx in
      let cg = ctx.cgContext
      let scale = min(outW / vbW, outH / vbH)
      let tx = (outW - vbW * scale) * 0.5 - vbX * scale
      let ty = (outH - vbH * scale) * 0.5 - vbY * scale
      cg.translateBy(x: tx, y: ty)
      cg.scaleBy(x: scale, y: scale)

      for shape in shapes {
        guard let kind = shape["k"] as? String else { continue }
        let opacity = CGFloat((shape["o"] as? NSNumber)?.doubleValue ?? 1.0)
        let fillStr = shape["f"] as? String
        let strokeStr = shape["s"] as? String
        let sw = CGFloat((shape["sw"] as? NSNumber)?.doubleValue ?? 0.0)
        let fillRule = (shape["fr"] as? String) ?? "nonzero"

        let path = CGMutablePath()
        switch kind {
        case "p":
          if let d = shape["d"] as? String {
            appendPath(d, to: path)
          }
        case "c":
          let cx = CGFloat((shape["cx"] as? NSNumber)?.doubleValue ?? 0)
          let cy = CGFloat((shape["cy"] as? NSNumber)?.doubleValue ?? 0)
          let r = CGFloat((shape["r"] as? NSNumber)?.doubleValue ?? 0)
          path.addEllipse(in: CGRect(x: cx - r, y: cy - r, width: r * 2, height: r * 2))
        case "e":
          let cx = CGFloat((shape["cx"] as? NSNumber)?.doubleValue ?? 0)
          let cy = CGFloat((shape["cy"] as? NSNumber)?.doubleValue ?? 0)
          let rx = CGFloat((shape["rx"] as? NSNumber)?.doubleValue ?? 0)
          let ry = CGFloat((shape["ry"] as? NSNumber)?.doubleValue ?? 0)
          path.addEllipse(in: CGRect(x: cx - rx, y: cy - ry, width: rx * 2, height: ry * 2))
        case "r":
          let x = CGFloat((shape["x"] as? NSNumber)?.doubleValue ?? 0)
          let y = CGFloat((shape["y"] as? NSNumber)?.doubleValue ?? 0)
          let w = CGFloat((shape["w"] as? NSNumber)?.doubleValue ?? 0)
          let h = CGFloat((shape["h"] as? NSNumber)?.doubleValue ?? 0)
          let rx = min(CGFloat((shape["rx"] as? NSNumber)?.doubleValue ?? 0), min(w, h) * 0.5)
          if rx > 0 {
            path.addRoundedRect(
              in: CGRect(x: x, y: y, width: w, height: h), cornerWidth: rx, cornerHeight: rx)
          } else {
            path.addRect(CGRect(x: x, y: y, width: w, height: h))
          }
        case "l":
          let x1 = CGFloat((shape["x1"] as? NSNumber)?.doubleValue ?? 0)
          let y1 = CGFloat((shape["y1"] as? NSNumber)?.doubleValue ?? 0)
          let x2 = CGFloat((shape["x2"] as? NSNumber)?.doubleValue ?? 0)
          let y2 = CGFloat((shape["y2"] as? NSNumber)?.doubleValue ?? 0)
          path.move(to: CGPoint(x: x1, y: y1))
          path.addLine(to: CGPoint(x: x2, y: y2))
        default:
          continue
        }

        cg.saveGState()
        cg.setAlpha(max(0, min(1, opacity)))
        if let fs = fillStr, fs != "none", fs != "transparent", let color = parseColor(fs) {
          cg.addPath(path)
          cg.setFillColor(color.cgColor)
          cg.fillPath(using: fillRule == "evenodd" ? .evenOdd : .winding)
        }
        if let ss = strokeStr, ss != "none", ss != "transparent", sw > 0, let color = parseColor(ss)
        {
          cg.addPath(path)
          cg.setStrokeColor(color.cgColor)
          cg.setLineWidth(sw)
          let lc = (shape["lc"] as? String) ?? "butt"
          cg.setLineCap(lc == "round" ? .round : (lc == "square" ? .square : .butt))
          let lj = (shape["lj"] as? String) ?? "miter"
          cg.setLineJoin(lj == "round" ? .round : (lj == "bevel" ? .bevel : .miter))
          cg.strokePath()
        }
        cg.restoreGState()
      }
    }
  }

  private static func parseColor(_ raw: String) -> UIColor? {
    let s = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    if s == "white" { return .white }
    if s == "black" { return .black }
    if s.hasPrefix("#") {
      let hex = String(s.dropFirst())
      var v: UInt64 = 0
      guard Scanner(string: hex).scanHexInt64(&v) else { return nil }
      switch hex.count {
      case 3:
        let r = CGFloat((v >> 8) & 0xf) / 15.0
        let g = CGFloat((v >> 4) & 0xf) / 15.0
        let b = CGFloat(v & 0xf) / 15.0
        return UIColor(red: r, green: g, blue: b, alpha: 1)
      case 6:
        let r = CGFloat((v >> 16) & 0xff) / 255.0
        let g = CGFloat((v >> 8) & 0xff) / 255.0
        let b = CGFloat(v & 0xff) / 255.0
        return UIColor(red: r, green: g, blue: b, alpha: 1)
      case 8:
        let r = CGFloat((v >> 24) & 0xff) / 255.0
        let g = CGFloat((v >> 16) & 0xff) / 255.0
        let b = CGFloat((v >> 8) & 0xff) / 255.0
        let a = CGFloat(v & 0xff) / 255.0
        return UIColor(red: r, green: g, blue: b, alpha: a)
      default:
        return nil
      }
    }
    if s.hasPrefix("rgb(") || s.hasPrefix("rgba("),
      let open = s.firstIndex(of: "("), let close = s.lastIndex(of: ")")
    {
      let parts = s[s.index(after: open)..<close]
        .split(whereSeparator: { $0 == "," || $0 == " " || $0 == "/" })
        .compactMap { Double($0) }
      if parts.count >= 3 {
        return UIColor(
          red: CGFloat(parts[0] / 255.0),
          green: CGFloat(parts[1] / 255.0),
          blue: CGFloat(parts[2] / 255.0),
          alpha: parts.count >= 4 ? CGFloat(parts[3]) : 1.0
        )
      }
    }
    if s.hasPrefix("hsl(") || s.hasPrefix("hsla("),
      let open = s.firstIndex(of: "("), let close = s.lastIndex(of: ")")
    {
      let parts = s[s.index(after: open)..<close]
        .replacingOccurrences(of: "%", with: "")
        .split(whereSeparator: { $0 == "," || $0 == " " || $0 == "/" })
        .compactMap { Double($0) }
      if parts.count >= 3 {
        let h =
          ((parts[0].truncatingRemainder(dividingBy: 360)) + 360).truncatingRemainder(
            dividingBy: 360) / 360.0
        let sat = max(0, min(1, parts[1] / 100.0))
        let l = max(0, min(1, parts[2] / 100.0))
        let a = parts.count >= 4 ? max(0, min(1, parts[3])) : 1.0
        let q = l < 0.5 ? l * (1 + sat) : l + sat - l * sat
        let p = 2 * l - q
        func hue2rgb(_ tRaw: Double) -> Double {
          var t = tRaw
          if t < 0 { t += 1 }
          if t > 1 { t -= 1 }
          if t < 1.0 / 6.0 { return p + (q - p) * 6 * t }
          if t < 0.5 { return q }
          if t < 2.0 / 3.0 { return p + (q - p) * (2.0 / 3.0 - t) * 6 }
          return p
        }
        return UIColor(
          red: CGFloat(hue2rgb(h + 1.0 / 3.0)),
          green: CGFloat(hue2rgb(h)),
          blue: CGFloat(hue2rgb(h - 1.0 / 3.0)),
          alpha: CGFloat(a)
        )
      }
    }
    return nil
  }

  private struct PathScanner {
    let bytes: [UInt8]
    var i: Int = 0

    init(_ s: String) {
      self.bytes = Array(s.utf8)
    }

    mutating func skipSep() {
      while i < bytes.count {
        let b = bytes[i]
        if b == 32 || b == 9 || b == 10 || b == 13 || b == 44 {
          i += 1
        } else {
          break
        }
      }
    }

    mutating func nextCommand() -> UInt8? {
      skipSep()
      guard i < bytes.count else { return nil }
      let b = bytes[i]
      if (b >= 65 && b <= 90) || (b >= 97 && b <= 122) {
        i += 1
        return b
      }
      return nil
    }

    mutating func hasNumber() -> Bool {
      skipSep()
      guard i < bytes.count else { return false }
      let b = bytes[i]
      return (b >= 48 && b <= 57) || b == 43 || b == 45 || b == 46
    }

    mutating func nextFlag() -> CGFloat? {
      skipSep()
      guard i < bytes.count else { return nil }
      let b = bytes[i]
      if b == 48 || b == 49 {
        i += 1
        return b == 49 ? 1.0 : 0.0
      }
      return nil
    }

    mutating func nextNumber() -> CGFloat? {
      skipSep()
      guard i < bytes.count else { return nil }
      let start = i
      if bytes[i] == 43 || bytes[i] == 45 { i += 1 }
      var sawDigit = false
      while i < bytes.count && bytes[i] >= 48 && bytes[i] <= 57 {
        sawDigit = true
        i += 1
      }
      if i < bytes.count && bytes[i] == 46 {
        i += 1
        while i < bytes.count && bytes[i] >= 48 && bytes[i] <= 57 {
          sawDigit = true
          i += 1
        }
      }
      if !sawDigit {
        i = start
        return nil
      }
      if i < bytes.count && (bytes[i] == 101 || bytes[i] == 69) {
        let expStart = i
        i += 1
        if i < bytes.count && (bytes[i] == 43 || bytes[i] == 45) { i += 1 }
        var expDigits = false
        while i < bytes.count && bytes[i] >= 48 && bytes[i] <= 57 {
          expDigits = true
          i += 1
        }
        if !expDigits { i = expStart }
      }
      let slice = String(bytes: bytes[start..<i], encoding: .ascii) ?? ""
      guard let d = Double(slice) else { return nil }
      return CGFloat(d)
    }
  }

  private static func appendPath(_ d: String, to path: CGMutablePath) {
    var sc = PathScanner(d)
    var cx: CGFloat = 0
    var cy: CGFloat = 0
    var sx: CGFloat = 0
    var sy: CGFloat = 0
    var lastCtrlX: CGFloat = 0
    var lastCtrlY: CGFloat = 0
    var lastCmd: UInt8 = 0
    var cmd: UInt8 = 0

    while true {
      if let c = sc.nextCommand() {
        cmd = c
      } else if sc.hasNumber() && cmd != 0 {
        if cmd == 77 {
          cmd = 76
        }  // M -> L
        else if cmd == 109 {
          cmd = 108
        }  // m -> l
      } else {
        break
      }

      switch cmd {
      case 77, 109:  // M / m
        guard let x = sc.nextNumber(), let y = sc.nextNumber() else { return }
        let rel = (cmd == 109)
        cx = rel ? cx + x : x
        cy = rel ? cy + y : y
        sx = cx
        sy = cy
        path.move(to: CGPoint(x: cx, y: cy))
        lastCtrlX = cx
        lastCtrlY = cy
      case 76, 108:  // L / l
        guard let x = sc.nextNumber(), let y = sc.nextNumber() else { return }
        let rel = (cmd == 108)
        cx = rel ? cx + x : x
        cy = rel ? cy + y : y
        path.addLine(to: CGPoint(x: cx, y: cy))
        lastCtrlX = cx
        lastCtrlY = cy
      case 72, 104:  // H / h
        guard let x = sc.nextNumber() else { return }
        cx = (cmd == 104) ? cx + x : x
        path.addLine(to: CGPoint(x: cx, y: cy))
        lastCtrlX = cx
        lastCtrlY = cy
      case 86, 118:  // V / v
        guard let y = sc.nextNumber() else { return }
        cy = (cmd == 118) ? cy + y : y
        path.addLine(to: CGPoint(x: cx, y: cy))
        lastCtrlX = cx
        lastCtrlY = cy
      case 67, 99:  // C / c
        guard let x1 = sc.nextNumber(), let y1 = sc.nextNumber(),
          let x2 = sc.nextNumber(), let y2 = sc.nextNumber(),
          let x = sc.nextNumber(), let y = sc.nextNumber()
        else { return }
        let rel = (cmd == 99)
        let c1 = CGPoint(x: rel ? cx + x1 : x1, y: rel ? cy + y1 : y1)
        let c2 = CGPoint(x: rel ? cx + x2 : x2, y: rel ? cy + y2 : y2)
        let p = CGPoint(x: rel ? cx + x : x, y: rel ? cy + y : y)
        path.addCurve(to: p, control1: c1, control2: c2)
        lastCtrlX = c2.x
        lastCtrlY = c2.y
        cx = p.x
        cy = p.y
      case 83, 115:  // S / s
        guard let x2 = sc.nextNumber(), let y2 = sc.nextNumber(),
          let x = sc.nextNumber(), let y = sc.nextNumber()
        else { return }
        let rel = (cmd == 115)
        let isCubicPrev = (lastCmd == 67 || lastCmd == 99 || lastCmd == 83 || lastCmd == 115)
        let c1 =
          isCubicPrev
          ? CGPoint(x: 2 * cx - lastCtrlX, y: 2 * cy - lastCtrlY) : CGPoint(x: cx, y: cy)
        let c2 = CGPoint(x: rel ? cx + x2 : x2, y: rel ? cy + y2 : y2)
        let p = CGPoint(x: rel ? cx + x : x, y: rel ? cy + y : y)
        path.addCurve(to: p, control1: c1, control2: c2)
        lastCtrlX = c2.x
        lastCtrlY = c2.y
        cx = p.x
        cy = p.y
      case 81, 113:  // Q / q
        guard let x1 = sc.nextNumber(), let y1 = sc.nextNumber(),
          let x = sc.nextNumber(), let y = sc.nextNumber()
        else { return }
        let rel = (cmd == 113)
        let c1 = CGPoint(x: rel ? cx + x1 : x1, y: rel ? cy + y1 : y1)
        let p = CGPoint(x: rel ? cx + x : x, y: rel ? cy + y : y)
        path.addQuadCurve(to: p, control: c1)
        lastCtrlX = c1.x
        lastCtrlY = c1.y
        cx = p.x
        cy = p.y
      case 84, 116:  // T / t
        guard let x = sc.nextNumber(), let y = sc.nextNumber() else { return }
        let rel = (cmd == 116)
        let isQuadPrev = (lastCmd == 81 || lastCmd == 113 || lastCmd == 84 || lastCmd == 116)
        let c1 =
          isQuadPrev ? CGPoint(x: 2 * cx - lastCtrlX, y: 2 * cy - lastCtrlY) : CGPoint(x: cx, y: cy)
        let p = CGPoint(x: rel ? cx + x : x, y: rel ? cy + y : y)
        path.addQuadCurve(to: p, control: c1)
        lastCtrlX = c1.x
        lastCtrlY = c1.y
        cx = p.x
        cy = p.y
      case 65, 97:  // A / a (elliptical arc)
        guard let rxRaw = sc.nextNumber(), let ryRaw = sc.nextNumber(),
          let xRotDeg = sc.nextNumber(),
          let largeArc = sc.nextFlag(), let sweep = sc.nextFlag(),
          let x = sc.nextNumber(), let y = sc.nextNumber()
        else { return }
        let rel = (cmd == 97)
        let ex = rel ? cx + x : x
        let ey = rel ? cy + y : y
        addSvgArc(
          to: path,
          x1: cx, y1: cy, x2: ex, y2: ey,
          rxIn: abs(rxRaw), ryIn: abs(ryRaw),
          phiDeg: xRotDeg,
          largeArc: largeArc > 0.5,
          sweep: sweep > 0.5
        )
        cx = ex
        cy = ey
        lastCtrlX = cx
        lastCtrlY = cy
      case 90, 122:  // Z / z
        path.closeSubpath()
        cx = sx
        cy = sy
        lastCtrlX = cx
        lastCtrlY = cy
      default:
        return
      }
      lastCmd = cmd
    }
  }

  private static func addSvgArc(
    to path: CGMutablePath,
    x1: CGFloat, y1: CGFloat,
    x2: CGFloat, y2: CGFloat,
    rxIn: CGFloat, ryIn: CGFloat,
    phiDeg: CGFloat,
    largeArc: Bool,
    sweep: Bool
  ) {
    if rxIn < 1e-6 || ryIn < 1e-6 {
      path.addLine(to: CGPoint(x: x2, y: y2))
      return
    }
    let phi = phiDeg * .pi / 180.0
    let cosP = cos(phi)
    let sinP = sin(phi)
    let dx2 = (x1 - x2) * 0.5
    let dy2 = (y1 - y2) * 0.5
    let x1p = cosP * dx2 + sinP * dy2
    let y1p = -sinP * dx2 + cosP * dy2

    var rx = rxIn
    var ry = ryIn
    let lam = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry)
    if lam > 1.0 {
      let s = sqrt(lam)
      rx *= s
      ry *= s
    }

    let rx2 = rx * rx
    let ry2 = ry * ry
    let num = max(0, rx2 * ry2 - rx2 * y1p * y1p - ry2 * x1p * x1p)
    let den = rx2 * y1p * y1p + ry2 * x1p * x1p
    let coef = (largeArc == sweep ? -1.0 : 1.0) * (den > 1e-12 ? sqrt(num / den) : 0.0)
    let cxp = coef * (rx * y1p / ry)
    let cyp = coef * (-ry * x1p / rx)

    let mx = (x1 + x2) * 0.5
    let my = (y1 + y2) * 0.5
    let cx = cosP * cxp - sinP * cyp + mx
    let cy = sinP * cxp + cosP * cyp + my

    func angle(_ ux: CGFloat, _ uy: CGFloat, _ vx: CGFloat, _ vy: CGFloat) -> CGFloat {
      let dot = ux * vx + uy * vy
      let len = max(1e-12, sqrt(ux * ux + uy * uy) * sqrt(vx * vx + vy * vy))
      let a = acos(max(-1.0, min(1.0, dot / len)))
      return (ux * vy - uy * vx < 0) ? -a : a
    }

    let theta1 = angle(1, 0, (x1p - cxp) / rx, (y1p - cyp) / ry)
    var dTheta = angle((x1p - cxp) / rx, (y1p - cyp) / ry, (-x1p - cxp) / rx, (-y1p - cyp) / ry)
    if !sweep && dTheta > 0 { dTheta -= 2 * .pi }
    if sweep && dTheta < 0 { dTheta += 2 * .pi }

    let segs = max(1, Int(ceil(abs(dTheta) / (.pi * 0.5))))
    let step = dTheta / CGFloat(segs)
    let alpha = (4.0 / 3.0) * tan(step * 0.25)

    var t1 = theta1
    for _ in 0..<segs {
      let t2 = t1 + step
      let c1 = cos(t1)
      let s1 = sin(t1)
      let c2 = cos(t2)
      let s2 = sin(t2)
      let p1x = c1 - alpha * s1
      let p1y = s1 + alpha * c1
      let p2x = c2 + alpha * s2
      let p2y = s2 - alpha * c2

      func mapPt(_ px: CGFloat, _ py: CGFloat) -> CGPoint {
        let ex = rx * px
        let ey = ry * py
        return CGPoint(x: cosP * ex - sinP * ey + cx, y: sinP * ex + cosP * ey + cy)
      }
      path.addCurve(to: mapPt(c2, s2), control1: mapPt(p1x, p1y), control2: mapPt(p2x, p2y))
      t1 = t2
    }
  }
}
