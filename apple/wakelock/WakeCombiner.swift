/// Combines the wake results of an application's windows into its one idle-timer switch
/// (LLP 1172.008.001 D2). It holds no platform object: the host tells it what each window
/// delivered and whether the window is in the foreground, writes what `apply` returns, and
/// tells `confirm` what the switch reads afterwards.
struct WakeCombiner {
  /// What one window's session delivered: the session, its incarnation and revision, and
  /// whether it wants the display awake.
  struct Delivery: Equatable {
    var session: UInt64
    var incarnation: UInt64
    var revision: UInt64
    var held: Bool
  }

  private var latest: [ObjectIdentifier: Delivery] = [:]
  private var foreground: Set<ObjectIdentifier> = []
  /// The setting the switch had before the first contribution, restored after the last.
  private var prior: Bool?
  /// The value last written, until the switch agrees with what the windows want.
  private var attempted: Bool?
  /// The writes this combiner has made to the switch.
  private(set) var writes = 0
  /// The switch did not take the last write. This is the host's refusal, kept apart from
  /// what the windows want (`desired`); the value is not written again until they want
  /// another.
  private(set) var refused = false

  /// Whether a foreground window's latest delivery wants the display awake.
  var desired: Bool {
    foreground.contains { latest[$0]?.held == true }
  }

  /// Keep a window's delivery unless it is older than or the same as the one kept for the
  /// same session. A later session replaces an earlier one whatever its stamp.
  @discardableResult
  mutating func deliver(_ window: ObjectIdentifier, _ delivery: Delivery) -> Bool {
    if let kept = latest[window], kept.session == delivery.session {
      let later =
        delivery.incarnation > kept.incarnation
        || (delivery.incarnation == kept.incarnation && delivery.revision > kept.revision)
      guard later else { return false }
    }
    latest[window] = delivery
    return true
  }

  /// A window entered or left the foreground, or its view was attached to or detached from
  /// a window. Only a foreground window contributes; its latest delivery is kept either
  /// way, so a window that returns holds again at once.
  mutating func setForeground(_ window: ObjectIdentifier, _ isForeground: Bool) {
    if isForeground {
      foreground.insert(window)
    } else {
      foreground.remove(window)
    }
  }

  /// A window's session ended or its view left: its contribution is released.
  mutating func detach(_ window: ObjectIdentifier) {
    latest[window] = nil
    foreground.remove(window)
  }

  /// The value to write to the switch, given the one it has, or nil where it already
  /// agrees or refused that value. Holding remembers the setting it found; releasing
  /// restores it.
  mutating func apply(current: Bool) -> Bool? {
    let target: Bool
    if desired {
      if prior == nil {
        prior = current
      }
      guard !current else { return settled() }
      target = true
    } else {
      guard let restore = prior else { return settled() }
      guard current != restore else {
        prior = nil
        return settled()
      }
      target = restore
    }
    if refused, attempted == target {
      return nil
    }
    attempted = target
    writes += 1
    return target
  }

  /// What the switch reads after a write: another value is a refusal.
  mutating func confirm(_ readBack: Bool) {
    guard let attempted else { return }
    refused = readBack != attempted
    if !refused, !desired {
      prior = nil
    }
  }

  private mutating func settled() -> Bool? {
    attempted = nil
    refused = false
    return nil
  }
}
