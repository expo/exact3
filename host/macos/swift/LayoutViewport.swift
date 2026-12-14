/// Compare the window used by successive placements. A change in host
/// geometry moves its contents directly, even for an opted-in card.
@MainActor struct MacLayoutViewport {
  static let enabled = true
  private var size = CGSize.zero
  private var insets = NSEdgeInsets()

  mutating func changed(_ host: SessionView) -> Bool {
    let next = host.bounds.size
    let safe = host.safeAreaInsets
    if size == next && NSEdgeInsetsEqual(insets, safe) {
      return host.placementScale != host.textScale
    }
    size = next
    insets = safe
    return true
  }
}
