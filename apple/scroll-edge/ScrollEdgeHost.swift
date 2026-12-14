import ObjectiveC
import UIKit

@MainActor private final class ScrollEdgeHostAssocKey {
  static let token = ScrollEdgeHostAssocKey()
}

/// Opt-in UIKit iOS 26+ `UIScrollView` edge-effect presenter (`LLP 1172.002` E7, `P9` opt-in link
/// unit, `P12` session-scoped via associated object on `SessionView`).
///
/// Apply only authored edge overrides. Keep the outgoing presentation intact
/// through an interactive pop and reset styles and visibility before reuse.
@MainActor
final class ScrollEdgeHost {
  private var active: Set<UInt32> = []

  private static func assocKey() -> UnsafeRawPointer {
    UnsafeRawPointer(Unmanaged.passUnretained(ScrollEdgeHostAssocKey.token).toOpaque())
  }

  static func attached(to view: SessionView) -> ScrollEdgeHost? {
    objc_getAssociatedObject(view, assocKey()) as? ScrollEdgeHost
  }

  static func ensure(on view: SessionView) -> ScrollEdgeHost {
    if let existing = attached(to: view) { return existing }
    let host = ScrollEdgeHost()
    objc_setAssociatedObject(view, assocKey(), host, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    return host
  }

  static func detach(from view: SessionView) {
    guard let host = attached(to: view) else { return }
    for id in host.active {
      if let child = view.views[id] {
        resetEffects(on: child)
      }
    }
    host.active.removeAll()
    objc_setAssociatedObject(view, assocKey(), nil, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }

  private static func scrollView(for view: UIView) -> UIScrollView? {
    guard let scroll = view as? UIScrollView, !(scroll is UITextView) else { return nil }
    return scroll
  }

  private static func applyEffect(_ row: ExactSceneScrollEdge?, to scroll: UIScrollView) {
    guard #available(iOS 26.0, *) else { return }
    let rtl = scroll.effectiveUserInterfaceLayoutDirection == .rightToLeft
    let uniform = row?.effect ?? 0
    let soft = row?.soft ?? 0
    let hard = row?.hard ?? 0
    let hidden = row?.hidden ?? 0
    func set(_ edge: UIScrollEdgeEffect, _ physical: UInt32, _ logical: UInt32 = 0) {
      // A direction-relative style takes precedence over the physical side.
      let bit = (soft | hard) & logical == 0 ? physical : logical
      let style: UIScrollEdgeEffect.Style
      if hard & bit != 0 || uniform == 2 {
        style = .hard
      } else if soft & bit != 0 || uniform == 1 {
        style = .soft
      } else {
        style = .automatic
      }
      let hide = uniform == 3 || hidden & (physical | logical) != 0
      if edge.style != style { edge.style = style }
      if edge.isHidden != hide { edge.isHidden = hide }
    }
    set(scroll.topEdgeEffect, 1)
    set(scroll.rightEdgeEffect, 2, rtl ? 16 : 32)
    set(scroll.bottomEdgeEffect, 4)
    set(scroll.leftEdgeEffect, 8, rtl ? 32 : 16)
  }

  static func resetEffects(on view: UIView) {
    guard let scroll = scrollView(for: view) else { return }
    applyEffect(nil, to: scroll)
  }

  func isTracking(_ id: UInt32) -> Bool {
    active.contains(id)
  }

  func sync(_ id: UInt32, on session: SessionView) {
    guard let view = session.views[id], let scroll = Self.scrollView(for: view) else {
      active.remove(id)
      return
    }
    guard let snapshot = session.snapshot,
      let row: ExactSceneScrollEdge = snapshot.row(id, .scrolledge)
    else {
      if active.remove(id) != nil {
        Self.applyEffect(nil, to: scroll)
      }
      return
    }
    active.insert(id)
    Self.applyEffect(row, to: scroll)
  }

  func retire(_ id: UInt32, _ view: UIView?, keepingDisplay: Bool) {
    if active.remove(id) != nil, !keepingDisplay, let view {
      Self.resetEffects(on: view)
    }
  }

  func resetRecycled(_ id: UInt32, _ view: UIView) {
    active.remove(id)
    Self.resetEffects(on: view)
  }
}

extension SessionView {
  func syncScrollEdgeFace(_ id: UInt32) {
    if let view = views[id], view is UIScrollView, !(view is UITextView),
      let snapshot, snapshot.row(id, .scrolledge) as ExactSceneScrollEdge? != nil
    {
      ScrollEdgeHost.ensure(on: self).sync(id, on: self)
    } else {
      ScrollEdgeHost.attached(to: self)?.sync(id, on: self)
    }
  }

  func retireScrollEdge(_ id: UInt32, _ view: UIView?, keepingDisplay: Bool) {
    ScrollEdgeHost.attached(to: self)?.retire(id, view, keepingDisplay: keepingDisplay)
  }

  func resetRecycledScrollEdgeView(_ id: UInt32, _ view: UIView) {
    ScrollEdgeHost.attached(to: self)?.resetRecycled(id, view)
  }

  func detachScrollEdgeHost() {
    ScrollEdgeHost.detach(from: self)
  }
}
