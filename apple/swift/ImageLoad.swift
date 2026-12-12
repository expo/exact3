import ObjectiveC
import UIKit

private final class ImageLoadAssocKey {
  static let token = ImageLoadAssocKey()
}

private struct ImageLoadIdentity: Equatable {
  let generation: UInt32
  let kind: UInt32
  let source: String
}

private struct PendingImageLoad {
  let identity: ImageLoadIdentity
  let requiresView: Bool
  weak var view: UIView?
}

/// Session-scoped coordinator for `<image load=...>` native event delivery (`P9`, `P12`).
/// Linked only when a plan binds `EventKind::Load` on an `Image` node.
@MainActor
final class ImageLoadHost {
  private var delivered: [UInt32: ImageLoadIdentity] = [:]
  private var pending: [UInt32: PendingImageLoad] = [:]
  private var flushPosted = false

  private static func assocKey() -> UnsafeRawPointer {
    UnsafeRawPointer(Unmanaged.passUnretained(ImageLoadAssocKey.token).toOpaque())
  }

  private static func attached(to view: SessionView) -> ImageLoadHost? {
    objc_getAssociatedObject(view, assocKey()) as? ImageLoadHost
  }

  private static func ensure(on view: SessionView) -> ImageLoadHost {
    if let existing = attached(to: view) { return existing }
    let created = ImageLoadHost()
    objc_setAssociatedObject(view, assocKey(), created, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    return created
  }

  static func detach(from view: SessionView) {
    if let existing = attached(to: view) {
      existing.delivered.removeAll()
      existing.pending.removeAll()
      existing.flushPosted = false
    }
    objc_setAssociatedObject(view, assocKey(), nil, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }

  static func syncSource(
    _ view: SessionView,
    id: UInt32,
    generation: UInt32,
    kind: UInt32,
    source: String
  ) {
    guard let host = attached(to: view) else { return }
    let identity = ImageLoadIdentity(generation: generation, kind: kind, source: source)
    if let previous = host.delivered[id], previous != identity {
      host.delivered.removeValue(forKey: id)
    }
    if let queued = host.pending[id], queued.identity != identity {
      host.pending.removeValue(forKey: id)
    }
  }

  static func reset(_ view: SessionView, id: UInt32) {
    guard let host = attached(to: view) else { return }
    host.delivered.removeValue(forKey: id)
    host.pending.removeValue(forKey: id)
  }

  static func notifyLoaded(
    _ sessionView: SessionView,
    id: UInt32,
    generation: UInt32,
    kind: UInt32,
    source: String,
    view: UIView?
  ) {
    guard !source.isEmpty else { return }
    let host = ensure(on: sessionView)
    let identity = ImageLoadIdentity(generation: generation, kind: kind, source: source)
    if host.delivered[id] == identity || host.pending[id]?.identity == identity {
      return
    }
    host.pending[id] = PendingImageLoad(
      identity: identity, requiresView: view != nil, view: view)
    if host.flushPosted { return }
    host.flushPosted = true
    DispatchQueue.main.async { [weak host, weak sessionView] in
      host?.flush(sessionView)
    }
  }

  static func resume(_ sessionView: SessionView) {
    guard let host = attached(to: sessionView), !host.pending.isEmpty, !host.flushPosted else {
      return
    }
    host.flush(sessionView)
  }

  private func flush(_ sessionView: SessionView?) {
    flushPosted = false
    guard let sessionView, sessionView.session != nil, sessionView.acknowledgement == nil,
      let applied = sessionView.snapshot
    else { return }
    if delivered.count > sessionView.views.count + 64 {
      delivered = delivered.filter { applied.node($0.key) != nil }
    }
    // Deliver at most one image load per turn so its runPosted/take can advance
    // the snapshot revision and inner shown identity before the next image fires.
    for id in pending.keys.sorted() {
      guard let entry = pending.removeValue(forKey: id) else { continue }
      if entry.requiresView {
        guard let expectedView = entry.view, sessionView.views[id] === expectedView else {
          continue
        }
      }
      guard let mounted = applied.node(id), mounted.generation == entry.identity.generation else {
        continue
      }
      guard sessionView.currentImageSource(applied, id) == entry.identity.source else {
        continue
      }
      guard let current: ExactSceneImageSource = applied.row(id, .imagesource),
        current.kind == entry.identity.kind
      else { continue }
      guard let target = applied.nativeTarget(id) else { continue }
      if sessionView.nativeInput(target, .load) {
        delivered[id] = entry.identity
        if !pending.isEmpty {
          flushPosted = true
          DispatchQueue.main.async { [weak self, weak sessionView] in
            self?.flush(sessionView)
          }
        }
        return
      }
    }
  }
}
