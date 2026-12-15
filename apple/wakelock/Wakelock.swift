#if canImport(UIKit)
  import UIKit

  @MainActor private let coordinatorKey = unsafeBitCast(
    WakeCoordinator.self, to: UnsafeRawPointer.self)

  /// Read the session's committed wake result after a take, and apply what the windows
  /// together want (LLP 1172.008.001 D2).
  @MainActor
  func syncWakelock(_ view: SessionView) {
    WakeCoordinator.attached(create: true)?.sync(view)
  }

  /// The view was attached to or detached from a window. Attaching reads the committed
  /// result at once, though it may have changed before. Detaching releases the view's
  /// contribution and keeps its delivery for when it returns, unless the view is shown
  /// through a modal it presents in a foreground window.
  @MainActor
  func updateWakelockWindow(_ view: SessionView) {
    WakeCoordinator.attached(create: view.window != nil)?.sync(view)
  }

  /// The view's session has ended: release its contribution.
  @MainActor
  func closeWakelock(_ view: SessionView) {
    WakeCoordinator.attached(create: false)?.close(view)
  }

  /// The application's idle-timer switch is shared by every window, so one coordinator,
  /// held by the application object that owns the switch, combines their results. A
  /// window in the background contributes nothing; returning to the foreground reads its
  /// session's result again. No background CPU time is asked for.
  @MainActor
  private final class WakeCoordinator {
    private final class Weak {
      weak var view: SessionView?
      init(_ view: SessionView) { self.view = view }
    }

    private var combiner = WakeCombiner()
    private var views: [ObjectIdentifier: Weak] = [:]
    private var observers: [NSObjectProtocol] = []

    static func attached(create: Bool) -> WakeCoordinator? {
      let app = UIApplication.shared
      if let held = objc_getAssociatedObject(app, coordinatorKey) as? WakeCoordinator {
        return held
      }
      guard create else { return nil }
      let made = WakeCoordinator()
      objc_setAssociatedObject(app, coordinatorKey, made, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
      return made
    }

    func sync(_ view: SessionView) {
      let id = ObjectIdentifier(view)
      if views[id] == nil {
        views[id] = Weak(view)
        observe()
      }
      read(view, id)
      combiner.setForeground(id, Self.isForeground(view))
      apply()
    }

    func close(_ view: SessionView) {
      let id = ObjectIdentifier(view)
      views[id] = nil
      combiner.detach(id)
      apply()
      if views.isEmpty {
        for observer in observers {
          NotificationCenter.default.removeObserver(observer)
        }
        observers = []
      }
    }

    private func read(_ view: SessionView, _ id: ObjectIdentifier) {
      guard let session = view.session else { return }
      var record = ExactWakeRecord()
      guard readWakelock(session, &record) else { return }
      let delivery = WakeCombiner.Delivery(
        session: view.snapshot.map { UInt64($0.header.session) } ?? 0,
        incarnation: record.incarnation, revision: record.revision, held: record.held)
      combiner.deliver(id, delivery)
    }

    /// A scene changed state: each window contributes as its scene now stands, and one
    /// back in the foreground reads its session's latest result.
    private func resample() {
      for (id, weak) in views {
        guard let view = weak.view else {
          views[id] = nil
          combiner.detach(id)
          continue
        }
        let foreground = Self.isForeground(view)
        if foreground {
          read(view, id)
        }
        combiner.setForeground(id, foreground)
      }
      apply()
    }

    private func apply() {
      let app = UIApplication.shared
      if let value = combiner.apply(current: app.isIdleTimerDisabled) {
        app.isIdleTimerDisabled = value
        combiner.confirm(app.isIdleTimerDisabled)
        if combiner.refused {
          NSLog("UIKit declined the idle timer change requested by wakelock")
        }
      }
    }

    private func observe() {
      guard observers.isEmpty else { return }
      let names: [Notification.Name] = [
        UIScene.willEnterForegroundNotification, UIScene.didActivateNotification,
        UIScene.didEnterBackgroundNotification, UIScene.didDisconnectNotification,
      ]
      observers = names.map { name in
        NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) {
          [weak self] _ in
          MainActor.assumeIsolated { self?.resample() }
        }
      }
    }

    private static func isForeground(_ view: SessionView) -> Bool {
      var window = view.window
      #if NAVIGATION
        window = window ?? view.modals.presentedWindow
      #endif
      guard let state = window?.windowScene?.activationState else { return false }
      return state == .foregroundActive || state == .foregroundInactive
    }
  }
#endif
