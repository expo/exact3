import UIKit

func textWeight(_ css: UInt32) -> UIFont.Weight {
  let weights: [UIFont.Weight] = [
    .ultraLight, .thin, .light, .regular, .medium, .semibold, .bold, .heavy, .black,
  ]
  let pos = min(8, max(0, CGFloat(css) / 100 - 1))
  let (lo, hi) = (Int(pos), min(8, Int(pos) + 1))
  return UIFont.Weight(
    rawValue: weights[lo].rawValue + (weights[hi].rawValue - weights[lo].rawValue)
      * (pos - CGFloat(lo)))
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
      let font = platformFont(id)
      if label.font != font { label.font = font }
      applyAlignment(label, id)
      applyTypography(label, id, text: snapshot?.text(id) ?? "")
    }
    func styleText(_ label: UILabel, _ id: UInt32) {
      applyAlignment(label, id)
      applyTypography(label, id)
    }
  #else
    func applyLabel(_ label: UILabel, _ id: UInt32) {
      let font = platformFont(id)
      if label.font != font { label.font = font }
      let text = snapshot?.text(id) ?? ""
      if label.text != text { label.text = text }
      styleText(label, id)
    }
    func styleText(_ label: UILabel, _ id: UInt32) {
      applyAlignment(label, id)
    }
  #endif
}
