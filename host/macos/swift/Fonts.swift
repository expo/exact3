import AppKit
import CoreText
import Foundation

/// Session-scoped custom bundled font registry (`LLP 1019`, `P12`) loading `Resources/font-stacks.json`
/// and registering bundled `.ttf`/`.otf`/`.woff2` faces into the process via CoreText.
final class MacCustomFontRegistry {
  /// Immutable read-only bundle font map for stateless `ExactStyledMeasure` callbacks (`P12`).
  static let sharedReadOnly = MacCustomFontRegistry()

  struct FaceSpec {
    let source: String
    let familyName: String
    let postScriptName: String?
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
            var registeredFamily = fam
            var registeredPS: String?
            if FileManager.default.fileExists(atPath: url.path) {
              CTFontManagerRegisterFontsForURL(url as CFURL, .process, nil)
              if let descs = CTFontManagerCreateFontDescriptorsFromURL(url as CFURL)
                as? [CTFontDescriptor],
                let first = descs.first
              {
                if let name = CTFontDescriptorCopyAttribute(first, kCTFontFamilyNameAttribute)
                  as? String
                {
                  registeredFamily = name
                }
                if let ps = CTFontDescriptorCopyAttribute(first, kCTFontNameAttribute) as? String,
                  !ps.isEmpty
                {
                  registeredPS = ps
                }
              }
            }
            let w = (item["weight"] as? NSNumber)?.intValue ?? 400
            let wMax = (item["weightMax"] as? NSNumber)?.intValue ?? w
            let italic = (item["italic"] as? NSNumber)?.boolValue ?? false
            specs.append(
              FaceSpec(
                source: src, familyName: registeredFamily, postScriptName: registeredPS,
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

  private func applyTraits(_ font: NSFont, size: CGFloat, weight: UInt32, slant: UInt32) -> NSFont {
    let wantWeight = weight == 0 ? 400 : Int(weight)
    var traits: NSFontDescriptor.SymbolicTraits = font.fontDescriptor.symbolicTraits
    if wantWeight >= 600 { traits.insert(.bold) }
    if slant != 0 { traits.insert(.italic) }
    if traits != font.fontDescriptor.symbolicTraits {
      let desc = font.fontDescriptor.withSymbolicTraits(traits)
      if let updated = NSFont(descriptor: desc, size: size),
        updated.familyName == font.familyName
      {
        return updated
      }
    }
    return font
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

  func resolve(
    familyIndex: UInt32, size: CGFloat, weight: UInt32, slant: UInt32
  ) -> NSFont? {
    guard let members = stacks[familyIndex] else { return nil }
    let wantWeight = weight == 0 ? 400 : Int(weight)
    let wantItalic = slant != 0
    for member in members {
      if let specs = facesByFamily[member] {
        let best = specs.min { a, b in
          faceScore(a, wantWeight: wantWeight, wantItalic: wantItalic)
            < faceScore(b, wantWeight: wantWeight, wantItalic: wantItalic)
        }
        if let best {
          if let ps = best.postScriptName, let faceFont = NSFont(name: ps, size: size) {
            return applyTraits(faceFont, size: size, weight: weight, slant: slant)
          }
          var traitsDict: [NSFontDescriptor.TraitKey: Any] = [
            .weight: macTextWeight(UInt32(max(100, wantWeight)))
          ]
          if wantItalic {
            traitsDict[.symbolic] = NSFontDescriptor.SymbolicTraits.italic.rawValue
          }
          let desc = NSFontDescriptor(fontAttributes: [
            .family: best.familyName,
            .traits: traitsDict,
          ])
          if let font = NSFont(descriptor: desc, size: size)
            ?? NSFont(name: best.familyName, size: size)
          {
            return applyTraits(font, size: size, weight: weight, slant: slant)
          }
        }
      } else {
        var traitsDict: [NSFontDescriptor.TraitKey: Any] = [
          .weight: macTextWeight(UInt32(max(100, wantWeight)))
        ]
        if wantItalic {
          traitsDict[.symbolic] = NSFontDescriptor.SymbolicTraits.italic.rawValue
        }
        let desc = NSFontDescriptor(fontAttributes: [
          .family: member,
          .traits: traitsDict,
        ])
        if let matched = NSFont(descriptor: desc, size: size),
          matched.familyName?.caseInsensitiveCompare(member) == .orderedSame
        {
          return matched
        }
        if let direct = NSFont(name: member, size: size) {
          return applyTraits(direct, size: size, weight: weight, slant: slant)
        }
      }
    }
    return nil
  }
}
