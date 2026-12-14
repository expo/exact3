import AppKit

// Only the opted-in paragraph owns a field of selectable glyphs. AppKit
// tracks the range, services and edit menu in this window's responder chain.
@MainActor final class MacParagraph: NSTextView {
  private var acceptsPointer = true

  override func hitTest(_ point: NSPoint) -> NSView? {
    acceptsPointer ? super.hitTest(point) : nil
  }

  static func display(_ reader: NSTextView, _ text: NSAttributedString) {
    guard let storage = reader.textStorage else { return }
    let sameText = reader.string.utf8.elementsEqual(text.string.utf8)
    if sameText && storage.isEqual(to: text) { return }
    let range = sameText ? reader.selectedRange() : NSRange(location: 0, length: 0)
    storage.setAttributedString(text)
    reader.setSelectedRange(range)
  }
  static func reader(_ view: SceneTextView) -> MacParagraph? {
    view.subviews.first as? MacParagraph
  }

  static func configure(
    _ view: SceneTextView, _ snapshot: Snapshot, _ id: UInt32, _ enabled: Bool, _ pointerNone: Bool
  ) {
    let old = reader(view)
    guard let row: ExactSceneText = snapshot.row(id, .text), row.selectable != 0 else {
      if let old {
        old.removeFromSuperview()
        view.needsDisplay = true
      }
      return
    }
    let text = old ?? MacParagraph(frame: view.bounds)
    if old == nil {
      text.isEditable = false
      text.drawsBackground = false
      text.isHorizontallyResizable = false
      text.isVerticallyResizable = false
      text.autoresizingMask = [.width, .height]
      text.textContainerInset = .zero
      text.textContainer?.lineFragmentPadding = 0
      text.textContainer?.widthTracksTextView = true
      text.textContainer?.heightTracksTextView = true
      view.addSubview(text)
      view.needsDisplay = true
    }
    // Copy and accessibility can read the new model before the next draw.
    if let label = view.label, !text.string.utf8.elementsEqual(label.text.utf8) {
      display(text, view.readerText(label))
    }
    text.acceptsPointer = !pointerNone
    if let label = view.label, let container = text.textContainer {
      let mode: NSLineBreakMode =
        label.ellipsis && label.clamp > 0
        ? .byTruncatingTail : (label.clips ? .byClipping : .byWordWrapping)
      if container.maximumNumberOfLines != label.clamp {
        container.maximumNumberOfLines = label.clamp
      }
      if container.lineBreakMode != mode { container.lineBreakMode = mode }
    }
    if text.isSelectable != enabled { text.isSelectable = enabled }
    text.setAccessibilityHidden(view.axHidden)
    text.setAccessibilityIdentifier(view.axIdentifier)
  }
}
