// A transparent sheet lets AppKit sample the parent window through the glass.
// Keep AppKit's document modality and keyboard handling for text editors.
private final class MacGlassPanel: NSPanel {
  weak var dialogs: MacDialogHost?
  var dialogId: UInt32 = 0

  override var canBecomeKey: Bool { true }
  override var canBecomeMain: Bool { false }

  override func cancelOperation(_ sender: Any?) {
    guard let dialogs, dialogs.inputWindow === self else { return }
    dialogs.requestCloseDialog(dialogId)
  }

  override func sendEvent(_ event: NSEvent) {
    if event.type == .keyDown && event.keyCode == 53,
      event.modifierFlags.intersection([.command, .shift, .option, .control]).isEmpty,
      (firstResponder as? NSTextView)?.hasMarkedText() != true
    {
      cancelOperation(nil)
      return
    }
    super.sendEvent(event)
  }
}

func macGlassPanel(
  _ dialogs: MacDialogHost, _ id: UInt32, _ snapshot: Snapshot, _ frame: NSRect
) -> NSPanel? {
  guard let row: ExactSceneMaterial = snapshot.row(id, .material),
    case .glass = macBackdrop(row)
  else { return nil }
  let panel = MacGlassPanel(
    contentRect: frame, styleMask: [.borderless], backing: .buffered, defer: true)
  panel.dialogs = dialogs
  panel.dialogId = id
  panel.hidesOnDeactivate = false
  panel.isMovable = false
  panel.isOpaque = false
  panel.backgroundColor = .clear
  panel.hasShadow = true
  return panel
}
