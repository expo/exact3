// Standalone UIKit entry point for launching the Exact SDUI Showcase on iOS Simulator.
import UIKit

@main
final class SduiDemoAppDelegate: UIResponder, UIApplicationDelegate {
  func application(
    _ application: UIApplication,
    configurationForConnecting connectingSceneSession: UISceneSession,
    options: UIScene.ConnectionOptions
  ) -> UISceneConfiguration {
    let cfg = UISceneConfiguration(
      name: "Default Configuration",
      sessionRole: connectingSceneSession.role
    )
    cfg.delegateClass = SduiDemoSceneDelegate.self
    return cfg
  }
}

final class SduiDemoSceneDelegate: UIResponder, UIWindowSceneDelegate {
  var window: UIWindow?

  func scene(
    _ scene: UIScene,
    willConnectTo session: UISceneSession,
    options connectionOptions: UIScene.ConnectionOptions
  ) {
    guard let windowScene = scene as? UIWindowScene else { return }
    let rawUrl = ProcessInfo.processInfo.environment["EXACT_SDUI_URL"] ?? "http://127.0.0.1:8787"
    let url = URL(string: rawUrl) ?? URL(string: "http://127.0.0.1:8787")!
    let window = UIWindow(windowScene: windowScene)
    window.rootViewController = UINavigationController(
      rootViewController: SduiDemoViewController(baseURL: url)
    )
    self.window = window
    window.makeKeyAndVisible()
  }
}
