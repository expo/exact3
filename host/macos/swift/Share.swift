import AppKit

/// Assemble a single acknowledged command before entering the system picker.
@MainActor final class MacShare: NSObject, @MainActor NSSharingServicePickerDelegate {
  private var decoder = AppleShareDecoder()
  private var subject = ""
  private(set) var picker: NSSharingServicePicker?

  func apply(_ host: SessionView, _ kind: UInt32, _ arg: UInt32) {
    let request = decoder.read(kind, arg)
    guard kind == 15 else { return }
    guard let request, present(request, in: host) else {
      AppleShareDecoder.refused()
      return
    }
  }

  private func present(_ request: AppleShareDecoder.Request, in host: SessionView) -> Bool {
    guard let owner = macInputWindow(host), let content = owner.contentView else { return false }
    func mounted(_ id: UInt32) -> NSView? {
      guard let view = host.views[id], view.window === owner, !view.isHiddenOrHasHiddenAncestor,
        !view.bounds.isEmpty, host.snapshot?.node(id) != nil
      else { return nil }
      return view
    }
    guard var items = request.initialItems() else { return false }
    var anchor = request.origin.flatMap(mounted)
    if anchor?.visibleRect.isEmpty == true { anchor = nil }
    for id in request.pictures {
      guard let view = mounted(id), macPictureReady(view),
        let pixels = view.bitmapImageRepForCachingDisplay(in: view.bounds)
      else { return false }
      view.cacheDisplay(in: view.bounds, to: pixels)
      let image = NSImage(size: view.bounds.size)
      image.addRepresentation(pixels)
      if !request.title.isEmpty { image.accessibilityDescription = request.title }
      items.append(image)
      if anchor == nil && !view.visibleRect.isEmpty { anchor = view }
    }
    guard !items.isEmpty else { return false }
    let view = anchor ?? content
    let rect =
      anchor?.visibleRect
      ?? NSRect(x: content.bounds.midX, y: content.bounds.midY, width: 1, height: 1)
    let next = NSSharingServicePicker(items: items)
    next.delegate = self
    subject = request.title
    picker = next
    next.show(relativeTo: rect, of: view, preferredEdge: .minY)
    return true
  }

  func sharingServicePicker(
    _ sender: AppKit.NSSharingServicePicker, didChoose service: NSSharingService?
  ) {
    guard sender === picker else { return }
    if !subject.isEmpty { service?.subject = subject }
    picker = nil
    subject = ""
  }
}
