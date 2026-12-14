import UIKit

// The window sees the press before UIKit edits, including presses for alert-owned fields.
final class KeyWindow: UIWindow {
  weak var editing: (any TextInputView)?

  override func sendEvent(_ event: UIEvent) {
    if let keys = event as? UIPressesEvent {
      for press in keys.allPresses where press.key != nil {
        var responder = press.responder
        while let current = responder, !(current is any TextInputView) {
          responder = current.next
        }
        let field = (responder as? any TextInputView) ?? editing
        if let field, field.isFirstResponder, let host = field.textInputHost {
          host.receiveKey(press, field)
        }
      }
    }
    super.sendEvent(event)
  }
}

extension SessionView {
  func receiveKey(_ press: UIPress, _ field: any TextInputView) {
    guard let key = press.key else { return }
    let id = UInt32(clamping: field.tag)
    switch press.phase {
    case .ended, .cancelled:
      if heldKeys[key.keyCode] == id { heldKeys[key.keyCode] = nil }
    case .began, .changed:
      guard views[id] === field, field.textInputIsEnabled, let snapshot, !snapshot.fieldInert(id),
        let node = snapshot.node(id),
        node.flags & (SceneFlag.fieldKey | SceneFlag.disabled) == SceneFlag.fieldKey,
        let target = snapshot.nativeTarget(id)
      else { return }
      let repeated = heldKeys[key.keyCode] == id
      let value = keyboardPayload(key, repeated: repeated, composing: field.markedTextRange != nil)
      guard nativeInput(target, .key, value: value) else { return }
      heldKeys[key.keyCode] = id
    default:
      break
    }
  }
}

private func keyboardPayload(_ key: UIKey, repeated: Bool, composing: Bool) -> String {
  let modifiers = key.modifierFlags
  let chord = [
    (UIKeyModifierFlags.shift, "Shift+"), (.control, "Control+"),
    (.alternate, "Alt+"), (.command, "Meta+"),
  ].compactMap { modifiers.contains($0.0) ? $0.1 : nil }.joined()
  let (name, code) = keyboardNames(Int(key.keyCode.rawValue))
  let typed =
    modifiers.intersection([.command, .control]).isEmpty && !key.characters.isEmpty
    ? key.characters : key.charactersIgnoringModifiers
  return
    "\(chord)\(name ?? (typed.isEmpty ? "Unidentified" : typed))\n\(code)\n\(repeated)\n\(composing)"
}

private func keyboardNames(_ hid: Int) -> (String?, String) {
  switch hid {
  case 0x04...0x1d:
    return (nil, "Key" + String(UnicodeScalar(65 + hid - 0x04)!))
  case 0x1e...0x27:
    return (nil, "Digit\((hid - 0x1d) % 10)")
  case 0x28: return ("Enter", "Enter")
  case 0x29: return ("Escape", "Escape")
  case 0x2a: return ("Backspace", "Backspace")
  case 0x2b: return ("Tab", "Tab")
  case 0x2c: return (" ", "Space")
  case 0x2d...0x38:
    return (
      nil,
      [
        "Minus", "Equal", "BracketLeft", "BracketRight", "Backslash", "IntlHash",
        "Semicolon", "Quote", "Backquote", "Comma", "Period", "Slash",
      ][hid - 0x2d]
    )
  case 0x39: return ("CapsLock", "CapsLock")
  case 0x3a...0x45:
    let name = "F\(hid - 0x39)"
    return (name, name)
  case 0x49: return ("Insert", "Insert")
  case 0x4a: return ("Home", "Home")
  case 0x4b: return ("PageUp", "PageUp")
  case 0x4c: return ("Delete", "Delete")
  case 0x4d: return ("End", "End")
  case 0x4e: return ("PageDown", "PageDown")
  case 0x4f: return ("ArrowRight", "ArrowRight")
  case 0x50: return ("ArrowLeft", "ArrowLeft")
  case 0x51: return ("ArrowDown", "ArrowDown")
  case 0x52: return ("ArrowUp", "ArrowUp")
  case 0x58: return ("Enter", "NumpadEnter")
  case 0xe0...0xe7:
    let name = ["Control", "Shift", "Alt", "Meta"][hid % 4]
    return (name, name + (hid < 0xe4 ? "Left" : "Right"))
  default: return (nil, "")
  }
}
