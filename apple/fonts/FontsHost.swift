import CoreText
import Foundation
import ObjectiveC
import UIKit

/// Session-scoped custom font stack resolver and bundled `.ttf`/`.otf` registrar (`LLP 1019`, `P9`, `P12`).
///
/// Compiled ONLY when the app declares custom font stacks (`Plan.stacks.len() > 8`) or ships
/// bundled fonts under `assets/fonts/`, or in resident development hosts. Zero bytes in `apps/hello`.
/// Loads `font-stacks.json` (stack ordinal -> ordered CSS family list) and registers bundled
/// `.ttf`/`.otf` fonts via `CTFontManagerRegisterFontsForURL(.process)` so both Tier-1 UIKit
/// (`UILabel` / `TextMeasurement.swift`) and Tier-2 CoreText (`CoreTextShaper`) resolve custom
/// bundled faces before first layout.
final class CustomFontsHost {
  private struct DeclaredFace {
    let source: String
    let weight: UInt32
    let weightMax: UInt32
    let italic: Bool
  }

  private let stacks: [UInt32: [String]]
  private let declaredFaces: [String: [DeclaredFace]]
  private let lock = NSLock()
  private var registeredFonts = false
  private var sourcePostScript: [String: String] = [:]
  private var familyPostScript: [String: String] = [:]
  private var uiFontCache: [FontKey: UIFont] = [:]
  private var ctFontCache: [FontKey: CTFont] = [:]

  private struct FontKey: Hashable {
    let family: UInt32
    let sizeBits: UInt32
    let weight: UInt32
    let slant: UInt32
  }

  private init(stacks: [UInt32: [String]], declaredFaces: [String: [DeclaredFace]]) {
    self.stacks = stacks
    self.declaredFaces = declaredFaces
    registerBundledFontsIfNeeded()
  }

  /// Session-scoped instance attached to a `SessionView` (or lazily loaded from `Bundle.main`
  /// on `StyledTextMeasurer` / `WorkerCoreTextMeasurer` without global mutable state).
  static func loadFromBundle() -> CustomFontsHost {
    var parsedStacks: [UInt32: [String]] = [:]
    var parsedFaces: [String: [DeclaredFace]] = [:]
    if let url = Bundle.main.url(forResource: "font-stacks", withExtension: "json"),
      let data = try? Data(contentsOf: url),
      let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    {
      let rawStacks = (obj["stacks"] as? [String: [String]]) ?? (obj as? [String: [String]]) ?? [:]
      for (k, v) in rawStacks {
        if let id = UInt32(k), !v.isEmpty {
          parsedStacks[id] = v
        }
      }
      if let rawFaces = obj["faces"] as? [String: [[String: Any]]] {
        for (famName, list) in rawFaces {
          let faces: [DeclaredFace] = list.compactMap { entry in
            guard let source = entry["source"] as? String, !source.isEmpty else { return nil }
            let weight = (entry["weight"] as? NSNumber)?.uint32Value ?? 400
            let weightMax = (entry["weightMax"] as? NSNumber)?.uint32Value ?? weight
            let italic = (entry["italic"] as? Bool) ?? false
            return DeclaredFace(
              source: source, weight: weight, weightMax: weightMax, italic: italic)
          }
          if !faces.isEmpty {
            parsedFaces[Self.normalize(famName)] = faces
          }
        }
      }
    }
    return CustomFontsHost(stacks: parsedStacks, declaredFaces: parsedFaces)
  }

  private func registerBundledFontsIfNeeded() {
    lock.lock()
    defer { lock.unlock() }
    if registeredFonts { return }
    registeredFonts = true
    var entries: [(String, URL)] = []
    var seen = Set<URL>()
    if let plistFonts = Bundle.main.object(forInfoDictionaryKey: "UIAppFonts") as? [String] {
      for rel in plistFonts {
        if let url = Bundle.main.resourceURL?.appendingPathComponent(rel),
          FileManager.default.fileExists(atPath: url.path), seen.insert(url).inserted
        {
          entries.append((rel, url))
        }
      }
    }
    for (_, list) in declaredFaces {
      for face in list {
        if let url = Bundle.main.resourceURL?.appendingPathComponent(face.source),
          FileManager.default.fileExists(atPath: url.path), seen.insert(url).inserted
        {
          entries.append((face.source, url))
        }
      }
    }
    if let fontsDir = Bundle.main.resourceURL?.appendingPathComponent("assets/fonts"),
      let enumerator = FileManager.default.enumerator(
        at: fontsDir, includingPropertiesForKeys: nil)
    {
      for case let url as URL in enumerator {
        let ext = url.pathExtension.lowercased()
        if (ext == "ttf" || ext == "otf") && seen.insert(url).inserted {
          let rel =
            "assets/fonts/"
            + url.path.replacingOccurrences(of: fontsDir.path + "/", with: "")
          entries.append((rel, url))
        }
      }
    }
    entries.sort { $0.0 < $1.0 }
    for (rel, url) in entries {
      CTFontManagerRegisterFontsForURL(url as CFURL, .process, nil)
      if let descs = CTFontManagerCreateFontDescriptorsFromURL(url as CFURL) as? [CTFontDescriptor]
      {
        for desc in descs {
          let ps = CTFontDescriptorCopyAttribute(desc, kCTFontNameAttribute) as? String ?? ""
          let fam = CTFontDescriptorCopyAttribute(desc, kCTFontFamilyNameAttribute) as? String ?? ""
          let stem = url.deletingPathExtension().lastPathComponent
          if !ps.isEmpty {
            if sourcePostScript[rel] == nil { sourcePostScript[rel] = ps }
            let normPs = Self.normalize(ps)
            if familyPostScript[normPs] == nil { familyPostScript[normPs] = ps }
            if !fam.isEmpty {
              let normFam = Self.normalize(fam)
              if familyPostScript[normFam] == nil { familyPostScript[normFam] = ps }
            }
            let normStem = Self.normalize(stem)
            if familyPostScript[normStem] == nil { familyPostScript[normStem] = ps }
          }
        }
      }
    }
  }

  private static func normalize(_ s: String) -> String {
    var out = ""
    out.reserveCapacity(s.count)
    for scalar in s.unicodeScalars {
      if CharacterSet.alphanumerics.contains(scalar) {
        out.append(String(scalar).lowercased())
      }
    }
    return out
  }

  func resolveUIFont(family: UInt32, size: CGFloat, weight: UInt32, slant: UInt32) -> UIFont? {
    guard family >= 3 else { return nil }
    let key = FontKey(
      family: family, sizeBits: Float(size).bitPattern, weight: weight, slant: slant)
    lock.lock()
    if let hit = uiFontCache[key] {
      lock.unlock()
      return hit
    }
    let psMap = familyPostScript
    let srcMap = sourcePostScript
    lock.unlock()

    let resolved: UIFont?
    if family < 8 {
      resolved = resolveGenericUIFont(family: family, size: size, weight: weight, slant: slant)
    } else if let members = stacks[family] {
      resolved = resolveStackUIFont(
        members: members, size: size, weight: weight, slant: slant, psMap: psMap, srcMap: srcMap)
    } else {
      resolved = nil
    }
    if let resolved {
      lock.lock()
      if uiFontCache.count >= 128 { uiFontCache.removeAll(keepingCapacity: true) }
      uiFontCache[key] = resolved
      lock.unlock()
    }
    return resolved
  }

  func resolveCTFont(family: UInt32, size: CGFloat, weight: UInt32, slant: UInt32) -> CTFont? {
    guard family >= 3 else { return nil }
    let key = FontKey(
      family: family, sizeBits: Float(size).bitPattern, weight: weight, slant: slant)
    lock.lock()
    if let hit = ctFontCache[key] {
      lock.unlock()
      return hit
    }
    let psMap = familyPostScript
    let srcMap = sourcePostScript
    lock.unlock()
    let resolved: CTFont?
    if family < 8 {
      resolved = Self.resolveGenericCTFont(family: family, size: size, weight: weight, slant: slant)
    } else if let members = stacks[family] {
      resolved = resolveStackCTFont(
        members: members, size: size, weight: weight, slant: slant, psMap: psMap, srcMap: srcMap)
    } else {
      resolved = nil
    }
    if let resolved {
      lock.lock()
      if ctFontCache.count >= 128 { ctFontCache.removeAll(keepingCapacity: true) }
      ctFontCache[key] = resolved
      lock.unlock()
    }
    return resolved
  }

  private static func resolveGenericCTFont(
    family: UInt32, size: CGFloat, weight: UInt32, slant: UInt32
  ) -> CTFont {
    let base: CTFont
    if family == 5 || family == 6 {
      base =
        CTFontCreateUIFontForLanguage(.userFixedPitch, size, nil)
        ?? CTFontCreateUIFontForLanguage(.system, size, nil)!
    } else if family == 3 || family == 4 {
      base = CTFontCreateWithName("Georgia" as CFString, size, nil)
    } else if family == 7 {
      base = CTFontCreateWithName("AvenirNext-Regular" as CFString, size, nil)
    } else {
      base = CTFontCreateUIFontForLanguage(.system, size, nil)!
    }
    var traits: [CFString: Any] = [:]
    if weight != 0 && weight != 400 {
      let stops: [CGFloat] = [-0.8, -0.6, -0.4, 0.0, 0.23, 0.3, 0.4, 0.56, 0.62]
      let p = min(8.0, max(0.0, CGFloat(weight) / 100.0 - 1.0))
      let lo = Int(p)
      let hi = min(8, lo + 1)
      traits[kCTFontWeightTrait] = stops[lo] + (stops[hi] - stops[lo]) * (p - CGFloat(lo))
    }
    if slant == 1 {
      traits[kCTFontSymbolicTrait] = CTFontSymbolicTraits.traitItalic.rawValue
    }
    guard !traits.isEmpty else { return base }
    let desc = CTFontDescriptorCreateWithAttributes(
      [kCTFontTraitsAttribute: traits] as CFDictionary)
    return CTFontCreateCopyWithAttributes(base, size, nil, desc)
  }

  private func resolveStackCTFont(
    members: [String], size: CGFloat, weight: UInt32, slant: UInt32, psMap: [String: String],
    srcMap: [String: String]
  ) -> CTFont? {
    var resolved: [CTFont] = []
    for member in members {
      let font: CTFont?
      switch member.lowercased() {
      case "system-ui", "-apple-system", "ui-sans-serif", "sans-serif":
        font = Self.resolveGenericCTFont(family: 0, size: size, weight: weight, slant: slant)
      case "ui-serif", "serif":
        font = Self.resolveGenericCTFont(family: 4, size: size, weight: weight, slant: slant)
      case "ui-monospace", "monospace":
        font = Self.resolveGenericCTFont(family: 6, size: size, weight: weight, slant: slant)
      case "ui-rounded":
        font = Self.resolveGenericCTFont(family: 7, size: size, weight: weight, slant: slant)
      default:
        font = resolveNamedCTFont(
          member, size: size, weight: weight, slant: slant, psMap: psMap, srcMap: srcMap)
      }
      if let font { resolved.append(font) }
    }
    guard let primary = resolved.first else { return nil }
    if resolved.count == 1 { return primary }
    let cascade = resolved.dropFirst().map { CTFontCopyFontDescriptor($0) } as CFArray
    let desc = CTFontDescriptorCreateWithAttributes(
      [kCTFontCascadeListAttribute: cascade] as CFDictionary)
    return CTFontCreateCopyWithAttributes(primary, size, nil, desc)
  }

  private func resolveNamedCTFont(
    _ name: String, size: CGFloat, weight: UInt32, slant: UInt32, psMap: [String: String],
    srcMap: [String: String]
  ) -> CTFont? {
    let norm = Self.normalize(name)
    if let faces = declaredFaces[norm], !faces.isEmpty {
      let wantWeight = weight == 0 ? 400 : weight
      let wantItalic = slant == 1
      if let best = faces.min(by: {
        faceScore($0, wantWeight: wantWeight, wantItalic: wantItalic)
          < faceScore($1, wantWeight: wantWeight, wantItalic: wantItalic)
      }), let ps = srcMap[best.source] {
        return applyCTTraits(
          CTFontCreateWithName(ps as CFString, size, nil), size: size, weight: weight, slant: slant)
      }
    }
    if let ps = psMap[norm] {
      return applyCTTraits(
        CTFontCreateWithName(ps as CFString, size, nil), size: size, weight: weight, slant: slant)
    }
    let candidate = CTFontCreateWithName(name as CFString, size, nil)
    let ps = CTFontCopyPostScriptName(candidate) as String
    let fam = CTFontCopyFamilyName(candidate) as String
    if Self.normalize(ps) == norm || Self.normalize(fam) == norm {
      return applyCTTraits(candidate, size: size, weight: weight, slant: slant)
    }
    return nil
  }

  private func applyCTTraits(_ font: CTFont, size: CGFloat, weight: UInt32, slant: UInt32) -> CTFont
  {
    var mask: CTFontSymbolicTraits = []
    if slant == 1 { mask.insert(.traitItalic) }
    if weight >= 600 { mask.insert(.traitBold) }
    guard !mask.isEmpty else { return font }
    return CTFontCreateCopyWithSymbolicTraits(font, size, nil, mask, mask) ?? font
  }

  private func resolveGenericUIFont(
    family: UInt32, size: CGFloat, weight: UInt32, slant: UInt32
  ) -> UIFont {
    let w = weight == 0 ? UIFont.Weight.regular : Self.cssWeight(weight)
    let base: UIFont
    switch family {
    case 5, 6:
      base = UIFont.monospacedSystemFont(ofSize: size, weight: w)
    case 3, 4, 7:
      let sys = UIFont.systemFont(ofSize: size, weight: w)
      base =
        sys.fontDescriptor.withDesign(family == 7 ? .rounded : .serif)
        .map { UIFont(descriptor: $0, size: size) } ?? sys
    default:
      base = UIFont.systemFont(ofSize: size, weight: w)
    }
    if slant == 1,
      let desc = base.fontDescriptor.withSymbolicTraits(
        base.fontDescriptor.symbolicTraits.union(.traitItalic))
    {
      return UIFont(descriptor: desc, size: size)
    }
    return base
  }

  private static func cssWeight(_ css: UInt32) -> UIFont.Weight {
    let w: [UIFont.Weight] = [
      .ultraLight, .thin, .light, .regular, .medium, .semibold, .bold, .heavy, .black,
    ]
    let p = min(8, max(0, CGFloat(css) / 100 - 1))
    let (lo, hi) = (Int(p), min(8, Int(p) + 1))
    return UIFont.Weight(
      rawValue: w[lo].rawValue + (w[hi].rawValue - w[lo].rawValue) * (p - CGFloat(lo)))
  }

  private func resolveStackUIFont(
    members: [String], size: CGFloat, weight: UInt32, slant: UInt32, psMap: [String: String],
    srcMap: [String: String]
  ) -> UIFont? {
    var resolved: [UIFont] = []
    for member in members {
      let font: UIFont?
      switch member.lowercased() {
      case "system-ui", "-apple-system", "ui-sans-serif", "sans-serif":
        font = resolveGenericUIFont(family: 0, size: size, weight: weight, slant: slant)
      case "ui-serif", "serif":
        font = resolveGenericUIFont(family: 4, size: size, weight: weight, slant: slant)
      case "ui-monospace", "monospace":
        font = resolveGenericUIFont(family: 6, size: size, weight: weight, slant: slant)
      case "ui-rounded":
        font = resolveGenericUIFont(family: 7, size: size, weight: weight, slant: slant)
      default:
        font = resolveNamedUIFont(
          member, size: size, weight: weight, slant: slant, psMap: psMap, srcMap: srcMap)
      }
      if let font {
        resolved.append(font)
      }
    }
    guard let primary = resolved.first else { return nil }
    if resolved.count == 1 { return primary }
    let cascade = resolved.dropFirst().map { $0.fontDescriptor }
    let desc = primary.fontDescriptor.addingAttributes([.cascadeList: cascade])
    return UIFont(descriptor: desc, size: size)
  }

  private func resolveNamedUIFont(
    _ name: String, size: CGFloat, weight: UInt32, slant: UInt32, psMap: [String: String],
    srcMap: [String: String]
  ) -> UIFont? {
    let norm = Self.normalize(name)
    // 1. Author-declared `font "Brand" = "assets/fonts/body.otf"` face records take priority.
    if let faces = declaredFaces[norm], !faces.isEmpty {
      let wantWeight = weight == 0 ? 400 : weight
      let wantItalic = slant == 1
      let best = faces.min { a, b in
        let aScore = faceScore(a, wantWeight: wantWeight, wantItalic: wantItalic)
        let bScore = faceScore(b, wantWeight: wantWeight, wantItalic: wantItalic)
        return aScore < bScore
      }
      if let best, let ps = srcMap[best.source], let bundled = UIFont(name: ps, size: size) {
        return applyTraits(to: bundled, size: size, weight: weight, slant: slant)
      }
    }
    if let direct = UIFont(name: name, size: size), UIFont.fontNames(forFamilyName: name).count <= 1
    {
      return applyTraits(to: direct, size: size, weight: weight, slant: slant)
    }
    let familyMatches = UIFont.fontNames(forFamilyName: name)
    if !familyMatches.isEmpty {
      let wantBold = weight >= 600
      let wantItalic = slant == 1
      let scored = familyMatches.compactMap { fontName -> (Int, UIFont)? in
        guard let candidate = UIFont(name: fontName, size: size) else { return nil }
        let sym = candidate.fontDescriptor.symbolicTraits
        let isBold = sym.contains(.traitBold)
        let isItalic = sym.contains(.traitItalic)
        let penalty = (isBold == wantBold ? 0 : 2) + (isItalic == wantItalic ? 0 : 1)
        return (penalty, candidate)
      }
      if let best = scored.min(by: { $0.0 < $1.0 })?.1 {
        return best
      }
    }
    if let ps = psMap[norm], let bundled = UIFont(name: ps, size: size) {
      return applyTraits(to: bundled, size: size, weight: weight, slant: slant)
    }
    let desc = UIFontDescriptor(fontAttributes: [.family: name])
    let candidate = UIFont(descriptor: desc, size: size)
    if Self.normalize(candidate.familyName) == norm || Self.normalize(candidate.fontName) == norm {
      return applyTraits(to: candidate, size: size, weight: weight, slant: slant)
    }
    return nil
  }

  private func faceScore(_ face: DeclaredFace, wantWeight: UInt32, wantItalic: Bool) -> Int {
    let slantPenalty = face.italic == wantItalic ? 0 : 1000
    let dist: Int
    if wantWeight >= face.weight && wantWeight <= face.weightMax {
      dist = 0
    } else if wantWeight < face.weight {
      dist = Int(face.weight - wantWeight)
    } else {
      dist = Int(wantWeight - face.weightMax)
    }
    return slantPenalty + dist
  }

  private func applyTraits(to font: UIFont, size: CGFloat, weight: UInt32, slant: UInt32) -> UIFont
  {
    var traits = font.fontDescriptor.symbolicTraits
    if slant == 1 { traits.insert(.traitItalic) }
    if weight >= 600 { traits.insert(.traitBold) }
    if traits != font.fontDescriptor.symbolicTraits,
      let desc = font.fontDescriptor.withSymbolicTraits(traits)
    {
      let updated = UIFont(descriptor: desc, size: size)
      if updated.familyName == font.familyName {
        return updated
      }
    }
    return font
  }
}

private final class CustomFontsAssociationKey {}
private let customFontsHostKey = CustomFontsAssociationKey()

extension SessionView {
  var customFontsHost: CustomFontsHost {
    if let held = objc_getAssociatedObject(
      self, Unmanaged.passUnretained(customFontsHostKey).toOpaque()) as? CustomFontsHost
    {
      return held
    }
    let created = CustomFontsHost.loadFromBundle()
    objc_setAssociatedObject(
      self, Unmanaged.passUnretained(customFontsHostKey).toOpaque(), created,
      .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    return created
  }

  func prepareCustomFontsHost() {
    _ = customFontsHost
  }

  func resolveSessionFontFamily(_ id: UInt32, fallback: UIFont) -> UIFont {
    #if TYPOGRAPHY
      guard let row = textStyle(id), row.family >= 3 else { return fallback }
      let effectiveWeight: UInt32 =
        row.weight != 0
        ? row.weight
        : (fallback.fontDescriptor.symbolicTraits.contains(.traitBold) ? 700 : 0)
      guard
        let resolved = customFontsHost.resolveUIFont(
          family: row.family, size: fallback.pointSize, weight: effectiveWeight, slant: row.slant)
      else {
        return fallback
      }
      if row.numeric == SceneKernelFontVariantNumeric.tabularnums.rawValue {
        let t: [UIFontDescriptor.FeatureKey: Int] = [
          .type: kNumberSpacingType, .selector: kMonospacedNumbersSelector,
        ]
        let desc = resolved.fontDescriptor.addingAttributes([.featureSettings: [t]])
        return UIFont(descriptor: desc, size: fallback.pointSize)
      }
      return resolved
    #else
      return fallback
    #endif
  }

  func detachCustomFontsHost() {
    objc_setAssociatedObject(
      self, Unmanaged.passUnretained(customFontsHostKey).toOpaque(), nil,
      .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }
}

private final class MeasurerFontsAssociationKey {}
private let measurerFontsHostKey = MeasurerFontsAssociationKey()

func measurerCustomFontsHost(for owner: AnyObject) -> CustomFontsHost {
  if let held = objc_getAssociatedObject(
    owner, Unmanaged.passUnretained(measurerFontsHostKey).toOpaque()) as? CustomFontsHost
  {
    return held
  }
  let created = CustomFontsHost.loadFromBundle()
  objc_setAssociatedObject(
    owner, Unmanaged.passUnretained(measurerFontsHostKey).toOpaque(), created,
    .OBJC_ASSOCIATION_RETAIN)
  return created
}

private final class WorkerFontsAssociationKey {}
private let workerFontsHostKey = WorkerFontsAssociationKey()

func workerCustomFontsHost(for owner: AnyObject) -> CustomFontsHost {
  if let held = objc_getAssociatedObject(
    owner, Unmanaged.passUnretained(workerFontsHostKey).toOpaque()) as? CustomFontsHost
  {
    return held
  }
  let created = CustomFontsHost.loadFromBundle()
  objc_setAssociatedObject(
    owner, Unmanaged.passUnretained(workerFontsHostKey).toOpaque(), created,
    .OBJC_ASSOCIATION_RETAIN)
  return created
}
