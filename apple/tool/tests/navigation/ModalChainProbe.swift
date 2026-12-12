import UIKit

/// Drives a `ModalChain` as `SessionView` does: each install retires, then presents its groups
/// above one presenter, and a retry or a window entry presents again while a group waits.
@MainActor final class ChainSession {
  let chain = ModalChain()
  let presenter: UIViewController
  var desired: [UInt32] = []
  var retries = 0
  var sheet = false

  init(presenter: UIViewController) { self.presenter = presenter }

  func install(_ groups: [UInt32]) {
    desired = groups
    present()
  }

  private func present() {
    chain.retire(keeping: Set(desired))
    chain.present(
      desired.map { (group: $0, outlet: $0) }, above: presenter,
      make: { _, registered in
        if let registered { return registered }
        let nav = UINavigationController(rootViewController: UIViewController())
        if self.sheet { nav.modalPresentationStyle = .pageSheet }
        return nav
      },
      retry: { [weak self] in
        self?.retries += 1
        self?.presentWaiting()
      })
  }

  /// As `SessionView.presentWaitingModals`, which a retry and a window entry run.
  func presentWaiting() {
    if chain.waiting(desired, above: presenter) { present() }
  }

  /// Whether UIKit presents exactly `groups` above the presenter, each from the one before,
  /// and the chain records that order.
  func presents(_ groups: [UInt32]) -> Bool {
    var host = presenter
    for group in groups {
      guard let nav = chain.navigation[group], nav.presentingViewController === host,
        !nav.isBeingDismissed
      else { return false }
      host = nav
    }
    return host.presentedViewController == nil && chain.order == groups
  }

  var summary: String {
    "order \(chain.order), recorded \(chain.navigation.keys.sorted()), retries \(retries)"
  }
}

@MainActor final class ChainChecks {
  let scene: UIWindowScene
  var failures: [String] = []
  var windows: [UIWindow] = []

  init(scene: UIWindowScene) { self.scene = scene }

  func check(_ ok: Bool, _ message: @autoclosure () -> String) {
    if !ok { failures.append(message()) }
  }

  func later(_ seconds: Double = 0.6, _ next: @escaping @MainActor () -> Void) {
    DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { next() }
  }

  /// A window of its own showing `root`.
  func show(_ root: UIViewController) {
    let window = UIWindow(windowScene: scene)
    window.rootViewController = root
    window.isHidden = false
    windows.append(window)
  }

  func run(done: @escaping @MainActor ([String]) -> Void) {
    let fast = ChainSession(presenter: UIViewController())
    fast.sheet = true
    show(fast.presenter)
    // A presenter outside a window presents and records nothing; once its view enters one,
    // the waiting group is presented.
    let outside = UIViewController()
    let waiting = ChainSession(presenter: outside)
    waiting.sheet = true
    waiting.install([1])
    check(
      waiting.chain.navigation.isEmpty && waiting.chain.order.isEmpty,
      "a group presented from outside a window was recorded: \(waiting.summary)")
    show(outside)
    // A presenter mid-presentation declines: no group is recorded until UIKit takes it, and
    // the groups are presented when the presentation ends.
    let busyRoot = UIViewController()
    show(busyRoot)
    let cover = UIViewController()
    let rolled = ChainSession(presenter: cover)
    // A presenter with one group presented, asked for a group before it.
    let reorderRoot = UIViewController()
    show(reorderRoot)
    let reordered = ChainSession(presenter: reorderRoot)
    // A presenter with two groups presented, asked for the second alone.
    let shrinkRoot = UIViewController()
    show(shrinkRoot)
    let shrunk = ChainSession(presenter: shrinkRoot)
    later {
      fast.install([1])
      fast.install([])
      waiting.presentWaiting()
      busyRoot.present(cover, animated: false)
      self.check(cover.isBeingPresented, "the cover was not mid-presentation")
      rolled.install([1, 2])
      self.check(
        rolled.chain.navigation.isEmpty && rolled.chain.order.isEmpty,
        "a group UIKit did not present was recorded: \(rolled.summary)")
      reordered.install([2])
      shrunk.install([1, 2])
      self.later {
        self.check(
          waiting.presents([1]),
          "a group waiting for a window was not presented once its presenter entered one: "
            + waiting.summary)
        self.check(
          rolled.presents([1, 2]),
          "groups that waited on a presentation were not presented when it ended: "
            + rolled.summary)
        self.check(reordered.presents([2]), "the group [B] was not presented: \(reordered.summary)")
        reordered.install([1, 2])
        self.check(
          shrunk.presents([1, 2]), "the chain [A, B] was not presented: \(shrunk.summary)")
        let first = shrunk.chain.navigation[1]
        shrunk.install([2])
        self.later(1.2) {
          self.check(
            shrunk.presents([2]) && first != nil && first?.presentingViewController == nil
              && first?.viewIfLoaded?.window == nil,
            "the chain [A, B] did not become [B]: \(shrunk.summary)")
          self.check(shrunk.retries < 40, "the shrunk chain retried \(shrunk.retries) times")
          self.check(
            reordered.presents([1, 2]),
            "the chain [B] did not become [A, B]: \(reordered.summary)")
          self.check(
            reordered.retries < 40, "the reordered chain retried \(reordered.retries) times")
          let sheet = waiting.chain.navigation[1]
          UIView.performWithoutAnimation { waiting.install([]) }
          self.check(
            sheet?.transitionCoordinator?.isAnimated == true,
            "the sheet disappeared without a UIKit transition")
          waiting.install([2])
          self.check(fast.presents([]), "close during presentation left a sheet: \(fast.summary)")
          rolled.install([])
          self.later(1.5) {
            self.check(rolled.presents([]), "nested dismissal left a sheet: \(rolled.summary)")
            self.check(
              sheet?.presentingViewController == nil && waiting.presents([2]),
              "reopening during dismissal lost the next sheet: \(waiting.summary)")
            done(self.failures)
          }
        }
      }
    }
  }
}

@main final class AppDelegate: UIResponder, UIApplicationDelegate {
  func application(
    _ app: UIApplication, configurationForConnecting s: UISceneSession,
    options: UIScene.ConnectionOptions
  ) -> UISceneConfiguration {
    let cfg = UISceneConfiguration(name: "Exact", sessionRole: s.role)
    cfg.delegateClass = SceneDelegate.self
    return cfg
  }
}

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
  var window: UIWindow?
  var checks: ChainChecks?

  func scene(
    _ scene: UIScene, willConnectTo session: UISceneSession,
    options: UIScene.ConnectionOptions
  ) {
    guard let ws = scene as? UIWindowScene else { return }
    let root = UIViewController()
    root.view.backgroundColor = .systemBackground
    let w = UIWindow(windowScene: ws)
    w.rootViewController = root
    window = w
    w.makeKeyAndVisible()
    let checks = ChainChecks(scene: ws)
    self.checks = checks
    DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) {
      checks.run { failures in
        let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
        let data = try! JSONSerialization.data(withJSONObject: ["failures": failures])
        try! data.write(to: docs.appendingPathComponent("modal-chain.json"), options: .atomic)
      }
    }
  }
}
