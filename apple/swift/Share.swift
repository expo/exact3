import LinkPresentation
import UIKit

@MainActor func shareCommands(_: SessionView) -> AppleShareDecoder {
  AppleShareDecoder()
}

extension SessionView {
  @inline(__always) fileprivate func sharingBarItem<T>(_: T, in _: UIWindow) -> (
    UIViewController, UIBarButtonItem
  )? { nil }
}

@MainActor private final class ActivityItem: NSObject, UIActivityItemSource {
  let value: Any
  let title: String

  init(_ value: Any, _ title: String) {
    self.value = value
    self.title = title
  }

  func activityViewControllerLinkMetadata(_: UIActivityViewController) -> LPLinkMetadata? {
    guard !title.isEmpty else { return nil }
    let metadata = LPLinkMetadata()
    metadata.title = title
    if let image = value as? UIImage {
      let provider = NSItemProvider(object: sharePreview(image))
      provider.suggestedName = title
      metadata.imageProvider = provider
      metadata.iconProvider = provider
    } else if let url = value as? URL {
      metadata.originalURL = url
      metadata.url = url
    }
    return metadata
  }

  func activityViewControllerPlaceholderItem(_: UIActivityViewController) -> Any { value }

  func activityViewController(
    _: UIActivityViewController, itemForActivityType _: UIActivity.ActivityType?
  ) -> Any? { value }

  func activityViewController(
    _: UIActivityViewController, subjectForActivityType _: UIActivity.ActivityType?
  ) -> String { title }
}

extension AppleShareDecoder {
  @MainActor mutating func apply(_ host: SessionView, _ kind: UInt32, _ argument: UInt32) {
    let request = read(kind, argument)
    guard kind == 15 else { return }
    guard let request, let (presenter, sheet) = request.activity(in: host) else {
      AppleShareDecoder.refused()
      return
    }
    presenter.present(sheet, animated: true)
  }
}

extension AppleShareDecoder.Request {
  @MainActor func activity(in host: SessionView) -> (UIViewController, UIActivityViewController)? {
    guard let window = host.window, !window.isHidden, var items = initialItems() else { return nil }
    func mounted(_ id: UInt32) -> UIView? {
      guard let view = host.views[id], view.window === window, !view.bounds.isEmpty,
        host.snapshot?.node(id) != nil
      else { return nil }
      var parent: UIView? = view
      while let next = parent {
        if next.isHidden || next.alpha <= 0 { return nil }
        parent = next.superview
      }
      return view
    }
    var owner = origin.flatMap(mounted)
    var source = owner.flatMap { visible($0, in: window) ? $0 : nil }
    var views: [UIView] = []
    for id in pictures {
      guard let view = mounted(id) else { return nil }
      if let image = view as? UIImageView, image.image == nil { return nil }
      views.append(view)
      if owner == nil { owner = view }
      if source == nil, visible(view, in: window) { source = view }
    }
    guard !items.isEmpty || !views.isEmpty else { return nil }
    let bar = origin.flatMap { host.sharingBarItem($0, in: window) }
    var responder: UIResponder? = source ?? owner ?? host
    while let next = responder, !(next is UIViewController) { responder = next.next }
    guard let presenter = bar?.0 ?? (responder as? UIViewController),
      let container = presenter.viewIfLoaded, container.window === window,
      !presenter.isBeingDismissed, !presenter.isBeingPresented,
      presenter.presentedViewController == nil
    else { return nil }
    for view in views {
      items.append(renderSharePicture(view))
    }
    let sheet = UIActivityViewController(
      activityItems: items.map { ActivityItem($0, title) }, applicationActivities: nil)
    if let popover = sheet.popoverPresentationController {
      anchor(popover, in: container, source: source, button: bar?.1)
    }
    return (presenter, sheet)
  }

  @MainActor private func visible(_ source: UIView, in container: UIView) -> Bool {
    var rect = source.bounds
    var view = source
    while view !== container {
      guard let parent = view.superview else { return false }
      rect = view.convert(rect, to: parent)
      if parent.clipsToBounds || parent is UIScrollView {
        rect = rect.intersection(parent.bounds)
        if rect.isEmpty { return false }
      }
      view = parent
    }
    return container.bounds.intersects(rect)
  }

  @MainActor func anchor(
    _ popover: UIPopoverPresentationController, in container: UIView,
    source: UIView?, button: UIBarButtonItem?
  ) {
    if let button {
      popover.sourceItem = button
    } else if let source {
      popover.sourceItem = source
    } else {
      popover.sourceView = container
      popover.sourceRect = CGRect(
        x: container.bounds.midX, y: container.bounds.midY, width: 1, height: 1)
      popover.permittedArrowDirections = []
    }
  }
}

/// Keep the preview small. The selected service still receives the original picture.
@MainActor func sharePreview(_ image: UIImage) -> UIImage {
  let length = max(image.size.width, image.size.height)
  guard length * image.scale > 192 else { return image }
  let ratio = 192 / length
  let size = CGSize(
    width: max(1, round(image.size.width * ratio)), height: max(1, round(image.size.height * ratio))
  )
  let format = UIGraphicsImageRendererFormat.preferred()
  format.scale = 1
  return UIGraphicsImageRenderer(size: size, format: format).image { _ in
    image.draw(in: CGRect(origin: .zero, size: size))
  }
}

@MainActor func renderSharePicture(_ view: UIView) -> UIImage {
  let format = UIGraphicsImageRendererFormat.preferred()
  format.scale = view.traitCollection.displayScale
  return UIGraphicsImageRenderer(bounds: view.bounds, format: format).image { context in
    if !view.drawHierarchy(in: view.bounds, afterScreenUpdates: true) {
      context.cgContext.clear(view.bounds)
      view.layer.render(in: context.cgContext)
    }
  }
}
