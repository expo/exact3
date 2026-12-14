#if canImport(UIKit)
  import UIKit
  typealias SymbolInk = UIColor
  typealias SymbolConfig = UIImage.SymbolConfiguration
#else
  import AppKit
  typealias SymbolInk = NSColor
  typealias SymbolConfig = NSImage.SymbolConfiguration
#endif

private func symbolInk(_ light: UInt32, _ dark: UInt32, _ role: UInt32) -> SymbolInk {
  if let color = nativeSymbolInk(role) { return color }
  func rgba(_ packed: UInt32) -> SymbolInk {
    SymbolInk(
      red: CGFloat(packed >> 24) / 255, green: CGFloat(packed >> 16 & 255) / 255,
      blue: CGFloat(packed >> 8 & 255) / 255, alpha: CGFloat(packed & 255) / 255)
  }
  if light == dark { return rgba(light) }
  #if canImport(UIKit)
    return UIColor { rgba($0.userInterfaceStyle == .dark ? dark : light) }
  #else
    return NSColor(name: nil) {
      rgba($0.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? dark : light)
    }
  #endif
}

func symbolForeground(_ style: ExactSceneImageStyle?) -> SymbolInk? {
  guard let role = style?.symbol_ink, role != 0 else { return nil }
  return nativeSymbolInk(role)
}

func symbolPaint(_ style: ExactSceneImageStyle?, _ tint: SymbolInk?) -> SymbolConfig? {
  guard let s = style, let mode = SceneKernelSymbolRendering(rawValue: s.symbol_rendering) else {
    return nil
  }
  switch mode {
  case .monochrome: return nil
  case .multicolor: return .preferringMulticolor()
  case .hierarchical:
    if let tint { return SymbolConfig(hierarchicalColor: tint) }
    #if canImport(UIKit)
      return SymbolConfig(hierarchicalColor: .tintColor)
    #else
      return .preferringHierarchical()
    #endif
  case .palette:
    guard s.palette_count > 0 else { return nil }
    var colors = [symbolInk(s.palette_1_light, s.palette_1_dark, s.palette_1_role)]
    if s.palette_count > 1 {
      colors.append(symbolInk(s.palette_2_light, s.palette_2_dark, s.palette_2_role))
    }
    if s.palette_count > 2 {
      colors.append(symbolInk(s.palette_3_light, s.palette_3_dark, s.palette_3_role))
    }
    return SymbolConfig(paletteColors: colors)
  }
}
