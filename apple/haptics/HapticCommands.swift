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
  guard !cues.isEmpty else { return }
  let feedback = HapticFeedback.forSession(view)
  for cue in cues { feedback.play(cue, in: view) }
}
