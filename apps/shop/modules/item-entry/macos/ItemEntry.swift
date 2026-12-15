import AppKit
import ExactAppModules

final class ItemEntryModule: ExactModule {
  override class var views: [String: ExactNativeFactory] {
    [ItemEntry.tag: ItemEntry.factory { _, events in ItemEntry(events: events) }]
  }
}

private final class ItemEntry: LocalItemEntry_ItemEntry {
  private let field = NSTextField()
  override var view: NSView { field }

  override init(events: ExactNativeEvents) {
    super.init(events: events)
    field.target = self
    field.action = #selector(submit)
    (field.cell as? NSTextFieldCell)?.sendsActionOnEndEditing = false
  }

  override func update(_ props: Props) {
    field.placeholderString = props.prompt
    field.setAccessibilityLabel(props.prompt)
  }

  @objc private func submit() {
    try? emitEntered(field.stringValue)
  }

  override func destroy() {
    field.target = nil
    field.action = nil
    field.abortEditing()
  }
}
