import AppKit
import CoreText
import Foundation

/// Session-scoped custom bundled font registry (`LLP 1019`, `P12`) loading `Resources/font-stacks.json`
/// and registering bundled `.ttf`/`.otf`/`.woff2` faces into the process via CoreText.
final class MacCustomFontRegistry {
  struct FaceSpec {
    let source: String
    let familyName: String
    let weight: Int
    let weightMax: Int
    let italic: Bool
  }

  private var stacks: [UInt32: [String]] = [:]
  private var facesByFamily: [String: [FaceSpec]] = [:]

  init() {
    guard let resDir = Bundle.main.resourceURL,
      let jsonURL = Bundle.main.url(forResource: "font-stacks", withExtension: "json"),
      let data = try? Data(contentsOf: jsonURL),
      let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    else { return }
    if let rawStacks = obj["stacks"] as? [String: [String]] {
      for (k, v) in rawStacks {
        if let idx = UInt32(k) { stacks[idx] = v }
      }
    }
    if let rawFaces = obj["faces"] as? [String: [[String: Any]]] {
      for (fam, list) in rawFaces {
        var specs: [FaceSpec] = []
        for item in list {
          guard let src = item["source"] as? String else { continue }
          let url = resDir.appendingPathComponent(src)
          var registeredFamily = fam
          if FileManager.default.fileExists(atPath: url.path) {
            CTFontManagerRegisterFontsForURL(url as CFURL, .process, nil)
            if let descs = CTFontManagerCreateFontDescriptorsFromURL(url as CFURL)
              as? [CTFontDescriptor],
              let first = descs.first,
              let name = CTFontDescriptorCopyAttribute(first, kCTFontFamilyNameAttribute) as? String
            {
              registeredFamily = name
            }
          }
          let w = (item["weight"] as? NSNumber)?.intValue ?? 400
          let wMax = (item["weightMax"] as? NSNumber)?.intValue ?? w
          let italic = (item["italic"] as? NSNumber)?.boolValue ?? false
          specs.append(
            FaceSpec(
              source: src, familyName: registeredFamily, weight: w, weightMax: wMax, italic: italic)
          )
        }
        if !specs.isEmpty { facesByFamily[fam] = specs }
      }
    }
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
          let scoreA =
            abs(((a.weight + a.weightMax) / 2) - wantWeight) + (a.italic == wantItalic ? 0 : 500)
          let scoreB =
            abs(((b.weight + b.weightMax) / 2) - wantWeight) + (b.italic == wantItalic ? 0 : 500)
          return scoreA < scoreB
        }
        if let best,
          let font = NSFont(name: best.familyName, size: size)
            ?? NSFontDescriptor(fontAttributes: [.family: best.familyName]).toNSFont(size: size)
        {
          return font
        }
      } else if let direct = NSFont(name: member, size: size) {
        return direct
      }
    }
    return nil
  }
}

extension NSFontDescriptor {
  fileprivate func toNSFont(size: CGFloat) -> NSFont? {
    NSFont(descriptor: self, size: size)
  }
}
