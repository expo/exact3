import CoreText
import ObjectiveC

private typealias CustomFace = (UInt32, CGFloat, UInt32, UInt32, (UInt32) -> CTFont) -> CTFont?

// A regular UI font can ignore a new weight trait. Preserve the faces AppKit
// chose, including its weight boundaries for the serif and rounded designs.
private struct MacDesign {
  let stops: [(weight: UInt32, font: CTFont)]

  init(_ family: UInt32, _ slant: UInt32, _ weights: [UInt32]) {
    func face(_ weight: UInt32) -> CTFont {
      resolveMacFont(size: 13, weight: weight, slant: slant, numeric: 0, family: family)
    }
    if !weights.isEmpty {
      stops = weights.map { ($0, face($0)) }
      return
    }
    var result: [(UInt32, CTFont)] = [(100, face(100))]
    for step in 2...9 {
      let weight = UInt32(step * 100)
      let next = face(weight)
      let name = CTFontCopyPostScriptName(next) as String
      if CTFontCopyPostScriptName(result.last!.1) as String == name { continue }
      // Fixed-pitch advances are constant between adjacent weights.
      var low = family == 6 ? weight - 50 : weight - 99
      if family != 6 {
        var high = weight
        while low < high {
          let mid = (low + high) / 2
          if CTFontCopyPostScriptName(face(mid)) as String == name {
            high = mid
          } else {
            low = mid + 1
          }
        }
      }
      result.append((low, next))
    }
    stops = result
  }

  func face(_ weight: UInt32, _ size: CGFloat) -> CTFont {
    let css = weight == 0 ? 400 : max(100, weight)
    let base = (stops.last { $0.weight <= css } ?? stops[0]).font
    return CTFontCreateCopyWithAttributes(base, size, nil, nil)
  }
}

private final class MacListFonts {
  let designs: [[MacDesign]]
  let custom: CustomFace?

  init(custom: CustomFace?, weights: [UInt32], families: Bool) {
    self.custom = custom
    let ids: [UInt32] = families ? [0, 4, 6, 7] : [0]
    designs = ids.map { family in
      [MacDesign(family, 0, weights), MacDesign(family, 1, weights)]
    }
  }

  func resolve(_ family: UInt32, _ size: CGFloat, _ weight: UInt32, _ slant: UInt32) -> CTFont? {
    func system(_ id: UInt32) -> CTFont {
      let index = id < 3 ? 0 : id == 7 ? 3 : id >= 5 ? 2 : 1
      return designs[index][slant == 0 ? 0 : 1].face(weight, size)
    }
    guard family < 3 || designs.count > 1 else { return nil }
    if family < 8 { return system(family) }
    return custom?(family, size, weight, slant, system)
  }
}

private let macListFontsKey = Unmanaged.passUnretained(MacListFonts.self as AnyObject).toOpaque()

private final class MacFontSeed {
  let fonts: MacListFonts
  init(custom: CustomFace?, weights: [UInt32], families: Bool) {
    fonts = MacListFonts(custom: custom, weights: weights, families: families)
  }

  lazy var measurer: WorkerCoreTextMeasurer = {
    let worker = WorkerCoreTextMeasurer()
    objc_setAssociatedObject(worker, macListFontsKey, fonts, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    return worker
  }()
}

func resolveWorkerCustomFontHook(
  _ worker: WorkerCoreTextMeasurer, _ family: UInt32, _ size: CGFloat,
  _ weight: UInt32, _ slant: UInt32
) -> CTFont? {
  // CoreText interpolates intermediate system weights. AppKit selects a named face.
  guard family >= 3 || weight % 100 != 0 else { return nil }
  let fonts = objc_getAssociatedObject(worker, macListFontsKey) as? MacListFonts
  return fonts?.resolve(family, size, weight, slant)
}

private func dropMacFontSeed(_ raw: UnsafeMutableRawPointer?) {
  if let raw { Unmanaged<MacFontSeed>.fromOpaque(raw).release() }
}

private func measureMacFontSeed(
  _ raw: UnsafeMutableRawPointer?,
  _ runs: UnsafePointer<ExactSceneMeasureRun>?, _ count: Int,
  _ paragraph: UnsafePointer<ExactSceneMeasureParagraph>?,
  _ bytes: UnsafePointer<UInt8>?, _ byteCount: Int,
  _ width: Float, _ output: UnsafeMutablePointer<ExactSceneMetrics>?
) {
  guard let raw else { return }
  let seed = Unmanaged<MacFontSeed>.fromOpaque(raw).takeUnretainedValue()
  measureWorkerCoreText(
    Unmanaged.passUnretained(seed.measurer).toOpaque(), runs, count, paragraph, bytes,
    byteCount, width, output)
}
