import ObjectiveC
import UIKit

private func measureButton(
  _ context: UnsafeMutableRawPointer?, _ style: UInt32, _ size: UInt32,
  _ bytes: UnsafePointer<UInt8>?, _ count: Int, _ symbolWidth: Int32, _ symbolHeight: Int32,
  _ width: Int32, _ result: UnsafeMutablePointer<ExactSceneMetrics>?
) {
  guard let context, let result else { return }
  let snapshot = Unmanaged<ButtonSnapshot>.fromOpaque(context).takeUnretainedValue()
  let title = String(decoding: UnsafeBufferPointer(start: bytes, count: count), as: UTF8.self)
  let symbol = CGSize(width: CGFloat(symbolWidth) / 64, height: CGFloat(symbolHeight) / 64)
  guard
    let answer = snapshot.measure(
      ButtonFace(style: style, size: size), title: title, symbol: symbol, width: width)
  else { return }
  result.pointee.width = Float(answer.size.width)
  result.pointee.height = Float(answer.size.height)
  result.pointee.baseline = Float(answer.baseline)
}

private func measureSymbol(
  _ context: UnsafeMutableRawPointer?, _ bytes: UnsafePointer<UInt8>?,
  _ count: Int, _ result: UnsafeMutablePointer<ExactSceneMetrics>?
) {
  guard let context, let result else { return }
  let snapshot = Unmanaged<ButtonSnapshot>.fromOpaque(context).takeUnretainedValue()
  let role = String(decoding: UnsafeBufferPointer(start: bytes, count: count), as: UTF8.self)
  guard let size = snapshot.symbols[role] else { return }
  result.pointee.width = Float(size.width)
  result.pointee.height = Float(size.height)
}

private func releaseButtons(_ context: UnsafeMutableRawPointer?) {
  if let context { Unmanaged<ButtonSnapshot>.fromOpaque(context).release() }
}

@MainActor
final class ButtonEnvironment {
  private struct Key: Equatable {
    let category: UIContentSizeCategory
    let scale: CGFloat
    let locale: String
    let weight: UILegibilityWeight
  }

  private static let token = NSObject()
  private static func key() -> UnsafeRawPointer {
    UnsafeRawPointer(Unmanaged.passUnretained(token).toOpaque())
  }
  private var previous: Key?
  private var generation: UInt64 = 0
  private var observer: NSObjectProtocol?

  static func install(_ view: SessionView, _ raw: UnsafeMutableRawPointer, _ open: Bool) throws {
    let environment = ButtonEnvironment()
    guard environment.update(view, raw) == true else {
      throw NSError(
        domain: "Could not capture native button measurements for this session", code: 1)
    }
    objc_setAssociatedObject(view, key(), environment, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    environment.observer = NotificationCenter.default.addObserver(
      forName: NSLocale.currentLocaleDidChangeNotification, object: nil, queue: .main
    ) { [weak view] _ in
      MainActor.assumeIsolated {
        if let view { refresh(view) }
      }
    }
    if open {
      let root: StaticString = "/"
      guard exact_session_open(raw, root.utf8Start, root.utf8CodeUnitCount) else {
        throw NSError(domain: stringBytes { exact_session_error(raw, $0) }, code: 1)
      }
    }
  }

  deinit {
    if let observer { NotificationCenter.default.removeObserver(observer) }
  }

  static func refresh(_ view: SessionView) {
    guard let environment = objc_getAssociatedObject(view, key()) as? ButtonEnvironment,
      let session = view.session, let changed = environment.update(view, session)
    else { return }
    if changed {
      view.refreshMaterialAppearance()
      view.take()
    } else {
      view.refuse("Could not update native button measurements")
    }
  }

  private func update(_ view: SessionView, _ raw: UnsafeMutableRawPointer) -> Bool? {
    var traits = view.traitCollection
    if traits.displayScale <= 0 {
      traits = UITraitCollection(traitsFrom: [
        traits, UITraitCollection(displayScale: UIScreen.main.scale),
      ])
    }
    let key = Key(
      category: traits.preferredContentSizeCategory, scale: traits.displayScale,
      locale: Locale.current.identifier, weight: traits.legibilityWeight)
    guard key != previous else { return nil }
    var symbols: [String: UIImage] = [:]
    let font = UIFont.preferredFont(forTextStyle: .body, compatibleWith: traits)
    let configuration = UIImage.SymbolConfiguration(font: font)
    for (role, key) in admittedButtonSymbols {
      guard let image = view.symbolImage(key) else { return false }
      symbols[role] = image.applyingSymbolConfiguration(configuration) ?? image
    }
    guard let snapshot = ButtonSnapshot(faces: admittedButtons, traits: traits, symbols: symbols),
      publishButtonMetrics(
        raw, generation + 1, Unmanaged.passRetained(snapshot).toOpaque(), measureButton,
        measureSymbol, releaseButtons)
    else { return false }
    generation += 1
    previous = key
    return true
  }
}
