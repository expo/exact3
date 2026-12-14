import UIKit

extension SessionView {
  func textInputFocus(_ input: TextInputView, _ kind: SceneNativeEvent) {
    let id = UInt32(clamping: input.tag)
    guard views[id] === input, let snapshot, let node = snapshot.node(id),
      !snapshot.fieldInert(id), node.flags & SceneFlag.disabled == 0
    else { return }
    let listener = kind == .focus ? SceneFlag.fieldFocus : SceneFlag.fieldBlur
    #if CANVAS_FIELD_EVENTS
      if node.flags & SceneFlag.fieldPolicy != 0 && node.flags & listener == 0 { return }
    #else
      guard node.flags & listener != 0 else { return }
    #endif
    if let target = snapshot.nativeTarget(id) { nativeInput(target, kind) }
  }
}
