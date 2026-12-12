import ObjectiveC.runtime
import UIKit

private let feedbackKey = UnsafeRawPointer(bitPattern: 0x6578_6863)!

@MainActor
func drainHapticCommands(_ view: SessionView) {
  guard let session = view.session else { return }
  var cues: [HapticCue] = []
  withUnsafeMutablePointer(to: &cues) { pointer in
    takeHapticCommands(session, pointer) { context, raw in
      if let cue = HapticCue(rawValue: raw) {
        context?.assumingMemoryBound(to: [HapticCue].self).pointee.append(cue)
      }
    }
  }
  guard !cues.isEmpty, view.window != nil else { return }
  let feedback: HapticFeedback
  if let existing = objc_getAssociatedObject(view, feedbackKey) as? HapticFeedback {
    feedback = existing
  } else {
    feedback = HapticFeedback()
    objc_setAssociatedObject(view, feedbackKey, feedback, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }
  for cue in cues { feedback.play(cue, in: view) }
}

@MainActor
func closeHapticCommands(_ view: SessionView) {
  (objc_getAssociatedObject(view, feedbackKey) as? HapticFeedback)?.stop()
  objc_setAssociatedObject(view, feedbackKey, nil, .OBJC_ASSOCIATION_ASSIGN)
}
