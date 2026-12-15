import CoreImage
import CoreImage.CIFilterBuiltins
import ExactAppModules

#if os(macOS)
  import AppKit
#else
  import UIKit
#endif

final class LabelsModule: ExactModule {
  override class var views: [String: ExactNativeFactory] {
    [Label.tag: Label.factory { _, events in Label(events: events) }]
  }
}

private final class Label: LocalLabels_ItemLabel {
  private let tile = ExactNativeView()
  private let renderer = CIContext()
  private var code = ""
  override var view: ExactNativeView { tile }

  override func update(_ props: Props) {
    guard code != props.code else { return }
    code = props.code
    let filter = CIFilter.qrCodeGenerator()
    filter.message = Data(code.utf8)
    filter.correctionLevel = "M"
    guard let image = filter.outputImage else { return }
    let white = CIImage(color: .white)
    let bounds = image.extent.insetBy(dx: -4, dy: -4)
    let pixels = renderer.createCGImage(image.composited(over: white), from: bounds)
    #if os(macOS)
      tile.wantsLayer = true
      guard let layer = tile.layer else { return }
      tile.setAccessibilityLabel("Product code \(code)")
    #else
      let layer = tile.layer
      tile.accessibilityLabel = "Product code \(code)"
      tile.isAccessibilityElement = true
    #endif
    layer.magnificationFilter = .nearest
    layer.contentsGravity = .resizeAspect
    layer.contents = pixels
  }
}
