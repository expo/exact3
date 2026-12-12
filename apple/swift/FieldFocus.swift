import UIKit

@MainActor
func fieldFocusHook(_ host: SessionView, _ field: UITextField, began: Bool) {
  host.deliverOrdinaryFieldFocus(field, began ? .focus : .blur)
}

@MainActor
func textInputFocusHook(_ host: SessionView, _ input: TextInputView, began: Bool) {
  host.deliverOrdinaryFieldFocus(input, began ? .focus : .blur)
}

extension SessionView {
  /// Deliver authored `focus` and `blur` handlers for ordinary UIKit and image-companion fields
  /// through the session's native door once the target is live, enabled, non-inert, and listens.
  func deliverOrdinaryFieldFocus(_ input: TextInputView, _ kind: SceneNativeEvent) {
    let id = UInt32(clamping: input.tag)
    guard views[id] === input, let snapshot, let node = snapshot.node(id),
      !snapshot.inert(id), node.flags & SceneFlag.disabled == 0
    else { return }
    #if FIELD_POLICY
      let listener = kind == .focus ? SceneFlag.fieldFocus : SceneFlag.fieldBlur
      if node.flags & SceneFlag.fieldPolicy != 0 && node.flags & listener == 0 { return }
    #endif
    if let target = snapshot.nativeTarget(id) { nativeInput(target, kind) }
  }
}
