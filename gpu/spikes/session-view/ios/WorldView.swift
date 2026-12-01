import UIKit

/// The world's view: a view whose layer is a `CAMetalLayer`. The main thread
/// makes it and forwards what UIKit hands it; the frame thread presents to its layer.
final class SpikeWorldView: UIView {
  override class var layerClass: AnyClass { CAMetalLayer.self }
  var mount: UnsafeMutableRawPointer?

  override init(frame: CGRect) {
    super.init(frame: frame)
    isOpaque = true
    // A picture of an old size stays where it was, never stretched.
    layer.contentsGravity = .topLeft
  }
  required init?(coder: NSCoder) { preconditionFailure("made with a frame") }

  /// Each coalesced sample crosses with its own timestamp, in order.
  private func forward(_ touches: Set<UITouch>, _ event: UIEvent?, _ kind: UInt32) {
    guard let mount else { return }
    for touch in touches {
      for sample in event?.coalescedTouches(for: touch) ?? [touch] {
        exact_spike_input(mount, sample.timestamp, kind)
      }
    }
  }
  override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
    forward(touches, event, 1)
  }
  override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
    forward(touches, event, 2)
  }
}
