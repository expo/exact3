import UIKit

/// The game receives a slot from down through up or cancellation. UIKit identities stay in this view.
@MainActor
final class TwoContactWorldView: WorldView {
  var twoContactInput = false {
    didSet {
      if twoContactInput != oldValue { touches = twoContactInput ? [nil, nil] : [] }
    }
  }
  private var touches: [UITouch?] = []

  override func forgetTouches() {
    super.forgetTouches()
    for slot in touches.indices { touches[slot] = nil }
  }

  override func touchesBegan(_ incoming: Set<UITouch>, with event: UIEvent?) {
    guard twoContactInput else { return super.touchesBegan(incoming, with: event) }
    guard acceptsInput, let handle else { return }
    let ordered = incoming.sorted { a, b in
      let p = a.location(in: self)
      let q = b.location(in: self)
      return (a.timestamp, p.x, p.y) < (b.timestamp, q.x, q.y)
    }
    for touch in ordered {
      guard let slot = touches.firstIndex(where: { $0 == nil }) else { return }
      guard !touches.contains(where: { $0 === touch }) else { continue }
      if send(touch, to: handle, slot: slot, phase: 0, event: event) { touches[slot] = touch }
    }
  }

  override func touchesMoved(_ incoming: Set<UITouch>, with event: UIEvent?) {
    guard twoContactInput else { return super.touchesMoved(incoming, with: event) }
    guard acceptsInput, let handle else { return }
    var samples: [(Int, UITouch)] = []
    for (slot, item) in touches.enumerated() {
      guard let touch = item, incoming.contains(touch) else { continue }
      for sample in event?.coalescedTouches(for: touch) ?? [touch] {
        samples.append((slot, sample))
      }
    }
    for (slot, sample) in samples.sorted(by: { ($0.1.timestamp, $0.0) < ($1.1.timestamp, $1.0) }) {
      _ = send(sample, to: handle, slot: slot, phase: 1, event: event)
    }
  }

  override func touchesEnded(_ incoming: Set<UITouch>, with event: UIEvent?) {
    guard twoContactInput else { return super.touchesEnded(incoming, with: event) }
    finish(incoming, phase: 2, event: event)
  }

  override func touchesCancelled(_ incoming: Set<UITouch>, with event: UIEvent?) {
    guard twoContactInput else { return super.touchesCancelled(incoming, with: event) }
    finish(incoming, phase: 3, event: event)
  }

  private func finish(_ incoming: Set<UITouch>, phase: UInt8, event: UIEvent?) {
    guard let handle else { return }
    for (slot, item) in touches.enumerated() {
      guard let touch = item, incoming.contains(touch) else { continue }
      _ = send(touch, to: handle, slot: slot, phase: phase, event: event)
      touches[slot] = nil
    }
  }

  private func send(
    _ touch: UITouch, to handle: OpaquePointer, slot: Int, phase: UInt8, event: UIEvent?
  ) -> Bool {
    let p = touch.location(in: self)
    let timestamp = touch.timestamp > 0 ? touch.timestamp : (event?.timestamp ?? 0)
    return exact_world_contact(handle, UInt8(slot), phase, Double(p.x), Double(p.y), timestamp)
  }
}
