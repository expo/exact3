import AppKit
import CoreText
import Foundation

/// Session-scoped custom bundled font registry (`LLP 1019`, `P12`) loading `Resources/font-stacks.json`
/// and registering bundled `.ttf`/`.otf`/`.woff2` faces into the process via CoreText.
final class MacCustomFontRegistry {
  /// Immutable read-only bundle font map for stateless `ExactStyledMeasure` callbacks (`P12`).
  static let sharedReadOnly = MacCustomFontRegistry()

  struct FaceSpec {
    let postScriptName: String
    let weight: Int
    let weightMax: Int
    let italic: Bool
  }

  private let stacks: [UInt32: [String]]
  private let facesByFamily: [String: [FaceSpec]]

  init() {
    var parsedStacks: [UInt32: [String]] = [:]
    var parsedFaces: [String: [FaceSpec]] = [:]
    if let resDir = Bundle.main.resourceURL,
      let jsonURL = Bundle.main.url(forResource: "font-stacks", withExtension: "json"),
      let data = try? Data(contentsOf: jsonURL),
      let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    {
      if let rawStacks = obj["stacks"] as? [String: [String]] {
        for (k, v) in rawStacks {
          if let idx = UInt32(k) { parsedStacks[idx] = v }
        }
      }
      if let rawFaces = obj["faces"] as? [String: [[String: Any]]] {
        for (fam, list) in rawFaces {
          var specs: [FaceSpec] = []
          for item in list {
            guard let src = item["source"] as? String else { continue }
            let url = resDir.appendingPathComponent(src)
            guard
              let descriptors = CTFontManagerCreateFontDescriptorsFromURL(url as CFURL)
                as? [CTFontDescriptor], let descriptor = descriptors.first,
              let postScriptName = CTFontDescriptorCopyAttribute(descriptor, kCTFontNameAttribute)
                as? String, !postScriptName.isEmpty
            else { continue }
            CTFontManagerRegisterFontsForURL(url as CFURL, .process, nil)
            let w = (item["weight"] as? NSNumber)?.intValue ?? 400
            let wMax = (item["weightMax"] as? NSNumber)?.intValue ?? w
            let italic = (item["italic"] as? NSNumber)?.boolValue ?? false
            specs.append(
              FaceSpec(
                postScriptName: postScriptName,
                weight: w, weightMax: wMax, italic: italic)
            )
          }
          if !specs.isEmpty { parsedFaces[fam] = specs }
        }
      }
    }
    self.stacks = parsedStacks
    self.facesByFamily = parsedFaces
  }

  private func faceScore(_ face: FaceSpec, wantWeight: Int, wantItalic: Bool) -> Int {
    let slantPenalty = face.italic == wantItalic ? 0 : 1000
    let dist: Int
    if wantWeight >= face.weight && wantWeight <= face.weightMax {
      dist = 0
    } else if wantWeight < face.weight {
      dist = face.weight - wantWeight
    } else {
      dist = wantWeight - face.weightMax
    }
    return slantPenalty + dist
  }

  private func installed(
    _ name: String, size: CGFloat, weight: UInt32, slant: UInt32
  ) -> CTFont? {
    let stops: [CGFloat] = [-0.8, -0.6, -0.4, 0, 0.23, 0.3, 0.4, 0.56, 0.62]
    let p = min(8, max(0, CGFloat(weight == 0 ? 400 : weight) / 100 - 1))
    let lo = Int(p)
    let trait = stops[lo] + (stops[min(8, lo + 1)] - stops[lo]) * (p - CGFloat(lo))
    var traits: [CFString: Any] = [kCTFontWeightTrait: trait]
    if slant != 0 { traits[kCTFontSymbolicTrait] = CTFontSymbolicTraits.traitItalic.rawValue }
    let desc = CTFontDescriptorCreateWithAttributes(
      [kCTFontFamilyNameAttribute: name, kCTFontTraitsAttribute: traits] as CFDictionary)
    let font = CTFontCreateWithFontDescriptor(desc, size, nil)
    // CoreText returns a substitute even when the requested family is missing.
    if (CTFontCopyFamilyName(font) as String).caseInsensitiveCompare(name) == .orderedSame {
      return font
    }
    let direct = CTFontCreateWithName(name as CFString, size, nil)
    guard (CTFontCopyPostScriptName(direct) as String).caseInsensitiveCompare(name) == .orderedSame
    else { return nil }
    var add: CTFontSymbolicTraits = []
    if weight >= 600 { add.insert(.traitBold) }
    if slant != 0 { add.insert(.traitItalic) }
    return add.isEmpty
      ? direct : CTFontCreateCopyWithSymbolicTraits(direct, size, nil, add, add) ?? direct
  }

  func resolve(
    _ familyIndex: UInt32, _ size: CGFloat, _ weight: UInt32, _ slant: UInt32,
    system: (UInt32) -> CTFont
  ) -> CTFont? {
    guard let members = stacks[familyIndex] else { return nil }
    let wantWeight = weight == 0 ? 400 : Int(weight)
    let fonts = members.compactMap { member -> CTFont? in
      switch member.lowercased() {
      case "system-ui", "-apple-system", "ui-sans-serif", "sans-serif": return system(0)
      case "ui-serif", "serif": return system(4)
      case "ui-monospace", "monospace": return system(6)
      case "ui-rounded": return system(7)
      default: break
      }
      if let face = facesByFamily[member]?.min(by: {
        faceScore($0, wantWeight: wantWeight, wantItalic: slant != 0)
          < faceScore($1, wantWeight: wantWeight, wantItalic: slant != 0)
      }) {
        return CTFontCreateWithName(face.postScriptName as CFString, size, nil)
      }
      return installed(member, size: size, weight: weight, slant: slant)
    }
    guard let first = fonts.first else { return nil }
    guard fonts.count > 1 else { return first }
    let cascade = fonts.dropFirst().map { CTFontCopyFontDescriptor($0) }
    let desc = CTFontDescriptorCreateWithAttributes(
      [kCTFontCascadeListAttribute: cascade] as CFDictionary)
    return CTFontCreateCopyWithAttributes(first, size, nil, desc)
  }
}

// Direct measurements have no view. Only the window caches resolved AppKit fonts.
private final class MacPresentedFonts {
  struct Key: Hashable {
    let family: UInt32
    let size: CGFloat
    let weight, slant, numeric: UInt32
  }

  var faces: [Key: NSFont] = [:]
}

func resolveMacCustomFont(
  _ host: SessionView?, _ family: UInt32, _ size: CGFloat, _ weight: UInt32,
  _ slant: UInt32, _ numeric: UInt32
) -> NSFont? {
  guard family >= 8 else { return nil }
  let key = MacPresentedFonts.Key(
    family: family, size: size, weight: weight, slant: slant, numeric: numeric)
  let cache = host.map { view -> MacPresentedFonts in
    if let existing = view.fontRegistryStorage as? MacPresentedFonts { return existing }
    let created = MacPresentedFonts()
    view.fontRegistryStorage = created
    return created
  }
  if let hit = cache?.faces[key] { return hit }
  let face = MacCustomFontRegistry.sharedReadOnly.resolve(family, size, weight, slant) { id in
    resolveMacFont(size: size, weight: weight, slant: slant, numeric: 0, family: id)
  }
  guard let face else { return nil }
  let font = macNumericFont(face, numeric)
  if let cache {
    if cache.faces.count >= 64 { cache.faces.removeAll(keepingCapacity: true) }
    cache.faces[key] = font
  }
  return font
}
