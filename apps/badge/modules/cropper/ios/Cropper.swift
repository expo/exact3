import ExactAppModules
import TOCropViewController
import UIKit

import struct ExactModules.CallContext

final class CropperModule: ExactModule {
  private let original = midnight()
  private var latest: (token: String, image: UIImage)?

  override class var views: [String: ExactNativeFactory] {
    [Preview.tag: Preview.factory { module, events in Preview(module, events) }]
  }

  func edit(context: CallContext, args: LocalCropper_EditArgs) async throws -> Crop {
    let image: UIImage? = try await self.context.present(context) { presenter, reply in
      let editor = TOCropViewController(croppingStyle: .circular, image: original)
      editor.modalPresentationStyle = .fullScreen
      editor.toolbar.cancelIconButton.accessibilityLabel = "Cancel"
      editor.toolbar.doneIconButton.accessibilityLabel = "Done"
      let finish: (UIImage?) -> Void = { [weak editor] image in
        guard let editor, !editor.isBeingDismissed, editor.presentingViewController != nil else {
          return
        }
        editor.dismiss(animated: true) { reply.send(image) }
      }
      editor.onDidCropToCircleImage = { image, _, _ in finish(image) }
      editor.onDidFinishCancelled = { cancelled in
        if cancelled { finish(nil) }
      }
      presenter.present(editor, animated: true)
      return { [weak editor] in editor?.dismiss(animated: false) }
    }
    guard let image else { return Crop(token: "", size: "") }
    let token = UUID().uuidString
    latest = (token, image)
    let pixels = Int(image.size.width * image.scale)
    return Crop(token: token, size: "\(pixels) × \(pixels) px")
  }

  // Keep the pixels inside this session. Contract selects the original or an accepted crop.
  private final class Preview: LocalCropper_BadgePreview {
    let module: CropperModule
    let picture = UIImageView()
    override var view: UIView { picture }

    init(_ module: CropperModule, _ events: ExactNativeEvents) {
      self.module = module
      super.init(events: events)
      picture.contentMode = .scaleAspectFit
    }

    override func update(_ props: Props) {
      if let latest = module.latest, latest.token == props.token {
        picture.image = latest.image
      } else {
        picture.image = module.original
      }
    }
  }
}
