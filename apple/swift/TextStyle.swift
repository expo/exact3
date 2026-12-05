import UIKit

func textWeight(_ css: UInt32) -> UIFont.Weight {
  let w: [UIFont.Weight] = [
    .ultraLight, .thin, .light, .regular, .medium, .semibold, .bold, .heavy, .black,
  ]
  let p = min(8, max(0, CGFloat(css) / 100 - 1))
  let (lo, hi) = (Int(p), min(8, Int(p) + 1))
  return UIFont.Weight(
    rawValue: w[lo].rawValue + (w[hi].rawValue - w[lo].rawValue) * (p - CGFloat(lo)))
}
extension SessionView {
  func textStyle(_ id: UInt32) -> ExactSceneTextStyle? { snapshot?.row(id, .textstyle) }
  func styledFont(_ id: UInt32, _ font: UIFont) -> UIFont {
    let row = textStyle(id)
    let weight: UInt32 =
      row.map {
        $0.weight != 0 && !seeded("dropped-weight")
          && !(seeded("inherited-weight-lost") && $0.own_weight == 0) ? $0.weight : 0
      } ?? 0
    #if TYPOGRAPHY
      return cachedTypographyFont(
        font, weight, seeded("italic-dropped") ? 0 : row?.slant ?? 0,
        seeded("tabular-figures-dropped") ? 0 : row?.numeric ?? 0)
    #else
      return weight == 0 ? font : .systemFont(ofSize: font.pointSize, weight: textWeight(weight))
    #endif
  }
  private func applyAlignment(_ label: UILabel, _ id: UInt32) {
    let a = textStyle(id)?.alignment ?? 0
    let next = a == 0 || seeded("dropped-alignment") ? .natural : textAlignment(a - 1)
    if label.textAlignment != next { label.textAlignment = next }
  }
  #if TYPOGRAPHY
    func applyLabel(_ label: UILabel, _ id: UInt32) {
      let f = platformFont(id)
      if label.font != f { label.font = f }
      applyAlignment(label, id)
      applyTypography(label, id, text: snapshot?.text(id) ?? "")
    }
    func styleText(_ label: UILabel, _ id: UInt32) {
      applyAlignment(label, id)
      applyTypography(label, id)
    }
  #else
    func applyLabel(_ label: UILabel, _ id: UInt32) {
      let (f, t) = (platformFont(id), snapshot?.text(id) ?? "")
      if label.font != f { label.font = f }
      if label.text != t { label.text = t }
      styleText(label, id)
    }
    func styleText(_ label: UILabel, _ id: UInt32) { applyAlignment(label, id) }
  #endif
}
