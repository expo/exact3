import ExactAppModules
import UIKit

final class ItemEntryModule: ExactModule {
  override class var views: [String: ExactNativeFactory] {
    [ItemEntry.tag: ItemEntry.factory { _, events in ItemEntry(events: events) }]
  }
}

private final class ItemEntry: LocalItemEntry_ItemEntry {
  private let field = UITextField()
  override var view: UIView { field }

  override init(events: ExactNativeEvents) {
    super.init(events: events)
    field.borderStyle = .roundedRect
    field.autocorrectionType = .no
    field.autocapitalizationType = .allCharacters
    field.returnKeyType = .search
    field.addTarget(self, action: #selector(submit), for: .editingDidEndOnExit)
  }

  override func update(_ props: Props) {
    field.placeholder = props.prompt
    field.accessibilityLabel = props.prompt
  }

  @objc private func submit() {
    try? emitEntered(field.text ?? "")
  }

  override func destroy() {
    field.removeTarget(self, action: #selector(submit), for: .editingDidEndOnExit)
    field.resignFirstResponder()
  }
}
