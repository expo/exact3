// Adapted from expo/exact b7232e06 (MIT, see LICENSE)
import Foundation

/// One UI update as a passive recorder (`UpdateRecorder`) hears its phases (UIUpdateActionPhase.h): when they began
/// and ended, the recorder's own time in it, and what it read as each commit ended. An update that dispatched
/// low-latency events (Apple Pencil's) commits twice, and the last commit's readings are the update's: what it
/// committed, against its completion deadline. Seconds on the media clock.
struct UpdateTimes {
  /// When its event dispatch began and ended, and its display links' callbacks
  var began = 0.0, eventsEnded = 0.0, linksBegan = 0.0, linksEnded = 0.0
  /// The recorder's own main-thread time in it
  var own = 0.0
  /// The number of the presentation probe's drawable it presented
  var drawable: Int?
  /// When the commit running began, how long the commits that ended took, and when the last ended
  private(set) var commitBegan = 0.0, committing = 0.0, committed = 0.0
  /// As its last commit ended: the followed scroller's offset and phase, which of the recording's taken scrollers it
  /// was, and the update's completion deadline
  private(set) var scroll: (Double, String)?, taken = -1, deadline = 0.0

  mutating func commitBegins(at now: Double) { commitBegan = now }

  mutating func commitEnded(at now: Double, scroll: (Double, String)?, taken: Int, deadline: Double)
  {
    committing += now - commitBegan
    committed = now
    (self.scroll, self.taken, self.deadline) = (scroll, taken, deadline)
  }

  /// Whether the recorder heard it from its event dispatch to a commit's end, as a kept frame needs
  var heard: Bool { began > 0 && committed > 0 }
  /// How far past its completion deadline its last commit ended, seconds
  var overrun: Double { max(0, committed - deadline) }
}
