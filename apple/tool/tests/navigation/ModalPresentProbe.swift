import UIKit

/// Checks `presentModal` against UIKit: its answer is whether UIKit presented, it presents
/// nothing from a presenter that is outside a window, mid-transition or presenting, and a
/// modal it could not present is presented by its retry once the transition ends.
@MainActor final class ModalChecks {
  let root: UIViewController
  var failures: [String] = []
  var retries = 0
  var steps: [() -> Void] = []

  init(root: UIViewController) { self.root = root }

  func check(_ ok: Bool, _ message: String) {
    if !ok { failures.append(message) }
  }

  /// Presents `modal` from `host`, checking the answer against what UIKit did; the retry
  /// presents again and counts.
  @discardableResult
  func present(_ modal: UIViewController, from host: UIViewController, _ step: String) -> Bool {
    let answer = presentModal(modal, from: host) { [weak self, weak modal, weak host] in
      guard let self, let modal, let host else { return }
      self.retries += 1
      self.present(modal, from: host, "\(step), retried")
    }
    check(
      answer == (modal.presentingViewController != nil),
      "\(step): the answer \(answer) disagreed with what UIKit presented")
    return answer
  }

  func later(_ seconds: Double = 0.4, _ next: @escaping @MainActor () -> Void) {
    DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { next() }
  }

  func run(done: @escaping @MainActor ([String]) -> Void) {
    // A presenter outside a window presents nothing and schedules nothing.
    let windowless = UIViewController()
    let stray = UINavigationController(rootViewController: UIViewController())
    check(!present(stray, from: windowless, "windowless"), "a presenter outside a window presented")
    let cover = UINavigationController(rootViewController: UIViewController())
    let first = UINavigationController(rootViewController: UIViewController())
    let second = UINavigationController(rootViewController: UIViewController())
    let third = UINavigationController(rootViewController: UIViewController())
    later {
      self.check(self.retries == 0, "a windowless presenter scheduled a retry")
      // A presenter mid-presentation presents nothing until its presentation ends.
      self.root.present(cover, animated: false)
      self.check(cover.isBeingPresented, "the cover was not mid-presentation")
      self.check(
        !self.present(first, from: cover, "mid-presentation"),
        "a modal was presented from a presenter mid-presentation")
      self.later {
        self.check(
          first.presentingViewController === cover,
          "a modal waiting on a presentation in progress was not presented when it ended")
        // A presenter whose modal is being dismissed presents nothing until it is gone.
        let retried = self.retries
        first.dismiss(animated: true)
        self.check(
          !self.present(second, from: cover, "mid-dismissal"),
          "a modal was presented over a modal being dismissed")
        self.later(1.0) {
          self.check(self.retries > retried, "a modal waiting on a dismissal was never retried")
          self.check(
            second.presentingViewController === cover,
            "a modal waiting on a dismissal was not presented when it ended")
          // A presenter showing a settled modal presents nothing and schedules nothing.
          let settled = self.retries
          self.check(
            !self.present(third, from: cover, "presenting"),
            "a modal was presented over a presenter that presents")
          self.later {
            self.check(self.retries == settled, "a settled presenter scheduled a retry")
            second.dismiss(animated: false) {
              third.modalPresentationStyle = .pageSheet
              UIView.performWithoutAnimation {
                self.check(
                  self.present(third, from: cover, "after dismissal"),
                  "a ready presenter did not present")
                self.check(
                  !UIView.areAnimationsEnabled, "sheet changed the surrounding animation policy")
              }
              self.check(
                third.transitionCoordinator?.isAnimated == true,
                "the sheet appeared without a UIKit transition")
              done(self.failures)
            }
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
  var checks: ModalChecks?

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
    let checks = ModalChecks(root: root)
    self.checks = checks
    DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) {
      checks.run { failures in
        let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
        let data = try! JSONSerialization.data(withJSONObject: ["failures": failures])
        try! data.write(to: docs.appendingPathComponent("modal-present.json"), options: .atomic)
      }
    }
  }
}
