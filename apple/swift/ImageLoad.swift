import Foundation
import ObjectiveC

#if !os(macOS)
  import UIKit

  extension SessionView {
    fileprivate var imageResultsReady: Bool { acknowledgement == nil }

    fileprivate func postImageResult(_ applied: Snapshot, _ id: UInt32, _ event: SceneNativeEvent)
      -> Bool
    {
      guard let target = applied.nativeTarget(id) else { return false }
      return nativeInput(target, event)
    }
  }
#endif

private struct ImageLoadIdentity: Equatable {
  let generation: UInt32
  let kind: UInt32
  let source: String

  static func == (lhs: Self, rhs: Self) -> Bool {
    lhs.generation == rhs.generation && lhs.kind == rhs.kind
      && lhs.source.utf8.elementsEqual(rhs.source.utf8)
  }
}

private struct PendingImageLoad {
  let identity: ImageLoadIdentity
  let event: SceneNativeEvent
  let requiresView: Bool
  weak var view: AnyObject?
}

/// Session-scoped coordinator for native image results (`P9`, `P12`).
/// Linked only when a plan binds `load` or `error` on an `Image` node.
@MainActor
final class ImageLoadHost {
  private var delivered: [UInt32: ImageLoadIdentity] = [:]
  private var pending: [UInt32: PendingImageLoad] = [:]
  private var flushPosted = false
  private enum Phase { case applying, accepted, refused }
  private var phase = Phase.accepted

  private static let token = NSObject()
  private static let key = UnsafeRawPointer(Unmanaged.passUnretained(token).toOpaque())

  private static func attached(to view: SessionView) -> ImageLoadHost? {
    objc_getAssociatedObject(view, key) as? ImageLoadHost
  }

  private static func ensure(on view: SessionView) -> ImageLoadHost {
    if let existing = attached(to: view) { return existing }
    let created = ImageLoadHost()
    objc_setAssociatedObject(view, key, created, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    return created
  }

  static func detach(from view: SessionView) {
    attached(to: view)?.pending.removeAll()
    objc_setAssociatedObject(view, key, nil, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }

  static func syncSource(
    _ view: SessionView, id: UInt32, generation: UInt32, kind: UInt32, source: String
  ) {
    guard let host = attached(to: view) else { return }
    let identity = ImageLoadIdentity(generation: generation, kind: kind, source: source)
    if host.delivered[id] != identity { host.delivered[id] = nil }
    if host.pending[id]?.identity != identity { host.pending[id] = nil }
  }

  static func reset(_ view: SessionView, id: UInt32) {
    guard let host = attached(to: view) else { return }
    host.delivered.removeValue(forKey: id)
    host.pending.removeValue(forKey: id)
  }

  static func notify(
    _ sessionView: SessionView,
    id: UInt32,
    generation: UInt32,
    kind: UInt32,
    source: String,
    view: AnyObject?,
    event: SceneNativeEvent
  ) {
    guard !source.isEmpty else { return }
    let host = ensure(on: sessionView)
    let identity = ImageLoadIdentity(generation: generation, kind: kind, source: source)
    guard host.phase != .refused, host.delivered[id] != identity,
      host.pending[id]?.identity != identity
    else { return }
    host.pending[id] = PendingImageLoad(
      identity: identity, event: event, requiresView: view != nil, view: view)
    host.schedule(sessionView)
  }

  private func schedule(_ view: SessionView) {
    guard !flushPosted, phase == .accepted, !pending.isEmpty else { return }
    flushPosted = true
    DispatchQueue.main.async { [weak self, weak view] in self?.flush(view) }
  }

  static func resume(_ sessionView: SessionView) {
    guard let host = attached(to: sessionView), !host.flushPosted else { return }
    host.flush(sessionView)
  }

  private func flush(_ sessionView: SessionView?) {
    flushPosted = false
    guard let sessionView, sessionView.session != nil, phase == .accepted,
      sessionView.imageResultsReady,
      let applied = sessionView.snapshot
    else { return }
    if delivered.count > sessionView.views.count + 64 {
      delivered = delivered.filter { applied.node($0.key) != nil }
    }
    // Deliver at most one image event per turn so its runPosted/take can advance
    // the snapshot revision and inner shown identity before the next image fires.
    for id in pending.keys.sorted() {
      guard let entry = pending.removeValue(forKey: id) else { continue }
      if entry.requiresView {
        guard let view = entry.view, sessionView.views[id] === view else { continue }
      }
      guard let node = applied.node(id),
        let row: ExactSceneImageSource = applied.row(id, .imagesource)
      else { continue }
      let current = ImageLoadIdentity(
        generation: node.generation, kind: row.kind,
        source: sessionView.currentImageSource(applied, id))
      guard current == entry.identity else { continue }
      // The action can synchronously apply a new source, retiring this identity.
      delivered[id] = entry.identity
      if sessionView.postImageResult(applied, id, entry.event) {
        schedule(sessionView)
        return
      }
      if delivered[id] == entry.identity { delivered.removeValue(forKey: id) }
    }
  }
}
