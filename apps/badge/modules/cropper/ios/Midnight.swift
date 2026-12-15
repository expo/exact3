import UIKit

/// A square illustration so the example needs neither a network nor access to Photos.
@MainActor func midnight() -> UIImage {
  let format = UIGraphicsImageRendererFormat()
  format.scale = 2
  return UIGraphicsImageRenderer(size: CGSize(width: 480, height: 480), format: format).image {
    ctx in
    let pen = ctx.cgContext
    let fur = 0x212137
    let cream = 0xFFF6C8
    let peach = 0xFFBBA6
    let mint = 0x80E2C1
    func color(_ rgb: Int) -> CGColor {
      UIColor(
        red: CGFloat(rgb >> 16) / 255, green: CGFloat(rgb >> 8 & 255) / 255,
        blue: CGFloat(rgb & 255) / 255, alpha: 1
      ).cgColor
    }
    func oval(_ ink: Int, _ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat) {
      pen.setFillColor(color(ink))
      pen.fillEllipse(in: CGRect(x: x - w / 2, y: y - h / 2, width: w, height: h))
    }
    func polygon(_ ink: Int, _ points: (CGFloat, CGFloat)...) {
      pen.setFillColor(color(ink))
      pen.addLines(between: points.map { CGPoint(x: $0.0, y: $0.1) })
      pen.fillPath()
    }
    pen.setFillColor(color(0xFCD55A))
    pen.fill(CGRect(x: 0, y: 0, width: 480, height: 480))
    for (x, y, r) in [
      (53, 110, 20), (235, 58, 14), (430, 157, 12), (52, 349, 11), (402, 380, 24), (95, 434, 9),
    ] as [(CGFloat, CGFloat, CGFloat)] {
      polygon(
        cream, (x, y - r * 1.4), (x + r * 0.25, y - r * 0.3), (x + r, y),
        (x + r * 0.25, y + r * 0.3),
        (x, y + r * 1.4), (x - r * 0.25, y + r * 0.3), (x - r, y), (x - r * 0.25, y - r * 0.3))
    }
    oval(fur, 240, 467, 276, 330)
    pen.saveGState()
    pen.clip(to: CGRect(x: 0, y: 380, width: 480, height: 100))
    oval(0xF35D3F, 240, 467, 276, 330)
    pen.addEllipse(in: CGRect(x: 102, y: 302, width: 276, height: 330))
    pen.clip()
    pen.setFillColor(color(cream))
    for y in [399, 435, 471] { pen.fill(CGRect(x: 0, y: y, width: 480, height: 12)) }
    pen.restoreGState()
    polygon(fur, (95, 213), (117, 66), (224, 147))
    polygon(fur, (256, 147), (363, 66), (385, 213))
    polygon(peach, (122, 172), (133, 106), (188, 148))
    polygon(peach, (292, 148), (347, 106), (358, 172))
    oval(fur, 240, 240, 319, 239)
    pen.setLineCap(.round)
    pen.setLineWidth(4)
    pen.setStrokeColor(color(fur))
    for side: CGFloat in [-1, 1] {
      for slope: CGFloat in [-1, 0, 1] {
        pen.move(to: CGPoint(x: 240 + side * 115, y: 282 + slope * 11))
        pen.addLine(to: CGPoint(x: 240 + side * 200, y: 284 + slope * 31))
        pen.strokePath()
      }
      let x = 240 + side * 70
      oval(mint, x, 232, 122, 122)
      oval(fur, x, 232, 105, 105)
      oval(cream, x, 232, 87, 87)
      oval(fur, x + 7, 226, 38, 72)
      oval(0xFFFFFF, x + 13, 208, 12, 12)
    }
    pen.setFillColor(color(mint))
    pen.fill(CGRect(x: 228, y: 226, width: 24, height: 9))
    polygon(peach, (224, 275), (256, 275), (240, 292))
    pen.setStrokeColor(color(cream))
    for x: CGFloat in [227, 253] {
      pen.addArc(
        center: CGPoint(x: x, y: 293), radius: 13, startAngle: 0, endAngle: .pi, clockwise: false)
      pen.strokePath()
    }
  }
}
