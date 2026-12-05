import UIKit

func textWeight(_ css: UInt32) -> UIFont.Weight {
  let weights: [UIFont.Weight] = [
    .ultraLight, .thin, .light, .regular, .medium, .semibold, .bold, .heavy, .black,
  ]
  let position = min(8, max(0, CGFloat(css) / 100 - 1))
  let low = Int(position)
  let high = min(8, low + 1)
  return UIFont.Weight(
    rawValue: weights[low].rawValue + (weights[high].rawValue - weights[low].rawValue)
      * (position - CGFloat(low)))
}
extension SessionView {
  func textStyle(_ id: UInt32) -> ExactSceneTextStyle? { snapshot?.row(id, .textstyle) }
  func styledFont(_ id: UInt32, _ font: UIFont) -> UIFont {
    #if TYPOGRAPHY
      let row = textStyle(id)
      let traits = font.fontDescriptor.object(forKey: .traits) as? [UIFontDescriptor.TraitKey: Any]
      var weight = UIFont.Weight(
        rawValue: CGFloat((traits?[.weight] as? NSNumber)?.doubleValue ?? 0))
      if let row = row, row.weight != 0 {
        weight = textWeight(row.weight)
      }
      let base = UIFont.systemFont(ofSize: font.pointSize, weight: weight)
      return typographyFont(base, row?.slant ?? 0, row?.numeric ?? 0)
    #else
      guard let row = textStyle(id), row.weight != 0 else { return font }
      return .systemFont(ofSize: font.pointSize, weight: textWeight(row.weight))
    #endif
  }
  func styleText(_ label: UILabel, _ id: UInt32) {
    let alignment = textStyle(id)?.alignment ?? 0
    label.textAlignment = alignment == 0 ? .natural : textAlignment(alignment - 1)
    #if TYPOGRAPHY
      applyTypography(label, id)
    #endif
  }
}
